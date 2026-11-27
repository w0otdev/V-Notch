//! ABI 2.2 coarse-grained `SettingsStoreHandle` and search C exports.

use std::ptr;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use vnotch_core::settings::{
    NotchSettings, PresetSelectParams, SettingsStoreCore, StoreContext, evaluate_batch,
    export_settings_to_string, import_settings_from_string, normalize_settings,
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

/// Opaque host behind `SettingsStoreHandle`.
pub struct SettingsStoreHost {
    core: Mutex<SettingsStoreCore>,
    last_snapshot: Mutex<Option<NotchSettings>>,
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
        let core = SettingsStoreCore::new(path).map_err(|e| VnStatus::from(&e))?;
        let host = SettingsStoreHost {
            core: Mutex::new(core),
            last_snapshot: Mutex::new(None),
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

/// Executes a settings command (`op: 0..=8`) on `store` (`vn_settings_store_command`).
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
        1 | 2 => {
            let save_req: SaveCommandPayload =
                serde_json::from_str(payload).map_err(|_| VnStatus::InvalidArg)?;
            host.core
                .lock()
                .save(&save_req.settings, save_req.keep_existing_backup, &ctx)
                .map_err(|e| VnStatus::from(&e))?;
            *host.last_snapshot.lock() = Some(save_req.settings);
            // SAFETY: `out` checked non-null.
            unsafe { write_owned_json(out, &serde_json::json!({ "ok": true })) }
        }
        3..=8 => dispatch_pure_store_op(host, op, payload, out),
        _ => Err(VnStatus::InvalidArg),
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
        6..=8 => dispatch_edit_session_op(host, op, payload, out),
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
        .get_or_insert_with(|| vnotch_core::settings::SettingsEditSession::new(&baseline));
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
