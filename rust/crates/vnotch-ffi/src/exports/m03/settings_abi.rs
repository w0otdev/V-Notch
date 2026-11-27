//! ABI 2.2 coarse-grained `SettingsStoreHandle` and search C exports.

use std::ptr;
use std::sync::{Arc, Condvar, Mutex as StdMutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use vnotch_core::settings::{
    LiquidGlassConfig, NotchSettings, PresetSelectParams, SettingsEditSession, SettingsStoreCore,
    StoreContext, evaluate_batch, export_settings_to_string, import_settings_from_string,
    normalize_settings,
};

use super::pods::{
    VnPresetSessionRequest, VnSettingsCommandRequest, VnSettingsSearchMatchResult,
    VnSettingsSearchOutput, VnSettingsSearchRequest, VnSettingsSearchRowSpan, read_utf8_slice,
    to_core_row_span, write_owned_json,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m03::{
    Win32Clock, Win32CrossProcessLock, Win32FileReplacer, Win32SecretProtector,
    Win32UnicodeNormalizer,
};

struct SaveJob {
    settings: NotchSettings,
    keep_existing_backup: bool,
    ack: Option<mpsc::SyncSender<Result<(), VnStatus>>>,
}

/// Opaque host behind `SettingsStoreHandle`.
pub struct SettingsStoreHost {
    core: Arc<Mutex<SettingsStoreCore>>,
    last_snapshot: Mutex<Option<NotchSettings>>,
    save_tx: Mutex<Option<Sender<SaveJob>>>,
    worker_done: Arc<(StdMutex<bool>, Condvar)>,
    save_thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for SettingsStoreHost {
    fn drop(&mut self) {
        drop(self.save_tx.lock().take());
        let (lock, cv) = &*self.worker_done;
        if let Ok(guard) = lock.lock() {
            let _ = cv.wait_timeout_while(guard, Duration::from_secs(3), |done| !*done);
        }
        let finished = *lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if finished && let Some(handle) = self.save_thread.lock().take() {
            let _ = handle.join();
        }
    }
}

fn spawn_save_worker(
    core: Arc<Mutex<SettingsStoreCore>>,
    rx: Receiver<SaveJob>,
    worker_done: Arc<(StdMutex<bool>, Condvar)>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("vnotch-settings-save".to_owned())
        .spawn(move || {
            let ctx = store_ctx();
            while let Ok(job) = rx.recv() {
                let res = core
                    .lock()
                    .save(&job.settings, job.keep_existing_backup, &ctx)
                    .map_err(|e| VnStatus::from(&e));
                if let Some(tx) = job.ack {
                    let _ = tx.send(res);
                }
            }
            if let Ok(mut done) = worker_done.0.lock() {
                *done = true;
                worker_done.1.notify_all();
            }
        })
        .unwrap_or_else(|_| thread::spawn(|| {}))
}

static SETTINGS_STORES: HandleRegistry<SettingsStoreHost> = HandleRegistry::new();

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveCommandPayload {
    settings: NotchSettings,
    #[serde(default = "default_true")]
    keep_existing_backup: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportCommandPayload {
    settings: NotchSettings,
    #[serde(default)]
    app_version: String,
    #[serde(default)]
    exported_at_iso: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportCommandPayload {
    raw_json: String,
    current: Option<NotchSettings>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportResponse {
    vns_json: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResponse {
    settings: NotchSettings,
    requires_restart: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NormalizeResponse {
    settings: NotchSettings,
    changed: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EditPreviewResponse {
    changed: bool,
    applied: NotchSettings,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadResponse {
    settings: NotchSettings,
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitInvisibleModePayload {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresetSelectPayload {
    current_snapshot: NotchSettings,
    #[serde(default)]
    app_version: String,
}

/// Creates a `SettingsStoreHandle` rooted at `settings_path_utf8` (`vn_settings_store_create`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates pointer nullness and UTF-8 length before dereferencing inside ffi_guard"
)]
pub extern "system" fn vn_settings_store_create(
    _session: i64,
    settings_path_utf8: *const u8,
    path_len: u32,
    out_store: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if out_store.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 buffer `(settings_path_utf8, path_len)`.
        let path = unsafe { read_utf8_slice(settings_path_utf8, path_len)? };
        let core = Arc::new(Mutex::new(
            SettingsStoreCore::new(path).map_err(|e| VnStatus::from(&e))?,
        ));
        let (tx, rx) = bounded(32);
        let worker_done = Arc::new((StdMutex::new(false), Condvar::new()));
        let handle_thread = spawn_save_worker(Arc::clone(&core), rx, Arc::clone(&worker_done));
        let host = SettingsStoreHost {
            core,
            last_snapshot: Mutex::new(None),
            save_tx: Mutex::new(Some(tx)),
            worker_done,
            save_thread: Mutex::new(Some(handle_thread)),
        };
        let handle = SETTINGS_STORES
            .insert(host)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_store` is non-null caller-allocated `i64`.
        unsafe {
            ptr::write(out_store, handle);
        }
        Ok(())
    })
}

/// Destroys a `SettingsStoreHandle` (`vn_settings_store_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_settings_store_destroy(store: i64) -> i32 {
    ffi_guard(|| {
        if SETTINGS_STORES.remove(store) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Executes a settings command (`op: 0..=12`) on `store` (`vn_settings_store_command`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and `out_resp_json` pointers inside ffi_guard"
)]
pub extern "system" fn vn_settings_store_command(
    store: i64,
    req: *const VnSettingsCommandRequest,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || out_resp_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = SETTINGS_STORES.acquire(store).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `req` was checked non-null and points to `VnSettingsCommandRequest`.
        let r = unsafe { ptr::read(req) };
        // SAFETY: Caller guarantees `(r.req_json, r.req_len)` is valid for the call duration.
        let payload = unsafe { read_utf8_slice(r.req_json, r.req_len)? };
        dispatch_store_command(&host, r.op, payload, out_resp_json)
    })
}

fn dispatch_store_command(
    host: &SettingsStoreHost,
    op: u32,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let ctx = store_ctx();
    match op {
        0 => {
            let res = host.core.lock().load(&ctx);
            *host.last_snapshot.lock() = Some(res.settings.clone_clean());
            let resp = LoadResponse {
                settings: res.settings,
                warnings: res.warnings,
            };
            // SAFETY: `out` checked non-null in `vn_settings_store_command`.
            unsafe { write_owned_json(out, &resp) }
        }
        1 => enqueue_save_op(host, payload, false, out),
        2 => enqueue_save_op(host, payload, true, out),
        3..=12 => dispatch_pure_store_op(host, op, payload, out),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn enqueue_save_op(
    host: &SettingsStoreHost,
    payload: &str,
    synchronous: bool,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let save_req: SaveCommandPayload =
        serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
    *host.last_snapshot.lock() = Some(save_req.settings.clone_clean());
    let tx = host
        .save_tx
        .lock()
        .as_ref()
        .cloned()
        .ok_or(VnStatus::InvalidArg)?;
    let (ack_tx, ack_rx) = if synchronous {
        let (s, r) = mpsc::sync_channel(1);
        (Some(s), Some(r))
    } else {
        (None, None)
    };
    tx.send(SaveJob {
        settings: save_req.settings,
        keep_existing_backup: save_req.keep_existing_backup,
        ack: ack_tx,
    })
    .map_err(|_| VnStatus::Fail)?;
    if let Some(rx) = ack_rx {
        rx.recv().map_err(|_| VnStatus::Fail)??;
    }
    // SAFETY: `out` checked non-null in `vn_settings_store_command`.
    unsafe {
        write_owned_json(
            out,
            &serde_json::json!({ "ok": true, "queued": !synchronous }),
        )
    }
}

fn dispatch_pure_store_op(
    host: &SettingsStoreHost,
    op: u32,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    match op {
        3 => {
            let req: ExportCommandPayload =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let vns_json =
                export_settings_to_string(&req.settings, &req.app_version, &req.exported_at_iso)
                    .map_err(|e| VnStatus::from(&e))?;
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &ExportResponse { vns_json }) }
        }
        4 => handle_import_op(payload, out),
        5 => {
            let mut settings: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let changed = normalize_settings(&mut settings);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &NormalizeResponse { settings, changed }) }
        }
        6..=12 => dispatch_edit_session_op(host, op, payload, out),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn handle_import_op(payload: &str, out: *mut VnOwnedBytes) -> Result<(), VnStatus> {
    let req: ImportCommandPayload =
        serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
    let (settings, requires_restart) =
        import_settings_from_string(&req.raw_json, req.current.as_ref(), &Win32SecretProtector)
            .map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out` checked non-null.
    unsafe {
        write_owned_json(
            out,
            &ImportResponse {
                settings,
                requires_restart,
            },
        )
    }
}

fn dispatch_edit_session_op(
    host: &SettingsStoreHost,
    op: u32,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let mut core = host.core.lock();
    let baseline = host.last_snapshot.lock().clone().unwrap_or_default();
    let session = core
        .edit_session_mut()
        .get_or_insert_with(|| SettingsEditSession::new(&baseline));
    match op {
        6..=8 => dispatch_edit_basic(session, op, payload, out),
        9..=12 => dispatch_edit_extended(session, op, payload, out),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn dispatch_edit_basic(
    session: &mut SettingsEditSession,
    op: u32,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    match op {
        6 => {
            let candidate: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let changed = session.preview(&candidate);
            let resp = EditPreviewResponse {
                changed,
                applied: session.applied(),
            };
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &resp) }
        }
        7 => {
            let committed: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            session.commit(&committed);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &committed) }
        }
        8 => {
            let reverted = session.revert();
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &reverted) }
        }
        _ => Err(VnStatus::InvalidArg),
    }
}

fn dispatch_edit_extended(
    session: &mut SettingsEditSession,
    op: u32,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    match op {
        9 => {
            let settings: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            session.reset(&settings);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &session.applied()) }
        }
        10 => {
            let req: CommitInvisibleModePayload =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let updated = session.commit_invisible_mode(req.enabled);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &updated) }
        }
        11 => {
            session.commit_cpp26_notice_seen();
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &session.applied()) }
        }
        12 => {
            let cfg: LiquidGlassConfig =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            session.ensure_custom_glass(&cfg);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &session.applied()) }
        }
        _ => Err(VnStatus::InvalidArg),
    }
}

/// Executes a preset session command (`op: 0..=6`) on `store` (`vn_settings_preset_session_command`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and `out_state_json` pointers inside ffi_guard"
)]
pub extern "system" fn vn_settings_preset_session_command(
    store: i64,
    req: *const VnPresetSessionRequest,
    out_state_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || out_state_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = SETTINGS_STORES.acquire(store).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `req` is non-null caller pointer.
        let r = unsafe { ptr::read(req) };
        // SAFETY: Caller guarantees `(r.payload_utf8, r.payload_len)` is valid UTF-8.
        let payload = unsafe { read_utf8_slice(r.payload_utf8, r.payload_len)? };
        dispatch_preset_session_op(&host, &r, payload, out_state_json)
    })
}

fn dispatch_preset_session_op(
    host: &SettingsStoreHost,
    req: &VnPresetSessionRequest,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    match req.op {
        0..=2 => dispatch_preset_apply_ops(host, req, payload, out),
        3..=6 => dispatch_preset_rollback_ops(host, req, payload, out),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn dispatch_preset_apply_ops(
    host: &SettingsStoreHost,
    req: &VnPresetSessionRequest,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let mut core = host.core.lock();
    let sess = core.preset_session_mut();
    match req.op {
        0 => {
            let snap: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let status = sess.status(&snap);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &status) }
        }
        1 => {
            let p: PresetSelectPayload =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let params = PresetSelectParams {
                preset_id: req.preset_id,
                current_snapshot: &p.current_snapshot,
                app_version: &p.app_version,
            };
            let state = sess
                .prepare_select(&params, &Win32SecretProtector, &Win32Clock)
                .map_err(|e| VnStatus::from(&e))?;
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &state) }
        }
        2 => {
            let snap: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            sess.commit_preset_applied(&snap);
            let status = sess.status(&snap);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &status) }
        }
        _ => Err(VnStatus::InvalidArg),
    }
}

fn dispatch_preset_rollback_ops(
    host: &SettingsStoreHost,
    req: &VnPresetSessionRequest,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let mut core = host.core.lock();
    let sess = core.preset_session_mut();
    match req.op {
        3 => {
            let snap: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            let state = sess.prepare_rollback(&snap, &Win32SecretProtector);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &state) }
        }
        4 => {
            let snap: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            sess.commit_rollback_applied(&snap);
            let status = sess.status(&snap);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &status) }
        }
        5 => {
            let snap: NotchSettings =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            sess.notify_external_changed(&snap);
            let status = sess.status(&snap);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &status) }
        }
        6 => {
            let override_path = (!payload.is_empty()).then(|| payload.to_owned());
            sess.set_backup_path_override(override_path);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &serde_json::json!({ "ok": true })) }
        }
        _ => Err(VnStatus::InvalidArg),
    }
}

/// Performs coarse batch search over a UTF-8 arena (`vn_settings_store_search`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, `io_out`, and all array spans inside ffi_guard"
)]
pub extern "system" fn vn_settings_store_search(
    store: i64,
    req: *const VnSettingsSearchRequest,
    io_out: *mut VnSettingsSearchOutput,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || io_out.is_null() || SETTINGS_STORES.acquire(store).is_none() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` and `io_out` were verified non-null.
        let (r, mut out_hdr) = unsafe { (ptr::read(req), ptr::read(io_out)) };
        // SAFETY: Caller guarantees `(r.arena_utf8, r.arena_len)` and `(r.query_utf8, r.query_len)` are valid.
        let arena = unsafe { read_utf8_slice(r.arena_utf8, r.arena_len)? };
        // SAFETY: Same lifetime/readability guarantee for query bytes.
        let query = unsafe { read_utf8_slice(r.query_utf8, r.query_len)? };
        let core_spans = read_search_spans(r.rows, r.row_count)?;
        let result = evaluate_batch(arena, &core_spans, query, Some(&Win32UnicodeNormalizer));
        write_search_matches(&result.matches, &mut out_hdr, io_out)
    })
}

fn read_search_spans(
    rows: *const VnSettingsSearchRowSpan,
    count: u32,
) -> Result<Vec<vnotch_core::settings::SearchRowSpan>, VnStatus> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if rows.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `rows` points to `count` valid `VnSettingsSearchRowSpan` structs.
    let slice = unsafe { std::slice::from_raw_parts(rows, count as usize) };
    slice.iter().map(to_core_row_span).collect()
}

fn write_search_matches(
    matches: &[vnotch_core::settings::SearchMatchResult],
    out_hdr: &mut VnSettingsSearchOutput,
    io_out: *mut VnSettingsSearchOutput,
) -> Result<(), VnStatus> {
    let needed = u32::try_from(matches.len()).unwrap_or(u32::MAX);
    out_hdr.written = needed;
    if needed > 0 && (out_hdr.results.is_null() || out_hdr.cap < needed) {
        // SAFETY: `io_out` is verified non-null; publish `written` count before returning `BufferTooSmall`.
        unsafe {
            ptr::write(io_out, *out_hdr);
        }
        return Err(VnStatus::BufferTooSmall);
    }
    if needed > 0 {
        // SAFETY: `out_hdr.results` is non-null with capacity `>= matches.len()`.
        let dst = unsafe { std::slice::from_raw_parts_mut(out_hdr.results, matches.len()) };
        for (slot, m) in dst.iter_mut().zip(matches.iter()) {
            *slot = VnSettingsSearchMatchResult {
                row_index: i32::try_from(m.row_index).map_err(|_| VnStatus::LimitExceeded)?,
                score: m.score,
            };
        }
    }
    // SAFETY: `io_out` verified non-null.
    unsafe {
        ptr::write(io_out, *out_hdr);
    }
    Ok(())
}

fn store_ctx<'a>() -> StoreContext<'a> {
    static PROTECTOR: Win32SecretProtector = Win32SecretProtector;
    static LOCK: Win32CrossProcessLock = Win32CrossProcessLock;
    static REPLACER: Win32FileReplacer = Win32FileReplacer;
    static CLOCK: Win32Clock = Win32Clock;
    StoreContext {
        protector: &PROTECTOR,
        lock: &LOCK,
        replacer: &REPLACER,
        clock: &CLOCK,
    }
}
