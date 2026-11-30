//! M03 C ABI exports (`SettingsStore`, `PerfMonitor`, `Updater`) and legacy 2.1 compatibility shims.

#[cfg(feature = "legacy-shims")]
pub mod legacy_shims;
pub mod perf_abi;
pub mod pods;
pub mod settings_abi;
pub mod updater_abi;

#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use perf_abi::*;
pub use pods::*;
pub use settings_abi::*;
pub use updater_abi::*;

#[cfg(test)]
mod tests {
    use std::ptr::{null, null_mut};

    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer;
    use p256::pkcs8::EncodePublicKey;
    use serde_json::json;

    use super::*;
    use crate::abi::{VnAbiInfo, VnOwnedBytes, VnStatus, vn_abi_query, vn_free_bytes};

    const VN_OK: i32 = VnStatus::Ok as i32;
    const VN_ERR_INVALID_ARG: i32 = VnStatus::InvalidArg as i32;
    const VN_ERR_BUFFER_TOO_SMALL: i32 = VnStatus::BufferTooSmall as i32;
    const VN_ERR_FAIL: i32 = VnStatus::Fail as i32;

    fn to_u16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn u32_len(len: usize) -> u32 {
        u32::try_from(len).unwrap_or(u32::MAX)
    }

    fn i32_len(len: usize) -> i32 {
        i32::try_from(len).unwrap_or(i32::MAX)
    }

    fn from_owned_json(owned: &mut VnOwnedBytes) -> serde_json::Value {
        assert!(!owned.ptr.is_null() && owned.len > 0);
        // SAFETY: `owned` was returned by an ABI export and remains valid until `vn_free_bytes`.
        let slice = unsafe { std::slice::from_raw_parts(owned.ptr, owned.len as usize) };
        let parsed = serde_json::from_slice(slice);
        assert!(parsed.is_ok(), "invalid JSON returned from FFI");
        assert_eq!(vn_free_bytes(owned.ptr, owned.len), VN_OK);
        *owned = VnOwnedBytes::empty();
        parsed.unwrap_or(serde_json::Value::Null)
    }

    #[test]
    fn abi_pod_sizes_are_stable() {
        assert_eq!(size_of::<VnSettingsCommandRequest>(), 16);
        assert_eq!(size_of::<VnPresetSessionRequest>(), 24);
        assert_eq!(size_of::<VnSettingsSearchRowSpan>(), 24);
        assert_eq!(size_of::<VnSettingsSearchMatchResult>(), 8);
        assert_eq!(size_of::<VnSettingsSearchRequest>(), 40);
        assert_eq!(size_of::<VnSettingsSearchOutput>(), 16);
        assert_eq!(size_of::<VnSettingsSearchMatchRequest>(), 56);
        assert_eq!(size_of::<VnPerfSampleInputPod>(), 72);
        assert_eq!(size_of::<VnPerfSampleInputsPod>(), 168);
        assert_eq!(size_of::<VnPerfSnapshotPod>(), 184);
        assert_eq!(size_of::<VnPerfLogPushRequest>(), 32);
        assert_eq!(size_of::<VnPerformancePresetState>(), 28);
        assert_eq!(size_of::<VnPresetSelectionRequest>(), 16);
        assert_eq!(size_of::<VnPresetSelectionOut>(), 8);
        assert_eq!(size_of::<VnManifestVerifyRequest>(), 48);
        assert_eq!(size_of::<VnAuthenticodeVerifyRequest>(), 24);
        assert_eq!(size_of::<VnVersionCompareRequest>(), 24);
        assert_eq!(size_of::<VnUpdaterHttpHook>(), 24);
        assert_eq!(size_of::<VnCsvAppendRequest>(), 24);
        assert_eq!(size_of::<VnRestartCheckRequest>(), 32);
        assert_eq!(size_of::<VnHashCompareRequest>(), 24);
        assert_eq!(size_of::<VnUpdaterSignatureHook>(), 16);
        assert_eq!(size_of::<VnSettingsProtectHook>(), 24);
        assert_eq!(size_of::<VnPerformancePresetStateLegacy>(), 25);
        assert_eq!(size_of::<VnLiquidGlassScalars>(), 223);
        assert_eq!(size_of::<VnSettingsNormalizationParams>(), 579);
        assert_eq!(size_of::<VnSettingsSearchRowSpanLegacy>(), 24);
        assert_eq!(align_of::<VnSettingsSearchRowSpanLegacy>(), 1);
        assert_eq!(size_of::<VnSettingsSearchMatchResultLegacy>(), 8);
        assert_eq!(align_of::<VnSettingsSearchMatchResultLegacy>(), 1);
    }

    #[test]
    fn abi_query_handshake_is_stable() {
        let info_sz = u32_len(size_of::<VnAbiInfo>());
        let mut info = VnAbiInfo {
            size: info_sz,
            major: 0,
            minor: 0,
            pointer_size: 0,
            registry_handle_version: 0,
            status_version: 0,
        };
        assert_eq!(vn_abi_query(info_sz, &raw mut info), VN_OK);
        assert_eq!({ info.major }, 2);
        assert_eq!({ info.minor }, 2);
        assert_eq!(vn_abi_query(info_sz, null_mut()), VN_ERR_INVALID_ARG);
    }

    #[test]
    fn perf_presets_v2_apply_and_match() {
        let cur = VnPerformancePresetState::default();
        let mut next = VnPerformancePresetState::default();
        assert_eq!(
            vn_perf_preset_apply_v2(0, &raw const cur, &raw mut next),
            VN_OK
        );
        assert_eq!(next.enable_blur_effects, 0);
        assert_eq!(
            vn_perf_preset_apply_v2(99, &raw const cur, &raw mut next),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_perf_preset_apply_v2(0, null(), &raw mut next),
            VN_ERR_INVALID_ARG
        );
        let mut matched = -1i32;
        assert_eq!(
            vn_perf_preset_match_v2(&raw const next, &raw mut matched),
            VN_OK
        );
        assert_eq!(matched, 0);
    }

    #[test]
    fn perf_presets_v2_selection_flags() {
        let (cur, mut next) = (
            VnPerformancePresetState::default(),
            VnPerformancePresetState::default(),
        );
        assert_eq!(
            vn_perf_preset_apply_v2(0, &raw const cur, &raw mut next),
            VN_OK
        );
        let mut out_sel = VnPresetSelectionOut::default();
        let req1 = VnPresetSelectionRequest {
            current: &raw const next,
            preferred_selection: 0,
            flags: 0b101,
        };
        assert_eq!(
            vn_perf_preset_decide_selection_v2(&raw const req1, &raw mut out_sel),
            VN_OK
        );
        assert_eq!((out_sel.active_item, out_sel.should_backup), (0, 0));
        let req2 = VnPresetSelectionRequest {
            current: &raw const next,
            preferred_selection: 0,
            flags: 0b001,
        };
        assert_eq!(
            vn_perf_preset_decide_selection_v2(&raw const req2, &raw mut out_sel),
            VN_OK
        );
        assert_eq!((out_sel.active_item, out_sel.should_backup), (0, 1));
    }

