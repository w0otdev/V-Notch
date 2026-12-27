//! Native download regressions using only an in-process loopback HTTP fixture.
#![cfg(all(windows, feature = "ffi-exports"))]
#![allow(clippy::unwrap_used, reason = "Test assertions fail on fixture errors")]
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use vnotch_core::VnCoreError;
use vnotch_rust::sys::download::{DownloadConfig, DownloadRequest};

fn config(url: String, max_bytes: usize) -> DownloadConfig {
    DownloadConfig {
        url,
        timeout_ms: 2000,
        max_bytes,
    }
}

fn read_request_headers(stream: &mut TcpStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut request = [0; 4096];
    let mut read = 0;
    // Wait for a complete request so Hyper never receives an unsolicited response.
    while !request[..read].windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let received = stream.read(&mut request[read..]).unwrap();
        assert!(
            received > 0,
            "request headers must finish within 4096 bytes"
        );
        read += received;
    }
}

fn response(raw: &'static [u8], max_bytes: usize) -> Result<Vec<u8>, VnCoreError> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/image", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request_headers(&mut stream);
        let _ = stream.write_all(raw);
    });
    let result = DownloadRequest::new_http_loopback_for_test(config(url, max_bytes))
        .unwrap()
        .send();
    server.join().unwrap();
    result
}

#[test]
fn fetches_bounded_body_and_rejects_oversized_headers_and_chunks() {
    assert_eq!(
        response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
            3
        )
        .unwrap(),
        b"abc"
    );
    assert!(
        response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\n",
            3
        )
        .is_err()
    );
    assert!(response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\nabcd\r\n0\r\n\r\n", 3).is_err());
    assert!(
        response(
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1\r\nContent-Length: 0\r\n\r\n",
            3
        )
        .is_err()
    );
    assert!(response(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n", 3).is_err());
}

#[test]
fn rejects_invalid_config_and_pre_cancel_without_network() {
    assert!(DownloadRequest::new(config("file:///C:/Windows/win.ini".to_owned(), 10)).is_err());
    assert!(DownloadRequest::new(config("http://example.com/image.png".to_owned(), 10)).is_err());
    assert!(DownloadRequest::new(config("http://127.0.0.1:1".to_owned(), 10)).is_err());
    assert!(
        DownloadRequest::new(config("https://user:password@example.com/".to_owned(), 10)).is_err()
    );
    assert!(
        DownloadRequest::new_http_loopback_for_test(config("http://127.0.0.1:1".to_owned(), 0))
            .is_err()
    );
    let request =
        DownloadRequest::new_http_loopback_for_test(config("http://127.0.0.1:1".to_owned(), 10))
            .unwrap();
    request.cancel();
    assert!(matches!(request.send(), Err(VnCoreError::Cancelled)));
}

#[test]
fn cancels_a_pending_body_read_promptly() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let request = Arc::new(
        DownloadRequest::new_http_loopback_for_test(config(
            format!("http://{}/", listener.local_addr().unwrap()),
            10,
        ))
        .unwrap(),
    );
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (finish_tx, finish_rx) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        read_request_headers(&mut stream);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n")
            .unwrap();
        ready_tx.send(()).unwrap();
        let _ = finish_rx.recv_timeout(Duration::from_secs(3));
    });
    let worker_request = Arc::clone(&request);
    let worker = thread::spawn(move || worker_request.send());
    ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let start = Instant::now();
    request.cancel();
    assert!(matches!(
        worker.join().unwrap(),
        Err(VnCoreError::Cancelled)
    ));
    assert!(start.elapsed() < Duration::from_secs(1));
    let _ = finish_tx.send(());
    server.join().unwrap();
}
