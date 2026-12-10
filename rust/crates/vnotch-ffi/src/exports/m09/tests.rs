//! Unit, Miri pointer-safety, and OS integration tests for M09 Spotlight FFI exports.

use std::ptr::{null, null_mut};

use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};

use super::*;

fn u32_len(len: usize) -> u32 {
    u32::try_from(len).unwrap()
}

fn take_owned_string(bytes: VnOwnedBytes) -> String {
    if bytes.ptr.is_null() || bytes.len == 0 {
        return String::new();
    }
    // SAFETY: `bytes` came from `VnOwnedBytes` returned by our FFI export.
    let s = unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len as usize) }.to_vec();
    assert_eq!(vn_free_bytes(bytes.ptr, bytes.len), VnStatus::Ok as i32);
    String::from_utf8(s).unwrap()
}

#[test]
fn miri_safe_abi_null_and_misaligned_rejections() {
    let inv = VnStatus::InvalidArg as i32;
    assert_eq!(vn_spotlight_event_session_create(0, null_mut()), inv);
    assert_eq!(vn_spotlight_engine_create(0, null(), 0, null_mut()), inv);
    assert_eq!(vn_spotlight_ai_create(0, null_mut()), inv);
    assert_eq!(vn_chat_repo_create(0, null(), null_mut()), inv);
    assert_eq!(vn_spotlight_ai_prune_context(null(), 5, null_mut()), inv);
    let mut out = VnOwnedBytes::empty();
    let bad_utf8 = [0xFFu8, 0xFEu8];
    assert_eq!(
        vn_spotlight_ai_prune_context(bad_utf8.as_ptr(), 2, &raw mut out),
        inv
    );
    let fmt = VnSpotlightModelFormatReq {
        model_utf8: null(),
        model_len: 3,
        _pad0: 0,
        provider_utf8: null(),
        provider_len: 0,
        _pad1: 0,
    };
    assert_eq!(
        vn_spotlight_ai_format_model_name(&raw const fmt, &raw mut out),
        inv
    );
}

#[test]
fn miri_safe_ai_prune_and_format_exports() {
    let msgs = r#"[{"Role":"user","Content":"hello"},{"Role":"assistant","Content":"world"}]"#;
    let mut out = VnOwnedBytes::empty();
    assert_eq!(
        vn_spotlight_ai_prune_context(msgs.as_ptr(), u32_len(msgs.len()), &raw mut out),
        0
    );
    let pruned = take_owned_string(out);
    assert!(pruned.contains("hello") && pruned.contains("world"));

    let (model, prov) = (b"gpt-4o", b"OpenAI");
    let req = VnSpotlightModelFormatReq {
        model_utf8: model.as_ptr(),
        model_len: u32_len(model.len()),
        _pad0: 0,
        provider_utf8: prov.as_ptr(),
        provider_len: u32_len(prov.len()),
        _pad1: 0,
    };
    let mut name_out = VnOwnedBytes::empty();
    assert_eq!(
        vn_spotlight_ai_format_model_name(&raw const req, &raw mut name_out),
        0
    );
    assert_eq!(take_owned_string(name_out), "GPT-4o");
}

#[cfg_attr(miri, ignore)]
#[test]
fn engine_latest_query_single_flight_and_prefs_commands() {
    let (mut session, mut engine, mut last_gen) = (0i64, 0i64, 0u64);
    assert_eq!(vn_spotlight_event_session_create(0, &raw mut session), 0);
    let cfg = r#"{"decimalSeparator":",","negativeSign":"-"}"#;
    assert_eq!(
        vn_spotlight_engine_create(session, cfg.as_ptr(), u32_len(cfg.len()), &raw mut engine),
        0
    );
    for i in 1..=100u64 {
        let q = format!("{i} + 1,5");
        let req = VnSpotlightQueryReq {
            query_utf8: q.as_ptr(),
            query_len: u32_len(q.len()),
            limit: 10,
        };
        assert_eq!(
            vn_spotlight_engine_submit_query(engine, &raw const req, &raw mut last_gen),
            0
        );
        assert_eq!(last_gen, i);
    }
    verify_engine_prefs_and_events(session, engine);
    assert_eq!(vn_spotlight_engine_destroy(engine), 0);
    assert_eq!(vn_spotlight_event_session_destroy(session), 0);
}

