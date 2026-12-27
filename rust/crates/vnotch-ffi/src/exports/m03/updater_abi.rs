//! ABI 2.2 `UpdaterHandle`, changelog snapshot, manifest/Authenticode verification exports.

use std::ptr;

use serde::{Deserialize, Serialize};
use vnotch_core::updater::{
    ChangelogMergeRequest, ManifestVerifyContext, ManifestVerifyInput, ReleaseAsset, ReleaseInfo,
    UpdateSecurityPolicy, compare_versions, hashes_match_constant_time, is_approved_update,
    normalize_thumbprint, select_release_assets, try_parse_release_version, verify_signed_manifest,
};

use super::pods::{
    VnAuthenticodeVerifyRequest, VnHashCompareRequest, VnManifestVerifyRequest,
    VnVersionCompareRequest, read_byte_slice, read_utf8_slice, write_owned_bytes, write_owned_json,
};
use crate::abi::{
    VnOwnedBytes, VnStatus, ensure_aligned_out, ffi_guard, read_aligned, write_aligned,
};
use crate::handles::HandleRegistry;
pub(crate) use crate::sys::m03::build_changelog_page_url;
use crate::sys::m03::{
    DownloadRawRequest, DownloadVerifyRequest, UpdateCheckRequest, UpdaterHost, UpdaterHostConfig,
    Win32AuthenticodeVerifier, win_verify_trust_file,
};

#[cfg(any(test, feature = "test-hooks"))]
use super::pods::{VnUpdaterHttpHook, VnUpdaterSignatureHook};
#[cfg(any(test, feature = "test-hooks"))]
use crate::sys::m03::{HttpTestHook, HttpsProbeRequest, SignatureTestHook};

static UPDATERS: HandleRegistry<UpdaterHost> = HandleRegistry::new();

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct UpdaterConfig {
    target_hwnd: isize,
    current_version: String,
    feed_url: Option<String>,
    cache_path: Option<String>,
    public_key_pem: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestContextJson {
    expected_version: String,
    expected_installer: String,
    current_version: String,
}

/// Creates an `UpdaterHandle` (`vn_updater_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `config_json` and `out_updater` inside ffi_guard"
)]
pub extern "system" fn vn_updater_create(
    _session: i64,
    config_json: *const u8,
    json_len: u32,
    out_updater: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_updater)?;
        // SAFETY: Caller guarantees `(config_json, json_len)` is valid UTF-8.
        let cfg_str = unsafe { read_utf8_slice(config_json, json_len)? };
        let cfg: UpdaterConfig = if cfg_str.trim().is_empty() {
            UpdaterConfig::default()
        } else {
            serde_json::from_str(cfg_str).map_err(|_| VnStatus::InvalidArg)?
        };
        let host = UpdaterHost::with_config(UpdaterHostConfig {
            target_hwnd: cfg.target_hwnd,
            current_version: cfg.current_version,
            feed_url: cfg.feed_url,
            cache_path: cfg.cache_path,
            public_key_pem: cfg.public_key_pem,
        })
        .map_err(|e| VnStatus::from(&e))?;
        let handle = UPDATERS.insert(host).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_updater` was validated non-null and aligned above.
        unsafe { write_aligned(out_updater, handle) }
    })
}

/// Destroys an `UpdaterHandle` (`vn_updater_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_updater_destroy(updater: i64) -> i32 {
    ffi_guard(|| {
        if UPDATERS.remove(updater) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Starts an async GitHub Atom check job (`vn_updater_check_async`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_job_id` non-null inside ffi_guard"
)]
pub extern "system" fn vn_updater_check_async(
    updater: i64,
    flags: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_job_id)?;
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let job_id = host.start_check_async(UpdateCheckRequest {
            current_version: host.current_version().to_owned(),
            include_prereleases: (flags & 1) != 0,
            cached_etag: None,
            feed_url: None,
            force_refresh: (flags & 2) != 0,
            use_feed_cache: true,
        });
        // SAFETY: `out_job_id` was validated non-null and aligned above.
        unsafe { write_aligned(out_job_id, job_id) }
    })
}

/// Starts an async GitHub Releases REST API page fetch (`vn_updater_get_changelog_page_async`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_job_id` non-null inside ffi_guard"
)]
pub extern "system" fn vn_updater_get_changelog_page_async(
    updater: i64,
    page: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_job_id)?;
        if page == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let url = build_changelog_page_url(page);
        let job_id = host.start_changelog_page_async(page, url);
        // SAFETY: `out_job_id` was validated non-null and aligned above.
        unsafe { write_aligned(out_job_id, job_id) }
    })
}

