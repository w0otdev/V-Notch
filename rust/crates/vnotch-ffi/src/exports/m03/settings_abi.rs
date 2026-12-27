//! ABI 2.2 coarse-grained `SettingsStoreHandle` and search C exports.

use std::ffi::c_void;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex as StdMutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use vnotch_core::VnCoreError;
use vnotch_core::seam::SecretProtector;
use vnotch_core::settings::{
    LiquidGlassConfig, NormalizedRow, NotchSettings, PresetSelectParams, RestartCheckEndpoint,
    SettingsEditSession, SettingsStoreCore, StoreContext, append_csv_token_if_missing,
    check_requires_restart, create_mutex_name, diagnose_migration_invalid_arg, evaluate_batch,
    export_settings_to_string, import_settings_from_string, is_generated_backup_name, is_match,
    migrate_json_str, normalize, normalize_settings, score_row,
};

use super::pods::{
    VnCsvAppendRequest, VnLiquidGlassScalarsV2, VnPresetSessionRequest, VnRestartCheckRequest,
    VnSettingsCommandRequest, VnSettingsFreeFn, VnSettingsProtectFn, VnSettingsProtectHook,
    VnSettingsSearchMatchRequest, VnSettingsSearchMatchResult, VnSettingsSearchOutput,
    VnSettingsSearchRequest, VnSettingsSearchRowSpan, read_utf8_slice, to_core_row_span,
    write_owned_bytes, write_owned_json,
};
use crate::abi::{
    VnOwnedBytes, VnStatus, ensure_aligned_out, ffi_guard, read_aligned, read_slice_aligned,
    write_aligned, write_slice_aligned_mut,
};
use crate::handles::HandleRegistry;
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::m03::hook_slot::HookSlot;
use crate::sys::m03::{
    Win32Clock, Win32CrossProcessLock, Win32FileReplacer, Win32SecretProtector,
    Win32UnicodeNormalizer,
};

#[derive(Clone, Copy)]
struct SettingsProtectHook {
    transform_fn: VnSettingsProtectFn,
    free_fn: Option<VnSettingsFreeFn>,
    ctx: *mut c_void,
}

// SAFETY: Caller guarantees the `ctx` + callback pointers remain thread-safe across
// background save worker invocations until `vn_settings_store_set_protect_hook(..., None)` or destroy drains.
unsafe impl Send for SettingsProtectHook {}
// SAFETY: Shared across `HookSlot::acquire` readers under `Mutex` + `HookGuard` refcount.
unsafe impl Sync for SettingsProtectHook {}

struct HookedSecretProtector<'a> {
    slot: &'a HookSlot<SettingsProtectHook>,
}

impl HookedSecretProtector<'_> {
    fn invoke(&self, op: u32, input: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        let Some(guard) = self.slot.acquire() else {
            return if op == 0 {
                Win32SecretProtector.protect(input)
            } else {
                Win32SecretProtector.unprotect(input)
            };
        };
        run_protect_hook(guard.hook(), op, input)
    }
}

fn run_protect_hook(
    hook: SettingsProtectHook,
    op: u32,
    input: &[u8],
) -> Result<Vec<u8>, VnCoreError> {
    let in_len = u32::try_from(input.len())
        .map_err(|_| VnCoreError::LimitExceeded("DPAPI input exceeds u32::MAX"))?;
    let mut out_ptr: *mut u8 = ptr::null_mut();
    let mut out_len: u32 = 0;
    let in_ptr = if input.is_empty() {
        ptr::null()
    } else {
        input.as_ptr()
    };
    // SAFETY: `HookGuard` in caller keeps callbacks/ctx alive; `(in_ptr, in_len)` is valid and `out_*` are stack pointers.
    let status = unsafe {
        (hook.transform_fn)(
            hook.ctx,
            op,
            in_ptr,
            in_len,
            &raw mut out_ptr,
            &raw mut out_len,
        )
    };
    let copied = if status == 0 {
        copy_hook_output(out_ptr, out_len)
    } else {
        Err(VnCoreError::Unauthorized(
            "DPAPI transform hook rejected secret",
        ))
    };
    if !out_ptr.is_null()
        && let Some(free) = hook.free_fn
    {
        // SAFETY: `(out_ptr, out_len)` was returned by `hook.transform_fn` with `hook.ctx`.
        unsafe { free(hook.ctx, out_ptr, out_len) };
    }
    copied
}