fn verify_engine_prefs_and_events(session: i64, engine: i64) {
    let prefs_req = VnSpotlightPrefsCmdReq {
        op: 0,
        payload_len: 0,
        payload_json_utf8: null(),
    };
    let (mut prefs_out, mut events_out) = (VnOwnedBytes::empty(), VnOwnedBytes::empty());
    assert_eq!(
        vn_spotlight_engine_prefs_command(engine, &raw const prefs_req, &raw mut prefs_out),
        0
    );
    assert!(take_owned_string(prefs_out).contains("ExcludedFolders"));
    assert_eq!(
        vn_spotlight_event_session_poll(session, 256, &raw mut events_out),
        0
    );
    let polled = take_owned_string(events_out);
    assert!(polled.contains("101,5"), "events: {polled}");
    assert!(polled.contains("100 + 1,5 ="), "calc subtitle: {polled}");
    assert!(polled.contains("1100.0"), "calc score: {polled}");

    let clear_cfg = r#"{"preferences":{"apps":[],"excludedFolders":[]}}"#;
    assert_eq!(
        vn_spotlight_engine_update_prefs(engine, clear_cfg.as_ptr(), u32_len(clear_cfg.len())),
        0
    );
    assert_eq!(
        vn_spotlight_engine_prefs_command(engine, &raw const prefs_req, &raw mut prefs_out),
        0
    );
    let cleared = take_owned_string(prefs_out);
    assert!(cleared.contains("\"Apps\":[]"), "cleared: {cleared}");
}