/// Merges a fetched release page into `ChangelogMergeState` (`vn_updater_changelog_snapshot`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req_json` and `out_snapshot_json` inside ffi_guard"
)]
pub extern "system" fn vn_updater_changelog_snapshot(
    updater: i64,
    req_json: *const u8,
    req_len: u32,
    out_snapshot_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_snapshot_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller passes UTF-8 JSON `(req_json, req_len)`.
        let json_str = unsafe { read_utf8_slice(req_json, req_len)? };
        let req: ChangelogMergeRequest =
            serde_json::from_str(json_str).map_err(|_| VnStatus::InvalidArg)?;
        let snapshot = host.merge_changelog(&req);
        // SAFETY: `out_snapshot_json` verified non-null.
        unsafe { write_owned_json(out_snapshot_json, &snapshot) }
    })
}

/// Starts an async download + SHA-256 + ECDSA + Authenticode job (`vn_updater_download_and_verify_async`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `update_info_json` and `out_job_id` inside ffi_guard"
)]
pub extern "system" fn vn_updater_download_and_verify_async(
    updater: i64,
    update_info_json: *const u8,
    json_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_job_id)?;
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller passes UTF-8 JSON `(update_info_json, json_len)`.
        let json_str = unsafe { read_utf8_slice(update_info_json, json_len)? };
        let req: DownloadVerifyRequest =
            serde_json::from_str(json_str).map_err(|_| VnStatus::InvalidArg)?;
        let job_id = host.start_download_and_verify_async(req);
        // SAFETY: `out_job_id` was validated non-null and aligned above.
        unsafe { write_aligned(out_job_id, job_id) }
    })
}

/// Releases the locked file handle on a verified installer (`vn_updater_release_installer`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_updater_release_installer(updater: i64, job_id: u64) -> i32 {
    ffi_guard(|| {
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        if host.release_installer(job_id) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Cancels an active async updater job (`vn_updater_cancel`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_updater_cancel(updater: i64, job_id: u64) -> i32 {
    ffi_guard(|| {
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        if host.cancel_job(job_id) {
            Ok(())
        } else {
            Err(VnStatus::Cancelled)
        }
    })
}

/// Drains up to `max_events` queued updater notifications as JSON (`vn_updater_poll_events`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_events_json` non-null inside ffi_guard"
)]
pub extern "system" fn vn_updater_poll_events(
    updater: i64,
    max_events: u32,
    out_events_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_events_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let events = host.drain_events(max_events.min(256) as usize);
        // SAFETY: `out_events_json` verified non-null.
        unsafe { write_owned_json(out_events_json, &events) }
    })
}

