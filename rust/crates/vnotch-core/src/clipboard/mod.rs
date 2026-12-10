//! M08 Clipboard history, vault crypto, sensitive scan, SSRF drop, preview, archive & store.

pub mod archive;
pub mod blob;
pub mod categories;
pub mod classifier;
pub mod index;
pub mod jwt;
pub mod model;
pub mod presentation;
pub mod preview;
pub mod record_log;
pub mod selection;
pub mod sensitive;
pub mod ssrf;
pub mod store;
pub mod tray_ui;
pub mod vault;

pub use model::{
    ClipboardCapture, ClipboardContent, ClipboardEntry, ClipboardFile, ClipboardImportResult,
    ClipboardKind, ClipboardLabel, ClipboardPolicy, ClipboardSearchCard, ClipboardSearchPage,
    ClipboardUnlockResult, ClipboardUnlockStatus, EntryId, UtcTicks, prefix_utf16_chars,
};

#[cfg(test)]
mod proptests {
    use aes_gcm::{Aes256Gcm, KeyInit};
    use proptest::prelude::*;

    use super::archive::{ArchiveStepInput, validate_archive_extract_step};
    use super::blob::{
        build_public_blob_nonce_aad, compute_public_blob_geometry, open_vault_bytes,
        seal_vault_bytes, validate_encrypted_attachment_length, write_vnc1_stream,
    };
    use super::classifier::{classify_groups, detect_kind, try_extract_hex_color, try_parse_color};
    use super::index::fnv1a_64;
    use super::jwt::verify_jwt_segments;
    use super::model::{ClipboardCapture, EntryId, UtcTicks};
    use super::selection::{
        clamp_include_range, compute_scroll_speed, filter_ordered_indices, merge_optimistic_order,
    };
    use super::sensitive::{analyze, analyze_utf16};
    use super::ssrf::{
        is_blocked_device_path, is_local_import_path, is_public_ip_bytes, strip_html_fragment_tags,
    };
    use super::tray_ui::{category_overscroll, resolve_category_move};
    use super::vault::try_copy_passcode_digits;