#[cfg(not(miri))]
mod os_mock_helpers {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::{Arc, mpsc};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, MSG, PostMessageW,
        PostQuitMessage, RegisterClassExW, SendMessageW, SetWindowLongPtrW, TranslateMessage,
        UnregisterClassW, WM_APP, WM_COPYDATA, WM_DESTROY, WM_NCCREATE, WNDCLASSEXW,
    };

    use crate::sys::m03::to_wide_null;

    use super::u32_len;

    pub struct MockCfg {
        pub reply_bad_nonce: bool,
    }

    pub struct MockWindow {
        hwnd: isize,
        class_w: Vec<u16>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for MockWindow {
        fn drop(&mut self) {
            // SAFETY: Posts `WM_APP` stop message to our active mock `HWND_MESSAGE` window.
            unsafe {
                let _ = PostMessageW(self.hwnd as HWND, WM_APP, 0, 0);
            }
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
            // SAFETY: Thread exited and destroyed its window; unregister test window class.
            unsafe {
                let _ = UnregisterClassW(self.class_w.as_ptr(), GetModuleHandleW(null()));
            }
        }
    }

    pub fn spawn_mock_window(class: &str, reply_bad_nonce: bool) -> MockWindow {
        let wide = to_wide_null(class).unwrap();
        let w2 = wide.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let jh = std::thread::spawn(move || mock_thread_main(&w2, reply_bad_nonce, &tx));
        MockWindow {
            hwnd: rx.recv().unwrap(),
            class_w: wide,
            thread: Some(jh),
        }
    }

    fn create_mock_hwnd(w2: &[u16], ptr: *mut c_void) -> isize {
        // SAFETY: Current module HINSTANCE for test `HWND_MESSAGE` registration.
        let hinst = unsafe { GetModuleHandleW(null()) };
        let wc = WNDCLASSEXW {
            cbSize: u32_len(size_of::<WNDCLASSEXW>()),
            style: 0,
            lpfnWndProc: Some(mock_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: w2.as_ptr(),
            hIconSm: null_mut(),
        };
        // SAFETY: Valid `WNDCLASSEXW` descriptor and NUL-terminated class name.
        unsafe {
            RegisterClassExW(&raw const wc);
            CreateWindowExW(
                0,
                w2.as_ptr(),
                w2.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinst,
                ptr,
            ) as isize
        }
    }

    fn mock_thread_main(w2: &[u16], reply_bad_nonce: bool, tx: &mpsc::SyncSender<isize>) {
        let cfg_arc = Arc::new(MockCfg { reply_bad_nonce });
        let hwnd = create_mock_hwnd(w2, Arc::as_ptr(&cfg_arc).cast_mut().cast::<c_void>());
        let _ = tx.send(hwnd);
        let mut msg = MSG::default();
        // SAFETY: Standard Win32 message pump.
        while unsafe { GetMessageW(&raw mut msg, null_mut(), 0, 0) } > 0 {
            // SAFETY: `msg` populated by `GetMessageW`.
            unsafe {
                let _ = TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
        drop(cfg_arc);
    }

    unsafe extern "system" fn mock_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match m {
            WM_NCCREATE => {
                // SAFETY: `l` is `CREATESTRUCTW*` during `WM_NCCREATE`.
                let cs = unsafe { &*(l as *const CREATESTRUCTW) };
                // SAFETY: Stores `MockCfg` raw pointer in `GWLP_USERDATA`.
                unsafe { SetWindowLongPtrW(h, GWLP_USERDATA, cs.lpCreateParams as isize) };
                1
            }
            WM_COPYDATA => {
                handle_mock_copydata(h, w, l);
                1
            }
            WM_APP => {
                // SAFETY: Destroys mock window on its owning thread.
                unsafe {
                    let _ = DestroyWindow(h);
                }
                0
            }
            WM_DESTROY => {
                // SAFETY: Terminates mock message loop.
                unsafe { PostQuitMessage(0) };
                0
            }
            // SAFETY: Default window procedure fallback.
            _ => unsafe { DefWindowProcW(h, m, w, l) },
        }
    }

    fn handle_mock_copydata(h: HWND, w: WPARAM, l: LPARAM) {
        // SAFETY: Reads pointer stored in `GWLP_USERDATA`.
        let cfg_ptr = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *const MockCfg;
        // SAFETY: `l` points to valid `COPYDATASTRUCT`.
        let cds = unsafe { &*(l as *const COPYDATASTRUCT) };
        // SAFETY: `cfg_ptr` is valid until `WM_DESTROY`; `cds.lpData` holds query header.
        let (cfg, pkt) = unsafe {
            (
                &*cfg_ptr,
                std::slice::from_raw_parts(cds.lpData.cast::<u8>(), cds.cbData as usize),
            )
        };
        let qid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        let reply_qid = if cfg.reply_bad_nonce {
            qid ^ 0xDEAD
        } else {
            qid
        };
        let mut reply = build_mock_reply_bytes("notes.txt", "C:\\Work");
        let mut r_cds = COPYDATASTRUCT {
            dwData: reply_qid as usize,
            cbData: u32_len(reply.len()),
            lpData: reply.as_mut_ptr().cast::<c_void>(),
        };
        // SAFETY: Synchronous reply back to `w as HWND`.
        unsafe {
            SendMessageW(
                w as HWND,
                WM_COPYDATA,
                h as WPARAM,
                (&raw mut r_cds) as LPARAM,
            )
        };
    }

    fn build_mock_reply_bytes(name: &str, parent: &str) -> Vec<u8> {
        let mut out = vec![0u8; 40];
        out[20..24].copy_from_slice(&1u32.to_le_bytes());
        let name_off = u32_len(out.len());
        for u in name.encode_utf16().chain([0]) {
            out.extend_from_slice(&u.to_le_bytes());
        }
        let path_off = u32_len(out.len());
        for u in parent.encode_utf16().chain([0]) {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out[28..32].copy_from_slice(&0i32.to_le_bytes());
        out[32..36].copy_from_slice(&name_off.to_le_bytes());
        out[36..40].copy_from_slice(&path_off.to_le_bytes());
        out
    }
}

#[cfg(not(miri))]
#[test]
fn everything_ipc_mock_hwnd_message_nonce_and_timeout() {
    use crate::sys::m09::everything_ipc::{EverythingIpcClient, EverythingQueryReq};
    use crate::sys::m09::shared_tokio_runtime;

    let rt = shared_tokio_runtime().unwrap();
    let cls_ok = format!("VNotchMockEvOk_{}", std::process::id());
    let _mock_ok = os_mock_helpers::spawn_mock_window(&cls_ok, false);
    let client_ok = EverythingIpcClient::with_timeout_ms(200).unwrap();
    let rows = rt
        .block_on(client_ok.query_window(EverythingQueryReq {
            window_class: &cls_ok,
            query: "notes",
            search_flags: 0,
            max_results: 10,
        }))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "notes.txt");

    let cls_bad = format!("VNotchMockEvBad_{}", std::process::id());
    let _mock_bad = os_mock_helpers::spawn_mock_window(&cls_bad, true);
    let client_bad = EverythingIpcClient::with_timeout_ms(80).unwrap();
    assert!(
        rt.block_on(client_bad.query_window(EverythingQueryReq {
            window_class: &cls_bad,
            query: "notes",
            search_flags: 0,
            max_results: 10,
        }))
        .is_err()
    );
}

#[cfg(not(miri))]
fn spawn_sse_503_server() -> (
    std::net::SocketAddr,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let resp = if hits_srv.fetch_add(1, Ordering::SeqCst) == 0 {
                "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 1\r\nContent-Length: 0\r\n\r\n"
            } else {
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"OK\"}}]}\n\ndata: [DONE]\n\n"
            };
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (addr, hits, srv)
}

#[cfg(not(miri))]
#[test]
fn ai_sse_503_retry_and_stream_cancel() {
    use std::sync::atomic::Ordering;

    let (addr, hits, srv) = spawn_sse_503_server();
    let (mut session, mut ai, mut req_id) = (0i64, 0i64, 0u64);
    assert_eq!(vn_spotlight_event_session_create(0, &raw mut session), 0);
    assert_eq!(vn_spotlight_ai_create(session, &raw mut ai), 0);

    let req_json = format!(
        r#"{{"provider":"OpenAI","apiKey":"sk-test-valid-key-1234","model":"gpt-4o","messages":[{{"Role":"user","Content":"hi"}}],"endpointOverride":"http://{addr}/v1/chat/completions"}}"#
    );
    assert_eq!(
        vn_spotlight_ai_start_stream(
            ai,
            req_json.as_ptr(),
            u32_len(req_json.len()),
            &raw mut req_id
        ),
        0
    );

    let mut combined = String::new();
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(80));
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_spotlight_event_session_poll(session, 64, &raw mut out),
            0
        );
        combined.push_str(&take_owned_string(out));
        if combined.contains("aiStreamCompleted") {
            break;
        }
    }
    assert!(combined.contains("\"delta\":\"OK\""), "events: {combined}");
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    srv.join().unwrap();
    assert_eq!(vn_spotlight_ai_destroy(ai), 0);
    assert_eq!(vn_spotlight_event_session_destroy(session), 0);
}