fn copy_hook_output(out_ptr: *mut u8, out_len: u32) -> Result<Vec<u8>, VnCoreError> {
    if out_len == 0 {
        return Ok(Vec::new());
    }
    if out_ptr.is_null() {
        return Err(VnCoreError::Failure(
            "protect hook returned null non-empty buffer".to_owned(),
        ));
    }
    // SAFETY: Caller's hook produced `out_ptr` valid for `out_len` bytes before `free_fn` runs.
    Ok(unsafe { std::slice::from_raw_parts(out_ptr, out_len as usize) }.to_vec())
}

impl SecretProtector for HookedSecretProtector<'_> {
    fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        self.invoke(0, plaintext)
    }

    fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        if ciphertext.is_empty() && self.slot.acquire().is_none() {
            return Win32SecretProtector.unprotect(ciphertext);
        }
        self.invoke(1, ciphertext)
    }
}

struct SaveJob {
    settings: NotchSettings,
    keep_existing_backup: bool,
    ack: Option<mpsc::SyncSender<Result<(), VnStatus>>>,
}

/// Opaque host behind `SettingsStoreHandle`.
pub struct SettingsStoreHost {
    core: Arc<Mutex<SettingsStoreCore>>,
    last_snapshot: Mutex<Option<NotchSettings>>,
    protect_hook: Arc<HookSlot<SettingsProtectHook>>,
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
        self.protect_hook.swap_and_drain(None);
    }
}