/// Synchronously verifies an ECDSA P-256 signed release manifest (`vn_updater_verify_manifest`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, slice pointers, and `out_manifest_json` inside ffi_guard"
)]
pub extern "system" fn vn_updater_verify_manifest(
    req: *const VnManifestVerifyRequest,
    out_manifest_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_manifest_json)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: Caller passes valid byte/UTF-8 slices described by `r`.
        let payload = unsafe { read_byte_slice(r.payload, r.payload_len)? };
        // SAFETY: Same lifetime/readability guarantee for signature slice.
        let sig = unsafe { read_byte_slice(r.sig, r.sig_len)? };
        // SAFETY: Same guarantee for PEM UTF-8 bytes.
        let pem = unsafe { read_utf8_slice(r.pubkey_pem, r.pem_len)? };
        // SAFETY: Same guarantee for context JSON UTF-8 bytes.
        let ctx_str = unsafe { read_utf8_slice(r.ctx_json, r.ctx_len)? };
        let ctx: ManifestContextJson =
            serde_json::from_str(ctx_str).map_err(|_| VnStatus::InvalidArg)?;
        let manifest = verify_signed_manifest(
            ManifestVerifyInput {
                payload,
                signature: sig,
                public_key_pem: pem,
            },
            ManifestVerifyContext {
                expected_version: &ctx.expected_version,
                expected_installer: &ctx.expected_installer,
                current_version: &ctx.current_version,
            },
        )
        .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_manifest_json` verified non-null.
        unsafe { write_owned_json(out_manifest_json, &manifest) }
    })
}

/// Verifies Authenticode signature + allowlist policy (`vn_updater_verify_authenticode`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, `out_trusted`, and `out_reason_utf8` inside ffi_guard"
)]
pub extern "system" fn vn_updater_verify_authenticode(
    req: *const VnAuthenticodeVerifyRequest,
    out_trusted: *mut u8,
    out_reason_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_trusted)?;
        ensure_aligned_out(out_reason_utf8)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: Caller passes UTF-8 path and optional policy JSON.
        let path = unsafe { read_utf8_slice(r.path_utf8, r.path_len)? };
        // SAFETY: Optional policy UTF-8 JSON.
        let policy_str = unsafe { read_utf8_slice(r.policy_json, r.policy_len)? };
        let policy: UpdateSecurityPolicy = if policy_str.trim().is_empty() {
            UpdateSecurityPolicy::default()
        } else {
            serde_json::from_str(policy_str).map_err(|_| VnStatus::InvalidArg)?
        };
        let (trusted, reason) =
            match policy.verify_installer_signature(path, &Win32AuthenticodeVerifier) {
                Ok(status) => (1u8, status.into_bytes()),
                Err(msg) => (0u8, msg.into_bytes()),
            };
        // SAFETY: `out_trusted` and `out_reason_utf8` were verified non-null.
        unsafe {
            ptr::write(out_trusted, trusted);
            write_owned_bytes(out_reason_utf8, reason)?;
        }
        Ok(())
    })
}

/// Statelessly checks Windows Authenticode trust for UTF-8 file path (`vn_update_verify_authenticode_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates UTF-8 path slice and `out_trusted` inside ffi_guard"
)]
pub extern "system" fn vn_update_verify_authenticode_utf8(
    path_utf8: *const u8,
    path_len: u32,
    out_trusted: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_trusted.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_trusted` verified non-null (`*mut u8` align 1).
        unsafe { ptr::write(out_trusted, 0) };
        // SAFETY: Caller passes valid UTF-8 `(path_utf8, path_len)`.
        let path = unsafe { read_utf8_slice(path_utf8, path_len)? };
        if path.is_empty() || path.contains('\0') {
            return Err(VnStatus::InvalidArg);
        }
        let mut wide: Vec<u16> = path.encode_utf16().collect();
        wide.push(0);
        let trusted = win_verify_trust_file(&wide);
        // SAFETY: `out_trusted` verified non-null.
        unsafe { ptr::write(out_trusted, u8::from(trusted)) };
        Ok(())
    })
}

/// Returns cached update check snapshot JSON (`vn_updater_get_latest_cached`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_json` non-null inside ffi_guard"
)]
pub extern "system" fn vn_updater_get_latest_cached(
    updater: i64,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let snap = host.get_latest_cached_snapshot();
        // SAFETY: `out_json` verified non-null.
        unsafe { write_owned_json(out_json, &snap) }
    })
}

/// Normalizes an X.509 certificate thumbprint to uppercase without spaces (`vn_updater_normalize_thumbprint_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates UTF-8 input slice and `out_utf8` inside ffi_guard"
)]
pub extern "system" fn vn_updater_normalize_thumbprint_utf8(
    thumbprint_utf8: *const u8,
    len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_utf8.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 slice `(thumbprint_utf8, len)`.
        let raw = unsafe { read_utf8_slice(thumbprint_utf8, len)? };
        let norm = normalize_thumbprint(raw);
        // SAFETY: `out_utf8` verified non-null.
        unsafe { write_owned_bytes(out_utf8, norm.into_bytes()) }
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ParsedVersionJson {
    valid: bool,
    major: i32,
    minor: i32,
    build: i32,
    revision: i32,
    prerelease: Vec<String>,
}

/// Parses a `SemVer` / 4-part release version string (`vn_updater_try_parse_version_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `ver_utf8` and `out_json` inside ffi_guard"
)]
pub extern "system" fn vn_updater_try_parse_version_utf8(
    ver_utf8: *const u8,
    ver_len: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 slice `(ver_utf8, ver_len)`.
        let ver = unsafe { read_utf8_slice(ver_utf8, ver_len)? };
        let resp = if let Some(p) = try_parse_release_version(ver) {
            ParsedVersionJson {
                valid: true,
                major: p.version.major,
                minor: p.version.minor,
                build: p.version.build,
                revision: p.version.revision,
                prerelease: p.version.prerelease,
            }
        } else {
            ParsedVersionJson {
                valid: false,
                major: 0,
                minor: 0,
                build: 0,
                revision: 0,
                prerelease: Vec::new(),
            }
        };
        // SAFETY: `out_json` verified non-null.
        unsafe { write_owned_json(out_json, &resp) }
    })
}

