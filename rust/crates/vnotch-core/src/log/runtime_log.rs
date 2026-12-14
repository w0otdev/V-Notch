//! Bounded asynchronous runtime log writer, rotation predicates, and pure log policies.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use parking_lot::Mutex;

use super::crash_reporter::{backup_path_for, is_safe_non_symlink_path};
use crate::error::VnCoreError;
use crate::security::scrubber;

/// Normal-priority queue soft capacity (`Trace..=Info`).
pub const NORMAL_QUEUE_CAPACITY: usize = 4096;
/// Critical-priority queue hard capacity (`Warn..=Error`).
pub const CRITICAL_QUEUE_CAPACITY: usize = 8192;
/// Maximum runtime log file size before rotating to `.old` (`5 MiB`).
pub const MAX_LOG_SIZE_BYTES: i64 = 5 * 1024 * 1024;
/// Default shutdown drain timeout (`2000 ms`).
pub const DEFAULT_SHUTDOWN_TIMEOUT_MS: u32 = 2000;

const MAX_BATCH_ENTRIES: usize = 128;
const MAX_BATCH_BYTES: usize = 64 * 1024;
const BATCH_WINDOW: Duration = Duration::from_millis(40);

/// Runtime log severity levels matching C# `VNotch.Services.LogLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i32)]
pub enum LogLevel {
    /// Verbose trace diagnostics.
    Trace = 0,
    /// Debug diagnostics.
    Debug = 1,
    /// Informational lifecycle events.
    Info = 2,
    /// Recoverable warnings (uses critical queue capacity).
    Warn = 3,
    /// Errors (uses critical queue capacity).
    Error = 4,
    /// Logging disabled.
    None = 5,
}