    #[test]
    fn perf_presets_legacy_roundtrip() {
        let legacy_cur = VnPerformancePresetStateLegacy::default();
        let mut legacy_next = VnPerformancePresetStateLegacy::default();
        assert_eq!(
            vn_perf_preset_apply(2, &raw const legacy_cur, &raw mut legacy_next),
            VN_OK
        );
        let mut legacy_id = -1i32;
        assert_eq!(
            vn_perf_preset_match(&raw const legacy_next, &raw mut legacy_id),
            VN_OK
        );
        assert_eq!(legacy_id, 2);
    }

    #[test]
    fn perf_diag_cpu_math_and_null_guards() {
        let mut proc_cpu = 12.5f64;
        assert_eq!(
            vn_perf_diag_compute_process_cpu(
                2_000_000,
                0,
                10_000_001,
                1,
                10_000_000,
                4,
                0.0,
                &raw mut proc_cpu
            ),
            VN_OK
        );
        assert!(proc_cpu > 0.0);
        assert_eq!(
            vn_perf_diag_compute_process_cpu(0, 0, 1, 0, 0, 4, 12.5, &raw mut proc_cpu),
            VN_OK
        );
        assert!((proc_cpu - 12.5).abs() < f64::EPSILON);
    }

    #[test]
    fn settings_liquid_glass_equals_and_numeric_norm() {
        let mut lg_a = VnLiquidGlassScalars::default();
        let mut lg_b = VnLiquidGlassScalars::default();
        lg_a.blur_amount = f64::NAN;
        lg_b.blur_amount = f64::NAN;
        lg_a.refraction = 1.000_05;
        lg_b.refraction = 1.000_00;
        let mut eq = 0u8;
        assert_eq!(
            vn_liquid_glass_config_equals(&raw const lg_a, &raw const lg_b, &raw mut eq),
            VN_OK
        );
        assert_eq!(eq, 1);

        let mut norm = VnSettingsNormalizationParams {
            width: 5,
            height: 500,
            min_fps: 240,
            max_fps: 60,
            animation_fps: 500,
            extended_magic: 0x564E_5F4E_4F52_4D32,
            ..Default::default()
        };
        let mut changed = 0u8;
        assert_eq!(
            vn_settings_service_normalize_numeric(&raw mut norm, &raw mut changed),
            VN_OK
        );
        assert_eq!(changed, 1);
        let (w, min_fps, max_fps, anim) =
            (norm.width, norm.min_fps, norm.max_fps, norm.animation_fps);
        assert_eq!((w, min_fps, max_fps, anim), (100, 60, 240, 240));
    }

    #[test]
    fn settings_city_cleaning_and_backup_pattern_legacy() {
        let city = to_u16("  Seattle\x07\n  ");
        let mut small = [0u16; 2];
        let mut out_len = 0i32;
        assert_eq!(
            vn_settings_service_clean_manual_city(
                city.as_ptr(),
                i32_len(city.len()),
                small.as_mut_ptr(),
                i32_len(small.len()),
                &raw mut out_len,
            ),
            VN_ERR_BUFFER_TOO_SMALL
        );
        assert_eq!(out_len, 7);

        let bak = to_u16("settings.bak-20260405-120000-123.json");
        let mut is_bak = 0u8;
        assert_eq!(
            vn_settings_is_generated_backup_name(bak.as_ptr(), i32_len(bak.len()), &raw mut is_bak),
            VN_OK
        );
        assert_eq!(is_bak, 1);
    }

    #[test]
    fn updater_atom_parse_legacy() {
        let atom = br#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom"><entry>
  <id>tag:github.com,2008:Repository/1/v2.4.0</id><title>v2.4.0</title>
  <link rel="alternate" type="text/html" href="https://github.com/w0otdev/V-Notch/releases/tag/v2.4.0" />
  <updated>2026-04-01T00:00:00Z</updated><content type="html">Notes</content>
</entry></feed>"#;
        let (mut tiny, mut written) = ([0u16; 4], 0i32);
        let sz = i32_len(atom.len());
        assert_eq!(
            vn_update_parse_atom(atom.as_ptr(), sz, tiny.as_mut_ptr(), 4, &raw mut written),
            VN_ERR_BUFFER_TOO_SMALL
        );
        let mut buf = vec![0u16; usize::try_from(written).unwrap_or(0)];
        assert_eq!(
            vn_update_parse_atom(
                atom.as_ptr(),
                sz,
                buf.as_mut_ptr(),
                written,
                &raw mut written
            ),
            VN_OK
        );
        let json = String::from_utf16_lossy(&buf[..usize::try_from(written).unwrap_or(0)]);
        assert!(json.contains("v2.4.0"));
        assert_eq!(
            vn_update_parse_atom(
                b"<!DOCTYPE foo><feed/>".as_ptr(),
                21,
                buf.as_mut_ptr(),
                written,
                &raw mut written
            ),
            VN_ERR_FAIL
        );
    }

    #[test]
    fn updater_version_parse_legacy() {
        let ver = to_u16("v1.2.3-beta.4");
        let (mut maj, mut min, mut bld, mut rev, mut ps, mut pl, mut ok) = (0, 0, 0, 0, 0, 0, 0u8);
        assert_eq!(
            vn_update_service_try_parse_release_version(
                ver.as_ptr(),
                i32_len(ver.len()),
                &raw mut maj,
                &raw mut min,
                &raw mut bld,
                &raw mut rev,
                &raw mut ps,
                &raw mut pl,
                &raw mut ok
            ),
            VN_OK
        );
        assert_eq!((ok, maj, min, bld, rev, ps, pl), (1, 1, 2, 3, 0, 7, 6));
    }

