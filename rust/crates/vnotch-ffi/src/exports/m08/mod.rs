//! M08 Clipboard FFI exports (ABI 2.2 coarse UTF-8/POD API + frozen ABI 2.1 shims).

#[cfg(feature = "legacy-shims")]
mod legacy;
mod pods;
mod store_abi;

#[cfg(feature = "legacy-shims")]
pub use legacy::*;
pub use pods::*;
pub use store_abi::*;

#[cfg(test)]
mod tests {
    use std::ptr::{null, null_mut};

    use crate::abi::VnStatus;

    use super::*;

    #[test]
    fn abi_v2_selection_eval_and_null_guards_under_miri() {
        let mut sel_resp = VnClipboardSelectionResp::default();
        assert_eq!(
            vn_clipboard_selection_eval(null(), &raw mut sel_resp),
            VnStatus::InvalidArg as i32
        );
        let sel_req = make_selection_req(0, 10, -2, 15);
        assert_eq!(
            vn_clipboard_selection_eval(&raw const sel_req, &raw mut sel_resp),
            VnStatus::Ok as i32
        );
        assert_eq!((sel_resp.start_or_first, sel_resp.end_or_last), (0, 9));
    }

    fn make_selection_req(op: u32, count: i32, first: i32, last: i32) -> VnClipboardSelectionReq {
        VnClipboardSelectionReq {
            op,
            item_count: count,
            first_or_anchor: first,
            last_or_index: last,
            ref_index: 0,
            flags: 0,
            x: 0.0,
            width: 0.0,
            margin_left: 0.0,
            margin_right: 0.0,
            origin_x: 0.0,
            origin_y: 0.0,
            container_height: 0.0,
            scroll_offset: 0.0,
            rect_left: 0.0,
            rect_top: 0.0,
            rect_right: 0.0,
            rect_bottom: 0.0,
            row_top: 0.0,
            row_bottom: 0.0,
            indices_ptr: null(),
            indices_len: 0,
            _pad: 0,
            out_indices_ptr: null_mut(),
            out_indices_cap: 0,
            _pad2: 0,
        }
    }

    #[test]
    fn abi_v2_tray_eval_under_miri() {
        let ext = b"rs";
        let tray_req = VnClipboardTrayReq {
            op: 2,
            desired_count: 0,
            existing_count: 0,
            file_count: 1,
            desired_to_existing_ptr: null(),
            out_survivor_mask_ptr: null_mut(),
            now_utc_ticks: 639_000_005_000_000_000,
            copied_utc_ticks: 639_000_000_000_000_000,
            byte_size: 2048,
            primary_ext_utf8: ext.as_ptr(),
            primary_ext_len: 2,
            kind: 1,
        };
        let mut tray_resp = VnClipboardTrayResp::default();
        assert_eq!(
            vn_clipboard_tray_eval(&raw const tray_req, &raw mut tray_resp),
            VnStatus::Ok as i32
        );
        assert_eq!((tray_resp.size_unit, tray_resp.tag_len), (1, 2));
    }

    #[test]
    fn abi_v2_reorder_and_scroll_eval_under_miri() {
        let re_req = VnClipboardCategoryReorderReq {
            op: 1,
            count: 5,
            source_index: 1,
            before_or_item_index: 4,
            ..VnClipboardCategoryReorderReq::default()
        };
        let mut re_resp = VnClipboardCategoryReorderResp::default();
        assert_eq!(
            vn_clipboard_category_reorder_eval(&raw const re_req, &raw mut re_resp),
            VnStatus::Ok as i32
        );
        assert_eq!((re_resp.destination_index, re_resp.changed), (3, 1));
        let sc_req = VnClipboardScrollReq {
            op: 1,
            reduce_motion: 0,
            x_or_excess_or_target: 100.0,
            ..VnClipboardScrollReq::default()
        };
        let mut sc_resp = VnClipboardScrollResp::default();
        assert_eq!(
            vn_clipboard_scroll_eval(&raw const sc_req, &raw mut sc_resp),
            VnStatus::Ok as i32
        );
        assert!(sc_resp.next_offset_or_speed < 0.0 && sc_resp.next_offset_or_speed >= -20.0);
    }

