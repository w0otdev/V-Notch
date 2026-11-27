//! ABI 2.2 `UpdaterHandle`, changelog snapshot, manifest/Authenticode verification exports.

use std::ptr;

use serde::Deserialize;
use vnotch_core::updater::{
    ChangelogMergeRequest, ManifestVerifyContext, ManifestVerifyInput, UpdateSecurityPolicy,
    verify_signed_manifest,
};

use super::pods::{
    VnAuthenticodeVerifyRequest, VnManifestVerifyRequest, read_byte_slice, read_utf8_slice,
    write_owned_bytes, write_owned_json,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m03::{
    DownloadVerifyRequest, UpdateCheckRequest, UpdaterHost, UpdaterHostConfig,
    Win32AuthenticodeVerifier,
};

static UPDATERS: HandleRegistry<UpdaterHost> = HandleRegistry::new();

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct UpdaterConfig {
    target_hwnd: isize,
    current_version: String,
    feed_url: Option<String>,
    cache_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestContextJson {
    expected_version: String,
    expected_installer: String,
    current_version: String,
}

/// Creates an `UpdaterHandle` (`vn_updater_create`).
#[unsafe(no_mangle)]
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
        if out_updater.is_null() {
            return Err(VnStatus::InvalidArg);
        }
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
        })
        .map_err(|e| VnStatus::from(&e))?;
        let handle = UPDATERS.insert(host).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_updater` verified non-null.
        unsafe {
            ptr::write(out_updater, handle);
        }
        Ok(())
    })
}

/// Destroys an `UpdaterHandle` (`vn_updater_destroy`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
        if out_job_id.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let job_id = host.start_check_async(UpdateCheckRequest {
            current_version: host.current_version().to_owned(),
            include_prereleases: (flags & 1) != 0,
            cached_etag: None,
            feed_url: None,
            force_refresh: (flags & 2) != 0,
            use_feed_cache: true,
        });
        // SAFETY: `out_job_id` verified non-null.
        unsafe {
            ptr::write(out_job_id, job_id);
        }
        Ok(())
    })
}

/// Starts an async GitHub Releases REST API page fetch (`vn_updater_get_changelog_page_async`).
#[unsafe(no_mangle)]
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
        if out_job_id.is_null() || page == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        let url = build_changelog_page_url(page);
        let job_id = host.start_check_async(UpdateCheckRequest {
            current_version: host.current_version().to_owned(),
            include_prereleases: true,
            cached_etag: None,
            feed_url: Some(url),
            force_refresh: true,
            use_feed_cache: false,
        });
        // SAFETY: `out_job_id` verified non-null.
        unsafe {
            ptr::write(out_job_id, job_id);
        }
        Ok(())
    })
}

/// Merges a fetched release page into `ChangelogMergeState` (`vn_updater_changelog_snapshot`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
        if out_job_id.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = UPDATERS.acquire(updater).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller passes UTF-8 JSON `(update_info_json, json_len)`.
        let json_str = unsafe { read_utf8_slice(update_info_json, json_len)? };
        let req: DownloadVerifyRequest =
            serde_json::from_str(json_str).map_err(|_| VnStatus::InvalidArg)?;
        let job_id = host.start_download_and_verify_async(req);
        // SAFETY: `out_job_id` verified non-null.
        unsafe {
            ptr::write(out_job_id, job_id);
        }
        Ok(())
    })
}

/// Releases the locked file handle on a verified installer (`vn_updater_release_installer`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req`, slice pointers, and `out_manifest_json` inside ffi_guard"
)]
pub extern "system" fn vn_updater_verify_manifest(
    req: *const VnManifestVerifyRequest,
    out_manifest_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if req.is_null() || out_manifest_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` verified non-null.
        let r = unsafe { ptr::read(req) };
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
#[unsafe(no_mangle)]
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
        if req.is_null() || out_trusted.is_null() || out_reason_utf8.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` verified non-null.
        let r = unsafe { ptr::read(req) };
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
                Ok(_status) => (1u8, Vec::new()),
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

pub(crate) fn build_changelog_page_url(page: u32) -> String {
    format!("https://api.github.com/repos/w0otdev/V-Notch/releases?per_page=12&page={page}")
}
