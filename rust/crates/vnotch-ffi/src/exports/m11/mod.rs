//! M11 C ABI 2.2 exports (`TranslationEngine`, `SelectionReader`) and frozen ABI 2.1 shims.

mod currency_abi;
mod engine_abi;
#[cfg(feature = "legacy-shims")]
mod legacy_shims;
mod pods;
mod policy_abi;
mod selection_abi;
mod text_abi;

pub use currency_abi::*;
pub use engine_abi::*;
#[cfg(feature = "legacy-shims")]
pub use legacy_shims::*;
pub use pods::{
    VnCurrencyRateValidateReq, VnCustomModelImportRequest, VnHardwareRecommendReq,
    VnIntegrityInspectOut, VnSelectedPriceParseOut, VnSelectionReaderConfigPod,
    VnSelectionReplaceRequest, VnTranslationOptionsV2, VnTranslationSubmitResult,
    VnTranslationUriCheckReq, VnUtf8PairReq, VnUtf8QuadReq,
};
#[cfg(feature = "legacy-shims")]
pub use pods::{
    VnJsonBoundaryStateLegacy, VnShiftTapStateLegacy, VnSubTextSliceLegacy, VnTextFactSpanLegacy,
    VnTranslationOptionsLegacy, VnWeekdaySpanLegacy,
};
pub use policy_abi::*;
pub use selection_abi::*;
pub use text_abi::*;

#[cfg(test)]
mod tests {
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    use serde_json::json;