#[cfg_attr(miri, ignore)]
#[test]
fn chat_repo_actor_dpapi_crud_and_recovery() {
    let dir = std::env::temp_dir().join(format!("vn_m09_chat_ffi_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_str = dir.to_string_lossy().into_owned();
    let req = VnChatRepoCreateReq {
        store_dir_utf8: dir_str.as_ptr(),
        dir_len: u32_len(dir_str.len()),
        _pad0: 0,
        legacy_path_utf8: null(),
        legacy_len: 0,
        _pad1: 0,
    };
    let mut repo = 0i64;
    assert_eq!(vn_chat_repo_create(0, &raw const req, &raw mut repo), 0);
    verify_chat_crud_cycle(repo);
    assert_eq!(vn_chat_repo_destroy(repo), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg_attr(miri, ignore)]
#[test]
fn chat_save_returns_each_write_result_with_a_full_event_queue() {
    use crate::events::EventQueue;
    use crate::sys::m09::{chat_repo::ChatRepoActor, events::SpotlightEvent};

    let root = std::env::temp_dir().join(format!("vn_chat_ack_{}", std::process::id()));
    let events = std::sync::Arc::new(EventQueue::new(1, 0, 0));
    events
        .push(SpotlightEvent::AiStreamDelta {
            request_id: 1,
            delta: "busy".into(),
        })
        .unwrap();
    let repo = ChatRepoActor::open(&events, &root.to_string_lossy(), None).unwrap();
    let id = "0123456789abcdef0123456789abcdef";
    let chat = format!(r#"{{"Id":"{id}","Draft":"saved"}}"#);
    let chat_dir = root.join(id);
    std::fs::write(&chat_dir, b"blocks directory creation").unwrap();
    assert!(repo.save_json(&chat).is_err());
    std::fs::remove_file(&chat_dir).unwrap();
    repo.save_json(&chat).unwrap();
    assert!(chat_dir.join("index.enc").is_file());
    repo.flush().unwrap();
    drop(repo);
    std::fs::remove_dir_all(root).unwrap();
}

fn verify_chat_crud_cycle(repo: i64) {
    let id = "0123456789abcdef0123456789abcdef";
    let chat = format!(
        r#"{{"Id":"{id}","Provider":"OpenAI","Model":"gpt-4o","Draft":"","UpdatedUtcTicks":42,"Messages":[{{"Role":"user","Content":"ping"}}],"MessageOffset":0,"TotalMessages":1}}"#
    );
    let mut queued = 0u8;
    assert_eq!(
        vn_chat_repo_save(repo, chat.as_ptr(), u32_len(chat.len()), &raw mut queued),
        0
    );
    assert_eq!(queued, 1);
    assert_eq!(vn_chat_repo_flush(repo), 0);

    let (mut page_bytes, mut chat_bytes) = (VnOwnedBytes::empty(), VnOwnedBytes::empty());
    assert_eq!(vn_chat_repo_list(repo, 0, 10, &raw mut page_bytes), 0);
    assert!(page_bytes.len > 0 && vn_free_bytes(page_bytes.ptr, page_bytes.len) == 0);
    let load_req = VnChatRepoLoadReq {
        chat_id_utf8: id.as_ptr(),
        id_len: u32_len(id.len()),
        before: 10,
        count: 10,
        _pad: 0,
    };
    assert_eq!(
        vn_chat_repo_load(repo, &raw const load_req, &raw mut chat_bytes),
        0
    );
    assert!(chat_bytes.len > 0 && vn_free_bytes(chat_bytes.ptr, chat_bytes.len) == 0);
    assert_eq!(vn_chat_repo_delete(repo, id.as_ptr(), u32_len(id.len())), 0);
}

#[cfg_attr(miri, ignore)]
#[test]
fn round1_os_fixes_backup_legacy_migration_launcher_and_start_menu() {
    use crate::sys::m03::Win32FileReplacer;
    use crate::sys::m09::shell_launcher::execute_target;
    use vnotch_core::seam::FileReplacer as _;

    let root = std::env::temp_dir().join(format!("vn_m09_r1_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let (dst, bak, tmp) = (
        root.join("index.enc"),
        root.join("index.enc.bak"),
        root.join("index.enc.tmp"),
    );
    std::fs::write(&dst, b"old-manifest").unwrap();
    std::fs::write(&tmp, b"new-manifest").unwrap();
    Win32FileReplacer
        .replace_file_with_backup(
            &tmp.to_string_lossy(),
            &dst.to_string_lossy(),
            Some(&bak.to_string_lossy()),
        )
        .unwrap();
    assert_eq!(std::fs::read(&bak).unwrap(), b"old-manifest");

    verify_legacy_migration_and_abort(&root);
    assert!(execute_target(r"\\server\share\evil.exe", false).is_err());
    assert!(execute_target("https://example.com", false).is_err());
    assert!(execute_target("ms-msdt:/id", false).is_err());

    verify_start_menu_normalization_and_precancel(&root);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg_attr(miri, ignore)]
#[test]
fn atomic_backup_replace_handles_long_paths() {
    use crate::sys::m03::Win32FileReplacer;
    use vnotch_core::seam::FileReplacer as _;
    let temp = std::env::temp_dir();
    let root = temp.join(format!("vn_backup_long_{}", std::process::id()));
    let dir = root.join("x".repeat(180));
    std::fs::create_dir_all(&dir).unwrap();
    let dst = dir.join("index.enc");
    let src = dir.join("index.enc.12345678901234567890123456789012.tmp");
    let bak = dir.join("index.enc.bak");
    std::fs::write(&dst, b"old").unwrap();
    std::fs::write(&src, b"new").unwrap();
    assert!(src.as_os_str().len() > 260);
    let result = Win32FileReplacer.replace_file_with_backup(
        &src.to_string_lossy(),
        &dst.to_string_lossy(),
        Some(&bak.to_string_lossy()),
    );
    let current = std::fs::read(&dst).unwrap();
    let backup = std::fs::read(&bak);
    assert!(root.starts_with(&temp));
    std::fs::remove_dir_all(&root).unwrap();
    result.unwrap();
    assert_eq!(current, b"new");
    assert_eq!(backup.unwrap(), b"old");
}

fn verify_legacy_migration_and_abort(root: &std::path::Path) {
    use crate::sys::m09::chat_repo::ChatRepoActor;

    let q = std::sync::Arc::new(crate::events::EventQueue::new(64, 0, 0));
    let (bad_legacy, bad_store) = (root.join("bad-legacy.enc"), root.join("bad-store"));
    std::fs::write(&bad_legacy, b"not-encrypted-corrupt").unwrap();
    assert!(
        ChatRepoActor::open(
            &q,
            &bad_store.to_string_lossy(),
            Some(&bad_legacy.to_string_lossy())
        )
        .is_ok()
    );
    assert!(bad_store.join("ready").exists());
    assert!(!bad_legacy.exists());
    let quarantined = std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("bad-legacy.enc.")
        })
        .unwrap();
    assert_eq!(
        std::fs::read(quarantined.path()).unwrap(),
        b"not-encrypted-corrupt"
    );

    verify_good_legacy_migration(root);
}

fn verify_good_legacy_migration(root: &std::path::Path) {
    use crate::sys::m03::Win32SecretProtector;
    use crate::sys::m09::chat_repo::ChatRepoActor;
    use vnotch_core::settings::protect_string;
    let q = std::sync::Arc::new(crate::events::EventQueue::new(64, 0, 0));
    let chat_id = "0123456789abcdef0123456789abcdef";
    let legacy_json = format!(
        r#"[{{"Id":"{chat_id}","Provider":"OpenAI","Model":"gpt-4o","Draft":"","UpdatedUtc":"2026-11-28T08:30:00Z","Messages":[{{"Role":"user","Content":"legacy-hi"}}]}}]"#
    );
    let (good_legacy, good_store) = (root.join("good-legacy.enc"), root.join("good-store"));
    let sealed = protect_string(&legacy_json, &Win32SecretProtector).unwrap();
    std::fs::write(&good_legacy, sealed).unwrap();
    let actor = ChatRepoActor::open(
        &q,
        &good_store.to_string_lossy(),
        Some(&good_legacy.to_string_lossy()),
    )
    .unwrap();
    assert_ne!(actor.load_postcard(chat_id, 10, 10).unwrap().len(), 0);
    assert!(good_store.join("ready").exists());
}

fn verify_start_menu_normalization_and_precancel(root: &std::path::Path) {
    use crate::sys::m09::{
        dir_walk::{LocalFileSearchSession, LocalWalkRequest},
        shell_launcher::scan_start_menu_u16_pairs,
    };

    let programs = root.join("StartMenu").join("Programs");
    std::fs::create_dir_all(&programs).unwrap();
    std::fs::write(programs.join("AlphaTool.lnk"), b"").unwrap();
    let padded = format!(
        "  {}/StartMenu/  ",
        root.to_string_lossy().replace('\\', "/")
    );
    let padded_u16: Vec<u16> = padded.encode_utf16().collect();
    let (needed, fit) = scan_start_menu_u16_pairs(&padded_u16, None).unwrap();
    assert!(!fit && needed > 0);
    let mut out = vec![0u16; needed];
    let (written, ok) = scan_start_menu_u16_pairs(&padded_u16, Some(&mut out)).unwrap();
    assert!(ok && written == needed);
    let text = String::from_utf16_lossy(&out);
    assert!(text.contains("AlphaTool"));

    let session = LocalFileSearchSession::new();
    session.cancel();
    let outcome = session.run(&LocalWalkRequest {
        query: "AlphaTool".to_owned(),
        roots: vec![root.to_string_lossy().into_owned()],
        hidden_roots: Vec::new(),
        limit: 10,
        budget_ms: 500,
    });
    assert!(outcome.items.is_empty() && !outcome.partial);
}

#[cfg(not(miri))]
fn spawn_empty_sse_server() -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf);
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 0\r\n\r\n",
        );
    });
    (addr, srv)
}