    fn prop_cfg() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 2,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::with_cases(48)
        }
    }

    proptest! {
        #![proptest_config(prop_cfg())]

        #[test]
        fn prop_entry_id_and_ticks_roundtrip(bytes in any::<[u8; 16]>(), ticks in 0i64..=3_000_000_000_000_000_000i64) {
            let id = EntryId::from_bytes(bytes);
            let d = id.to_d_string();
            let n = id.to_n_string();
            prop_assert_eq!(EntryId::parse_str(&d), Some(id));
            prop_assert_eq!(EntryId::parse_str(&n), Some(id));
            let (lo, hi) = id.to_u64_pair();
            prop_assert_eq!(EntryId::from_u64_pair(lo, hi), id);

            let t = UtcTicks(ticks);
            let iso = t.to_iso_string();
            prop_assert_eq!(UtcTicks::parse_iso(&iso), Some(t));
        }

        #[test]
        fn prop_color_parsers_never_panic(s in "\\PC{0,64}", r in 0u8..=255, g in 0u8..=255, b in 0u8..=255, a in 0u8..=255) {
            let _ = try_parse_color(&s);
            let _ = try_extract_hex_color(&s);
            let hex = format!("#{r:02X}{g:02X}{b:02X}{a:02X}");
            let expected = (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            prop_assert_eq!(try_parse_color(&hex), Some(expected));
        }

        #[test]
        fn prop_sensitive_and_classifier_utf8_utf16_parity(
            text in "\\PC{0,128}",
            app in "[A-Za-z0-9_. ]{0,24}",
            exe in "[A-Za-z0-9_.:\\\\/]{0,32}",
        ) {
            let res8 = analyze(&text, &app, &exe);
            let t16: Vec<u16> = text.encode_utf16().collect();
            let a16: Vec<u16> = app.encode_utf16().collect();
            let e16: Vec<u16> = exe.encode_utf16().collect();
            let res16 = analyze_utf16(&t16, &a16, &e16);
            prop_assert_eq!(res8, res16);

            let cap = ClipboardCapture { text: text.clone(), ..ClipboardCapture::default() };
            let _ = detect_kind(&cap);
            let _ = classify_groups(&text);
            let _ = verify_jwt_segments(&text, &app, &exe);
        }

        #[test]
        fn prop_ssrf_and_device_paths_total(
            octets4 in any::<[u8; 4]>(),
            octets16 in any::<[u8; 16]>(),
            path in "\\PC{0,64}",
            html in "\\PC{0,128}",
        ) {
            let _ = is_public_ip_bytes(&octets4)?;
            let _ = is_public_ip_bytes(&octets16)?;
            let blocked = is_blocked_device_path(&path);
            if blocked {
                prop_assert!(!is_local_import_path(&path));
            }
            let stripped = strip_html_fragment_tags(&html);
            let _ = stripped.len();
        }

        #[test]
        fn prop_crypto_blob_and_vnc1_roundtrips_and_tamper(
            key in any::<[u8; 32]>(),
            plain in proptest::collection::vec(any::<u8>(), 0..2048),
            sid in any::<[u8; 12]>(),
            idx in 0u64..10_000,
        ) {
            let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| TestCaseError::fail(format!("{e}")))?;
            let sealed = seal_vault_bytes(&cipher, &plain).map_err(|e| TestCaseError::fail(format!("{e}")))?;
            let opened = open_vault_bytes(&cipher, &sealed).map_err(|e| TestCaseError::fail(format!("{e}")))?;
            prop_assert_eq!(opened.as_slice(), plain.as_slice());

            if !sealed.is_empty() {
                let mut tampered = sealed.clone();
                let last = tampered.len() - 1;
                tampered[last] ^= 0x42;
                prop_assert!(open_vault_bytes(&cipher, &tampered).is_err());
            }

            let mut vnc1 = Vec::new();
            let mut cursor = std::io::Cursor::new(&plain);
            write_vnc1_stream(&cipher, &mut cursor, plain.len() as u64, &mut vnc1)
                .map_err(|e| TestCaseError::fail(format!("{e}")))?;
            let plain_i64 = i64::try_from(plain.len()).map_err(|e| TestCaseError::fail(format!("{e}")))?;
            let vnc1_i64 = i64::try_from(vnc1.len()).map_err(|e| TestCaseError::fail(format!("{e}")))?;
            prop_assert!(validate_encrypted_attachment_length(plain_i64, vnc1_i64, 1_048_576));

            let (nonce, aad) = build_public_blob_nonce_aad(&sid, idx, 16, true);
            prop_assert_eq!(aad[32], 1);
            prop_assert_eq!(&nonce[..4], &sid[..4]);
            let _ = compute_public_blob_geometry(plain_i64);
        }

        #[test]
        fn prop_selection_tray_and_archive_invariants(
            count in 0i32..64,
            first in -10i32..80,
            last in -10i32..80,
            x in -50.0f64..500.0f64,
            width in 0.0f64..400.0f64,
            selected in proptest::collection::vec(-5i32..80, 0..32),
            pin in "[0-9A-Za-z]{0,10}",
            excess in -50.0f64..500.0f64,
            reduce in any::<bool>(),
        ) {
            let (s, e) = clamp_include_range(count, first, last);
            prop_assert!(s >= 0);
            prop_assert!(e < count);
            let _ = compute_scroll_speed(x, width);
            let ucount = usize::try_from(count).unwrap_or(0);
            let mut mask = vec![0u8; ucount];
            let mut out = vec![0i32; ucount];
            let n = filter_ordered_indices(&selected, ucount, &mut mask, &mut out);
            prop_assert!(n <= ucount);
            for w in out[..n].windows(2) {
                prop_assert!(w[0] < w[1]);
            }
            let merged_n = merge_optimistic_order(ucount, &selected, &mut mask, &mut out);
            prop_assert_eq!(merged_n, ucount);

            let mut digits = [0u8; 6];
            let valid_pin = try_copy_passcode_digits(&pin, &mut digits);
            prop_assert_eq!(valid_pin, pin.len() == 6 && pin.bytes().all(|b| b.is_ascii_digit()));

            let _ = category_overscroll(excess, reduce);
            let _ = resolve_category_move(0, 1, 5);
            let _ = fnv1a_64(pin.as_bytes());
            let _ = validate_archive_extract_step(ArchiveStepInput {
                entry_index: 0,
                max_entries: 10,
                declared_length: 10,
                accumulated_bytes: 0,
                max_total_bytes: 100,
                root_prefix: "C:\\dst\\",
                resolved_path: "C:\\dst\\a.txt",
            });
        }
    }
}