/// Compares two release version strings using `SemVer` precedence (`vn_updater_compare_versions_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, embedded slices, and `out_cmp` inside ffi_guard"
)]
pub extern "system" fn vn_updater_compare_versions_utf8(
    req: *const VnVersionCompareRequest,
    out_cmp: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_cmp)?;
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: Caller passes UTF-8 slices for left and right versions.
        let left = unsafe { read_utf8_slice(r.left_utf8, r.left_len)? };
        // SAFETY: Caller passes UTF-8 slice for right version.
        let right = unsafe { read_utf8_slice(r.right_utf8, r.right_len)? };
        let cmp = compare_versions(left, right);
        // SAFETY: `out_cmp` was validated non-null and aligned above.
        unsafe { write_aligned(out_cmp, cmp) }
    })
}

/// Registers or clears (`null` / `fetch_fn = None`) a test HTTP transport hook (`vn_updater_set_http_hook`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `hook` pointer inside ffi_guard before dereferencing"
)]
#[cfg(any(test, feature = "test-hooks"))]
pub extern "system" fn vn_updater_set_http_hook(
    updater: i64,
    hook: *const VnUpdaterHttpHook,
) -> i32 {
    ffi_guard(|| {
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        if hook.is_null() {
            host.set_http_hook(None);
            return Ok(());
        }
        // SAFETY: `read_aligned` verifies `hook` is non-null and aligned.
        let h = unsafe { read_aligned(hook)? };
        let Some(fetch_fn) = h.fetch_fn else {
            host.set_http_hook(None);
            return Ok(());
        };
        let Some(free_fn) = h.free_fn else {
            return Err(VnStatus::InvalidArg);
        };
        host.set_http_hook(Some(HttpTestHook::new(fetch_fn, free_fn, h.ctx)));
        Ok(())
    })
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ApprovedUpdateInput {
    #[serde(alias = "InstallerName")]
    installer_name: String,
    #[serde(alias = "DownloadUrl")]
    download_url: String,
    #[serde(alias = "ManifestUrl")]
    manifest_url: String,
    #[serde(alias = "ManifestSignatureUrl")]
    manifest_signature_url: String,
}

/// Validates that a JSON release payload names an approved installer & official GitHub URLs (`vn_updater_is_approved_update_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `release_json` and `out_approved` inside ffi_guard"
)]
pub extern "system" fn vn_updater_is_approved_update_utf8(
    release_json: *const u8,
    json_len: u32,
    out_approved: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_approved.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passes UTF-8 JSON `(release_json, json_len)`.
        let s = unsafe { read_utf8_slice(release_json, json_len)? };
        let input: ApprovedUpdateInput =
            serde_json::from_str(s).map_err(|_| VnStatus::InvalidArg)?;
        let info = ReleaseInfo {
            version: String::new(),
            release_tag: String::new(),
            download_url: input.download_url,
            manifest_url: input.manifest_url,
            manifest_signature_url: input.manifest_signature_url,
            installer_name: input.installer_name,
            release_notes: String::new(),
            published_at: String::new(),
            is_newer_version: false,
            is_prerelease: false,
        };
        let approved = u8::from(is_approved_update(&info));
        // SAFETY: `out_approved` verified non-null.
        unsafe { ptr::write(out_approved, approved) };
        Ok(())
    })
}

/// Returns a Win32 auto-reset event `HANDLE` signalled on updater pushes (`vn_updater_get_wake_handle`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_handle` non-null inside ffi_guard"
)]
pub extern "system" fn vn_updater_get_wake_handle(updater: i64, out_handle: *mut isize) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_handle)?;
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let handle = host.ensure_wake_handle().map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` was validated non-null and aligned above.
        unsafe { write_aligned(out_handle, handle) }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseAssetsWrapper {
    assets: Vec<ReleaseAsset>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelectedAssetsOut {
    installer: Option<ReleaseAsset>,
    checksum: Option<ReleaseAsset>,
}

/// Selects the preferred Windows installer + SHA-256 checksum asset from GitHub Releases JSON.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `asset_json_utf8` and `out_json` inside ffi_guard"
)]
pub extern "system" fn vn_updater_select_release_assets_utf8(
    asset_json_utf8: *const u8,
    json_len: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` validates `asset_json_utf8` non-null when `json_len > 0` and UTF-8.
        let json_str = unsafe { read_utf8_slice(asset_json_utf8, json_len)? };
        let assets: Vec<ReleaseAsset> = if let Ok(wrapped) =
            serde_json::from_str::<ReleaseAssetsWrapper>(json_str)
        {
            wrapped.assets
        } else {
            serde_json::from_str::<Vec<ReleaseAsset>>(json_str).map_err(|_| VnStatus::InvalidArg)?
        };
        let (installer, checksum) = select_release_assets(&assets);
        let out = SelectedAssetsOut {
            installer,
            checksum,
        };
        // SAFETY: `out_json` verified non-null above.
        unsafe { write_owned_json(out_json, &out) }
    })
}