#[cfg(not(miri))]
#[test]
fn ai_client_rejects_ssrf_and_emits_empty_error_on_empty_stream() {
    let (mut session, mut ai, mut req1, mut out_id) = (0i64, 0i64, 0u64, 0u64);
    assert_eq!(vn_spotlight_event_session_create(0, &raw mut session), 0);
    assert_eq!(vn_spotlight_ai_create(session, &raw mut ai), 0);
    let ssrf = r#"{"provider":"OpenAI","apiKey":"sk-test-valid-key-1234","model":"gpt-4o","messages":[{"Role":"user","Content":"hi"}],"endpointOverride":"http://169.254.169.254/latest/meta-data"}"#;
    assert_ne!(
        vn_spotlight_ai_start_stream(ai, ssrf.as_ptr(), u32_len(ssrf.len()), &raw mut out_id),
        0
    );

    let (addr, srv) = spawn_empty_sse_server();
    let empty_req = format!(
        r#"{{"provider":"OpenAI","apiKey":"sk-test-valid-key-1234","model":"gpt-4o","messages":[{{"Role":"user","Content":"hi"}}],"endpointOverride":"http://{addr}/v1/chat/completions"}}"#
    );
    let rc = vn_spotlight_ai_start_stream(
        ai,
        empty_req.as_ptr(),
        u32_len(empty_req.len()),
        &raw mut req1,
    );
    assert_eq!(rc, 0);
    let events = poll_events_until(session, "spotlight.ai.emptyError");
    assert!(
        events.contains("spotlight.ai.emptyError"),
        "events: {events}"
    );
    assert!(!events.contains("aiStreamCompleted"), "events: {events}");
    srv.join().unwrap();
    assert_eq!(vn_spotlight_ai_destroy(ai), 0);
    assert_eq!(vn_spotlight_event_session_destroy(session), 0);
}

