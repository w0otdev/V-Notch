//! Pure safe M11 translation domain algorithms (`#![forbid(unsafe_code)]`).

pub mod cache;
pub mod chunking;
pub mod currency;
pub mod currency_decimal;
pub mod currency_rates;
pub mod date_integrity;
pub mod errors;
pub mod fact_scanner;
pub mod formatting;
pub mod languages;
pub mod meaning_integrity;
pub mod phrase_glossary;
pub mod policy;
pub mod prompts;
pub mod structured;
pub mod text_integrity;
pub mod unicode;

pub use cache::{
    CacheEligibilityInput, CacheInsertValue, CachedTranslation, TranslationCacheKey,
    TranslationLruCache, TranslationOptions, is_cache_entry_expired, should_cache_result,
};
pub use chunking::find_chunk_end;
pub use currency::{
    ParsedSelectedPrice, RateWindowInput, SUPPORTED_CURRENCY_CODES, convert_amount,
    currency_for_language, decimal_places, has_conflicting_currency, is_supported_currency,
    normalize_amount, resolve_currency_token, resolve_currency_token_owned,
    try_parse_selected_price, validate_rate_window,
};
pub use date_integrity::{
    ProtectedWeekdays, WeekdaySpan, describe_weekdays, extract_weekdays,
    is_supported_weekday_language, preserves_weekdays, protect_weekdays,
};
pub use fact_scanner::{
    FactSpan, IntegrityInspection, IntegrityScratch, extract_facts, find_shortcodes,
    has_letter_outside_shortcodes, inspect_integrity, inspect_integrity_with_scratch,
};
pub use formatting::{
    MAX_INPUT_CHARACTERS, fit_tokens_with_count, format_text, is_keyboard_mash,
    prefix_within_utf16_limit, prepare_input, sanitize_input,
};
pub use languages::{
    LanguageAnalysis, MIN_DETECTION_LETTERS, PASSTHROUGH_CONFIDENCE_THRESHOLD,
    SUPPORTED_LANGUAGE_CODES, analyze_language, detect_for_passthrough, detect_language,
    detect_unambiguous_script, english_name, has_at_least_letters, is_supported_language,
    normalize_language, split_passthrough_sentences,
};
pub use meaning_integrity::{
    build_meaning_instruction, english_statement_subject, is_clear_statement, preserves_statement,
    preserves_statement_and_subject,
};
pub use phrase_glossary::{GlossaryEntry, find_glossary_entry};
pub use policy::{
    BUILTIN_GGUF_CATALOG, BuiltinModelProfile, MAX_RUNTIME_NUPKG_BYTES, ModelAsset, NupkgAssetSpec,
    PromptKind, SelectionBounds, ShiftKeyEvent, ShiftTapPhase, ShiftTapState, VULKAN_ASSETS,
    VULKAN_NUPKG_PREFIXES, VULKAN_NUPKG_URL, can_send_unicode_input, extract_nupkg_assets,
    hardware_fits, is_allowed_model_download_uri, is_allowed_runtime_download_uri,
    is_combobox_class_name, is_edit_class_name, is_listbox_class_name, is_scintilla_class_name,
    is_split_gguf_file_name, is_valid_custom_model_id, is_valid_sha256_hex, normalize_app_name,
    parse_apps_joined, recommended_model_id, resolve_selection_range, selection_needs_sanitization,
    selection_valid_bounds, sha256_hex, validate_gguf_header,
};
pub use prompts::{
    ContextShape, JsonBoundaryState, OutputBudgetInput, PromptBuildParams,
    SPECIALIST_STOP_SEQUENCES, build_specialist_prompt, build_summary_input_json,
    build_summary_instruction, compute_output_budget, compute_trim_stop_sequence_end,
    escape_json_html, format_translation_preview, glossary_hint, is_hunyuan_language,
    is_hunyuan_supported, qwen_try_read_output, read_json_string_prefix, requires_new_context,
    sanitize_control_tokens, split_summary_chunks, summarize_with_loops, summary_try_read_output,
};
pub use structured::{
    contains_emoji, has_markdown, is_only_icons, is_social_icon, normalize_social_icons,
    source_structured_signature, structured_signature, verify_structured_translation,
};
pub use text_integrity::{ProtectedText, clean_text, has_unresolved_placeholder, protect_literals};

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use proptest::prelude::*;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::VnCoreError;

    #[test]
    fn currency_convert_away_from_zero() {
        assert_eq!(
            convert_amount("100", "25432.505", "VND").as_deref(),
            Some("2543251")
        );
        assert_eq!(
            convert_amount("10.00", "1.2345", "USD").as_deref(),
            Some("12.35")
        );
        assert_eq!(
            convert_amount("1", "1.2345", "KWD").as_deref(),
            Some("1.235")
        );
    }

    #[test]
    fn cache_lru_evicts_oldest() {
        let mut cache = TranslationLruCache::new(2, 30);
        let k1 = TranslationCacheKey {
            model_id: "m".into(),
            source_language: "en".into(),
            target_language: "vi".into(),
            text: "one".into(),
        };
        let k2 = TranslationCacheKey {
            text: "two".into(),
            ..k1.clone()
        };
        let k3 = TranslationCacheKey {
            text: "three".into(),
            ..k1.clone()
        };
        let val = |s: &str| CacheInsertValue {
            translated_text: s.into(),
            detected_language: None,
        };
        cache.insert(k1.clone(), val("một"), 100);
        cache.insert(k2.clone(), val("hai"), 100);
        assert!(cache.get(&k1, 200).is_some());
        cache.insert(k3.clone(), val("ba"), 200);
        assert!(cache.get(&k2, 300).is_none());
        assert!(cache.get(&k1, 300).is_some());
        assert!(cache.get(&k3, 300).is_some());
    }

    #[test]
    fn nupkg_extract_and_sha256_bounds() {
        let payload = b"fake-dll-bytes";
        let digest = sha256_hex(payload);

        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            zw.start_file("LLamaSharpRuntimes/win-x64/native/vulkan/llama.dll", opts)
                .unwrap();
            zw.write_all(payload).unwrap();
            zw.finish().unwrap();
        }
        buf.set_position(0);

        let spec = [NupkgAssetSpec {
            name: "llama.dll",
            sha256_hex: &digest,
        }];
        let extracted =
            extract_nupkg_assets(buf.clone(), &VULKAN_NUPKG_PREFIXES, &spec, 1024).unwrap();
        assert_eq!(
            extracted.get("llama.dll").map(Vec::as_slice),
            Some(payload.as_slice())
        );

        let too_small = extract_nupkg_assets(buf.clone(), &VULKAN_NUPKG_PREFIXES, &spec, 4);
        assert!(matches!(too_small, Err(VnCoreError::LimitExceeded(_))));

        let bad_hash = [NupkgAssetSpec {
            name: "llama.dll",
            sha256_hex: &"0".repeat(64),
        }];
        let unauthorized = extract_nupkg_assets(buf, &VULKAN_NUPKG_PREFIXES, &bad_hash, 1024);
        assert!(matches!(unauthorized, Err(VnCoreError::Unauthorized(_))));
    }

    #[test]
    fn summarize_single_pass_and_no_selection() {
        assert_eq!(
            summarize_with_loops("   ", |_| true, |_| Ok("x".to_owned())),
            Err(VnCoreError::Failure(
                "translation.summaryNoSelection".to_owned()
            ))
        );
        let mut calls = 0_usize;
        let single = summarize_with_loops(
            "Short sentence.",
            |s| s.len() <= 32,
            |s| {
                calls += 1;
                Ok(format!(" sum({s}) "))
            },
        );
        assert_eq!(single.as_deref(), Ok("sum(Short sentence.)"));
        assert_eq!(calls, 1);
        assert!(build_summary_input_json("<|im_start|>").contains("\\u003c"));
        assert_eq!(
            summary_try_read_output(r#"{"summary":"  Concise note.  "}"#).as_deref(),
            Some("Concise note.")
        );
        assert_eq!(
            summary_try_read_output(r#"{"summary":"a","extra":1}"#),
            None
        );
    }

    #[test]
    fn summarize_multi_round_recursive_and_non_convergent() {
        let long_doc =
            "Alpha sentence one. Beta sentence two. Gamma sentence three. Delta sentence four.";
        let mut round_calls = Vec::new();
        let multi = summarize_with_loops(
            long_doc,
            |s| s.len() <= 24,
            |s| {
                round_calls.push(s.to_owned());
                if s.contains("\n\n") {
                    Ok("FINAL".to_owned())
                } else {
                    Ok(s.chars().take(3).collect())
                }
            },
        );
        assert_eq!(multi.as_deref(), Ok("FINAL"));
        assert!(round_calls.len() >= 4);
        let non_conv = summarize_with_loops(long_doc, |s| s.len() <= 24, |s| Ok(s.to_owned()));
        assert_eq!(
            non_conv,
            Err(VnCoreError::Failure("translation.summaryFailed".to_owned()))
        );
    }

    #[test]
    fn preview_json_prefix_unescapes_and_strips_partial_markers() {
        let lits = vec![("__VNT_LIT0__".to_owned(), "$99".to_owned())];
        assert_eq!(
            format_translation_preview(
                r#"{"translation": "Pay __VNT_LIT0__ today __VN"#,
                true,
                &lits
            ),
            "Pay $99 today "
        );
        assert_eq!(
            format_translation_preview(r#"{"translation": "Hi \uD83D\uDE00\uD83D"#, true, &[]),
            "Hi 😀"
        );
        assert_eq!(
            format_translation_preview("Hello world<end_of_turn", false, &[]),
            "Hello world"
        );
        // Multi-byte UTF-8 after `\` and `+`-prefixed `\u` hex must never panic or decode.
        assert_eq!(read_json_string_prefix(r#"{"translation":"\é""#), "");
        assert_eq!(read_json_string_prefix(r#"{"translation":"hi\ệ"#), "");
        assert_eq!(
            read_json_string_prefix(r#"{"translation":"ok\u+123""#),
            "ok"
        );
        assert_eq!(
            read_json_string_prefix(r#"{"translation":"ok\uD83D\u+E00""#),
            "ok"
        );
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
        if cfg!(miri) {
            ProptestConfig {
                cases: 16,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        } else {
            ProptestConfig {
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn fact_scanner_never_panics_and_bounds_are_valid(s in "\\PC{0,128}") {
            let mut spans = Vec::new();
            extract_facts(&s, &mut spans);
            let mut prev_end = 0;
            for span in spans {
                prop_assert!(span.offset >= prev_end);
                prop_assert!(span.offset + span.length <= s.len());
                prop_assert!(span.trimmed_length <= span.length);
                prop_assert!(s.is_char_boundary(span.offset));
                prop_assert!(s.is_char_boundary(span.offset + span.length));
                prop_assert!(s.is_char_boundary(span.offset + span.trimmed_length));
                prev_end = span.offset + span.length;
            }
        }

        #[test]
        fn json_boundary_and_parser_never_panic(chunks in proptest::collection::vec("\\PC{0,32}", 0..8)) {
            let mut state = JsonBoundaryState::default();
            let mut joined = String::new();
            for chunk in &chunks {
                joined.push_str(chunk);
                let _ = state.append(chunk);
            }
            let _ = qwen_try_read_output(&joined);
            let _ = summary_try_read_output(&joined);
            let _ = read_json_string_prefix(&joined);
            let prefixed = format!(r#"{{"translation":"{joined}"#);
            let _ = read_json_string_prefix(&prefixed);
            let _ = format_translation_preview(&joined, true, &[]);
            let _ = format_translation_preview(&joined, false, &[]);
            let _ = compute_trim_stop_sequence_end(&joined);
        }

        #[test]
        fn currency_parsers_and_formatting_never_panic(s in "\\PC{0,96}") {
            let _ = try_parse_selected_price(&s, "en", "USD", "");
            let _ = has_conflicting_currency(&s, "auto", "");
            let _ = normalize_amount(&s, "USD");
            let _ = format_text(&s);
            let sanitized = sanitize_input(&s);
            let has_nul = sanitized.contains('\0');
            let has_obj = sanitized.contains('\u{FFFC}');
            prop_assert!(!has_nul);
            prop_assert!(!has_obj);
        }

        #[test]
        fn weekday_and_chunking_are_in_bounds(
            s in "\\PC{0,96}",
            budget in 0usize..32,
            begin in 0usize..16,
        ) {
            let mut days = Vec::new();
            extract_weekdays(&s, "en", true, &mut days);
            for d in days {
                prop_assert!(d.index + d.length <= s.len());
                prop_assert!((0..7).contains(&d.day));
            }
            let toks: Vec<&str> = s.split_whitespace().collect();
            let end = find_chunk_end(&toks, begin, budget);
            if begin >= toks.len() || budget == 0 {
                prop_assert_eq!(end, begin);
            } else {
                prop_assert!(end > begin && end <= toks.len() && end - begin <= budget);
            }
        }
    }
}

pub mod custom_manifest;