fn spawn_save_worker(
    core: Arc<Mutex<SettingsStoreCore>>,
    rx: Receiver<SaveJob>,
    worker_done: Arc<(StdMutex<bool>, Condvar)>,
    protect_hook: Arc<HookSlot<SettingsProtectHook>>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("vnotch-settings-save".to_owned())
        .spawn(move || {
            let protector = HookedSecretProtector {
                slot: &protect_hook,
            };
            let ctx = store_ctx(&protector);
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
static EDIT_SESSIONS: HandleRegistry<Mutex<SettingsEditSession>> = HandleRegistry::new();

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
    #[serde(default)]
    file_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportCommandPayload {
    #[serde(default)]
    raw_json: String,
    current: Option<NotchSettings>,
    #[serde(default)]
    file_path: Option<String>,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MigrateResponse {
    settings: NotchSettings,
    migrated: bool,
    is_forward_version: bool,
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
        ensure_aligned_out(out_store)?;
        // SAFETY: Caller passes UTF-8 buffer `(settings_path_utf8, path_len)`.
        let path = unsafe { read_utf8_slice(settings_path_utf8, path_len)? };
        let core = Arc::new(Mutex::new(
            SettingsStoreCore::new(path).map_err(|e| VnStatus::from(&e))?,
        ));
        let (tx, rx) = bounded(32);
        let worker_done = Arc::new((StdMutex::new(false), Condvar::new()));
        let protect_hook = Arc::new(HookSlot::empty());
        let handle_thread = spawn_save_worker(
            Arc::clone(&core),
            rx,
            Arc::clone(&worker_done),
            Arc::clone(&protect_hook),
        );
        let host = SettingsStoreHost {
            core,
            last_snapshot: Mutex::new(None),
            protect_hook,
            save_tx: Mutex::new(Some(tx)),
            worker_done,
            save_thread: Mutex::new(Some(handle_thread)),
        };
        let handle = SETTINGS_STORES
            .insert(host)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_store` was validated non-null and aligned above.
        unsafe { write_aligned(out_store, handle) }
    })
}

/// Destroys a `SettingsStoreHandle` (`vn_settings_store_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_settings_store_destroy(store: i64) -> i32 {
    ffi_guard(|| {
        if SETTINGS_STORES.remove(store) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Installs or clears a test secret-protector hook on `store` (`vn_settings_store_set_protect_hook`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `hook` alignment/nullness inside ffi_guard"
)]
pub extern "system" fn vn_settings_store_set_protect_hook(
    store: i64,
    hook: *const VnSettingsProtectHook,
) -> i32 {
    ffi_guard(|| {
        let host = SETTINGS_STORES.acquire(store).ok_or(VnStatus::InvalidArg)?;
        if hook.is_null() {
            host.protect_hook.swap_and_drain(None);
            return Ok(());
        }
        // SAFETY: `read_aligned` verifies `hook` is non-null and aligned.
        let h = unsafe { read_aligned(hook)? };
        let next = h.transform_fn.map(|transform_fn| SettingsProtectHook {
            transform_fn,
            free_fn: h.free_fn,
            ctx: h.ctx,
        });
        host.protect_hook.swap_and_drain(next);
        Ok(())
    })
}

/// Executes a settings command (`op: 0..=12`) on `store` (`vn_settings_store_command`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
        ensure_aligned_out(out_resp_json)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        let host = SETTINGS_STORES.acquire(store).ok_or(VnStatus::InvalidArg)?;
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
    let protector = HookedSecretProtector {
        slot: &host.protect_hook,
    };
    let ctx = store_ctx(&protector);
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
        3 => handle_export_op(payload, out),
        4 => {
            let protector = HookedSecretProtector {
                slot: &host.protect_hook,
            };
            handle_import_op(&protector, payload, out)
        }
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

fn handle_import_op(
    protector: &dyn SecretProtector,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let mut req: ImportCommandPayload =
        serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
    if let Some(path) = &req.file_path {
        let Some(text) = crate::sys::m03::settings_transfer::read(path)? else {
            // SAFETY: The export verified `out` before dispatch.
            return unsafe { write_owned_json(out, &serde_json::json!({"missingFile": true})) };
        };
        req.raw_json = text;
    }
    let (settings, requires_restart) =
        import_settings_from_string(&req.raw_json, req.current.as_ref(), protector)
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
            let baseline = session.commit_cpp26_notice_seen();
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &baseline) }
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
        ensure_aligned_out(out_state_json)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        let host = SETTINGS_STORES.acquire(store).ok_or(VnStatus::InvalidArg)?;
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
        3..=7 => dispatch_preset_rollback_ops(host, req, payload, out),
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
        7 => handle_preset_ensure_disk_backup(sess, payload, out),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn handle_preset_ensure_disk_backup(
    sess: &mut vnotch_core::settings::PerformancePresetSession,
    payload: &str,
    out: *mut VnOwnedBytes,
) -> Result<(), VnStatus> {
    let snap: NotchSettings = if payload.trim().is_empty() {
        NotchSettings::default()
    } else {
        serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?
    };
    sess.ensure_disk_backup_loaded(&snap, &Win32SecretProtector);
    let status = sess.status(&snap);
    // SAFETY: `out` checked non-null.
    unsafe { write_owned_json(out, &status) }
}

/// Migrates raw `settings.json` in-memory without spawning threads or touching disk (`vn_settings_migrate_json`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `raw_json_utf8` and `out_resp_json` inside ffi_guard"
)]
pub extern "system" fn vn_settings_migrate_json(
    raw_json_utf8: *const u8,
    json_len: u32,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_resp_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 buffer `(raw_json_utf8, json_len)`.
        let raw = unsafe { read_utf8_slice(raw_json_utf8, json_len)? };
        run_stateless_migrate(raw, out_resp_json)
    })
}

fn run_stateless_migrate(raw: &str, out: *mut VnOwnedBytes) -> Result<(), VnStatus> {
    let mut outcome = match migrate_json_str(raw, &Win32SecretProtector) {
        Ok(o) => o,
        Err(VnCoreError::InvalidArg(_)) => {
            let diag = diagnose_migration_invalid_arg(raw);
            // SAFETY: Caller verified `out` non-null; diagnostic payload freed by caller on non-Ok status.
            let _ = unsafe { write_owned_json(out, &diag) };
            return Err(VnStatus::InvalidArg);
        }
        Err(other) => return Err(VnStatus::from(&other)),
    };
    let normalized = normalize_settings(&mut outcome.settings);
    let resp = MigrateResponse {
        settings: outcome.settings,
        migrated: !outcome.is_forward_version && (outcome.migrated || normalized),
        is_forward_version: outcome.is_forward_version,
    };
    // SAFETY: Caller verified `out` non-null.
    unsafe { write_owned_json(out, &resp) }
}

/// Executes stateless settings ops (`3=Export, 4=Import, 5=Normalize, 13=Migrate, 14=Notch appearance`) without a store handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and `out_resp_json` inside ffi_guard"
)]
pub extern "system" fn vn_settings_stateless_command(
    req: *const VnSettingsCommandRequest,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_resp_json)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: Caller passes UTF-8 slice `(r.req_json, r.req_len)`.
        let payload = unsafe { read_utf8_slice(r.req_json, r.req_len)? };
        match r.op {
            3 => handle_export_op(payload, out_resp_json),
            4 => handle_import_op(&Win32SecretProtector, payload, out_resp_json),
            5 => handle_normalize_op(payload, out_resp_json),
            13 => run_stateless_migrate(payload, out_resp_json),
            14 => {
                let settings: NotchSettings =
                    serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
                // SAFETY: Output was checked above. The caller frees the owned JSON bytes.
                unsafe { write_owned_json(out_resp_json, &settings.notch_appearance()) }
            }
            _ => Err(VnStatus::InvalidArg),
        }
    })
}