impl LogLevel {
    #[must_use]
    const fn label(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info | Self::None => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

impl TryFrom<i32> for LogLevel {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, VnCoreError> {
        match value {
            0 => Ok(Self::Trace),
            1 => Ok(Self::Debug),
            2 => Ok(Self::Info),
            3 => Ok(Self::Warn),
            4 => Ok(Self::Error),
            5 => Ok(Self::None),
            _ => Err(VnCoreError::InvalidArg("invalid log level")),
        }
    }
}

/// Pure predicate matching `RuntimeLog.cpp::IsLevelEnabled`.
#[must_use]
pub const fn is_level_enabled(initialized: bool, level: i32, minimum_level: i32) -> bool {
    initialized && level >= minimum_level
}

/// Pure predicate matching `RuntimeLog.cpp::ResolveQueueCapacity`.
#[must_use]
pub const fn resolve_queue_capacity(level: i32, normal_cap: i32, critical_cap: i32) -> i32 {
    if level >= 3 { critical_cap } else { normal_cap }
}

/// Pure predicate matching `RuntimeLog.cpp::ShouldRotateLog`.
#[must_use]
pub const fn should_rotate_log(
    force_session_rotation: bool,
    current_length: i64,
    incoming_bytes: i32,
    max_log_size_bytes: i64,
) -> bool {
    if current_length <= 0 {
        return false;
    }
    force_session_rotation
        || current_length.saturating_add(incoming_bytes as i64) > max_log_size_bytes
}

/// Pure predicate matching `RuntimeLog.cpp::ShouldForwardToCrashReporter`.
#[must_use]
pub fn should_forward_to_crash_reporter(initialized: bool, category: &str) -> bool {
    !(initialized || category.len() >= 5 && category.as_bytes()[..5].eq_ignore_ascii_case(b"CRASH"))
}

/// Returns `true` when log severity (`Warn` or `Error`) should be forwarded to crash logs.
#[must_use]
pub const fn should_forward_level(level: LogLevel) -> bool {
    matches!(level, LogLevel::Warn | LogLevel::Error)
}

enum LogCommand {
    Line(String),
    Flush(Sender<()>),
    Clear {
        crash_path: Option<PathBuf>,
        ack: Sender<()>,
    },
}

struct SharedState {
    min_level: AtomicI32,
    disk_enabled: AtomicBool,
    initialized: AtomicBool,
    stop_requested: AtomicBool,
    approx_queued: AtomicUsize,
    dropped_count: AtomicU64,
}

/// Asynchronous bounded runtime log engine backed by a dedicated `"vnotch-log-writer"` thread.
pub struct RuntimeLogEngine {
    tx: Sender<LogCommand>,
    stop_tx: Sender<()>,
    done_rx: Receiver<()>,
    shared: Arc<SharedState>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl RuntimeLogEngine {
    /// Creates and initializes a new runtime log session at `log_path`.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `log_path` is empty, or `VnCoreError::Failure`
    /// if the log file or writer thread cannot be created.
    pub fn create(
        log_path: &Path,
        min_level: LogLevel,
        force_rotate: bool,
    ) -> Result<Self, VnCoreError> {
        if min_level != LogLevel::None {
            prepare_log_file(log_path, force_rotate)?;
        }

        let (tx, rx) = bounded(CRITICAL_QUEUE_CAPACITY);
        let (stop_tx, stop_rx) = bounded(1);
        let (done_tx, done_rx) = bounded(0);
        let shared = Arc::new(SharedState {
            min_level: AtomicI32::new(min_level as i32),
            disk_enabled: AtomicBool::new(min_level != LogLevel::None),
            initialized: AtomicBool::new(true),
            stop_requested: AtomicBool::new(false),
            approx_queued: AtomicUsize::new(0),
            dropped_count: AtomicU64::new(0),
        });
        let worker_shared = Arc::clone(&shared);
        let path_owned = log_path.to_path_buf();
        let handle = thread::Builder::new()
            .name("vnotch-log-writer".to_owned())
            .spawn(move || {
                let _done_tx = done_tx;
                writer_loop(&path_owned, &rx, &stop_rx, &worker_shared);
                drop(rx);
            })
            .map_err(|e| VnCoreError::Failure(e.to_string()))?;

        Ok(Self {
            tx,
            stop_tx,
            done_rx,
            shared,
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Reports whether `level` is currently enabled for disk capture.
    #[must_use]
    pub fn is_enabled(&self, level: LogLevel) -> bool {
        self.shared.disk_enabled.load(Ordering::Acquire)
            && is_level_enabled(
                self.shared.initialized.load(Ordering::Acquire),
                level as i32,
                self.shared.min_level.load(Ordering::Acquire),
            )
    }

    /// Updates minimum level and disk capture enablement.
    pub fn set_level(&self, min_level: LogLevel, disk_enabled: bool) {
        self.shared
            .disk_enabled
            .store(disk_enabled, Ordering::Release);
        if disk_enabled {
            self.shared
                .min_level
                .store(min_level as i32, Ordering::Release);
        } else {
            self.shared
                .min_level
                .store(LogLevel::None as i32, Ordering::Release);
        }
    }

    /// Scrubs `message` and returns `(enqueued, scrubbed_message)`.
    ///
    /// Scrubbing always occurs even when disabled so callers can forward redacted events safely.
    #[must_use]
    pub fn scrub_only(message: &str) -> String {
        scrubber::scrub(message).into_owned()
    }

    /// Enqueues a pre-scrubbed entry when enabled, returning `true` if queued.
    pub fn enqueue_scrubbed(
        &self,
        level: LogLevel,
        category: &str,
        scrubbed_message: &str,
    ) -> bool {
        if self.shared.stop_requested.load(Ordering::Acquire) || !self.is_enabled(level) {
            return false;
        }
        let cap = queue_capacity_for(level);
        if self.shared.approx_queued.load(Ordering::Acquire) >= cap {
            self.shared.dropped_count.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let line = format_log_line(level, category, scrubbed_message);
        self.try_enqueue_line(line, cap)
    }

    /// Scrubs `message` and enqueues the formatted entry if enabled, returning `(enqueued, scrubbed)`.
    pub fn write(&self, level: LogLevel, category: &str, message: &str) -> (bool, String) {
        let scrubbed = Self::scrub_only(message);
        let enqueued = self.enqueue_scrubbed(level, category, &scrubbed);
        (enqueued, scrubbed)
    }

    fn try_enqueue_line(&self, mut line: String, cap: usize) -> bool {
        if self.shared.approx_queued.load(Ordering::Acquire) >= cap {
            self.shared.dropped_count.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        if line.len() > MAX_BATCH_BYTES {
            let cut = floor_char_boundary(&line, MAX_BATCH_BYTES);
            line.truncate(cut);
            line.push_str(" [truncated]\r\n");
        }
        self.shared.approx_queued.fetch_add(1, Ordering::AcqRel);
        match self.tx.try_send(LogCommand::Line(line)) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.shared.approx_queued.fetch_sub(1, Ordering::AcqRel);
                self.shared.dropped_count.fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                self.shared.approx_queued.fetch_sub(1, Ordering::AcqRel);
                false
            }
        }
    }

    /// Flushes pending queued log entries up to `timeout_ms`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the writer exited or timed out.
    pub fn flush(&self, timeout_ms: u32) -> Result<(), VnCoreError> {
        if self.shared.stop_requested.load(Ordering::Acquire) {
            return Ok(());
        }
        let (ack_tx, ack_rx) = bounded(1);
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        let deadline = Instant::now() + timeout;
        self.tx
            .send_timeout(LogCommand::Flush(ack_tx), timeout)
            .map_err(|_| VnCoreError::Failure("log flush enqueue timed out".to_owned()))?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        self.wait_sync_ack(&ack_rx, remaining, "log flush wait timed out")
    }

    /// Clears runtime log, `.old` backup, and optional crash log files safely on the writer thread.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the writer fails to acknowledge within default timeout.
    pub fn clear(&self, crash_path: Option<&Path>) -> Result<(), VnCoreError> {
        if self.shared.stop_requested.load(Ordering::Acquire) {
            return Ok(());
        }
        let (ack_tx, ack_rx) = bounded(1);
        let timeout = Duration::from_millis(u64::from(DEFAULT_SHUTDOWN_TIMEOUT_MS));
        let deadline = Instant::now() + timeout;
        self.tx
            .send_timeout(
                LogCommand::Clear {
                    crash_path: crash_path
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(Path::to_path_buf),
                    ack: ack_tx,
                },
                timeout,
            )
            .map_err(|_| VnCoreError::Failure("log clear enqueue timed out".to_owned()))?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        self.wait_sync_ack(&ack_rx, remaining, "log clear wait timed out")
    }

    /// Drains pending entries and stops the writer thread within `timeout_ms`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if shutdown does not finish before `timeout_ms`.
    pub fn shutdown(&self, timeout_ms: u32) -> Result<(), VnCoreError> {
        self.shared.initialized.store(false, Ordering::Release);
        if self.shared.stop_requested.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let _ = self.stop_tx.try_send(());
        let timeout = Duration::from_millis(u64::from(timeout_ms));
        match self.done_rx.recv_timeout(timeout) {
            Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {}
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                return Err(VnCoreError::Failure("log shutdown timed out".to_owned()));
            }
        }
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
        Ok(())
    }

    fn wait_sync_ack(
        &self,
        ack_rx: &Receiver<()>,
        timeout: Duration,
        err_msg: &str,
    ) -> Result<(), VnCoreError> {
        crossbeam_channel::select! {
            recv(ack_rx) -> res => res.map_err(|_| VnCoreError::Failure(err_msg.to_owned())),
            recv(self.done_rx) -> _ => {
                if self.shared.stop_requested.load(Ordering::Acquire) {
                    Ok(())
                } else {
                    Err(VnCoreError::Failure(err_msg.to_owned()))
                }
            }
            default(timeout) => Err(VnCoreError::Failure(err_msg.to_owned())),
        }
    }
}

impl Drop for RuntimeLogEngine {
    fn drop(&mut self) {
        let _ = self.shutdown(DEFAULT_SHUTDOWN_TIMEOUT_MS);
    }
}

fn prepare_log_file(log_path: &Path, force_rotate: bool) -> Result<(), VnCoreError> {
    if log_path.as_os_str().is_empty() {
        return Err(VnCoreError::InvalidArg("log_path cannot be empty"));
    }
    if !is_safe_non_symlink_path(log_path) {
        return Err(VnCoreError::Failure("refusing symlink log path".to_owned()));
    }
    if let Some(parent) = log_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    }
    if !is_safe_non_symlink_path(log_path) {
        return Err(VnCoreError::Failure("refusing symlink log path".to_owned()));
    }
    rotate_if_needed(log_path, force_rotate, 0);
    write_session_header(log_path, force_rotate)
}

struct WriterBatch {
    text: String,
    entries: usize,
    flushes: Vec<Sender<()>>,
    clears: Vec<(Option<PathBuf>, Sender<()>)>,
}

impl WriterBatch {
    fn new() -> Self {
        Self {
            text: String::with_capacity(4096),
            entries: 0,
            flushes: Vec::new(),
            clears: Vec::new(),
        }
    }

    fn push(&mut self, cmd: LogCommand, shared: &SharedState) {
        match cmd {
            LogCommand::Line(line) => {
                shared.approx_queued.fetch_sub(1, Ordering::AcqRel);
                self.text.push_str(&line);
                self.entries += 1;
            }
            LogCommand::Flush(ack) => self.flushes.push(ack),
            LogCommand::Clear { crash_path, ack } => self.clears.push((crash_path, ack)),
        }
    }

    fn has_sync_barrier(&self) -> bool {
        !self.flushes.is_empty() || !self.clears.is_empty()
    }
}

fn writer_loop(
    path: &Path,
    rx: &Receiver<LogCommand>,
    stop_rx: &Receiver<()>,
    shared: &SharedState,
) {
    let mut batch = WriterBatch::new();
    while let Some(mut stopping) = wait_next_or_stop(&mut batch, rx, stop_rx, shared) {
        if !stopping {
            collect_batch_window(&mut batch, rx, stop_rx, shared);
            stopping = shared.stop_requested.load(Ordering::Acquire);
        }
        if stopping {
            while let Ok(cmd) = rx.try_recv() {
                batch.push(cmd, shared);
            }
        }
        flush_batch_to_disk(path, &mut batch.text, shared);
        for tx in batch.flushes.drain(..) {
            let _ = tx.send(());
        }
        for (crash_path, ack) in batch.clears.drain(..) {
            best_effort_clear_files(path, crash_path.as_deref());
            let _ = ack.send(());
        }
        if stopping {
            break;
        }
        batch.entries = 0;
    }
}

fn wait_next_or_stop(
    batch: &mut WriterBatch,
    rx: &Receiver<LogCommand>,
    stop_rx: &Receiver<()>,
    shared: &SharedState,
) -> Option<bool> {
    crossbeam_channel::select! {
        recv(rx) -> msg => match msg {
            Ok(cmd) => {
                batch.push(cmd, shared);
                Some(false)
            }
            Err(_) => None,
        },
        recv(stop_rx) -> _ => Some(true),
    }
}

fn collect_batch_window(
    batch: &mut WriterBatch,
    rx: &Receiver<LogCommand>,
    stop_rx: &Receiver<()>,
    shared: &SharedState,
) {
    if batch.has_sync_barrier() || shared.stop_requested.load(Ordering::Acquire) {
        return;
    }
    let deadline = Instant::now() + BATCH_WINDOW;
    while batch.entries < MAX_BATCH_ENTRIES && batch.text.len() < MAX_BATCH_BYTES {
        if shared.stop_requested.load(Ordering::Acquire) {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        crossbeam_channel::select! {
            recv(rx) -> msg => {
                let Ok(cmd) = msg else { break };
                batch.push(cmd, shared);
                if batch.has_sync_barrier() {
                    break;
                }
            }
            recv(stop_rx) -> _ => break,
            default(remaining) => break,
        }
    }
}

fn flush_batch_to_disk(path: &Path, batch: &mut String, shared: &SharedState) {
    let dropped = shared.dropped_count.swap(0, Ordering::AcqRel);
    if dropped > 0 {
        let _ = writeln!(
            batch,
            "[{}] [WARN] [LOGGER] Dropped {dropped} low-priority log entries because the async queue was full.\r",
            format_utc_now()
        );
    }
    if batch.is_empty() {
        return;
    }
    let incoming = i32::try_from(batch.len()).unwrap_or(i32::MAX);
    if rotate_if_needed(path, false, incoming)
        && is_safe_non_symlink_path(path)
        && let Ok(file) = OpenOptions::new().create(true).append(true).open(path)
    {
        let mut writer = BufWriter::new(file);
        let _ = writer.write_all(batch.as_bytes());
        let _ = writer.flush();
    }
    batch.clear();
    if batch.capacity() > 16_384 {
        batch.shrink_to(8_192);
    }
}

fn best_effort_clear_files(log_path: &Path, crash_path: Option<&Path>) {
    let _ = fs::remove_file(log_path);
    let _ = fs::remove_file(backup_path_for(log_path));
    if let Some(crash) = crash_path {
        let _ = fs::remove_file(crash);
        let _ = fs::remove_file(backup_path_for(crash));
    }
}

fn write_session_header(log_path: &Path, force_rotate: bool) -> Result<(), VnCoreError> {
    if !is_safe_non_symlink_path(log_path) {
        return Err(VnCoreError::Failure("refusing symlink log path".to_owned()));
    }
    let header = format!("[{}] [SYSTEM] New session started\r\n", format_utc_now());
    let mut file = OpenOptions::new()
        .create(true)
        .append(!force_rotate)
        .write(true)
        .truncate(force_rotate)
        .open(log_path)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    file.write_all(header.as_bytes())
        .map_err(|e| VnCoreError::Failure(e.to_string()))
}

fn rotate_if_needed(path: &Path, force_session_rotation: bool, incoming_bytes: i32) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return is_safe_non_symlink_path(path);
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    let len = i64::try_from(meta.len()).unwrap_or(i64::MAX);
    if !should_rotate_log(
        force_session_rotation,
        len,
        incoming_bytes,
        MAX_LOG_SIZE_BYTES,
    ) {
        return true;
    }
    let backup = backup_path_for(path);
    if fs::symlink_metadata(&backup).is_ok_and(|m| m.file_type().is_symlink()) {
        return false;
    }
    if backup.exists() && fs::remove_file(&backup).is_err() {
        return false;
    }
    fs::rename(path, backup).is_ok()
}

fn queue_capacity_for(level: LogLevel) -> usize {
    usize::try_from(resolve_queue_capacity(
        level as i32,
        i32::try_from(NORMAL_QUEUE_CAPACITY).unwrap_or(4096),
        i32::try_from(CRITICAL_QUEUE_CAPACITY).unwrap_or(8192),
    ))
    .unwrap_or(NORMAL_QUEUE_CAPACITY)
}

fn format_log_line(level: LogLevel, category: &str, scrubbed_message: &str) -> String {
    let label = level.label();
    let ts = format_utc_now_buf();
    let mut line =
        String::with_capacity(32 + label.len() + category.len() + scrubbed_message.len());
    line.push('[');
    if let Ok(ts_str) = std::str::from_utf8(&ts) {
        line.push_str(ts_str);
    }
    line.push_str("] [");
    line.push_str(label);
    line.push_str("] [");
    line.push_str(category);
    line.push_str("] ");
    line.push_str(scrubbed_message);
    line.push_str("\r\n");
    line
}

fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[inline]
fn write_2digits(dst: &mut [u8], offset: usize, val: u64) {
    let v = u8::try_from(val % 100).unwrap_or(0);
    dst[offset] = b'0' + (v / 10);
    dst[offset + 1] = b'0' + (v % 10);
}

fn format_utc_now_buf() -> [u8; 23] {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let days = (total_secs / 86_400).cast_signed();
    let sod = total_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let y = year.clamp(0, 9999).cast_unsigned();
    let mut buf = *b"0000-00-00 00:00:00.000";
    write_2digits(&mut buf, 0, y / 100);
    write_2digits(&mut buf, 2, y % 100);
    write_2digits(&mut buf, 5, month.clamp(0, 99).cast_unsigned());
    write_2digits(&mut buf, 8, day.clamp(0, 99).cast_unsigned());
    write_2digits(&mut buf, 11, sod / 3600);
    write_2digits(&mut buf, 14, (sod % 3600) / 60);
    write_2digits(&mut buf, 17, sod % 60);
    buf[20] = b'0' + u8::try_from((millis / 100) % 10).unwrap_or(0);
    buf[21] = b'0' + u8::try_from((millis / 10) % 10).unwrap_or(0);
    buf[22] = b'0' + u8::try_from(millis % 10).unwrap_or(0);
    buf
}

fn format_utc_now() -> String {
    let buf = format_utc_now_buf();
    String::from_utf8_lossy(&buf).into_owned()
}

// Howard Hinnant's civil-from-days conversion (days since 1970-01-01).
const fn civil_from_days(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_predicates_match_baseline_contract() {
        assert!(!is_level_enabled(false, 4, 2));
        assert!(is_level_enabled(true, 3, 2));
        assert_eq!(resolve_queue_capacity(2, 4096, 8192), 4096);
        assert_eq!(resolve_queue_capacity(3, 4096, 8192), 8192);
        assert!(!should_rotate_log(true, 0, 100, MAX_LOG_SIZE_BYTES));
        assert!(should_rotate_log(true, 1, 0, MAX_LOG_SIZE_BYTES));
        assert!(should_rotate_log(
            false,
            MAX_LOG_SIZE_BYTES,
            1,
            MAX_LOG_SIZE_BYTES
        ));
        assert!(should_forward_to_crash_reporter(false, "M02-INIT"));
        assert!(!should_forward_to_crash_reporter(false, "crash:self"));
        assert!(!should_forward_to_crash_reporter(true, "M02-INIT"));
    }

    #[cfg(not(miri))]
    #[test]
    fn disabled_session_leaves_existing_log_untouched() {
        let path = std::env::temp_dir().join(format!(
            "vnotch-disabled-runtime-log-{}.log",
            std::process::id()
        ));
        fs::write(&path, "previous").unwrap();
        let engine = RuntimeLogEngine::create(&path, LogLevel::None, true).unwrap();
        assert!(!engine.is_enabled(LogLevel::Error));
        engine.shutdown(5_000).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "previous");
        fs::remove_file(path).unwrap();
    }

    // Windows Miri rejects `CreateFileW` access mode `0x1` inside `std::fs::remove_dir_all`.
    #[cfg(not(miri))]
    #[test]
    fn lifecycle_scrubbing_truncation_and_rotation() {
        let dir = std::env::temp_dir().join("vnotch-core-runtime-log-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("runtime.log");

        let engine = RuntimeLogEngine::create(&log_path, LogLevel::Info, true).unwrap();
        assert!(engine.is_enabled(LogLevel::Info));
        assert!(!engine.is_enabled(LogLevel::Debug));

        let (queued, scrubbed) = engine.write(LogLevel::Info, "M02", "token=secret_abc_123");
        assert!(queued);
        assert_eq!(scrubbed, "token=[REDACTED]");

        let huge = "Z".repeat(70_000);
        let (huge_queued, _) = engine.write(LogLevel::Warn, "M02", &huge);
        assert!(huge_queued);

        engine.flush(5_000).unwrap();
        engine.shutdown(5_000).unwrap();

        let text = fs::read_to_string(&log_path).unwrap();
        assert!(text.contains("New session started"));
        assert!(text.contains("token=[REDACTED]"));
        assert!(text.contains("[truncated]"));
        assert!(!text.contains("secret_abc_123"));

        // Re-opening rotates existing non-empty file to .old.
        let engine2 = RuntimeLogEngine::create(&log_path, LogLevel::Info, true).unwrap();
        engine2.shutdown(5_000).unwrap();
        assert!(backup_path_for(&log_path).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    // Windows Miri rejects `CreateFileW` access mode `0x1` inside `std::fs::remove_dir_all`.
    #[cfg(not(miri))]
    #[test]
    fn shutdown_completes_when_channel_is_full() {
        let dir = std::env::temp_dir().join("vnotch-core-runtime-log-full-shutdown-test");
        for iter in 0..16 {
            let iter_dir = dir.join(format!("iter-{iter}"));
            let _ = fs::remove_dir_all(&iter_dir);
            fs::create_dir_all(&iter_dir).unwrap();
            let log_path = iter_dir.join("runtime.log");

            let engine = RuntimeLogEngine::create(&log_path, LogLevel::Info, true).unwrap();
            while engine
                .tx
                .try_send(LogCommand::Line("saturated line\n".to_owned()))
                .is_ok()
            {}
            engine.shutdown(5_000).unwrap();
            assert!(engine.worker.lock().is_none());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_forward_level_matches_warn_and_error_only() {
        assert!(!should_forward_level(LogLevel::Debug));
        assert!(!should_forward_level(LogLevel::Info));
        assert!(should_forward_level(LogLevel::Warn));
        assert!(should_forward_level(LogLevel::Error));
    }
}