#[cfg(not(miri))]
fn poll_events_until(session: i64, needle: &str) -> String {
    let mut events = String::new();
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_spotlight_event_session_poll(session, 64, &raw mut out),
            0
        );
        events.push_str(&take_owned_string(out));
        if events.contains(needle) {
            break;
        }
    }
    events
}

#[test]
fn miri_safe_m09_abi_v2_pods_layout_check() {
    assert_eq!(std::mem::size_of::<VnSpotlightEntranceSizeReq>(), 56);
    assert_eq!(std::mem::align_of::<VnSpotlightEntranceSizeReq>(), 8);
    assert_eq!(std::mem::size_of::<VnSpotlightEntranceSizeOut>(), 16);
    assert_eq!(std::mem::align_of::<VnSpotlightEntranceSizeOut>(), 8);
    assert_eq!(std::mem::size_of::<VnSpotlightFallbackReq>(), 32);
    assert_eq!(std::mem::align_of::<VnSpotlightFallbackReq>(), 8);
}

#[test]
fn miri_safe_m09_abi_v2_layout_helpers_roundtrip() {
    let inv = VnStatus::InvalidArg as i32;
    assert_eq!(
        vn_spotlight_layout_resolve_measure_width_v2(600.0, 0.0, null_mut()),
        inv
    );
    let mut width = 0.0f64;
    assert_eq!(
        vn_spotlight_layout_resolve_measure_width_v2(600.0, 720.0, &raw mut width),
        0
    );
    assert!((width - 600.0).abs() < 1e-9);
    assert_eq!(
        vn_spotlight_layout_resolve_measure_width_v2(0.0, 720.0, &raw mut width),
        0
    );
    assert!((width - 720.0).abs() < 1e-9);
    let size_req = VnSpotlightEntranceSizeReq {
        measure_width: 600.0,
        desired_height: 100.0,
        actual_height: 80.0,
        margin_left: 4.0,
        margin_top: 0.0,
        margin_right: 4.0,
        margin_bottom: 0.0,
    };
    let mut size_out = VnSpotlightEntranceSizeOut::default();
    assert_eq!(
        vn_spotlight_layout_calculate_entrance_size_v2(null(), &raw mut size_out),
        inv
    );
    assert_eq!(
        vn_spotlight_layout_calculate_entrance_size_v2(&raw const size_req, &raw mut size_out),
        0
    );
    assert!((size_out.width - 592.0).abs() < 1e-9 && (size_out.height - 100.0).abs() < 1e-9);
}