    #[test]
    fn abi_v2_store_invalid_handles_and_null_reqs_under_miri() {
        let mut h = 0i64;
        assert_eq!(
            vn_clipboard_store_open(0, null(), &raw mut h),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_clipboard_store_close(999_999),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_clipboard_store_lock(999_999, 0),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_clipboard_store_prune(999_999, 0, 0),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn abi_v2_tray_icons_exports_work_under_miri() {
        let (mut kind, mut matched) = (0i32, 0u8);
        let req = VnTraySourceMatchReq {
            app_utf8: b"Figma".as_ptr(),
            exe_utf8: b"".as_ptr(),
            app_len: 5,
            exe_len: 0,
        };
        assert_eq!(
            vn_tray_icons_match_source_v2(&raw const req, &raw mut kind, &raw mut matched),
            0
        );
        assert_eq!((matched, kind), (1, 6));

        assert_eq!(
            vn_tray_icons_match_extension_v2(b".pdf".as_ptr(), 4, &raw mut kind, &raw mut matched),
            0
        );
        assert_eq!((matched, kind), (1, 9));

        assert_eq!(vn_tray_icons_for_clipboard_kind_v2(4, &raw mut kind), 0);
        assert_eq!(kind, 5);

        let sec_req = VnTrayColorSectorReq {
            cx: 10.0,
            cy: 20.0,
            radius: 5.0,
            index: 0,
            count: 4,
        };
        let mut pts = VnTrayColorSectorOut::default();
        assert_eq!(
            vn_tray_icons_compute_color_sector_v2(&raw const sec_req, &raw mut pts),
            0
        );
        assert!((pts.x1 - 15.0).abs() < 1e-12 && (pts.y2 - 25.0).abs() < 1e-12);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_shims_index_hash_and_selection_under_miri() {
        let mut idx_h = 0i64;
        assert_eq!(vn_clipboard_index_create(&raw mut idx_h), 0);
        let fp: Vec<u16> = "fp-1".encode_utf16().collect();
        assert_eq!(
            vn_clipboard_index_put(idx_h, 1, 2, -1, fp.as_ptr(), 4, 100, 0),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_clipboard_index_put(idx_h, 1, 2, 7, fp.as_ptr(), 4, 100, 0),
            0
        );
        let mut slot = -1i32;
        assert_eq!(vn_clipboard_index_find(idx_h, 1, 2, &raw mut slot), 0);
        assert_eq!(slot, 7);
        assert_eq!(vn_clipboard_index_close(idx_h), 0);

        let mut hash_h = 0i64;
        assert_eq!(vn_clipboard_hash_create(&raw mut hash_h), 0);
        assert_eq!(vn_clipboard_hash_append(hash_h, b"abc".as_ptr(), 3), 0);
        let mut digest = [0u8; 32];
        assert_eq!(vn_clipboard_hash_finish(hash_h, digest.as_mut_ptr(), 32), 0);
        assert_eq!(digest[0], 0xBA);
        assert_eq!(vn_clipboard_hash_close(hash_h), 0);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_utf16_hash_matches_utf8_bytes_under_miri() {
        let mut utf16_h = 0i64;
        assert_eq!(vn_clipboard_hash_create(&raw mut utf16_h), 0);
        let txt: Vec<u16> = "hi".encode_utf16().collect();
        assert_eq!(
            vn_clipboard_hash_append_utf16(utf16_h, txt.as_ptr(), 2, 1),
            0
        );
        let mut framed_u8_digest = [0u8; 32];
        assert_eq!(
            vn_clipboard_hash_finish(utf16_h, framed_u8_digest.as_mut_ptr(), 32),
            0
        );
        let mut expected_bytes = Vec::from(2i32.to_le_bytes());
        expected_bytes.extend_from_slice(b"hi");
        let mut expected_digest = [0u8; 32];
        let exp_len = i32::try_from(expected_bytes.len()).unwrap_or(0);
        assert_eq!(
            vn_clipboard_hash_bytes(
                expected_bytes.as_ptr(),
                exp_len,
                expected_digest.as_mut_ptr(),
                32
            ),
            0
        );
        assert_eq!(framed_u8_digest, expected_digest);
        assert_eq!(vn_clipboard_hash_close(utf16_h), 0);
    }

    #[cfg(feature = "legacy-shims")]
    fn empty_legacy_search_entry() -> LegacySearchEntry {
        let zero = LegacySearchSlice {
            offset: 0,
            length: 0,
        };
        LegacySearchEntry {
            title: zero,
            preview: zero,
            source: zero,
            full_text: LegacySearchSlice {
                offset: 0,
                length: -1,
            },
            group_start: 0,
            group_count: 0,
            kind: 0,
            personal: 0,
            archived: 0,
            pinned: 0,
            sensitive: 0,
        }
    }

    fn zero_tray_req() -> VnClipboardTrayReq {
        VnClipboardTrayReq {
            op: 0,
            desired_count: 0,
            existing_count: 0,
            file_count: 0,
            desired_to_existing_ptr: null(),
            out_survivor_mask_ptr: null_mut(),
            now_utc_ticks: 0,
            copied_utc_ticks: 0,
            byte_size: 0,
            primary_ext_utf8: null(),
            primary_ext_len: 0,
            kind: 0,
        }
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_filter_deferred_under_miri() {
        let e = empty_legacy_search_entry();
        let mut sens = e;
        sens.sensitive = 1;
        let rows = [e, sens];
        let mut matches = [0u8; 2];
        let q: Vec<u16> = "needle".encode_utf16().collect();
        let cat: Vec<u16> = "All".encode_utf16().collect();
        let rc = vn_clipboard_store_filter_entries_batch(
            rows.as_ptr(),
            2,
            null(),
            0,
            null(),
            0,
            null(),
            0,
            q.as_ptr(),
            6,
            cat.as_ptr(),
            3,
            0,
            matches.as_mut_ptr(),
            2,
        );
        assert_eq!(rc, 0);
        assert_eq!(matches, [2, 0]);
    }

    #[test]
    fn abi_v2_tray_alignment_and_negative_guards_under_miri() {
        let unaligned_i32 = [0u8; 16];
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "Intentional misaligned test pointer to verify FFI alignment guard"
        )]
        let unaligned_ptr = unaligned_i32[1..].as_ptr().cast::<i32>();
        let tray_bad_align = VnClipboardTrayReq {
            desired_count: 1,
            existing_count: 1,
            desired_to_existing_ptr: unaligned_ptr,
            ..zero_tray_req()
        };
        let mut tray_resp = VnClipboardTrayResp::default();
        assert_eq!(
            vn_clipboard_tray_eval(&raw const tray_bad_align, &raw mut tray_resp),
            VnStatus::InvalidArg as i32
        );
        let tray_neg = VnClipboardTrayReq {
            desired_count: -1,
            ..zero_tray_req()
        };
        assert_eq!(
            vn_clipboard_tray_eval(&raw const tray_neg, &raw mut tray_resp),
            VnStatus::InvalidArg as i32
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_drop_and_http_guards() {
        use crate::sys::m08::store_host::{ClipboardStoreHost, DropResolveInput};
        use vnotch_core::VnCoreError;
        use vnotch_core::clipboard::model::{ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_drop_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let host =
            ClipboardStoreHost::open(root.clone(), ClipboardPolicy::default(), false, 0).unwrap();
        let dis_drop = DropResolveInput {
            html: Some("SourceURL:https://example.com/page/\r\n<img src=\"img/pic&amp;1.png\">"),
            allow_network: true,
            ..empty_drop_input()
        };
        assert!(matches!(
            host.drop_resolve_capture(&dis_drop),
            Err(VnCoreError::Unauthorized(_))
        ));
        let bad_drop = DropResolveInput {
            file_paths: vec![r"C:\ok.txt".to_owned(), r"\\server\share\x.txt".to_owned()],
            ..empty_drop_input()
        };
        assert!(matches!(
            host.drop_resolve_capture(&bad_drop),
            Err(VnCoreError::InvalidArg(_))
        ));
        let fetcher = crate::sys::m08::http::M08HttpFetcher::new().unwrap();
        let (_tx, mut rx) = tokio::sync::watch::channel(false);
        assert!(matches!(
            fetcher.fetch_bounded("https://user:pass@example.com/a.png", 1024, &mut rx),
            Err(VnCoreError::InvalidArg(_))
        ));
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_export_image_and_set_groups() {
        use crate::sys::m08::store_host::{AbiUpdateRequest, ClipboardStoreHost, DropResolveInput};
        use vnotch_core::clipboard::model::{ClipboardEntry, ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_exp_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let host =
            ClipboardStoreHost::open(root.clone(), ClipboardPolicy::default(), false, 0).unwrap();
        let bgra_drop = DropResolveInput {
            raw_image_bytes: &[255, 0, 0, 255, 0, 255, 0, 255],
            raw_width: 2,
            raw_height: 1,
            raw_stride: 8,
            ..empty_drop_input()
        };
        let capture = host.drop_resolve_capture(&bgra_drop).unwrap();
        let imported = host.capture(capture, true).unwrap().entry.unwrap();
        let exported = host.export_batch(0, &[imported.id], &[]).unwrap();
        assert!(exported.len() == 1 && exported[0].ends_with("Image.png"));
        assert!(std::path::Path::new(&exported[0]).is_file());
        let _ = host.export_batch(1, &[], &exported).unwrap();

        let grp_payload = postcard::to_allocvec(&vec!["Work".to_owned()]).unwrap();
        let bytes = host
            .update_abi(AbiUpdateRequest {
                op: 2,
                id: imported.id,
                flag: false,
                payload: grp_payload,
            })
            .unwrap();
        let updated: Option<ClipboardEntry> = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(updated.unwrap().groups, vec!["Work".to_owned()]);
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_hash_finish_resets_reusable_handle() {
        use sha2::{Digest, Sha256};
        let mut h = 0i64;
        assert_eq!(vn_clipboard_hash_create(&raw mut h), 0);
        let msg1 = b"abc";
        assert_eq!(vn_clipboard_hash_append(h, msg1.as_ptr(), 3), 0);
        let mut d1 = [0u8; 32];
        assert_eq!(vn_clipboard_hash_finish(h, d1.as_mut_ptr(), 32), 0);
        assert_eq!(d1.as_slice(), Sha256::digest(msg1).as_slice());

        let msg2 = b"def";
        assert_eq!(vn_clipboard_hash_append(h, msg2.as_ptr(), 3), 0);
        let mut d2 = [0u8; 32];
        assert_eq!(vn_clipboard_hash_finish(h, d2.as_mut_ptr(), 32), 0);
        assert_eq!(d2.as_slice(), Sha256::digest(msg2).as_slice());
        assert_eq!(vn_clipboard_hash_close(h), 0);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_directory_scan_rejects_null_out_pointers_without_leak() {
        let root: Vec<u16> = r"C:\".encode_utf16().collect();
        let mut h = 0i64;
        let mut rows = null();
        let mut count = 0i32;
        let mut text = null();
        let rc = vn_clipboard_directory_scan(
            root.as_ptr(),
            i32::try_from(root.len()).unwrap(),
            null(),
            0,
            10,
            &raw mut h,
            &raw mut rows,
            &raw mut count,
            &raw mut text,
            null_mut(),
        );
        assert_eq!(rc, VnStatus::InvalidArg as i32);
        assert_eq!(h, 0);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_export_dir_release_and_personal_lock_cleanup() {
        use crate::sys::m08::store_host::ClipboardStoreHost;
        use vnotch_core::clipboard::model::{ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_dir_exp_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let src_dir = root.join("src_folder");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(src_dir.join("hello.txt"), b"dir payload").unwrap();
        let host =
            ClipboardStoreHost::open(root.clone(), ClipboardPolicy::default(), false, 0).unwrap();
        let pub_id = capture_file_entry(&host, &src_dir, None);
        let pub_out = host.export_batch(0, &[pub_id], &[]).unwrap();
        assert!(std::path::Path::new(&pub_out[0]).is_dir() && host.active_lease_count() == 1);
        let _ = host.export_batch(1, &[], &pub_out).unwrap();
        assert!(std::path::Path::new(&pub_out[0]).is_dir() && host.active_lease_count() == 0);
        let pub_out2 = host.export_batch(0, &[pub_id], &[]).unwrap();
        assert!(std::path::Path::new(&pub_out2[0]).is_dir() && host.active_lease_count() == 1);

        assert!(host.unlock("123456", true).unwrap().succeeded());
        let p_id = capture_file_entry(&host, &src_dir, Some("Personal"));
        let p_out = host.export_batch(0, &[p_id], &[]).unwrap();
        assert!(std::path::Path::new(&p_out[0]).is_dir() && host.active_lease_count() == 2);
        host.lock(false).unwrap();
        assert!(!std::path::Path::new(&p_out[0]).exists());
        assert!(!root.join("exports").join("personal").exists());
        assert!(std::path::Path::new(&pub_out2[0]).is_dir() && host.active_lease_count() == 1);
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn setup_colliding_personal_export(
        root: &std::path::Path,
    ) -> (crate::sys::m08::store_host::ClipboardStoreHost, Vec<String>) {
        use vnotch_core::clipboard::model::{ClipboardCapture, ClipboardPolicy};

        let (s1, s2, s3) = (root.join("s1"), root.join("s2"), root.join("s3"));
        for (idx, d) in [&s1, &s2, &s3].into_iter().enumerate() {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("doc.txt"), format!("p{idx}")).unwrap();
        }
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.to_path_buf(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        assert!(host.unlock("123456", true).unwrap().succeeded());
        let cap = ClipboardCapture {
            file_paths: vec![
                s1.join("doc.txt").to_string_lossy().into_owned(),
                s2.join("doc.txt").to_string_lossy().into_owned(),
                s3.join("doc.txt").to_string_lossy().into_owned(),
            ],
            target_category: Some("Personal".to_owned()),
            ..ClipboardCapture::default()
        };
        let entry = host.capture(cap, true).unwrap().entry.unwrap();
        let out = host.export_batch(0, &[entry.id], &[]).unwrap();
        (host, out)
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_collisions_and_private_delete_on_close() {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;
        use vnotch_core::clipboard::model::EntryId;

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_priv_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let (host, out) = setup_colliding_personal_export(&root);
        assert_eq!(out.len(), 3);
        assert!(out[1].ends_with("doc (2).txt") && out[2].ends_with("doc (3).txt"));

        let mut ext = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1 | 4)
            .open(&out[0])
            .unwrap();
        assert!(
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&out[0])
                .is_err()
        );
        let _ = host.export_batch(1, &[], &out).unwrap();
        let mut body = String::new();
        ext.read_to_string(&mut body).unwrap();
        assert_eq!(body, "p0");
        drop(ext);
        assert!(!std::path::Path::new(&out[0]).exists());
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn abi_v2_set_policy_toggles_network_artwork() {
        use vnotch_core::clipboard::model::EntryId;
        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_pol_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let r_str = root.to_string_lossy().into_owned();
        let open_req = VnClipboardOpenReq {
            root_utf8: r_str.as_ptr(),
            root_len: u32::try_from(r_str.len()).unwrap_or(0),
            _pad: 0,
            policy: VnClipboardPolicyPod::default(),
        };
        let mut handle = 0i64;
        assert_eq!(
            vn_clipboard_store_open(0, &raw const open_req, &raw mut handle),
            0
        );
        let next_pol = VnClipboardPolicyPod {
            allow_network_artwork: 1,
            ..VnClipboardPolicyPod::default()
        };
        assert_eq!(
            vn_clipboard_store_set_policy(handle, &raw const next_pol),
            0
        );
        assert_eq!(vn_clipboard_store_close(handle), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn open_exported_single_file(
        root: &std::path::Path,
    ) -> (crate::sys::m08::store_host::ClipboardStoreHost, Vec<String>) {
        use vnotch_core::clipboard::model::{ClipboardCapture, ClipboardPolicy};

        let src = root.join("source.txt");
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(&src, b"keep clipboard data").unwrap();
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.to_path_buf(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        let cap = ClipboardCapture {
            file_paths: vec![src.to_string_lossy().into_owned()],
            ..ClipboardCapture::default()
        };
        let entry = host.capture(cap, true).unwrap().entry.unwrap();
        let exported = host.export_batch(0, &[entry.id], &[]).unwrap();
        (host, exported)
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_keep_export_paths_replaces_retained_set_and_prune_clears() {
        use vnotch_core::clipboard::model::EntryId;

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_keep_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let (host, exported) = open_exported_single_file(&root);
        assert_eq!(host.active_lease_count(), 1);
        let bad_personal = root
            .join("exports")
            .join("personal")
            .join(EntryId::new_random().unwrap().to_n_string())
            .join("missing.txt")
            .to_string_lossy()
            .into_owned();
        assert!(
            host.export_batch(2, &[], &[exported[0].clone(), bad_personal])
                .is_err()
        );
        assert_eq!(host.active_lease_count(), 1);
        let _ = host.export_batch(2, &[], &exported).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        let _ = host.export_batch(2, &[], &[]).unwrap();
        assert_eq!(host.active_lease_count(), 0);
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_traversal_zip_file(src_file: &std::path::Path, dest: &std::path::Path) {
        use vnotch_core::clipboard::archive::{ScannedEntry, pack_directory_entries};
        let entries = vec![
            ScannedEntry {
                path: src_file.to_path_buf(),
                relative_name: "valid.txt".to_owned(),
                is_dir: false,
                size: 2,
                modified_unix_secs: 1_780_000_000,
            },
            ScannedEntry {
                path: src_file.to_path_buf(),
                relative_name: "../escaped.txt".to_owned(),
                is_dir: false,
                size: 2,
                modified_unix_secs: 1_780_000_000,
            },
        ];
        let mut raw_zip = Vec::new();
        pack_directory_entries(&entries, &mut raw_zip, 4096).unwrap();
        std::fs::write(dest, &raw_zip).unwrap();
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_zip_traversal_cleans_partial_export_dir() {
        use vnotch_core::clipboard::model::{ClipboardCapture, ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_zipt_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let src_dir = root.join("folder");
        std::fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("orig.txt");
        std::fs::write(&src_file, b"ok").unwrap();
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.clone(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        let cap = ClipboardCapture {
            file_paths: vec![src_dir.to_string_lossy().into_owned()],
            ..ClipboardCapture::default()
        };
        let e = host.capture(cap, true).unwrap().entry.unwrap();
        let att = root.join("items").join(e.id.to_n_string()).join("0.zip");
        write_traversal_zip_file(&src_file, &att);
        assert!(host.export_batch(0, &[e.id], &[]).is_err());
        assert_eq!(
            std::fs::read_dir(root.join("exports").join("public"))
                .unwrap()
                .count(),
            0
        );
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_drop_file_short_circuits_and_text_gates_html_img() {
        use crate::sys::m08::store_host::{ClipboardStoreHost, DropResolveInput};
        use vnotch_core::clipboard::model::{ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_drop_gate_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let host =
            ClipboardStoreHost::open(root.clone(), ClipboardPolicy::default(), true, 0).unwrap();
        let file_drop = DropResolveInput {
            file_paths: vec![r"C:\local\sample.txt".to_owned()],
            image_url: Some("https://127.0.0.1/blocked.png"),
            allow_network: true,
            ..empty_drop_input()
        };
        let file_cap = host.drop_resolve_capture(&file_drop).unwrap();
        assert!(file_cap.file_paths.len() == 1 && file_cap.image_png.is_none());

        let text_html = DropResolveInput {
            text: Some("plain non-url caption"),
            html: Some("SourceURL:https://example.com/\r\n<img src=\"http://127.0.0.1/bad.png\">"),
            allow_network: false,
            ..empty_drop_input()
        };
        let text_cap = host.drop_resolve_capture(&text_html).unwrap();
        assert!(text_cap.image_png.is_none() && text_cap.text == "plain non-url caption");
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_stream_copy_rejects_invalid_handle_value_without_os_deref() {
        unsafe extern "system" fn noop_read(_ctx: isize, _buf: *mut u8, _cap: i32) -> i32 {
            0
        }
        unsafe extern "system" fn noop_write(_ctx: isize, _buf: *const u8, _len: i32) -> i32 {
            0
        }
        let mut written = -1i64;
        let mut err = 0i32;
        let rc_src = legacy::vn_clipboard_stream_copy(
            -1,
            0,
            None,
            Some(noop_write),
            0,
            1024,
            &raw mut written,
            &raw mut err,
        );
        assert_eq!(rc_src, VnStatus::Fail as i32);
        assert_eq!(err, 6);
        assert_eq!(written, 0);

        let mut err_dst = 0i32;
        let rc_dst = legacy::vn_clipboard_stream_copy(
            0,
            -1,
            Some(noop_read),
            None,
            0,
            1024,
            &raw mut written,
            &raw mut err_dst,
        );
        assert_eq!(rc_dst, VnStatus::Fail as i32);
        assert_eq!(err_dst, 6);
    }

    fn empty_drop_input<'a>() -> crate::sys::m08::store_host::DropResolveInput<'a> {
        crate::sys::m08::store_host::DropResolveInput {
            text: None,
            html: None,
            download_url: None,
            uri_list: None,
            image_url: None,
            raw_image_bytes: &[],
            raw_width: 0,
            raw_height: 0,
            raw_stride: 0,
            file_paths: Vec::new(),
            allow_network: false,
        }
    }

    fn capture_file_entry(
        host: &crate::sys::m08::store_host::ClipboardStoreHost,
        path: &std::path::Path,
        target: Option<&str>,
    ) -> vnotch_core::clipboard::model::EntryId {
        use vnotch_core::clipboard::model::ClipboardCapture;
        host.capture(
            ClipboardCapture {
                file_paths: vec![path.to_string_lossy().into_owned()],
                target_category: target.map(str::to_owned),
                ..ClipboardCapture::default()
            },
            true,
        )
        .unwrap()
        .entry
        .unwrap()
        .id
    }

    fn setup_pub_and_personal_exports(
        root: &std::path::Path,
    ) -> (
        crate::sys::m08::store_host::ClipboardStoreHost,
        vnotch_core::clipboard::model::EntryId,
        vnotch_core::clipboard::model::EntryId,
    ) {
        use vnotch_core::clipboard::model::ClipboardPolicy;

        std::fs::create_dir_all(root).unwrap();
        let (pub_src, priv_src) = (root.join("pub.txt"), root.join("priv.txt"));
        std::fs::write(&pub_src, b"public").unwrap();
        std::fs::write(&priv_src, b"private").unwrap();
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.to_path_buf(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        assert!(host.unlock("123456", true).unwrap().succeeded());
        let pub_id = capture_file_entry(&host, &pub_src, None);
        let priv_id = capture_file_entry(&host, &priv_src, Some("Personal"));
        (host, pub_id, priv_id)
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_release_export_paths_handles_public_personal_and_empty() {
        use std::path::Path;
        use vnotch_core::clipboard::model::EntryId;

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_rel_exp_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let (host, pub_id, priv_id) = setup_pub_and_personal_exports(&root);
        let pub_paths = host.export_batch(0, &[pub_id], &[]).unwrap();
        let priv_paths = host.export_batch(0, &[priv_id], &[]).unwrap();
        assert_eq!(host.active_lease_count(), 2);

        let _ = host.export_batch(1, &[], &pub_paths).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        assert!(Path::new(&pub_paths[0]).is_file());

        let pub_paths_2 = host.export_batch(0, &[pub_id], &[]).unwrap();
        assert_eq!(host.active_lease_count(), 2);
        let _ = host.export_batch(1, &[], &priv_paths).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        assert!(!Path::new(&priv_paths[0]).exists() && Path::new(&pub_paths_2[0]).is_file());

        let priv_paths_2 = host.export_batch(0, &[priv_id], &[]).unwrap();
        assert_eq!(host.active_lease_count(), 2);
        let _ = host.export_batch(1, &[], &[]).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        assert!(!Path::new(&priv_paths_2[0]).exists());
        assert!(!root.join("exports").join("personal").exists());
        assert!(Path::new(&pub_paths_2[0]).is_file());

        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn setup_three_public_exports(
        root: &std::path::Path,
    ) -> (
        crate::sys::m08::store_host::ClipboardStoreHost,
        [vnotch_core::clipboard::model::EntryId; 3],
        [String; 3],
    ) {
        use vnotch_core::clipboard::model::ClipboardPolicy;
        std::fs::create_dir_all(root).unwrap();
        let files = [root.join("a.txt"), root.join("b.txt"), root.join("c.txt")];
        for f in &files {
            std::fs::write(f, b"data").unwrap();
        }
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.to_path_buf(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        let ids = files.each_ref().map(|f| capture_file_entry(&host, f, None));
        let _ = host
            .update_abi(crate::sys::m08::store_host::AbiUpdateRequest {
                op: 0,
                id: ids[2],
                flag: true,
                payload: Vec::new(),
            })
            .unwrap();
        let paths = ids.map(|id| host.export_batch(0, &[id], &[]).unwrap().remove(0));
        (host, ids, paths)
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_delete_entry_and_clear_unpinned_clean_exports_only_for_deleted() {
        use std::path::Path;
        use vnotch_core::clipboard::model::EntryId;

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_del_exp_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let (host, ids, paths) = setup_three_public_exports(&root);
        assert_eq!(host.active_lease_count(), 3);
        assert!(host.delete_entry(ids[0]).unwrap());
        assert_eq!(host.active_lease_count(), 2);
        assert!(!Path::new(&paths[0]).parent().unwrap().exists());
        assert!(Path::new(&paths[1]).is_file() && Path::new(&paths[2]).is_file());
        host.delete_batch(1, Vec::new()).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        assert!(!Path::new(&paths[1]).parent().unwrap().exists());
        assert!(Path::new(&paths[2]).is_file());
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn seed_store_for_metadata_test(
        root: &std::path::Path,
    ) -> (
        crate::sys::m08::store_host::ClipboardStoreHost,
        vnotch_core::clipboard::model::EntryId,
        vnotch_core::clipboard::model::ClipboardLabel,
        Vec<String>,
    ) {
        use crate::sys::m08::store_host::AbiUpdateRequest;
        use vnotch_core::clipboard::model::{
            ClipboardCapture, ClipboardLabel, ClipboardPolicy, EntryId,
        };
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.to_path_buf(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        let cap = ClipboardCapture {
            text: "hello metadata".to_owned(),
            ..ClipboardCapture::default()
        };
        let entry_id = host.capture(cap, true).unwrap().entry.unwrap().id;
        let lbl_req = AbiUpdateRequest {
            op: 4,
            id: EntryId::default(),
            flag: false,
            payload: postcard::to_allocvec(&(0u8, "", "CustomTag")).unwrap(),
        };
        let lbl: ClipboardLabel = postcard::from_bytes(&host.update_abi(lbl_req).unwrap()).unwrap();
        let order = vec!["All".to_owned(), "Pin".to_owned(), lbl.id.clone()];
        let ord_req = AbiUpdateRequest {
            op: 5,
            id: EntryId::default(),
            flag: false,
            payload: postcard::to_allocvec(&order).unwrap(),
        };
        let _ = host.update_abi(ord_req).unwrap();
        let _ = host.drain_events();
        (host, entry_id, lbl, order)
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_update_op8_get_entry_and_op9_get_metadata_are_read_only() {
        use crate::sys::m08::store_host::{AbiUpdateRequest, VnClipboardEventPod};
        use vnotch_core::clipboard::model::{ClipboardEntry, ClipboardLabel, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_meta_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let (host, entry_id, created_lbl, order) = seed_store_for_metadata_test(&root);
        let run_read = |op, id| {
            host.update_abi(AbiUpdateRequest {
                op,
                id,
                flag: false,
                payload: Vec::new(),
            })
            .unwrap()
        };
        let got: Option<ClipboardEntry> = postcard::from_bytes(&run_read(8, entry_id)).unwrap();
        assert_eq!(got.map(|e| e.id), Some(entry_id));
        let missing: Option<ClipboardEntry> =
            postcard::from_bytes(&run_read(8, EntryId::new_random().unwrap())).unwrap();
        assert!(missing.is_none());
        let (labels, got_order): (Vec<ClipboardLabel>, Vec<String>) =
            postcard::from_bytes(&run_read(9, EntryId::default())).unwrap();
        assert_eq!(labels, vec![created_lbl]);
        assert_eq!(got_order, order);
        assert_eq!(host.drain_events(), [] as [VnClipboardEventPod; 0]);

        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn zero_drop_eval_req(category: &str) -> VnClipboardDropEvalReq {
        VnClipboardDropEvalReq {
            category_utf8: category.as_ptr(),
            entry_kinds_ptr: null(),
            file_paths_postcard: null(),
            text_utf8: null(),
            html_utf8: null(),
            uri_list_utf8: null(),
            image_url_utf8: null(),
            download_url_utf8: null(),
            category_len: u32::try_from(category.len()).unwrap_or(0),
            entry_count: 0,
            file_paths_len: 0,
            text_len: 0,
            html_len: 0,
            uri_list_len: 0,
            image_url_len: 0,
            download_url_len: 0,
            mode: 0,
            has_raw_image: 0,
            _reserved: [0; 6],
        }
    }

    #[test]
    fn abi_v2_try_parse_color_and_guards_under_miri() {
        let mut argb = 0xDEAD_BEEFu32;
        let mut ok = 9u8;
        assert_eq!(
            vn_clipboard_try_parse_color_v2(null(), 0, null_mut(), &raw mut ok),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_clipboard_try_parse_color_v2(null(), 3, &raw mut argb, &raw mut ok),
            VnStatus::InvalidArg as i32
        );

        let cases: &[(&str, bool, u32)] = &[
            ("#1F4E79", true, 0xFF1F_4E79),
            ("#abc", true, 0xFFAA_BBCC),
            ("rgb(10, 20, 30)", true, 0xFF0A_141E),
            ("rgba(255 0 0 / 50%)", true, 0x80FF_0000),
            ("hsl(120, 100%, 50%)", true, 0xFF00_FF00),
            ("hsla(240deg 100% 50% / 1)", true, 0xFF00_00FF),
            ("not-a-color", false, 0),
            ("", false, 0),
        ];
        for &(input, expect_ok, expect_argb) in cases {
            assert_eq!(
                vn_clipboard_try_parse_color_v2(
                    input.as_ptr(),
                    u32::try_from(input.len()).unwrap_or(0),
                    &raw mut argb,
                    &raw mut ok
                ),
                0
            );
            assert_eq!((ok, argb), (u8::from(expect_ok), expect_argb), "{input}");
        }
    }

    #[test]
    fn abi_v2_eval_drop_paths_under_miri() {
        let mut matched = 9u8;
        assert_eq!(
            vn_clipboard_eval_drop_category_v2(null(), &raw mut matched),
            VnStatus::InvalidArg as i32
        );
        let local_files = postcard::to_allocvec(&vec![r"C:\Temp\shot.png".to_owned()]).unwrap();
        let mut req = zero_drop_eval_req("Images");
        req.file_paths_postcard = local_files.as_ptr();
        req.file_paths_len = u32::try_from(local_files.len()).unwrap_or(0);
        assert_eq!(
            vn_clipboard_eval_drop_category_v2(&raw const req, &raw mut matched),
            0
        );
        assert_eq!(matched, 1);

        for bad in [
            r"\\server\share\shot.png",
            r"\\.\PhysicalDrive0",
            r"\??\C:\shot.png",
            "file:///C:/Temp/shot.png",
            r"C:\Temp\CON.png",
        ] {
            let bad_paths = postcard::to_allocvec(&vec![bad.to_owned()]).unwrap();
            let mut bad_req = zero_drop_eval_req("All");
            bad_req.file_paths_postcard = bad_paths.as_ptr();
            bad_req.file_paths_len = u32::try_from(bad_paths.len()).unwrap_or(0);
            assert_eq!(
                vn_clipboard_eval_drop_category_v2(&raw const bad_req, &raw mut matched),
                0
            );
            assert_eq!(matched, 0, "expected rejected drop path {bad}");
        }
    }

    #[test]
    fn abi_v2_eval_drop_entries_and_payload_under_miri() {
        use vnotch_core::clipboard::model::ClipboardKind;

        let mut matched = 9u8;
        let kinds = [ClipboardKind::Code as i32];
        let mut req = zero_drop_eval_req("Code");
        req.entry_kinds_ptr = kinds.as_ptr();
        req.entry_count = 1;
        assert_eq!(
            vn_clipboard_eval_drop_category_v2(&raw const req, &raw mut matched),
            0
        );
        assert_eq!(matched, 1);

        let url_txt = "https://example.com";
        let mut payload_req = zero_drop_eval_req("Links");
        payload_req.mode = 1;
        payload_req.text_utf8 = url_txt.as_ptr();
        payload_req.text_len = u32::try_from(url_txt.len()).unwrap_or(0);
        assert_eq!(
            vn_clipboard_eval_drop_category_v2(&raw const payload_req, &raw mut matched),
            0
        );
        assert_eq!(matched, 1);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_release_export_paths_rejects_traversal_and_non_uuid() {
        use std::path::Path;
        use vnotch_core::clipboard::model::EntryId;

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_trav_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        let (host, pub_id, priv_id) = setup_pub_and_personal_exports(&root);
        let pub_paths = host.export_batch(0, &[pub_id], &[]).unwrap();
        let priv_paths = host.export_batch(0, &[priv_id], &[]).unwrap();
        let non_uuid = root.join("exports").join("personal").join("somefile.txt");
        std::fs::write(&non_uuid, b"keep").unwrap();
        let trav = root
            .join("exports")
            .join("personal")
            .join("..")
            .join("missing")
            .join("a.txt");
        let args = [
            trav.to_string_lossy().into_owned(),
            non_uuid.to_string_lossy().into_owned(),
        ];
        let _ = host.export_batch(1, &[], &args).unwrap();
        assert_eq!(host.active_lease_count(), 2);
        assert!(Path::new(&pub_paths[0]).is_file() && Path::new(&priv_paths[0]).is_file());
        assert!(non_uuid.is_file());
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_capture_evicts_excess_public_entry_exports() {
        use std::path::Path;
        use vnotch_core::clipboard::model::{ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_evict_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let (f1, f2) = (root.join("first.txt"), root.join("second.txt"));
        std::fs::write(&f1, b"first").unwrap();
        std::fs::write(&f2, b"second").unwrap();
        let pol = ClipboardPolicy {
            max_unpinned_entries: 1,
            ..ClipboardPolicy::default()
        };
        let host =
            crate::sys::m08::store_host::ClipboardStoreHost::open(root.clone(), pol, false, 0)
                .unwrap();
        let id1 = capture_file_entry(&host, &f1, None);
        let p1 = host.export_batch(0, &[id1], &[]).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        assert!(Path::new(&p1[0]).is_file());

        let _id2 = capture_file_entry(&host, &f2, None);
        assert_eq!(host.active_lease_count(), 0);
        assert!(!Path::new(&p1[0]).parent().unwrap().exists());
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_host_lock_reset_vault_cleans_public_export_of_moved_entry() {
        use std::path::Path;
        use vnotch_core::clipboard::model::{ClipboardPolicy, EntryId};

        let root = std::env::temp_dir().join(format!(
            "vnotch_m08_rst_pub_{}",
            EntryId::new_random().unwrap().to_n_string()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let f1 = root.join("moved.txt");
        std::fs::write(&f1, b"payload").unwrap();
        let host = crate::sys::m08::store_host::ClipboardStoreHost::open(
            root.clone(),
            ClipboardPolicy::default(),
            false,
            0,
        )
        .unwrap();
        assert!(host.unlock("123456", true).unwrap().succeeded());
        let id1 = capture_file_entry(&host, &f1, None);
        let p1 = host.export_batch(0, &[id1], &[]).unwrap();
        let mv_req = crate::sys::m08::store_host::AbiUpdateRequest {
            op: 3,
            id: id1,
            flag: true,
            payload: Vec::new(),
        };
        let _ = host.update_abi(mv_req).unwrap();
        host.lock(false).unwrap();
        assert_eq!(host.active_lease_count(), 1);
        assert!(Path::new(&p1[0]).is_file());
        host.lock(true).unwrap();
        assert_eq!(host.active_lease_count(), 0);
        assert!(!Path::new(&p1[0]).parent().unwrap().exists());
        host.close();
        let _ = std::fs::remove_dir_all(&root);
    }
}
