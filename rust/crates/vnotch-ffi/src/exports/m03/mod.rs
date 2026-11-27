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
    fn abi_pod_sizes_and_abi_query_are_stable() {
        assert_eq!(size_of::<VnSettingsCommandRequest>(), 16);
        assert_eq!(size_of::<VnPresetSessionRequest>(), 24);
        assert_eq!(size_of::<VnSettingsSearchRowSpan>(), 24);
        assert_eq!(size_of::<VnSettingsSearchMatchResult>(), 8);
        assert_eq!(size_of::<VnSettingsSearchRequest>(), 40);
        assert_eq!(size_of::<VnSettingsSearchOutput>(), 16);
        assert_eq!(size_of::<VnPerfSampleInputPod>(), 72);
        assert_eq!(size_of::<VnPerfSnapshotPod>(), 176);
        assert_eq!(size_of::<VnPerfLogPushRequest>(), 32);
        assert_eq!(size_of::<VnPerformancePresetState>(), 28);
        assert_eq!(size_of::<VnPresetSelectionRequest>(), 16);
        assert_eq!(size_of::<VnPresetSelectionOut>(), 8);
        assert_eq!(size_of::<VnManifestVerifyRequest>(), 48);
        assert_eq!(size_of::<VnAuthenticodeVerifyRequest>(), 24);
        assert_eq!(size_of::<VnPerformancePresetStateLegacy>(), 25);
        assert_eq!(size_of::<VnLiquidGlassScalars>(), 223);
        assert_eq!(size_of::<VnSettingsNormalizationParams>(), 579);
        assert_eq!(size_of::<VnSettingsSearchRowSpanLegacy>(), 24);
        assert_eq!(align_of::<VnSettingsSearchRowSpanLegacy>(), 1);
        assert_eq!(size_of::<VnSettingsSearchMatchResultLegacy>(), 8);
        assert_eq!(align_of::<VnSettingsSearchMatchResultLegacy>(), 1);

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
}