fn handle_export_op(payload: &str, out: *mut VnOwnedBytes) -> Result<(), VnStatus> {
    let req: ExportCommandPayload =
        serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
    let vns_json = export_settings_to_string(&req.settings, &req.app_version, &req.exported_at_iso)
        .map_err(|e| VnStatus::from(&e))?;
    if let Some(path) = req.file_path {
        crate::sys::m03::settings_transfer::write(&path, &vns_json)?;
        // SAFETY: The export verified `out` before dispatch.
        return unsafe { write_owned_json(out, &serde_json::json!({})) };
    }
    // SAFETY: Caller verified `out` non-null.
    unsafe { write_owned_json(out, &ExportResponse { vns_json }) }
}

fn handle_normalize_op(payload: &str, out: *mut VnOwnedBytes) -> Result<(), VnStatus> {
    let mut settings: NotchSettings =
        serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
    let changed = normalize_settings(&mut settings);
    // SAFETY: Caller verified `out` non-null.
    unsafe { write_owned_json(out, &NormalizeResponse { settings, changed }) }
}

/// Creates a pure in-memory `SettingsEditSession` handle (`vn_settings_edit_session_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `initial_json_utf8` and `out_handle` inside ffi_guard"
)]
pub extern "system" fn vn_settings_edit_session_create(
    initial_json_utf8: *const u8,
    json_len: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_handle)?;
        // SAFETY: Caller passes UTF-8 JSON `(initial_json_utf8, json_len)`.
        let json = unsafe { read_utf8_slice(initial_json_utf8, json_len)? };
        let initial: NotchSettings = if json.trim().is_empty() {
            NotchSettings::default()
        } else {
            serde_json::from_str(json).map_err(|_| VnStatus::InvalidArg)?
        };
        let handle = EDIT_SESSIONS
            .insert(Mutex::new(SettingsEditSession::new(&initial)))
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` was validated non-null and aligned above.
        unsafe { write_aligned(out_handle, handle) }
    })
}

/// Destroys a pure in-memory `SettingsEditSession` handle (`vn_settings_edit_session_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_settings_edit_session_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if EDIT_SESSIONS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Executes an edit session op (`6..=12, 14=Baseline, 15=Applied`) without threads or disk I/O.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and `out_resp_json` inside ffi_guard"
)]
pub extern "system" fn vn_settings_edit_session_command(
    handle: i64,
    req: *const VnSettingsCommandRequest,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_resp_json)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        let session_arc = EDIT_SESSIONS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller passes UTF-8 slice `(r.req_json, r.req_len)`.
        let payload = unsafe { read_utf8_slice(r.req_json, r.req_len)? };
        let mut guard = session_arc.lock();
        match r.op {
            6..=8 => dispatch_edit_basic(&mut guard, r.op, payload, out_resp_json),
            9..=12 => dispatch_edit_extended(&mut guard, r.op, payload, out_resp_json),
            // SAFETY: `out_resp_json` verified non-null.
            14 => unsafe { write_owned_json(out_resp_json, &guard.baseline()) },
            // SAFETY: `out_resp_json` verified non-null.
            15 => unsafe { write_owned_json(out_resp_json, &guard.applied()) },
            _ => Err(VnStatus::InvalidArg),
        }
    })
}