    use super::*;
    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};
    use crate::sys::m11::engine::{TRANSLATION_ENGINES, TranslateRequestDto};

    const VN_OK: i32 = VnStatus::Ok as i32;
    const VN_ERR_INVALID_ARG: i32 = VnStatus::InvalidArg as i32;
    const VN_ERR_BUFFER_TOO_SMALL: i32 = VnStatus::BufferTooSmall as i32;
    const VN_TRANSLATION_RUNTIME: i32 = VnStatus::TranslationRuntime as i32;

    fn to_u16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn i32_len(len: usize) -> i32 {
        i32::try_from(len).unwrap_or(i32::MAX)
    }

    fn u32_len(len: usize) -> u32 {
        u32::try_from(len).unwrap_or(u32::MAX)
    }

    fn take_owned_str(bytes: &mut VnOwnedBytes) -> String {
        assert!(!bytes.ptr.is_null() && bytes.len > 0);
        // SAFETY: `bytes` originated from `VnOwnedBytes` in the same FFI module and has length `bytes.len`.
        let slice = unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len as usize) };
        let s = std::str::from_utf8(slice).unwrap_or("").to_owned();
        assert_eq!(vn_free_bytes(bytes.ptr, bytes.len), VN_OK);
        *bytes = VnOwnedBytes::empty();
        s
    }

    #[test]
    fn abi_pod_sizes_match_adr_and_legacy_contracts() {
        assert_eq!(size_of::<VnTranslationSubmitResult>(), 24);
        assert_eq!(size_of::<VnCustomModelImportRequest>(), 16);
        assert_eq!(size_of::<VnSelectionReaderConfigPod>(), 16);
        assert_eq!(size_of::<VnSelectionReplaceRequest>(), 24);

        #[cfg(feature = "legacy-shims")]
        {
            assert_eq!(size_of::<VnWeekdaySpanLegacy>(), 12);
            assert_eq!(size_of::<VnTextFactSpanLegacy>(), 16);
            assert_eq!(size_of::<VnSubTextSliceLegacy>(), 8);
            assert_eq!(size_of::<VnJsonBoundaryStateLegacy>(), 7);
            assert_eq!(size_of::<VnShiftTapStateLegacy>(), 32);
            assert_eq!(size_of::<VnTranslationOptionsLegacy>(), 53);
        }
    }

    #[test]
    fn abi_22_invalid_pointer_and_handle_guards_are_safe() {
        assert_eq!(
            vn_translation_engine_create(0, null(), 0, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_translation_engine_destroy(0), VN_ERR_INVALID_ARG);
        assert_eq!(
            vn_translation_configure(0, b"{}".as_ptr(), 2),
            VN_ERR_INVALID_ARG
        );
        let mut res = VnTranslationSubmitResult {
            job_id: 99,
            cached_json: VnOwnedBytes::empty(),
        };
        assert_eq!(
            vn_translation_translate(0, b"{}".as_ptr(), 2, &raw mut res),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_translation_events_drain(0, 8, null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_selection_reader_create(0, null(), null_mut()),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(vn_selection_reader_destroy(0), VN_ERR_INVALID_ARG);
        let mut ver = 0_u64;
        assert_eq!(
            vn_selection_reader_request_manual(0, &raw mut ver),
            VN_ERR_INVALID_ARG
        );
    }

    #[cfg(feature = "legacy-shims")]
    fn call_try_parse(
        raw: &str,
        amt_buf: &mut [u16],
        cur_buf: &mut [u16],
    ) -> (i32, i32, i32, u8, u8) {
        let text = to_u16(raw);
        let src = to_u16("auto");
        let (mut amt_len, mut cur_len) = (0_i32, 0_i32);
        let (mut assumed, mut parsed_ok) = (1_u8, 1_u8);
        let rc = vn_selected_price_try_parse(
            text.as_ptr(),
            i32_len(text.len()),
            src.as_ptr(),
            i32_len(src.len()),
            null(),
            0,
            null(),
            0,
            amt_buf.as_mut_ptr(),
            i32_len(amt_buf.len()),
            &raw mut amt_len,
            cur_buf.as_mut_ptr(),
            i32_len(cur_buf.len()),
            &raw mut cur_len,
            &raw mut assumed,
            &raw mut parsed_ok,
        );
        (rc, amt_len, cur_len, assumed, parsed_ok)
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_currency_and_selected_price_shims_roundtrip() {
        let mut ok = 0_u8;
        assert_eq!(
            vn_currency_supported(null(), 0, null_mut()),
            VN_ERR_INVALID_ARG
        );
        let usd = to_u16("USD");
        assert_eq!(vn_currency_supported(usd.as_ptr(), 3, &raw mut ok), VN_OK);
        assert_eq!(ok, 1);
        let (mut s_amt, mut s_cur) = ([0_u16; 2], [0_u16; 2]);
        let res = call_try_parse("US$123.45", &mut s_amt, &mut s_cur);
        assert_eq!(res, (VN_ERR_BUFFER_TOO_SMALL, 6, 3, 0, 0));
        let (mut amt_buf, mut cur_buf) = ([0_u16; 16], [0_u16; 8]);
        let (rc2, al2, cl2, _, ok2) = call_try_parse("US$123.45", &mut amt_buf, &mut cur_buf);
        assert_eq!((rc2, ok2), (VN_OK, 1));
        assert_eq!(
            String::from_utf16_lossy(&amt_buf[..usize::try_from(al2).unwrap_or(0)]),
            "123.45"
        );
        assert_eq!(
            String::from_utf16_lossy(&cur_buf[..usize::try_from(cl2).unwrap_or(0)]),
            "USD"
        );
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_utf16_offsets_and_surrogate_guards_match_baseline() {
        let emoji_lead_surrogate = [0xD83D_u16];
        let mut has_emoji = 1_u8;
        assert_eq!(
            vn_translation_structured_contains_emoji(
                emoji_lead_surrogate.as_ptr(),
                1,
                &raw mut has_emoji
            ),
            VN_OK
        );
        assert_eq!(has_emoji, 0);
        let s = to_u16("😀 Order $99.50 now");
        let mut facts = [VnTextFactSpanLegacy::default(); 4];
        let mut count = 0_i32;
        assert_eq!(
            vn_translation_integrity_extract_facts(
                s.as_ptr(),
                i32_len(s.len()),
                facts.as_mut_ptr(),
                4,
                &raw mut count
            ),
            VN_OK
        );
        assert_eq!(count, 1);
        let first = facts[0];
        let (off, len) = ({ first.offset }, { first.length });
        let start = usize::try_from(off).unwrap_or(0);
        let end = usize::try_from(off + len).unwrap_or(0);
        assert_eq!(String::from_utf16_lossy(&s[start..end]), "$99.50");
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_packed_boundary_and_shift_shims_are_miri_safe() {
        let mut jb = VnJsonBoundaryStateLegacy::default();
        let mut done = 1_u8;
        for (chunk, exp) in [("{\"translation\":", 0_u8), ("\"hi\"}", 1_u8)] {
            let u = to_u16(chunk);
            assert_eq!(
                vn_json_boundary_append(&raw mut jb, u.as_ptr(), i32_len(u.len()), &raw mut done),
                VN_OK
            );
            assert_eq!(done, exp);
        }
        let mut shift = VnShiftTapStateLegacy::default();
        let mut trig = 1_u8;
        for (down, time, exp) in [(1_u8, 100_u32, 0_u8), (0, 140, 0), (1, 220, 0), (0, 260, 1)] {
            assert_eq!(
                vn_transshift_process(&raw mut shift, 0xA0, down, time, 42, 0, &raw mut trig),
                VN_OK
            );
            assert_eq!(trig, exp);
        }
        assert_eq!(vn_transshift_reset(&raw mut shift), VN_OK);
        assert_eq!({ shift.held_key }, 0);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_options_and_gguf_header_shims_are_miri_safe() {
        let opt_a = VnTranslationOptionsLegacy::default();
        let mut can_reuse = 0_u8;
        assert_eq!(
            vn_transoptions_can_reuse_cached(
                &raw const opt_a,
                &raw const opt_a,
                &raw mut can_reuse
            ),
            VN_OK
        );
        assert_eq!(can_reuse, 1);

        let mut gguf = [0_u8; 24];
        gguf[..4].copy_from_slice(b"GGUF");
        gguf[4..8].copy_from_slice(&3_u32.to_le_bytes());
        gguf[8..16].copy_from_slice(&4_u64.to_le_bytes());
        let mut valid_hdr = 0_u8;
        assert_eq!(
            vn_custom_translation_models_validate_gguf_header(
                gguf.as_ptr(),
                24,
                &raw mut valid_hdr
            ),
            VN_OK
        );
        assert_eq!(valid_hdr, 1);
    }

    fn seed_hello_cache(engine: i64) {
        if let Some(eng) = TRANSLATION_ENGINES.acquire(engine) {
            eng.insert_cache_for_test(
                &TranslateRequestDto {
                    text: "Hello".to_owned(),
                    source_lang: "en".to_owned(),
                    target_lang: "vi".to_owned(),
                    model_id: None,
                    source_hint: None,
                    bypass_cache: false,
                },
                "Xin chào",
            );
        }
    }

    fn submit_translate_str(engine: i64, req_str: &str) -> VnTranslationSubmitResult {
        let mut res = VnTranslationSubmitResult {
            job_id: 99,
            cached_json: VnOwnedBytes::empty(),
        };
        assert_eq!(
            vn_translation_translate(
                engine,
                req_str.as_ptr(),
                u32_len(req_str.len()),
                &raw mut res
            ),
            VN_OK
        );
        res
    }

    #[cfg_attr(
        miri,
        ignore = "Spawns background OS worker threads unsupported under Miri"
    )]
    #[test]
    fn engine_abi_22_cache_hit_and_async_cancel_roundtrip() {
        let mut engine = 0_i64;
        assert_eq!(
            vn_translation_engine_create(0, null(), 0, &raw mut engine),
            VN_OK
        );
        let cfg = json!({ "modelId": "translategemma-4b", "enableHumanizer": true }).to_string();
        assert_eq!(
            vn_translation_configure(engine, cfg.as_ptr(), u32_len(cfg.len())),
            VN_OK
        );
        seed_hello_cache(engine);
        let mut hit = submit_translate_str(
            engine,
            &json!({ "text": "Hello", "sourceLang": "en", "targetLang": "vi" }).to_string(),
        );
        assert_eq!(hit.job_id, 0);
        assert!(take_owned_str(&mut hit.cached_json).contains("fromCache"));
        let miss = submit_translate_str(
            engine,
            &json!({ "text": "Uncached sentence", "sourceLang": "en", "targetLang": "vi" })
                .to_string(),
        );
        assert!(miss.job_id > 0);
        assert_eq!(vn_translation_cancel(engine, miss.job_id), VN_OK);
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut ev = VnOwnedBytes::empty();
        assert_eq!(vn_translation_events_drain(engine, 16, &raw mut ev), VN_OK);
        assert!(take_owned_str(&mut ev).starts_with('['));
        let mut released = 1_u8;
        assert_eq!(
            vn_translation_release_idle(engine, &raw mut released),
            VN_OK
        );
        assert_eq!(released, 0);
        assert_eq!(vn_translation_engine_destroy(engine), VN_OK);
    }

    #[cfg_attr(
        miri,
        ignore = "Spawns background COM/MTA OS worker thread unsupported under Miri"
    )]
    #[test]
    fn selection_reader_abi_22_lifecycle() {
        let mut reader = 0_i64;
        let cfg = VnSelectionReaderConfigPod {
            policy_json_utf8: null(),
            policy_len: 0,
            flags: 0,
        };
        assert_eq!(
            vn_selection_reader_create(0, &raw const cfg, &raw mut reader),
            VN_OK
        );
        let mut ver = 0_u64;
        assert_eq!(
            vn_selection_reader_request_manual(reader, &raw mut ver),
            VN_OK
        );
        assert!(ver >= 1);
        let mut ev = VnOwnedBytes::empty();
        assert_eq!(
            vn_selection_reader_events_drain(reader, 16, &raw mut ev),
            VN_OK
        );
        let _ = take_owned_str(&mut ev);
        assert_eq!(vn_selection_reader_destroy(reader), VN_OK);
    }

    #[cfg_attr(
        miri,
        ignore = "Spawns background COM/MTA OS worker thread unsupported under Miri"
    )]
    #[test]
    fn selection_reader_abi_22_replace_returns_false_for_unknown_handle() {
        let mut reader = 0_i64;
        let cfg = VnSelectionReaderConfigPod {
            policy_json_utf8: null(),
            policy_len: 0,
            flags: 0,
        };
        assert_eq!(
            vn_selection_reader_create(0, &raw const cfg, &raw mut reader),
            VN_OK
        );
        let repl_txt = "replaced";
        let repl_req = VnSelectionReplaceRequest {
            selection_id: 999_999,
            replacement_utf8: repl_txt.as_ptr(),
            replacement_len: u32_len(repl_txt.len()),
            reserved: 0,
        };
        let mut replaced = 1_u8;
        assert_eq!(
            vn_selection_reader_replace(reader, &raw const repl_req, &raw mut replaced),
            VN_OK
        );
        assert_eq!(replaced, 0);
        assert_eq!(vn_selection_reader_destroy(reader), VN_OK);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_glossary_buffer_too_small_populates_both_lengths_and_found() {
        let text = to_u16("yêu xa");
        let src = to_u16("auto");
        let mut tiny_src = [0_u16; 1];
        let mut tiny_meaning = [0_u16; 1];
        let mut src_need = 0_i32;
        let mut meaning_need = 0_i32;
        let mut found = 0_u8;
        let rc = vn_translation_glossary_find(
            text.as_ptr(),
            i32_len(text.len()),
            src.as_ptr(),
            i32_len(src.len()),
            tiny_src.as_mut_ptr(),
            1,
            &raw mut src_need,
            tiny_meaning.as_mut_ptr(),
            1,
            &raw mut meaning_need,
            &raw mut found,
        );
        assert_eq!(rc, VN_ERR_BUFFER_TOO_SMALL);
        assert_eq!(found, 1);
        assert_eq!(src_need, 2);
        assert!(meaning_need > 100);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_glossary_null_zero_probe_returns_buffer_too_small() {
        let text = to_u16("yêu xa");
        let src = to_u16("auto");
        let (mut probe_src_len, mut probe_meaning_len, mut probe_found) = (0_i32, 0_i32, 0_u8);
        let probe_rc = vn_translation_glossary_find(
            text.as_ptr(),
            i32_len(text.len()),
            src.as_ptr(),
            i32_len(src.len()),
            null_mut(),
            0,
            &raw mut probe_src_len,
            null_mut(),
            0,
            &raw mut probe_meaning_len,
            &raw mut probe_found,
        );
        assert_eq!(probe_rc, VN_ERR_BUFFER_TOO_SMALL);
        assert_eq!(probe_found, 1);
        assert_eq!(probe_src_len, 2);
        assert!(probe_meaning_len > 100);
    }

    #[cfg_attr(
        miri,
        ignore = "Calls GlobalMemoryStatusEx / LoadLibraryExW unsupported under Miri"
    )]
    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_hardware_and_missing_lite_runtime() {
        let mut ram = 0.0_f64;
        assert_eq!(vn_transhardware_detect_ram_gib(&raw mut ram), VN_OK);
        assert!(ram > 0.0);
        let root = to_u16("nonexistent");
        let mut lite = -1_i64;
        assert_eq!(
            vn_translation_lite_open(root.as_ptr(), i32_len(root.len()), 2, &raw mut lite),
            VN_TRANSLATION_RUNTIME
        );
        assert_eq!(lite, 0);
    }

    #[test]
    fn miri_safe_abi_v2_currency_and_price_roundtrip() {
        let mut sup = 0u8;
        assert_eq!(
            vn_currency_supported_v2(b"USD".as_ptr(), 3, &raw mut sup),
            VN_OK
        );
        assert_eq!(sup, 1);
        let (text, src, loc, ovr) = (b"$12.50", b"en", b"USD", b"");
        let q = VnUtf8QuadReq {
            s0_utf8: text.as_ptr(),
            s1_utf8: src.as_ptr(),
            s2_utf8: loc.as_ptr(),
            s3_utf8: ovr.as_ptr(),
            s0_len: 6,
            s1_len: 2,
            s2_len: 3,
            s3_len: 0,
        };
        let mut parsed = VnSelectedPriceParseOut {
            amount_utf8: VnOwnedBytes::empty(),
            currency_utf8: VnOwnedBytes::empty(),
            assumed_currency: 0,
            ok: 0,
            reserved: [0; 6],
        };
        assert_eq!(
            vn_selected_price_try_parse_v2(&raw const q, &raw mut parsed),
            VN_OK
        );
        assert_eq!(parsed.ok, 1);
        assert_eq!(take_owned_str(&mut parsed.amount_utf8), "12.50");
        assert_eq!(take_owned_str(&mut parsed.currency_utf8), "USD");
    }

    #[test]
    fn miri_safe_abi_v2_policy_options_roundtrip() {
        let opts = VnTranslationOptionsV2 {
            cache_entries: 64,
            ..Default::default()
        };
        let mut reuse = 0u8;
        assert_eq!(
            vn_transoptions_can_reuse_cached_v2(&raw const opts, &raw const opts, &raw mut reuse),
            VN_OK
        );
        assert_eq!(reuse, 1);

        let (src, dst) = (b"Pay $5 today", b"Tra $5 hom nay");
        let pair = VnUtf8PairReq {
            first_utf8: src.as_ptr(),
            second_utf8: dst.as_ptr(),
            first_len: 12,
            second_len: 14,
        };
        let mut inspect = VnIntegrityInspectOut::default();
        assert_eq!(
            vn_translation_integrity_inspect_v2(&raw const pair, &raw mut inspect),
            VN_OK
        );
        assert_eq!(
            (inspect.literals_preserved, inspect.protected_preserved),
            (1, 1)
        );
    }

    #[test]
    fn miri_safe_abi_v2_glossary_find_roundtrip() {
        let (g_text, g_src) = ("yêu xa".as_bytes(), b"auto");
        let g_pair = VnUtf8PairReq {
            first_utf8: g_text.as_ptr(),
            second_utf8: g_src.as_ptr(),
            first_len: u32_len(g_text.len()),
            second_len: 4,
        };
        let (mut found, mut json) = (0u8, VnOwnedBytes::empty());
        assert_eq!(
            vn_translation_glossary_find_v2(&raw const g_pair, &raw mut found, &raw mut json),
            VN_OK
        );
        assert_eq!(found, 1);
        assert!(take_owned_str(&mut json).contains("meaning"));
    }

    #[cfg_attr(miri, ignore = "Creates worker threads unsupported under Miri")]
    #[test]
    fn engine_cache_lookup_and_ensure_vulkan_abi_roundtrip() {
        let mut eng = 0i64;
        assert_eq!(
            vn_translation_engine_create(0, null(), 0, &raw mut eng),
            VN_OK
        );
        let req = br#"{"text":"Hello $5","sourceLang":"en","targetLang":"vi"}"#;
        let mut cached = VnOwnedBytes::empty();
        assert_eq!(
            vn_translation_cache_lookup(eng, req.as_ptr(), u32_len(req.len()), &raw mut cached),
            VN_OK
        );
        assert!(cached.ptr.is_null() && cached.len == 0);
        if let Some(actor) = TRANSLATION_ENGINES.acquire(eng) {
            actor.insert_cache_for_test(
                &TranslateRequestDto {
                    text: "Hello $5".to_owned(),
                    source_lang: "en".to_owned(),
                    target_lang: "vi".to_owned(),
                    model_id: None,
                    source_hint: None,
                    bypass_cache: false,
                },
                "Xin chao $5",
            );
        }
        assert_eq!(
            vn_translation_cache_lookup(eng, req.as_ptr(), u32_len(req.len()), &raw mut cached),
            VN_OK
        );
        let hit = take_owned_str(&mut cached);
        assert!(hit.contains(r#""fromCache":true"#) && hit.contains(r#""literalsPreserved":true"#));
        assert_eq!(vn_translation_engine_destroy(eng), VN_OK);
    }

    #[test]
    fn miri_safe_abi_v2_whatlang_detection_and_passthrough() {
        let en = b"This is a completely clear English sentence for reliable detection.";
        let (mut det, mut pt, mut json) = (
            VnOwnedBytes::empty(),
            VnOwnedBytes::empty(),
            VnOwnedBytes::empty(),
        );
        assert_eq!(
            vn_translation_lang_detect_v2(en.as_ptr(), u32_len(en.len()), &raw mut det),
            VN_OK
        );
        assert_eq!(take_owned_str(&mut det), "en");
        assert_eq!(
            vn_translation_lang_detect_for_passthrough_v2(
                en.as_ptr(),
                u32_len(en.len()),
                &raw mut pt
            ),
            VN_OK
        );
        assert_eq!(take_owned_str(&mut pt), "en");
        assert_eq!(
            vn_translation_lang_analyze_v2(en.as_ptr(), u32_len(en.len()), &raw mut json),
            VN_OK
        );
        let analyzed = take_owned_str(&mut json);
        assert!(analyzed.contains(r#""detectedLanguage":"en""#));
        assert!(analyzed.contains(r#""passthroughLanguage":"en""#));
        assert!(analyzed.contains(r#""confidence":0."#) || analyzed.contains(r#""confidence":1"#));
    }

    #[test]
    fn miri_safe_abi_v2_whatlang_short_mixed_and_error_guards() {
        let short = b"hi";
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_translation_lang_detect_v2(short.as_ptr(), u32_len(short.len()), &raw mut out),
            VN_OK
        );
        assert!(out.ptr.is_null() && out.len == 0);
        let bad_utf8 = [0xFFu8, 0xFEu8];
        assert_eq!(
            vn_translation_lang_detect_v2(bad_utf8.as_ptr(), 2, &raw mut out),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_translation_lang_detect_for_passthrough_v2(null(), 4, &raw mut out),
            VN_ERR_INVALID_ARG
        );
        assert_eq!(
            vn_translation_lang_analyze_v2(short.as_ptr(), 2, null_mut()),
            VN_ERR_INVALID_ARG
        );
        let mut valid = 0u8;
        let pair = VnUtf8PairReq {
            first_utf8: b"$10".as_ptr(),
            second_utf8: b"USD".as_ptr(),
            first_len: 3,
            second_len: 3,
        };
        assert_eq!(
            vn_currency_normalize_amount_v2(&raw const pair, &raw mut valid, null_mut()),
            VN_ERR_INVALID_ARG
        );
    }

    #[test]
    fn miri_safe_abi_v2_normalize_social_icons() {
        let sample =
            "Hi [😀](https://static.xx.fbcdn.net/images/emoji.php/v9/t1/1.5/16/1f600.png)!";
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_translation_structured_normalize_social_icons_v2(
                sample.as_ptr(),
                u32_len(sample.len()),
                &raw mut out
            ),
            VN_OK
        );
        assert_eq!(take_owned_str(&mut out), "Hi 😀!");
        assert_eq!(
            vn_translation_structured_normalize_social_icons_v2(null(), 0, &raw mut out),
            VN_OK
        );
        assert!(out.ptr.is_null() && out.len == 0);
        assert_eq!(
            vn_translation_structured_normalize_social_icons_v2(sample.as_ptr(), 2, null_mut()),
            VN_ERR_INVALID_ARG
        );
    }
}