/// Constant-time case-insensitive comparison of two 64-char SHA-256 hex strings.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req` and `out_matched` inside ffi_guard"
)]
pub extern "system" fn vn_updater_hashes_match_utf8(
    req: *const VnHashCompareRequest,
    out_matched: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || out_matched.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` verified non-null and points to caller-owned `VnHashCompareRequest`.
        // SAFETY: `read_aligned` verifies `req` is non-null and aligned.
        let r = unsafe { read_aligned(req)? };
        // SAFETY: `read_utf8_slice` validates each pointer for its paired byte length.
        let left = unsafe { read_utf8_slice(r.left_utf8, r.left_len)? };
        // SAFETY: `read_utf8_slice` validates `r.right_utf8` for `r.right_len` bytes.
        let right = unsafe { read_utf8_slice(r.right_utf8, r.right_len)? };
        let matched = u8::from(hashes_match_constant_time(left, right));
        // SAFETY: `out_matched` verified non-null.
        unsafe { ptr::write(out_matched, matched) };
        Ok(())
    })
}

/// Starts a raw async installer download without manifest/Authenticode verification.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req_json` and `out_job_id` inside ffi_guard"
)]
pub extern "system" fn vn_updater_download_raw_async(
    updater: i64,
    req_json: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_job_id)?;
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_utf8_slice` validates `req_json` for `req_len` bytes.
        let json_str = unsafe { read_utf8_slice(req_json, req_len)? };
        let req: DownloadRawRequest =
            serde_json::from_str(json_str).map_err(|_| VnStatus::InvalidArg)?;
        let job_id = host.start_download_raw_async(req);
        // SAFETY: `out_job_id` was validated non-null and aligned above.
        unsafe { write_aligned(out_job_id, job_id) }
    })
}

/// Executes an HTTPS GET probe with trusted redirect & header-stripping validation.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req_json` and `out_resp_json` inside ffi_guard"
)]
#[cfg(any(test, feature = "test-hooks"))]
pub extern "system" fn vn_updater_send_https_probe_utf8(
    updater: i64,
    req_json: *const u8,
    req_len: u32,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_resp_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_utf8_slice` validates `req_json` for `req_len` bytes.
        let json_str = unsafe { read_utf8_slice(req_json, req_len)? };
        let req: HttpsProbeRequest =
            serde_json::from_str(json_str).map_err(|_| VnStatus::InvalidArg)?;
        let resp = host.send_https_probe(req).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_resp_json` verified non-null above.
        unsafe { write_owned_json(out_resp_json, &resp) }
    })
}

/// Installs or clears an optional test signature validator hook on `UpdaterHost`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI checks `hook` nullability inside ffi_guard"
)]
#[cfg(any(test, feature = "test-hooks"))]
pub extern "system" fn vn_updater_set_signature_hook(
    updater: i64,
    hook: *const VnUpdaterSignatureHook,
) -> i32 {
    ffi_guard(|| {
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        if hook.is_null() {
            host.set_signature_hook(None);
            return Ok(());
        }
        // SAFETY: `read_aligned` verifies `hook` is non-null and aligned.
        let raw = unsafe { read_aligned(hook)? };
        match raw.verify_fn {
            Some(verify_fn) => {
                host.set_signature_hook(Some(SignatureTestHook::new(verify_fn, raw.ctx)));
            }
            None => host.set_signature_hook(None),
        }
        Ok(())
    })
}

/// Starts an async multi-page release history fetch (`page 1..=5`), deduplicating and ordering across all pages.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `out_job_id` inside ffi_guard"
)]
pub extern "system" fn vn_updater_get_all_releases_async(
    updater: i64,
    include_prereleases: u8,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_aligned_out(out_job_id)?;
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let job_id = host.start_all_releases_async(include_prereleases != 0);
        // SAFETY: `out_job_id` was validated non-null and aligned above.
        unsafe { write_aligned(out_job_id, job_id) }
    })
}