/// Stateless UTF-8 batch search over a caller-owned arena (`vn_settings_search_eval`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, `io_out`, and embedded slices inside ffi_guard"
)]
pub extern "system" fn vn_settings_search_eval(
    req: *const VnSettingsSearchRequest,
    io_out: *mut VnSettingsSearchOutput,
) -> i32 {
    ffi_guard(|| run_search_eval(req, io_out))
}

/// Stateless UTF-8 settings search normalizer (`vn_settings_search_normalize_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `input_utf8` and `out_utf8` inside ffi_guard"
)]
pub extern "system" fn vn_settings_search_normalize_utf8(
    input_utf8: *const u8,
    input_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_utf8.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 slice `(input_utf8, input_len)`.
        let input = unsafe { read_utf8_slice(input_utf8, input_len)? };
        let normalized = normalize(input, Some(&Win32UnicodeNormalizer));
        // SAFETY: `out_utf8` verified non-null.
        unsafe { write_owned_bytes(out_utf8, normalized.into_bytes()) }
    })
}

/// Stateless UTF-8 single-row scorer / matcher (`vn_settings_search_match_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, `out_score`, and embedded slices inside ffi_guard"
)]
pub extern "system" fn vn_settings_search_match_utf8(
    req: *const VnSettingsSearchMatchRequest,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_score)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        let score = eval_single_search_match(&r)?;
        // SAFETY: `out_score` was validated non-null and aligned above.
        unsafe { write_aligned(out_score, score) }
    })
}

/// Computes the Windows named-mutex key for `settings_path_utf8` (`vn_settings_create_mutex_name_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `path_utf8` and `out_utf8` inside ffi_guard"
)]
pub extern "system" fn vn_settings_create_mutex_name_utf8(
    path_utf8: *const u8,
    path_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_utf8.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 path bytes `(path_utf8, path_len)`.
        let path = unsafe { read_utf8_slice(path_utf8, path_len)? };
        let name = create_mutex_name(path);
        // SAFETY: `out_utf8` verified non-null.
        unsafe { write_owned_bytes(out_utf8, name.into_bytes()) }
    })
}

/// Appends a CSV token case-insensitively if absent (`vn_settings_migrator_append_csv_token_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, embedded slices, and `out_utf8` inside ffi_guard"
)]
pub extern "system" fn vn_settings_migrator_append_csv_token_utf8(
    req: *const VnCsvAppendRequest,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_utf8)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: Caller passes UTF-8 slices for CSV and token.
        let csv = unsafe { read_utf8_slice(r.csv_utf8, r.csv_len)? };
        // SAFETY: Same validity guarantee for token bytes.
        let token = unsafe { read_utf8_slice(r.token_utf8, r.token_len)? };
        let updated = append_csv_token_if_missing(csv, token);
        // SAFETY: `out_utf8` verified non-null.
        unsafe { write_owned_bytes(out_utf8, updated.into_bytes()) }
    })
}

/// Evaluates whether GPU preference or process priority change requires restart (`vn_settings_service_check_requires_restart_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, embedded priority strings, and `out_required` inside ffi_guard"
)]
pub extern "system" fn vn_settings_service_check_requires_restart_utf8(
    req: *const VnRestartCheckRequest,
    out_required: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_required)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: Caller passes UTF-8 slices for imported/current priorities.
        let imported_prio =
            unsafe { read_utf8_slice(r.imported_priority_utf8, r.imported_priority_len)? };
        // SAFETY: Same validity guarantee for current priority string.
        let current_prio =
            unsafe { read_utf8_slice(r.current_priority_utf8, r.current_priority_len)? };
        let required = check_requires_restart(
            RestartCheckEndpoint {
                gpu_preference: r.imported_gpu_preference,
                process_priority: imported_prio,
            },
            RestartCheckEndpoint {
                gpu_preference: r.current_gpu_preference,
                process_priority: current_prio,
            },
        );
        // SAFETY: `out_required` verified non-null.
        unsafe { ptr::write(out_required, u8::from(required)) };
        Ok(())
    })
}