#[test]
fn miri_safe_m09_abi_v2_catalog_and_launcher_helpers() {
    let mut fb_len = 0u32;
    assert_eq!(
        vn_spotlight_system_catalog_extract_fallback_len_v2(null(), 2, &raw mut fb_len),
        VnStatus::InvalidArg as i32
    );
    let kw = "Settings;fallback";
    assert_eq!(
        vn_spotlight_system_catalog_extract_fallback_len_v2(
            kw.as_ptr(),
            u32_len(kw.len()),
            &raw mut fb_len
        ),
        0
    );
    assert_eq!(fb_len, 8);

    let (text, key) = ("spotlight.sys.lock", "spotlight.sys.lock");
    let fb_req = VnSpotlightFallbackReq {
        text_utf8: text.as_ptr(),
        text_len: u32_len(text.len()),
        _pad0: 0,
        key_utf8: key.as_ptr(),
        key_len: u32_len(key.len()),
        _pad1: 0,
    };
    let mut use_fb = 0u8;
    assert_eq!(
        vn_spotlight_system_catalog_should_use_fallback_v2(&raw const fb_req, &raw mut use_fb),
        0
    );
    assert_eq!(use_fb, 1);
}

#[test]
fn miri_safe_m09_abi_v2_launcher_safety_roundtrip() {
    let (safe_t, apps_t) = ("C:\\Windows\\notepad.exe", "shell:AppsFolder\\App!Id");
    let (mut is_safe, mut is_apps) = (0u8, 0u8);
    assert_eq!(
        vn_spotlight_launcher_is_target_string_safe_v2(
            safe_t.as_ptr(),
            u32_len(safe_t.len()),
            &raw mut is_safe
        ),
        0
    );
    assert_eq!(is_safe, 1);
    assert_eq!(
        vn_spotlight_launcher_is_apps_folder_target_v2(
            apps_t.as_ptr(),
            u32_len(apps_t.len()),
            &raw mut is_apps
        ),
        0
    );
    assert_eq!(is_apps, 1);
}