    #[test]
    fn updater_signed_manifest_verify_across_ffi() {
        let payload = br#"{"SchemaVersion":1,"Version":"2.4.0","InstallerName":"V-Notch-Setup.exe","Size":1048576,"Sha256":"0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF"}"#;
        let Ok(sk) = SigningKey::from_bytes((&[7u8; 32]).into()) else {
            return;
        };
        let sig: p256::ecdsa::Signature = sk.sign(payload);
        let sig_bytes = sig.to_bytes();
        let Ok(pem) = sk
            .verifying_key()
            .to_public_key_pem(p256::pkcs8::LineEnding::LF)
        else {
            return;
        };
        let ctx = br#"{"expectedVersion":"2.4.0","expectedInstaller":"V-Notch-Setup.exe","currentVersion":"2.3.0"}"#;
        let req = VnManifestVerifyRequest {
            payload: payload.as_ptr(),
            sig: sig_bytes.as_ptr(),
            pubkey_pem: pem.as_ptr(),
            ctx_json: ctx.as_ptr(),
            payload_len: u32_len(payload.len()),
            sig_len: u32_len(sig_bytes.len()),
            pem_len: u32_len(pem.len()),
            ctx_len: u32_len(ctx.len()),
        };
        let mut out_manifest = VnOwnedBytes::empty();
        assert_eq!(
            vn_updater_verify_manifest(&raw const req, &raw mut out_manifest),
            VN_OK
        );
        let verified = from_owned_json(&mut out_manifest);
        assert_eq!(verified["Version"], "2.4.0");
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn settings_store_commands_and_preset_session_integration() {
        let dir = std::env::temp_dir().join(format!("vnotch-m03-ffi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json").to_string_lossy().into_owned();
        let mut store = 0i64;
        assert_eq!(
            vn_settings_store_create(0, path.as_ptr(), u32_len(path.len()), &raw mut store),
            VN_OK
        );
        let loaded = run_store_load(store);
        assert!(loaded["settings"]["Width"].as_i64().is_some());
        let pjson = run_preset_select(store, &loaded["settings"], 0);
        assert_eq!(pjson["activeSelection"], 0);
        assert_eq!(vn_settings_store_destroy(store), VN_OK);
        let (load, mut unused) = (
            VnSettingsCommandRequest {
                req_json: null(),
                op: 0,
                req_len: 0,
            },
            VnOwnedBytes::empty(),
        );
        assert_eq!(
            vn_settings_store_command(store, &raw const load, &raw mut unused),
            VN_ERR_INVALID_ARG
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn run_store_load(store: i64) -> serde_json::Value {
        let load = VnSettingsCommandRequest {
            req_json: null(),
            op: 0,
            req_len: 0,
        };
        let mut resp = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_store_command(store, &raw const load, &raw mut resp),
            VN_OK
        );
        from_owned_json(&mut resp)
    }

    fn run_preset_select(
        store: i64,
        snapshot: &serde_json::Value,
        preset_id: i32,
    ) -> serde_json::Value {
        let preset = json!({ "currentSnapshot": snapshot, "appVersion": "2.4.0" }).to_string();
        let preq = VnPresetSessionRequest {
            payload_utf8: preset.as_ptr(),
            op: 1,
            preset_id,
            payload_len: u32_len(preset.len()),
            pad0: 0,
        };
        let mut presp = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_preset_session_command(store, &raw const preq, &raw mut presp),
            VN_OK
        );
        from_owned_json(&mut presp)
    }

    fn normalize_u16_row(arena: &mut [u16]) -> (VnSettingsSearchRowSpanLegacy, i32) {
        let mut span = VnSettingsSearchRowSpanLegacy::default();
        let (mut len, t, c, s) = (
            0i32,
            to_u16("Blur Effects"),
            to_u16("GPU acrylic transparency"),
            to_u16("Appearance"),
        );
        let rc = vn_settings_search_normalize_row(
            t.as_ptr(),
            i32_len(t.len()),
            c.as_ptr(),
            i32_len(c.len()),
            s.as_ptr(),
            i32_len(s.len()),
            arena.as_mut_ptr(),
            i32_len(arena.len()),
            &raw mut span,
            &raw mut len,
        );
        assert_eq!(rc, VN_OK);
        (span, len)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn settings_search_legacy_normalize_and_batch_integration() {
        let mut arena = [0u16; 128];
        let (span, arena_len) = normalize_u16_row(&mut arena);
        let (qry, mut res, mut cnt) = (
            to_u16("blur"),
            [VnSettingsSearchMatchResultLegacy::default(); 4],
            0i32,
        );
        let rc = vn_settings_search_evaluate_batch(
            arena.as_ptr(),
            arena_len,
            &raw const span,
            1,
            qry.as_ptr(),
            i32_len(qry.len()),
            res.as_mut_ptr(),
            4,
            &raw mut cnt,
        );
        assert_eq!((rc, cnt), (VN_OK, 1));
        assert!({ res[0].score } > 0);
    }

    #[test]
    fn legacy_search_packed_structs_handle_unaligned_pointers() {
        let arena = to_u16("blur effectsgpu acrylicappearance gpu acrylic");
        let span = VnSettingsSearchRowSpanLegacy {
            title_offset: 0,
            title_len: 12,
            content_offset: 12,
            content_len: 11,
            combined_offset: 23,
            combined_len: 22,
        };
        let mut unaligned_span_buf = [0u8; 32];
        let unaligned_span_ptr = unaligned_span_buf[1..]
            .as_mut_ptr()
            .cast::<VnSettingsSearchRowSpanLegacy>();
        // SAFETY: `unaligned_span_buf[1..]` holds >= 24 bytes for packed `VnSettingsSearchRowSpanLegacy`.
        unsafe { std::ptr::write_unaligned(unaligned_span_ptr, span) };
        let (qry, mut out_buf, mut cnt) = (to_u16("blur"), [0u8; 16], 0i32);
        let unaligned_out = out_buf[1..]
            .as_mut_ptr()
            .cast::<VnSettingsSearchMatchResultLegacy>();
        let rc = vn_settings_search_evaluate_batch(
            arena.as_ptr(),
            i32_len(arena.len()),
            unaligned_span_ptr.cast_const(),
            1,
            qry.as_ptr(),
            i32_len(qry.len()),
            unaligned_out,
            1,
            &raw mut cnt,
        );
        assert_eq!((rc, cnt), (VN_OK, 1));
        // SAFETY: `unaligned_out` was populated by `vn_settings_search_evaluate_batch`.
        let matched = unsafe { std::ptr::read_unaligned(unaligned_out) };
        assert_eq!({ matched.row_index }, 0);
        assert!({ matched.score } > 0);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn perf_monitor_handle_lifecycle() {
        let mut perf = 0i64;
        assert_eq!(vn_perf_monitor_create(0, &raw mut perf), VN_OK);
        assert_eq!(vn_perf_monitor_set_gpu_sampling(perf, 0), VN_OK);
        let (cat, msg) = (b"PERF", b"frame budget nominal");
        let log_req = VnPerfLogPushRequest {
            cat_utf8: cat.as_ptr(),
            msg_utf8: msg.as_ptr(),
            severity: 0,
            cat_len: u32_len(cat.len()),
            msg_len: u32_len(msg.len()),
            pad0: 0,
        };
        assert_eq!(
            vn_perf_monitor_push_runtime_log(perf, &raw const log_req),
            VN_OK
        );
        let mut logs = VnOwnedBytes::empty();
        assert_eq!(vn_perf_monitor_get_logs(perf, 1, &raw mut logs), VN_OK);
        assert!(logs.len > 0);
        assert_eq!(vn_free_bytes(logs.ptr, logs.len), VN_OK);

        let inp = VnPerfSampleInputPod::default();
        let mut snap = VnPerfSnapshotPod::default();
        assert_eq!(
            vn_perf_monitor_sample_snapshot(perf, &raw const inp, &raw mut snap),
            VN_OK
        );
        assert_eq!(vn_perf_monitor_destroy(perf), VN_OK);
        assert_eq!(vn_perf_monitor_destroy(perf), VN_ERR_INVALID_ARG);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_handle_lifecycle_and_changelog_snapshot() {
        let mut upd = 0i64;
        assert_eq!(vn_updater_create(0, null(), 0, &raw mut upd), VN_OK);
        let req = json!({
            "pageNumber": 1, "currentVersion": "2.3.0", "currentInstalledText": "Current", "hasMore": false,
            "releases": [{
                "Version": "2.4.0", "ReleaseTag": "v2.4.0", "DownloadUrl": "", "ManifestUrl": "",
                "ManifestSignatureUrl": "", "InstallerName": "V-Notch-Setup.exe",
                "ReleaseNotes": "- Faster startup", "PublishedAt": "2026-04-01T00:00:00Z",
                "IsNewerVersion": true, "IsPrerelease": false
            }]
        })
        .to_string();
        let mut out_snap = VnOwnedBytes::empty();
        assert_eq!(
            vn_updater_changelog_snapshot(upd, req.as_ptr(), u32_len(req.len()), &raw mut out_snap),
            VN_OK
        );
        let cjson = from_owned_json(&mut out_snap);
        assert_eq!(cjson["entries"][0]["version"], "2.4.0");
        assert_eq!(cjson["entries"][0]["isLatest"], true);
        assert_eq!(vn_updater_destroy(upd), VN_OK);
        assert_eq!(vn_updater_destroy(upd), VN_ERR_INVALID_ARG);
    }

    #[test]
    fn settings_search_normalized_match_supports_fuzzy_typo() {
        let cand = to_u16("liquid glass refraction");
        let qry = to_u16("liqiud");
        let mut matched = 0u8;
        assert_eq!(
            vn_settings_search_is_normalized_match(
                cand.as_ptr(),
                i32_len(cand.len()),
                qry.as_ptr(),
                i32_len(qry.len()),
                &raw mut matched,
            ),
            VN_OK
        );
        assert_eq!(matched, 1);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn legacy_gpu_monitor_sample_zero_initializes_non_gpu_fields() {
        let mut raw = [0xAAu8; size_of::<crate::sys::m03::VnSystemMetricsSnapshot>()];
        let ptr = raw
            .as_mut_ptr()
            .cast::<crate::sys::m03::VnSystemMetricsSnapshot>();
        assert_eq!(vn_gpu_monitor_sample(ptr), VN_OK);
        // SAFETY: `ptr` points to initialized `VnSystemMetricsSnapshot` written by `vn_gpu_monitor_sample`.
        let snap = unsafe { std::ptr::read_unaligned(ptr) };
        assert_eq!({ snap.working_set }, 0);
        assert_eq!({ snap.ram_used }, 0);
        assert_eq!({ snap.ram_total }, 0);
        assert_eq!({ snap.process_cpu }, 0.0);
        assert_eq!({ snap.global_cpu }, 0.0);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn perf_monitor_host_populates_private_bytes_avail_ram_and_alloc_rate() {
        let mut perf = 0i64;
        assert_eq!(vn_perf_monitor_create(0, &raw mut perf), VN_OK);
        let mut inp = VnPerfSampleInputPod {
            total_allocated_bytes: 1_000_000,
            ..VnPerfSampleInputPod::default()
        };
        let mut snap = VnPerfSnapshotPod::default();
        assert_eq!(
            vn_perf_monitor_sample_snapshot(perf, &raw const inp, &raw mut snap),
            VN_OK
        );
        assert!(snap.process_private_bytes > 0);
        assert!(snap.global_ram_avail_bytes > 0);
        std::thread::sleep(std::time::Duration::from_millis(220));
        inp.total_allocated_bytes = 11_000_000;
        assert_eq!(
            vn_perf_monitor_sample_snapshot(perf, &raw const inp, &raw mut snap),
            VN_OK
        );
        assert!(snap.alloc_bytes_per_sec > 0.0);
        assert_eq!(vn_perf_monitor_destroy(perf), VN_OK);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_verify_authenticode_export_and_changelog_page_size() {
        assert!(build_changelog_page_url(2).contains("per_page=12&page=2"));
        let fake_path = b"C:\\nonexistent\\V-Notch-Setup.exe";
        let req = VnAuthenticodeVerifyRequest {
            path_utf8: fake_path.as_ptr(),
            policy_json: null(),
            path_len: u32_len(fake_path.len()),
            policy_len: 0,
        };
        let (mut trusted, mut reason) = (1u8, VnOwnedBytes::empty());
        assert_eq!(
            vn_updater_verify_authenticode(&raw const req, &raw mut trusted, &raw mut reason),
            VN_OK
        );
        assert_eq!(trusted, 1);
        assert!(reason.len > 0);
        // SAFETY: `reason` was returned by `vn_updater_verify_authenticode` and is freed right below.
        let reason_str = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(reason.ptr, reason.len as usize))
                .unwrap_or("")
        };
        assert!(reason_str.contains("No additional Authenticode policy configured"));
        assert_eq!(vn_free_bytes(reason.ptr, reason.len), VN_OK);
    }

    fn run_store_cmd(store: i64, op: u32, payload: &str) -> (i32, serde_json::Value) {
        let req = VnSettingsCommandRequest {
            req_json: if payload.is_empty() {
                null()
            } else {
                payload.as_ptr()
            },
            op,
            req_len: u32_len(payload.len()),
        };
        let mut resp = VnOwnedBytes::empty();
        let rc = vn_settings_store_command(store, &raw const req, &raw mut resp);
        if rc == VN_OK {
            (rc, from_owned_json(&mut resp))
        } else {
            (rc, serde_json::Value::Null)
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn settings_store_async_save_drains_on_destroy() {
        let dir = std::env::temp_dir().join(format!("vn-m03-saveq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json").to_string_lossy().into_owned();
        let mut store = 0i64;
        assert_eq!(
            vn_settings_store_create(0, path.as_ptr(), u32_len(path.len()), &raw mut store),
            VN_OK
        );
        let mut settings = run_store_load(store)["settings"].clone();
        settings["Width"] = json!(444);
        let save_req = json!({ "settings": settings, "keepExistingBackup": false }).to_string();
        assert_eq!(run_store_cmd(store, 1, &save_req).0, VN_OK);
        assert_eq!(vn_settings_store_destroy(store), VN_OK);
        assert_eq!(
            vn_settings_store_create(0, path.as_ptr(), u32_len(path.len()), &raw mut store),
            VN_OK
        );
        assert_eq!(run_store_load(store)["settings"]["Width"], 444);
        assert_eq!(vn_settings_store_destroy(store), VN_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn settings_edit_session_exposes_reset_invisible_cpp26_and_glass_ops() {
        let dir = std::env::temp_dir().join(format!("vn-m03-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json").to_string_lossy().into_owned();
        let mut store = 0i64;
        assert_eq!(
            vn_settings_store_create(0, path.as_ptr(), u32_len(path.len()), &raw mut store),
            VN_OK
        );
        let loaded = run_store_load(store)["settings"].to_string();
        assert_eq!(run_store_cmd(store, 9, &loaded).0, VN_OK);
        let (rc10, v10) = run_store_cmd(store, 10, r#"{"enabled":true}"#);
        assert_eq!((rc10, v10["InvisibleMode"].clone()), (VN_OK, json!(true)));
        let (rc11, v11) = run_store_cmd(store, 11, "");
        assert_eq!(
            (rc11, v11["HasSeenCpp26Notice"].clone()),
            (VN_OK, json!(true))
        );
        let glass = serde_json::to_string(&vnotch_core::settings::LiquidGlassConfig::default())
            .unwrap_or_default();
        assert_eq!(run_store_cmd(store, 12, &glass).0, VN_OK);
        assert_eq!(vn_settings_store_destroy(store), VN_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atom_parse_legacy_rejects_zero_and_oversize_with_invalid_arg() {
        let mut out = [0u16; 64];
        let mut written = 0i32;
        let sample = b"<feed></feed>";
        assert_eq!(
            vn_update_parse_atom(sample.as_ptr(), 0, out.as_mut_ptr(), 64, &raw mut written),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_update_parse_atom(
                sample.as_ptr(),
                (2 * 1024 * 1024) + 1,
                out.as_mut_ptr(),
                64,
                &raw mut written
            ),
            VN_ERR_INVALID_ARG
        );
    }

    #[test]
    fn stateless_migrate_and_edit_session_and_search_work_without_threads() {
        let raw = br#"{"SettingsVersion":14,"AnimationSpeed":-3.0,"LiquidGlass":null}"#;
        let mut mig_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_migrate_json(raw.as_ptr(), u32_len(raw.len()), &raw mut mig_out),
            VN_OK
        );
        let mig_json = from_owned_json(&mut mig_out);
        assert_eq!(mig_json["migrated"], true);
        assert_eq!(mig_json["settings"]["AnimationSpeed"], 0.5);

        let mut sess = 0i64;
        assert_eq!(
            vn_settings_edit_session_create(null(), 0, &raw mut sess),
            VN_OK
        );
        let inv_req = VnSettingsCommandRequest {
            req_json: br#"{"enabled":true}"#.as_ptr(),
            op: 10,
            req_len: 16,
        };
        let mut inv_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_edit_session_command(sess, &raw const inv_req, &raw mut inv_out),
            VN_OK
        );
        assert_eq!(from_owned_json(&mut inv_out)["InvisibleMode"], true);
        assert_eq!(vn_settings_edit_session_destroy(sess), VN_OK);

        let mut norm_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_search_normalize_utf8(b"Blur Effects".as_ptr(), 12, &raw mut norm_out),
            VN_OK
        );
        assert!(!norm_out.ptr.is_null());
        assert_eq!(vn_free_bytes(norm_out.ptr, norm_out.len), VN_OK);
    }

    #[test]
    fn stateless_search_match_utf8_works() {
        let m_req = VnSettingsSearchMatchRequest {
            title_or_source_utf8: b"Liquid Glass".as_ptr(),
            content_utf8: null(),
            combined_utf8: null(),
            query_utf8: b"liqiud".as_ptr(),
            title_or_source_len: 12,
            content_len: 0,
            combined_len: 0,
            query_len: 6,
            mode: 1,
            flags: 1,
        };
        let mut matched = 0i32;
        assert_eq!(
            vn_settings_search_match_utf8(&raw const m_req, &raw mut matched),
            VN_OK
        );
        assert_eq!(matched, 1);
    }

    #[test]
    fn updater_utf8_exports_work() {
        let mut thumb_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_updater_normalize_thumbprint_utf8(b"ab cd 12".as_ptr(), 8, &raw mut thumb_out),
            VN_OK
        );
        // SAFETY: `thumb_out` was returned by `vn_updater_normalize_thumbprint_utf8`.
        let thumb_s = unsafe { std::slice::from_raw_parts(thumb_out.ptr, thumb_out.len as usize) };
        assert_eq!(thumb_s, b"ABCD12");
        assert_eq!(vn_free_bytes(thumb_out.ptr, thumb_out.len), VN_OK);

        let cmp_req = VnVersionCompareRequest {
            left_utf8: b"2.5.0".as_ptr(),
            right_utf8: b"2.4.9".as_ptr(),
            left_len: 5,
            right_len: 5,
        };
        let mut cmp = 0i32;
        assert_eq!(
            vn_updater_compare_versions_utf8(&raw const cmp_req, &raw mut cmp),
            VN_OK
        );
        assert!(cmp > 0);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn perf_monitor_direct_log_and_lightweight_gpu_usage_work() {
        let mut perf = 0i64;
        assert_eq!(vn_perf_monitor_create(0, &raw mut perf), VN_OK);
        assert_eq!(vn_perf_monitor_set_gpu_sampling(perf, 0), VN_OK);
        let (mut proc_gpu, mut glob_gpu) = (-1.0f64, -1.0f64);
        assert_eq!(
            vn_perf_monitor_get_gpu_usage(perf, &raw mut proc_gpu, &raw mut glob_gpu),
            VN_OK
        );
        assert!((proc_gpu - 0.0).abs() < f64::EPSILON);
        assert!((glob_gpu - 0.0).abs() < f64::EPSILON);

        let log_req = VnPerfLogPushRequest {
            cat_utf8: b"DIRECT".as_ptr(),
            msg_utf8: b"direct-nominal-entry".as_ptr(),
            severity: 0,
            cat_len: 6,
            msg_len: 20,
            pad0: 0,
        };
        assert_eq!(
            vn_perf_monitor_push_direct_log(perf, 0, &raw const log_req),
            VN_OK
        );
        let mut logs = VnOwnedBytes::empty();
        assert_eq!(vn_perf_monitor_get_logs(perf, 0, &raw mut logs), VN_OK);
        assert!(logs.len > 0);
        assert_eq!(vn_free_bytes(logs.ptr, logs.len), VN_OK);
        assert_eq!(vn_perf_monitor_destroy(perf), VN_OK);
    }

    fn run_preset_cmd(store: i64, op: u32, payload: &str) -> serde_json::Value {
        let req = VnPresetSessionRequest {
            payload_utf8: payload.as_ptr(),
            op,
            preset_id: 0,
            payload_len: u32_len(payload.len()),
            pad0: 0,
        };
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_preset_session_command(store, &raw const req, &raw mut out),
            VN_OK
        );
        from_owned_json(&mut out)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn preset_session_op7_loads_disk_backup_without_mutating_selection() {
        let dir = std::env::temp_dir().join(format!("vn-m03-op7-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json").to_string_lossy().into_owned();
        let mut store = 0i64;
        assert_eq!(
            vn_settings_store_create(0, path.as_ptr(), u32_len(path.len()), &raw mut store),
            VN_OK
        );
        let loaded = run_store_load(store)["settings"].clone();
        let sel_payload = json!({ "currentSnapshot": loaded, "appVersion": "2.4.2" }).to_string();
        let eco_snap = run_preset_cmd(store, 1, &sel_payload)["snapshot"].to_string();
        let _ = run_preset_cmd(store, 2, &eco_snap);
        let status = run_preset_cmd(store, 7, &eco_snap);
        assert_eq!(status["activeSelection"], 0);
        assert_eq!(status["hasUserBackup"], true);
        assert_eq!(vn_settings_store_destroy(store), VN_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_diagnostic_and_csv_append_utf8_exports_work() {
        let bad_ver = r#"{"SettingsVersion":-5}"#;
        let mut diag_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_migrate_json(bad_ver.as_ptr(), u32_len(bad_ver.len()), &raw mut diag_out),
            VN_ERR_INVALID_ARG
        );
        let diag = from_owned_json(&mut diag_out);
        assert_eq!(diag["errorCode"], "UNSUPPORTED_VERSION");
        assert_eq!(diag["unsupportedVersion"], -5);

        let csv_req = VnCsvAppendRequest {
            csv_utf8: b"Media,Timer".as_ptr(),
            token_utf8: b"AiUsage".as_ptr(),
            csv_len: 11,
            token_len: 7,
        };
        let mut csv_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_migrator_append_csv_token_utf8(&raw const csv_req, &raw mut csv_out),
            VN_OK
        );
        // SAFETY: `csv_out` returned by `vn_settings_migrator_append_csv_token_utf8`.
        let csv_s = unsafe { std::slice::from_raw_parts(csv_out.ptr, csv_out.len as usize) };
        assert_eq!(csv_s, b"Media,Timer,AiUsage");
        assert_eq!(vn_free_bytes(csv_out.ptr, csv_out.len), VN_OK);
    }

    #[test]
    fn restart_check_utf8_export_works() {
        let rst_req = VnRestartCheckRequest {
            imported_priority_utf8: b"High".as_ptr(),
            current_priority_utf8: b"Normal".as_ptr(),
            imported_gpu_preference: 0,
            current_gpu_preference: 0,
            imported_priority_len: 4,
            current_priority_len: 6,
        };
        let mut req_flag = 0u8;
        assert_eq!(
            vn_settings_service_check_requires_restart_utf8(&raw const rst_req, &raw mut req_flag),
            VN_OK
        );
        assert_eq!(req_flag, 1);
    }

    #[test]
    fn backup_name_and_approved_update_utf8_exports_work() {
        let bak = b"C:\\temp\\settings.bak-20261127-120000-001.json";
        let mut is_bak = 0u8;
        assert_eq!(
            vn_settings_is_generated_backup_name_utf8(
                bak.as_ptr(),
                u32_len(bak.len()),
                &raw mut is_bak
            ),
            VN_OK
        );
        assert_eq!(is_bak, 1);

        let approved_json = json!({
            "InstallerName": "V-Notch-Setup.exe",
            "DownloadUrl": "https://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe",
            "ManifestUrl": "https://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe.manifest.json",
            "ManifestSignatureUrl": "https://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe.manifest.sig"
        })
        .to_string();
        let mut approved = 0u8;
        assert_eq!(
            vn_updater_is_approved_update_utf8(
                approved_json.as_ptr(),
                u32_len(approved_json.len()),
                &raw mut approved
            ),
            VN_OK
        );
        assert_eq!(approved, 1);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn create_mutex_name_utf8_export_matches_core() {
        let path = r"C:\Users\demo\AppData\Roaming\V-Notch\settings.json";
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_settings_create_mutex_name_utf8(path.as_ptr(), u32_len(path.len()), &raw mut out),
            VN_OK
        );
        // SAFETY: `out` returned by `vn_settings_create_mutex_name_utf8`.
        let name = unsafe { std::slice::from_raw_parts(out.ptr, out.len as usize) };
        let s = std::str::from_utf8(name).unwrap_or("");
        assert!(s.starts_with("Local\\VNotch_Settings_"));
        assert_eq!(vn_free_bytes(out.ptr, out.len), VN_OK);
    }

    struct HookCtxData {
        pem: String,
        manifest: Vec<u8>,
        sig: Vec<u8>,
        installer: Vec<u8>,
    }

    fn make_signed_hook_ctx() -> HookCtxData {
        use sha2::{Digest, Sha256};

        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let pem = key
            .verifying_key()
            .to_public_key_pem(p256::pkcs8::LineEnding::default())
            .unwrap();
        let installer = b"MOCK-INSTALLER-PAYLOAD".to_vec();
        let sha_hex = vnotch_core::updater::encode_upper_hex(&Sha256::digest(&installer));
        let manifest = serde_json::to_vec(&json!({
            "SchemaVersion": 1,
            "Version": "99.1.0",
            "InstallerName": "V-Notch-Setup.exe",
            "Size": installer.len(),
            "Sha256": sha_hex
        }))
        .unwrap();
        let sig: p256::ecdsa::Signature = key.sign(&manifest);
        HookCtxData {
            pem,
            manifest,
            sig: sig.to_bytes().to_vec(),
            installer,
        }
    }

    fn wait_and_poll_updater(updater: i64) -> serde_json::Value {
        let mut ready = 0u8;
        assert_eq!(
            vn_updater_wait_events(updater, 5_000, &raw mut ready),
            VN_OK
        );
        assert_eq!(ready, 1);
        let mut ev_bytes = VnOwnedBytes::empty();
        assert_eq!(vn_updater_poll_events(updater, 8, &raw mut ev_bytes), VN_OK);
        from_owned_json(&mut ev_bytes)
    }

    fn setup_updater_with_hook(hook_ctx: &mut HookCtxData) -> i64 {
        let cfg = json!({ "currentVersion": "2.4.0", "publicKeyPem": hook_ctx.pem }).to_string();
        let mut updater = 0i64;
        assert_eq!(
            vn_updater_create(0, cfg.as_ptr(), u32_len(cfg.len()), &raw mut updater),
            VN_OK
        );
        let hook = VnUpdaterHttpHook {
            fetch_fn: Some(mock_e2e_hook_fetch),
            free_fn: Some(mock_e2e_hook_free),
            ctx: (&raw mut *hook_ctx).cast::<std::ffi::c_void>(),
        };
        assert_eq!(vn_updater_set_http_hook(updater, &raw const hook), VN_OK);
        updater
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_http_hook_check_and_download_and_wake_work() {
        let mut hook_ctx = make_signed_hook_ctx();
        let updater = setup_updater_with_hook(&mut hook_ctx);
        let mut wake_handle = 0isize;
        assert_eq!(
            vn_updater_get_wake_handle(updater, &raw mut wake_handle),
            VN_OK
        );
        assert_ne!(wake_handle, 0);

        let mut job = 0u64;
        assert_eq!(vn_updater_check_async(updater, 0, &raw mut job), VN_OK);
        let evs = wait_and_poll_updater(updater);
        assert_eq!(evs[0]["releases"][0]["Version"], "99.1.0");
        assert_eq!(evs[0]["releases"][0]["IsNewerVersion"], true);
        assert_eq!(vn_updater_set_http_hook(updater, null()), VN_OK);
        assert_eq!(vn_updater_destroy(updater), VN_OK);
    }

    fn hook_download_req_json(pem: &str, dst: &str) -> String {
        let root = "https://github.com/w0otdev/V-Notch/releases/download/v99.1.0/V-Notch-Setup.exe";
        json!({
            "downloadUrl": root,
            "manifestUrl": format!("{root}.manifest.json"),
            "manifestSignatureUrl": format!("{root}.manifest.sig"),
            "publicKeyPem": pem,
            "expectedVersion": "99.1.0",
            "expectedInstaller": "V-Notch-Setup.exe",
            "currentVersion": "2.4.0",
            "destinationPath": dst
        })
        .to_string()
    }

    fn wait_for_download_finished(updater: i64) -> serde_json::Value {
        for _ in 0..16 {
            let evs = wait_and_poll_updater(updater);
            if let Some(fin) = evs
                .as_array()
                .and_then(|a| a.iter().find(|e| e["kind"] == "downloadFinished"))
            {
                return fin.clone();
            }
        }
        serde_json::Value::Null
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_http_hook_download_and_verify_works() {
        let dir = std::env::temp_dir().join(format!("vn-dl-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("V-Notch-Setup.exe").to_string_lossy().into_owned();
        let mut hook_ctx = make_signed_hook_ctx();
        let req = hook_download_req_json(&hook_ctx.pem, &dst);
        let updater = setup_updater_with_hook(&mut hook_ctx);
        let mut job = 0u64;
        assert_eq!(
            vn_updater_download_and_verify_async(
                updater,
                req.as_ptr(),
                u32_len(req.len()),
                &raw mut job
            ),
            VN_OK
        );
        let fin = wait_for_download_finished(updater);
        assert_eq!(fin["verified"], true);
        assert_eq!(vn_updater_release_installer(updater, job), VN_OK);
        assert_eq!(vn_updater_destroy(updater), VN_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "system" fn mock_e2e_hook_fetch(
        ctx: *mut std::ffi::c_void,
        req_json: *const u8,
        req_len: u32,
        out_resp: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: Caller passes valid `HookCtxData` pointer and UTF-8 `req_json` slice.
        let state = unsafe { &*ctx.cast::<HookCtxData>() };
        // SAFETY: `req_json` has `req_len` readable bytes.
        let req_s = unsafe { std::slice::from_raw_parts(req_json, req_len as usize) };
        let req_v: serde_json::Value = serde_json::from_slice(req_s).unwrap_or_default();
        let url = req_v["url"].as_str().unwrap_or("");
        let resp = build_mock_hook_response(url, state);
        let boxed = resp.into_bytes().into_boxed_slice();
        let len = u32_len(boxed.len());
        let raw = Box::into_raw(boxed).cast::<u8>();
        // SAFETY: `out_resp` is non-null output slot.
        unsafe {
            std::ptr::write(
                out_resp,
                VnOwnedBytes {
                    ptr: raw,
                    len,
                    _reserved: 0,
                },
            );
        }
        VN_OK
    }

    fn build_mock_hook_response(url: &str, state: &HookCtxData) -> String {
        if url.ends_with("/releases.atom") {
            let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>tag:github.com,2008:Repository/1/v99.1.0</id><updated>2026-10-31T00:00:00Z</updated><content>Notes</content></entry></feed>"#;
            return json!({
                "statusCode": 200,
                "etag": "\"e99\"",
                "bodyBase64": vnotch_core::settings::encode_base64(atom)
            })
            .to_string();
        }
        if url.ends_with("/V-Notch-Setup.exe.manifest.json") {
            return json!({ "statusCode": 200, "bodyBase64": vnotch_core::settings::encode_base64(&state.manifest) }).to_string();
        }
        if url.ends_with("/V-Notch-Setup.exe.manifest.sig") {
            return json!({ "statusCode": 200, "bodyBase64": vnotch_core::settings::encode_base64(&state.sig) }).to_string();
        }
        if url.ends_with("/V-Notch-Setup.exe") {
            return json!({ "statusCode": 200, "bodyBase64": vnotch_core::settings::encode_base64(&state.installer) }).to_string();
        }
        json!({ "statusCode": 404 }).to_string()
    }

    unsafe extern "system" fn mock_e2e_hook_free(
        _ctx: *mut std::ffi::c_void,
        ptr: *mut u8,
        len: u32,
    ) -> i32 {
        if !ptr.is_null() {
            // SAFETY: Matches `Box<[u8]>` returned by `mock_e2e_hook_fetch`.
            unsafe {
                drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                    ptr,
                    len as usize,
                )));
            }
        }
        VN_OK
    }

    #[test]
    fn select_release_assets_and_hashes_match_abi_roundtrip() {
        let payload = br#"{"assets":[{"name":"malware.exe","browser_download_url":"https://example.test/m.exe"},{"name":"V-Notch-Setup.exe","browser_download_url":"https://example.test/s"},{"name":"V-Notch-Setup-SelfContained.exe","browser_download_url":"https://example.test/sc"},{"name":"V-Notch-Setup-SelfContained.exe.sha256","browser_download_url":"https://example.test/sc.sha"}]}"#;
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_updater_select_release_assets_utf8(
                payload.as_ptr(),
                u32_len(payload.len()),
                &raw mut out
            ),
            VN_OK
        );
        let parsed = from_owned_json(&mut out);
        assert_eq!(
            parsed["installer"]["name"],
            "V-Notch-Setup-SelfContained.exe"
        );
        assert_eq!(
            parsed["checksum"]["name"],
            "V-Notch-Setup-SelfContained.exe.sha256"
        );

        let upper = "A".repeat(64);
        let lower = "a".repeat(64);
        let req = VnHashCompareRequest {
            left_utf8: upper.as_ptr(),
            right_utf8: lower.as_ptr(),
            left_len: 64,
            right_len: 64,
        };
        let mut matched = 0u8;
        assert_eq!(
            vn_updater_hashes_match_utf8(&raw const req, &raw mut matched),
            VN_OK
        );
        assert_eq!(matched, 1);
    }

    fn create_hooked_test_updater(state: &mut HookCtxData) -> i64 {
        let cfg = json!({ "currentVersion": "1.0.0" }).to_string();
        let mut updater = 0i64;
        assert_eq!(
            vn_updater_create(0, cfg.as_ptr(), u32_len(cfg.len()), &raw mut updater),
            VN_OK
        );
        let hook = VnUpdaterHttpHook {
            fetch_fn: Some(mock_e2e_hook_fetch),
            free_fn: Some(mock_e2e_hook_free),
            ctx: std::ptr::from_mut(state).cast::<std::ffi::c_void>(),
        };
        assert_eq!(vn_updater_set_http_hook(updater, &raw const hook), VN_OK);
        updater
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_abi_https_probe_roundtrip() {
        let mut state = HookCtxData {
            manifest: Vec::new(),
            sig: Vec::new(),
            installer: b"MZ".to_vec(),
            pem: String::new(),
        };
        let updater = create_hooked_test_updater(&mut state);
        let probe_req = json!({
            "url": "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/V-Notch-Setup.exe",
            "requireReleaseOrigin": true,
            "headers": [["Accept", "application/octet-stream"]]
        })
        .to_string();
        let mut out_probe = VnOwnedBytes::empty();
        assert_eq!(
            vn_updater_send_https_probe_utf8(
                updater,
                probe_req.as_ptr(),
                u32_len(probe_req.len()),
                &raw mut out_probe
            ),
            VN_OK
        );
        assert_eq!(from_owned_json(&mut out_probe)["statusCode"], 200);
        assert_eq!(vn_updater_destroy(updater), VN_OK);
    }

    fn empty_hook_ctx(installer: &[u8]) -> HookCtxData {
        HookCtxData {
            manifest: Vec::new(),
            sig: Vec::new(),
            installer: installer.to_vec(),
            pem: String::new(),
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_abi_raw_download_and_signature_hook() {
        let dir = std::env::temp_dir().join(format!("vnotch-abi22-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("raw.exe");
        let mut state = empty_hook_ctx(b"MZ");
        let updater = create_hooked_test_updater(&mut state);
        let sig_hook = VnUpdaterSignatureHook {
            verify_fn: Some(mock_sig_accept),
            ctx: null_mut(),
        };
        assert_eq!(
            vn_updater_set_signature_hook(updater, &raw const sig_hook),
            VN_OK
        );
        let dl_req = json!({
            "downloadUrl": "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/V-Notch-Setup.exe",
            "destinationPath": dst.display().to_string()
        })
        .to_string();
        let mut job = 0u64;
        assert_eq!(
            vn_updater_download_raw_async(
                updater,
                dl_req.as_ptr(),
                u32_len(dl_req.len()),
                &raw mut job
            ),
            VN_OK
        );
        assert_eq!(wait_for_download_finished(updater)["verified"], true);
        assert_eq!(vn_updater_destroy(updater), VN_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_releases_abi_rejects_null_out_job_id() {
        assert_eq!(
            vn_updater_get_all_releases_async(0, 1, null_mut()),
            VN_ERR_INVALID_ARG
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_abi_get_all_releases_async_roundtrip() {
        let mut state = empty_hook_ctx(b"");
        let updater = create_hooked_test_updater(&mut state);
        let mut job = 0u64;
        assert_eq!(
            vn_updater_get_all_releases_async(updater, 1, &raw mut job),
            VN_OK
        );
        let evs = wait_and_poll_updater(updater);
        assert_eq!(evs[0]["kind"], "checkCompleted");
        assert_eq!(evs[0]["releases"][0]["Version"], "99.1.0");
        assert_eq!(vn_updater_destroy(updater), VN_OK);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn perf_sample_snapshot_with_inputs_drives_real_ram_surge_alert() {
        let mut perf = 0i64;
        assert_eq!(vn_perf_monitor_create(0, &raw mut perf), VN_OK);
        let mut inp = VnPerfSampleInputsPod {
            fps: 60.0,
            frame_time_ms: 16.6,
            hz: 60,
            process_private_bytes: 140_000_000,
            process_working_set_bytes: 180_000_000,
            mono_ms: 10_000,
            ..VnPerfSampleInputsPod::default()
        };
        let mut snap = VnPerfSnapshotPod::default();
        assert_eq!(
            vn_perf_monitor_sample_snapshot_with_inputs(perf, &raw const inp, &raw mut snap),
            VN_OK
        );
        inp.mono_ms = 12_000;
        inp.process_private_bytes = 250_000_000;
        inp.process_working_set_bytes = 300_000_000;
        assert_eq!(
            vn_perf_monitor_sample_snapshot_with_inputs(perf, &raw const inp, &raw mut snap),
            VN_OK
        );
        assert!(snap.memory_surge_mb_per_sec > 50.0);
        assert_eq!(snap.health_level, 1);
        let mut logs_out = VnOwnedBytes::empty();
        assert_eq!(vn_perf_monitor_get_logs(perf, 0, &raw mut logs_out), VN_OK);
        assert!(logs_out.len > 0);
        assert_eq!(vn_free_bytes(logs_out.ptr, logs_out.len), VN_OK);
        assert_eq!(vn_perf_monitor_destroy(perf), VN_OK);
    }

    unsafe extern "system" fn mock_sig_accept(
        _ctx: *mut std::ffi::c_void,
        _path: *const u8,
        _len: u32,
    ) -> i32 {
        1
    }

    unsafe extern "system" fn mock_protect_fail(
        _ctx: *mut std::ffi::c_void,
        _op: u32,
        _in_ptr: *const u8,
        _in_len: u32,
        _out_ptr: *mut *mut u8,
        _out_len: *mut u32,
    ) -> i32 {
        -7
    }

    #[test]
    fn settings_store_set_protect_hook_rejects_invalid_handle() {
        assert_eq!(
            vn_settings_store_set_protect_hook(0, null()),
            VN_ERR_INVALID_ARG
        );
    }

    fn send_settings_save_sync(store: i64, secret: &str) -> (i32, VnOwnedBytes) {
        let body = json!({ "settings": { "YouTubeApiKey": secret } }).to_string();
        let mut out = VnOwnedBytes::empty();
        let req = VnSettingsCommandRequest {
            op: 2,
            req_len: u32_len(body.len()),
            req_json: body.as_ptr(),
        };
        (
            vn_settings_store_command(store, &raw const req, &raw mut out),
            out,
        )
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn settings_store_protect_hook_failure_preserves_existing_file() {
        let dir = std::env::temp_dir().join("vnotch-ffi-protect-hook-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path_bytes = dir.join("settings.json").to_string_lossy().into_owned();
        let mut store = 0i64;
        let len = u32_len(path_bytes.len());
        assert_eq!(
            vn_settings_store_create(0, path_bytes.as_ptr(), len, &raw mut store),
            VN_OK
        );
        let (rc1, mut out1) = send_settings_save_sync(store, "first-secret");
        assert_eq!(rc1, VN_OK);
        let _ = from_owned_json(&mut out1);
        let before = std::fs::read_to_string(dir.join("settings.json")).unwrap();

        let hook = VnSettingsProtectHook {
            transform_fn: Some(mock_protect_fail),
            free_fn: None,
            ctx: null_mut(),
        };
        assert_eq!(
            vn_settings_store_set_protect_hook(store, &raw const hook),
            VN_OK
        );
        let (rc2, _out2) = send_settings_save_sync(store, "second-secret");
        assert_eq!(rc2, VnStatus::Unauthorized as i32);
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json")).unwrap(),
            before
        );
        assert_eq!(vn_settings_store_set_protect_hook(store, null()), VN_OK);
        assert_eq!(vn_settings_store_destroy(store), VN_OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn liquid_glass_config_equals_v2_validates_and_compares() {
        let mut a = VnLiquidGlassScalarsV2::default();
        let mut b = VnLiquidGlassScalarsV2::default();
        let mut eq = 0u8;
        assert_eq!(
            vn_liquid_glass_config_equals_v2(null(), &raw const b, &raw mut eq),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_liquid_glass_config_equals_v2(&raw const a, &raw const b, &raw mut eq),
            VN_OK
        );
        assert_eq!(eq, 1);
        a.blur_amount = 0.5;
        b.blur_amount = 0.50005;
        assert_eq!(
            vn_liquid_glass_config_equals_v2(&raw const a, &raw const b, &raw mut eq),
            VN_OK
        );
        assert_eq!(eq, 1);
        b.blur_amount = 0.6;
        assert_eq!(
            vn_liquid_glass_config_equals_v2(&raw const a, &raw const b, &raw mut eq),
            VN_OK
        );
        assert_eq!(eq, 0);
    }

    #[test]
    fn sysmon_v2_validates_null_and_alignment_under_miri() {
        let mut st = VnSystemMonitorStateV2 {
            smoothed_cpu: 42.0,
            ..VnSystemMonitorStateV2::default()
        };
        assert_eq!(vn_sysmon_reset_v2(null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(vn_sysmon_reset_v2(&raw mut st), VN_OK);
        assert!((st.smoothed_cpu - 0.0).abs() < f64::EPSILON);

        let mut pct = 0.0;
        assert_eq!(
            vn_sysmon_sample_cpu_v2(null_mut(), &raw mut pct),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_sysmon_sample_cpu_v2(&raw mut st, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_sysmon_sample_network_v2(&raw mut st, &raw mut pct, &raw mut pct),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_sysmon_read_memory_v2(1, null_mut()), VN_ERR_INVALID_ARG);
        assert_eq!(
            vn_update_verify_authenticode_utf8(null(), 0, null_mut()),
            VN_ERR_INVALID_ARG
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn sysmon_v2_live_os_sampling_succeeds() {
        let mut st = VnSystemMonitorStateV2::default();
        let (mut cpu, mut down, mut up) = (0.0, 0.0, 0.0);
        assert_eq!(vn_sysmon_sample_cpu_v2(&raw mut st, &raw mut cpu), VN_OK);
        assert!((0.0..=100.0).contains(&cpu));
        assert_eq!(
            vn_sysmon_sample_network_v2(&raw mut st, &raw mut down, &raw mut up),
            VN_OK
        );
        let mut mem = VnSystemMemoryV2::default();
        assert_eq!(vn_sysmon_read_memory_v2(1, &raw mut mem), VN_OK);
        assert!(mem.total_physical > 0 && mem.memory_load_percent <= 100);
    }
}