/// Checks whether a path or filename matches V-Notch's generated backup naming scheme (`vn_settings_is_generated_backup_name_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `path_utf8` and `out_is_backup` inside ffi_guard"
)]
pub extern "system" fn vn_settings_is_generated_backup_name_utf8(
    path_utf8: *const u8,
    path_len: u32,
    out_is_backup: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_backup.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 slice `(path_utf8, path_len)`.
        let path = unsafe { read_utf8_slice(path_utf8, path_len)? };
        let matched = u8::from(is_generated_backup_name(path));
        // SAFETY: `out_is_backup` verified non-null.
        unsafe { ptr::write(out_is_backup, matched) };
        Ok(())
    })
}

fn eval_single_search_match(r: &VnSettingsSearchMatchRequest) -> Result<i32, VnStatus> {
    // SAFETY: Caller guarantees valid UTF-8 slices for each non-zero length in `r`.
    let (title_or_src, query) = unsafe {
        (
            read_utf8_slice(r.title_or_source_utf8, r.title_or_source_len)?,
            read_utf8_slice(r.query_utf8, r.query_len)?,
        )
    };
    match r.mode {
        0 => {
            // SAFETY: Caller guarantees valid UTF-8 slices for `content` and `combined`.
            let (content, combined) = unsafe {
                (
                    read_utf8_slice(r.content_utf8, r.content_len)?,
                    read_utf8_slice(r.combined_utf8, r.combined_len)?,
                )
            };
            let row = NormalizedRow {
                title: title_or_src,
                content,
                combined,
            };
            Ok(score_row(row, query, (r.flags & 1) != 0))
        }
        1 => Ok(i32::from(is_match(
            title_or_src,
            query,
            Some(&Win32UnicodeNormalizer),
        ))),
        _ => Err(VnStatus::InvalidArg),
    }
}

fn run_search_eval(
    req: *const VnSettingsSearchRequest,
    io_out: *mut VnSettingsSearchOutput,
) -> Result<(), VnStatus> {
    // SAFETY: `read_aligned` verifies `req` and `io_out` are non-null and aligned.
    let (r, mut out_hdr) = unsafe { (read_aligned(req)?, read_aligned(io_out)?) };
    // SAFETY: Caller guarantees `(r.arena_utf8, r.arena_len)` and `(r.query_utf8, r.query_len)` are valid.
    let arena = unsafe { read_utf8_slice(r.arena_utf8, r.arena_len)? };
    // SAFETY: Same lifetime/readability guarantee for query bytes.
    let query = unsafe { read_utf8_slice(r.query_utf8, r.query_len)? };
    let core_spans = read_search_spans(r.rows, r.row_count)?;
    let result = evaluate_batch(arena, &core_spans, query, Some(&Win32UnicodeNormalizer));
    write_search_matches(&result.matches, &mut out_hdr, io_out)
}

/// Performs coarse batch search over a UTF-8 arena (`vn_settings_store_search`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
        if SETTINGS_STORES.acquire(store).is_none() {
            return Err(VnStatus::InvalidArg);
        }
        run_search_eval(req, io_out)
    })
}

fn read_search_spans(
    rows: *const VnSettingsSearchRowSpan,
    count: u32,
) -> Result<Vec<vnotch_core::settings::SearchRowSpan>, VnStatus> {
    // SAFETY: `read_slice_aligned` validates non-null and aligned for `count` elements.
    let slice = unsafe { read_slice_aligned(rows, count as usize)? };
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
        // SAFETY: `io_out` was validated non-null and aligned before `run_search_eval` entered here.
        unsafe { write_aligned(io_out, *out_hdr)? };
        return Err(VnStatus::BufferTooSmall);
    }
    if needed > 0 {
        // SAFETY: `write_slice_aligned_mut` validates `out_hdr.results` alignment for `matches.len()`.
        let dst = unsafe { write_slice_aligned_mut(out_hdr.results, matches.len())? };
        for (slot, m) in dst.iter_mut().zip(matches.iter()) {
            *slot = VnSettingsSearchMatchResult {
                row_index: i32::try_from(m.row_index).map_err(|_| VnStatus::LimitExceeded)?,
                score: m.score,
            };
        }
    }
    // SAFETY: `io_out` was validated non-null and aligned.
    unsafe { write_aligned(io_out, *out_hdr) }
}

