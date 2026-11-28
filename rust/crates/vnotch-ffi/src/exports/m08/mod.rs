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

    #[cfg(feature = "legacy-shims")]
    #[test]
    fn legacy_shims_index_hash_and_selection_under_miri() {
        let mut idx_h = 0i64;
        assert_eq!(vn_clipboard_index_create(&raw mut idx_h), 0);
        let fp: Vec<u16> = "fp-1".encode_utf16().collect();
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
}