fn store_ctx(protector: &dyn SecretProtector) -> StoreContext<'_> {
    static LOCK: Win32CrossProcessLock = Win32CrossProcessLock;
    static REPLACER: Win32FileReplacer = Win32FileReplacer;
    static CLOCK: Win32Clock = Win32Clock;
    static INSPECTOR: Win32ReparseInspector = Win32ReparseInspector;
    StoreContext {
        protector,
        lock: &LOCK,
        replacer: &REPLACER,
        clock: &CLOCK,
        inspector: &INSPECTOR,
    }
}

fn double_equals(a: f64, b: f64) -> bool {
    if a.is_finite() && b.is_finite() {
        return (a - b).abs() <= 0.0001;
    }
    if a.is_nan() && b.is_nan() {
        return true;
    }
    a.is_infinite() && b.is_infinite() && a.is_sign_positive() == b.is_sign_positive()
}

fn scalar_floats_equal(a: &VnLiquidGlassScalarsV2, b: &VnLiquidGlassScalarsV2) -> bool {
    let pairs = [
        (a.blur_amount, b.blur_amount),
        (a.refraction, b.refraction),
        (a.edge_bend, b.edge_bend),
        (a.chromatic_aberration, b.chromatic_aberration),
        (a.edge_highlight, b.edge_highlight),
        (a.touch_light, b.touch_light),
        (a.specular, b.specular),
        (a.fresnel, b.fresnel),
        (a.distortion, b.distortion),
        (a.z_radius, b.z_radius),
        (a.opacity, b.opacity),
        (a.saturation, b.saturation),
        (a.brightness, b.brightness),
        (a.shadow_opacity, b.shadow_opacity),
        (a.power_factor, b.power_factor),
        (a.refraction_a, b.refraction_a),
        (a.refraction_b, b.refraction_b),
        (a.refraction_c, b.refraction_c),
        (a.refraction_d, b.refraction_d),
        (a.f_power, b.f_power),
        (a.noise, b.noise),
        (a.glow_weight, b.glow_weight),
        (a.glow_bias, b.glow_bias),
        (a.glow_edge0, b.glow_edge0),
        (a.glow_edge1, b.glow_edge1),
    ];
    pairs.into_iter().all(|(x, y)| double_equals(x, y))
}

pub(crate) fn scalars_v2_equal(a: &VnLiquidGlassScalarsV2, b: &VnLiquidGlassScalarsV2) -> bool {
    scalar_floats_equal(a, b)
        && a.corner_radius == b.corner_radius
        && a.shadow_spread == b.shadow_spread
        && a.bevel_mode == b.bevel_mode
        && a.target_fps == b.target_fps
        && a.variant == b.variant
        && (a.hide_from_screen_capture != 0) == (b.hide_from_screen_capture != 0)
        && (a.use_gpu_refraction != 0) == (b.use_gpu_refraction != 0)
        && (a.use_ultimate_gpu != 0) == (b.use_ultimate_gpu != 0)
}

/// Naturally aligned ABI 2.2 Liquid Glass scalar equality (`vn_liquid_glass_config_equals_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI export validates nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_liquid_glass_config_equals_v2(
    a: *const VnLiquidGlassScalarsV2,
    b: *const VnLiquidGlassScalarsV2,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned` verifies `a` and `b` are non-null and aligned.
        let (left, right) = unsafe { (read_aligned(a)?, read_aligned(b)?) };
        let eq = scalars_v2_equal(&left, &right);
        // SAFETY: `write_aligned` validates `out_equal`.
        unsafe { write_aligned(out_equal, u8::from(eq)) }
    })
}
