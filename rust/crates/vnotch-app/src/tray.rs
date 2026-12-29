//! Clipboard tray input, selection and scroll state, independent of Win32.
use super::canvas::{Rect, layout_count};
use super::motion::{mix, progress, spline};
use image::RgbaImage;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use vnotch_core::clipboard::categories;
use vnotch_core::clipboard::model::{
    ClipboardUnlockResult, ClipboardUnlockStatus, DEFAULT_MAX_IMPORT_ITEMS,
};
use vnotch_core::clipboard::selection::{
    LassoRangeInput, SelectActionInput, SelectionAction, compute_lasso_range, compute_scroll_speed,
    resolve_select_action,
};
use vnotch_core::clipboard::store::SearchPageRequest;
use vnotch_core::clipboard::tray_ui::{
    CategoryGapInput, CategoryGhostInput, ScrollStepInput, category_drop_speed,
    category_overscroll, compute_category_gap_x, compute_category_preview_shift,
    eval_category_ghost, match_tray_icon_extension, resolve_category_move,
    resolve_entry_source_icon, step_cards_frame, step_category_frame,
};
use vnotch_core::clipboard::vault::PASSCODE_LENGTH;
use vnotch_core::clipboard::{
    ClipboardCapture, ClipboardEntry, ClipboardKind, ClipboardSearchCard, EntryId,
};
use vnotch_core::foundation::math::{
    CategoryPillMotion, CategoryPillMotionInput, ClipboardReflowInput, MenuNavStepInput,
    MenuSurfaceMotionState, MotionMode as CoreMotionMode, NavHoverSpringState, NavHoverStepInput,
    NavPillSpringState, category_pill_motion, clipboard_motion_card_delay,
    clipboard_motion_compute_reflow_offset, step_menu_highlight, step_menu_surface, step_nav_hover,
};
use vnotch_core::platform::can_probe_local_filesystem_path;
use zeroize::Zeroizing;

use super::text::{word_left, word_right};
use super::tray_dust::Mask;
use super::tray_image::{IconRequest, Thumbnail};
use super::tray_store::{
    Approval, Command, DetailsData, DropPayload, Feedback, Payload, Reply, Request, Snapshot,
    ThumbnailRequest,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn masked_tray() -> crate::Result<Tray> {
        let mut tray = Tray::default();
        let mut card = ClipboardSearchCard::default();
        card.entry.is_sensitive = true;
        card.entry.byte_size = 18;
        tray.data.page.cards.push(card);
        tray.sync_masks(0.0, false)?;
        Ok(tray)
    }

    #[test]
    fn late_reveal_cannot_survive_blur_query_lock_or_dismissal() -> crate::Result<()> {
        for event in ["blur", "query", "lock", "dismiss", "removed"] {
            let mut tray = masked_tray()?;
            let id = EntryId::default();
            let command = tray.press(Hit::Reveal(id), Modifiers::default()).unwrap();
            let version = tray.request(command).version;
            assert!(tray.release(&Hit::Card(id)).is_none());
            match event {
                "blur" => tray.hide_secrets(),
                "query" => {
                    tray.character('a');
                }
                "lock" => {
                    tray.request(Command::Lock);
                }
                "dismiss" => tray.dismiss(),
                _ => tray.data.page.cards.clear(),
            }
            tray.sync_masks(16.0, false)?;
            let reply = Reply {
                version,
                data: None,
                feedback: Feedback::Reveal(id, Zeroizing::new("fixture".into())),
            };
            assert!(tray.receive(reply, 20.0).is_none());
            assert!(tray.masks.values().all(|m| !m.revealed()), "{event}");
        }
        Ok(())
    }

    #[test]
    fn dust_settles_and_hiding_drops_text_before_reform() -> crate::Result<()> {
        let mut tray = masked_tray()?;
        let id = EntryId::default();
        assert!(tray.animating_masks());
        let command = tray.press(Hit::Reveal(id), Modifiers::default()).unwrap();
        let version = tray.request(command).version;
        let reply = Reply {
            version,
            data: None,
            feedback: Feedback::Reveal(id, Zeroizing::new("fixture".into())),
        };
        assert!(tray.receive(reply, 20.0).is_none());
        assert!(tray.masks[&id].revealed());
        assert!(tray.sync_masks(379.0, false)?);
        assert!(tray.animating_masks());
        assert!(tray.sync_masks(380.0, false)?);
        assert!(!tray.animating_masks());
        assert!(tray.open_menu(&Hit::Card(id), (50.0, 115.0)));
        assert!(tray.press(Hit::Reveal(id), Modifiers::default()).is_none());
        assert!(!tray.masks[&id].revealed());
        assert!(tray.sync_masks(390.0, false)?);
        assert!(tray.animating_masks());
        tray.sync_masks(410.0, true)?;
        assert!(!tray.animating_masks());
        assert!(!tray.sync_masks(425.0, true)?);
        Ok(())
    }

    #[test]
    fn widening_clipboard_viewport_clamps_scroll_and_exposes_the_last_card() {
        let mut tray = Tray {
            width: 420.0,
            ..Tray::default()
        };
        tray.data
            .page
            .cards
            .resize(5, ClipboardSearchCard::default());
        tray.cards.offset = 722.0;
        tray.cards.target = 722.0;
        tray.categories.offset = 1150.0;
        tray.categories.target = 1150.0;
        tray.resize(920.0, 1540.0);
        assert_eq!(tray.cards.offset, 222.0);
        assert_eq!(tray.categories.offset, 660.0);
        assert_eq!(tray.visible_cards().count(), 4);
        assert_eq!(tray.visible_cards().last().unwrap().1, 687.0);
        tray.step(100.0, 1540.0);
        assert_eq!(tray.cards.offset, 222.0);
    }

    #[test]
    fn thumbnail_requests_follow_the_viewport_dpi_and_private_lock() {
        use vnotch_core::clipboard::{ClipboardKind, ClipboardSearchCard};
        let (jobs, queue) = crossbeam_channel::bounded(5);
        let mut tray = Tray {
            width: 420.0,
            ..Tray::default()
        };
        for i in 1..=5 {
            let mut card = ClipboardSearchCard::default();
            card.entry.kind = ClipboardKind::Image;
            card.entry.id = EntryId([i; 16]);
            card.entry.is_personal = i == 2;
            card.entry.is_sensitive = i == 4;
            tray.data.page.cards.push(card);
        }
        tray.sync_thumbnails(1.25, &jobs);
        let first = queue.try_recv().unwrap();
        assert_eq!(first.id, EntryId([1; 16]));
        assert_eq!(first.size, (263, 198));
        assert!(queue.is_empty());
        tray.data.unlocked = true;
        tray.sync_thumbnails(1.25, &jobs);
        let private = queue.try_recv().unwrap();
        assert_eq!(private.id, EntryId([2; 16]));
        tray.data.unlocked = false;
        tray.sync_thumbnails(1.25, &jobs);
        assert!(private.slot.upgrade().is_none());
        tray.sync_thumbnails(1.5, &jobs);
        assert!(first.slot.upgrade().is_none());
        assert_eq!(queue.try_recv().unwrap().size, (315, 237));
        tray.cards.offset = 444.0;
        tray.sync_thumbnails(1.5, &jobs);
        let third = queue.try_recv().unwrap();
        assert_eq!(third.id, EntryId([3; 16]));
        assert!(queue.is_empty());
        tray.dismiss();
        assert!(third.slot.upgrade().is_none());
        assert!(!tray.loading_thumbnails());
    }

    #[test]
    fn continuous_wheel_scroll_advances_without_stalling_last_timestamp() {
        let mut tray = Tray {
            width: 420.0,
            ..Tray::default()
        };
        for i in 1..=10 {
            let mut card = ClipboardSearchCard::default();
            card.entry.id = EntryId([i; 16]);
            tray.data.page.cards.push(card);
        }
        tray.scroll_clamped((120.0, 120.0), 420.0, 100.0);
        assert_eq!(tray.cards.offset, 0.0);
        tray.scroll_clamped((120.0, 120.0), 420.0, 116.0);
        assert!(
            tray.cards.offset > 20.0,
            "continuous wheel events must advance offset instead of resetting last: {}",
            tray.cards.offset
        );
        let mid = tray.cards.offset;
        tray.scroll_clamped((120.0, 120.0), 420.0, 132.0);
        assert!(tray.cards.offset > mid + 20.0);
    }

    #[test]
    fn sync_thumbnails_retains_settled_non_personal_slots_across_scroll() {
        let (jobs, queue) = crossbeam_channel::bounded(8);
        let mut tray = Tray {
            width: 420.0,
            ..Tray::default()
        };
        for i in 1..=5 {
            let mut card = ClipboardSearchCard::default();
            card.entry.kind = ClipboardKind::Image;
            card.entry.id = EntryId([i; 16]);
            tray.data.page.cards.push(card);
        }
        tray.sync_thumbnails(1.0, &jobs);
        while let Ok(req) = queue.try_recv() {
            let _ = req.slot.upgrade().unwrap().set(None);
        }
        assert!(tray.poll_thumbnails());
        tray.cards.offset = 666.0;
        tray.sync_thumbnails(1.0, &jobs);
        while queue.try_recv().is_ok() {}
        tray.cards.offset = 0.0;
        tray.sync_thumbnails(1.0, &jobs);
        assert!(
            queue.try_recv().is_err(),
            "settled non-personal thumbnails should stay cached across scroll"
        );
    }

    fn approval(name: &str) -> Approval {
        Approval::new(
            Box::new(ClipboardCapture {
                file_paths: vec![name.into()],
                ..Default::default()
            }),
            60 * 1024 * 1024,
        )
    }

    #[test]
    fn newer_refresh_keeps_earlier_approval_and_partial_import_feedback() {
        let mut tray = Tray::default();
        let older = tray.request(Command::Refresh).version;
        let latest = tray.request(Command::Refresh).version;
        for feedback in [
            Feedback::Approval(approval("one")),
            Feedback::PartialImport(2, 1),
        ] {
            tray.receive(
                Reply {
                    version: older,
                    data: None,
                    feedback,
                },
                1.0,
            );
        }
        assert!(tray.pending);
        assert_eq!(tray.partial_counts, (2, 1));
        tray.receive(
            Reply {
                version: latest,
                data: None,
                feedback: Feedback::None,
            },
            2.0,
        );
        tray.show_approval();
        assert!(matches!(
            tray.character('\r'),
            Some(Command::Import(_, true))
        ));
    }

    #[test]
    fn pending_approvals_preserve_the_active_dialog_and_respect_fifo_and_limits() {
        let mut tray = Tray::default();
        tray.overlay = Overlay::Label("draft".into());
        for name in ["one", "two", "three", "four", "overflow"] {
            tray.enqueue_approval(approval(name), 1.0);
        }
        tray.show_approval();
        assert!(matches!(&tray.overlay, Overlay::Label(name) if name == "draft"));
        assert_eq!(tray.status.unwrap().0, "clipboard.approvalQueueFull");
        tray.character('\u{1b}');
        tray.show_approval();
        tray.enqueue_approval(approval("overflow"), 2.0);
        assert_eq!(tray.status.unwrap().0, "clipboard.approvalQueueFull");
        tray.character('\u{1b}');
        tray.show_approval();
        let Some(Command::Import(item, true)) = tray.character('\r') else {
            panic!("missing approved capture")
        };
        assert_eq!(item.file_paths, ["two"]);
        tray.clear_approvals();
        tray.show_approval();
        assert!(matches!(tray.overlay, Overlay::None));
    }

    #[test]
    fn delayed_approval_leaves_search_intact_and_does_not_replay_a_card_click() {
        let mut tray = Tray::default();
        tray.character('a');
        let req = tray.request(Command::Refresh);
        tray.enqueue_approval(approval("doc"), 1.0);
        tray.show_approval();
        assert!(matches!(tray.overlay, Overlay::None));
        tray.receive(
            Reply {
                version: req.version,
                data: None,
                feedback: Feedback::None,
            },
            2.0,
        );
        tray.show_approval();
        assert!(matches!(tray.overlay, Overlay::Approve(_)));
        tray.character('\u{1b}');
        assert_eq!(tray.query, "a");
        assert!(matches!(tray.overlay, Overlay::None));
        let mut huge = approval("large");
        huge.memory_bytes = 192 * 1024 * 1024;
        tray.enqueue_approval(huge, 3.0);
        tray.enqueue_approval(approval("another"), 3.0);
        assert_eq!(tray.approvals.len(), 1);
    }

    #[test]
    fn search_discards_stale_replies_and_resets_the_scroll() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        tray.cards.offset = 160.0;
        let request = tray.request(Command::Refresh);
        tray.press(Hit::Search, Modifiers::default());
        tray.character('x');
        let latest = tray.request(Command::Refresh);
        assert_eq!(latest.search.query, "x");
        tray.receive(
            Reply {
                version: request.version,
                data: Some(Snapshot::default()),
                feedback: Feedback::None,
            },
            20.0,
        );
        assert_eq!(tray.data.page.cards.len(), 2);
        assert_eq!(tray.cards.offset, 0.0);
    }

    #[test]
    fn a_burst_of_input_runs_one_search_and_skips_an_older_result() {
        let mut tray = Tray::default();
        let old = tray.request(Command::Refresh);
        for ch in "Project notes".chars() {
            let cmd = tray.character(ch);
            assert!(tray.defer_search(cmd).is_none());
        }
        assert!(!tray.search_ready());
        tray.receive(
            Reply {
                version: old.version,
                data: Some(crate::compare::sample_cards()),
                feedback: Feedback::None,
            },
            10.0,
        );
        assert!(tray.data.page.cards.is_empty());
        assert!(tray.search_ready());
        let latest = tray.request(Command::Refresh);
        assert_eq!(latest.search.query, "Project notes");
        assert!(!tray.search_ready());
        tray.dismiss();
        assert!(!tray.search_ready());
    }

    #[test]
    fn range_selection_and_confirmed_deletion_keep_original_ids() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let first = tray.data.page.cards[0].entry.id;
        let last = tray.data.page.cards[1].entry.id;
        tray.press(
            Hit::Card(first),
            Modifiers {
                control: true,
                shift: false,
            },
        );
        tray.press(
            Hit::Card(last),
            Modifiers {
                control: false,
                shift: true,
            },
        );
        assert_eq!(tray.selected.len(), 2);
        tray.press(Hit::Delete, Modifiers::default());
        tray.selected.clear();
        assert!(
            matches!(tray.press(Hit::Accept,Modifiers::default()),Some(Command::Delete(ids)) if ids==[first,last])
        );
    }

    #[test]
    fn a_drag_away_from_a_card_must_not_copy_it() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id = tray.data.page.cards[0].entry.id;
        tray.press(Hit::Card(id), Modifiers::default());
        assert!(tray.release(&Hit::Background).is_none());
        tray.press(Hit::Card(id), Modifiers::default());
        assert!(matches!(tray.release(&Hit::Card(id)),Some(Command::Copy(ids)) if ids==[id]));
    }

    #[test]
    fn dismiss_cancels_pressed_cards_replies_and_modal_shortcuts() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id = tray.data.page.cards[0].entry.id;
        tray.press(Hit::Card(id), Modifiers::default());
        tray.press(Hit::Add, Modifiers::default());
        assert!(tray.character('\u{3}').is_none());
        assert!(tray.release(&Hit::Card(id)).is_none());
        let old = tray.request(Command::Refresh);
        tray.dismiss();
        assert!(
            tray.receive(
                Reply {
                    version: old.version,
                    data: Some(crate::compare::sample_cards()),
                    feedback: Feedback::Copy(Payload::default())
                },
                1.0
            )
            .is_none()
        );
        assert!(tray.data.page.cards.is_empty());
        assert!(tray.selected.is_empty());
        assert!(!tray.pending);
    }

    #[test]
    fn only_the_latest_query_can_act_on_cards() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id = tray.data.page.cards[0].entry.id;
        tray.press(Hit::Card(id), Modifiers::default());
        tray.character('q');
        tray.request(Command::Refresh);
        tray.press(Hit::Card(id), Modifiers::default());
        assert!(tray.release(&Hit::Card(id)).is_none());
        assert!(tray.character('\r').is_none());
        tray.press(Hit::Empty, Modifiers::default());
        assert!(matches!(tray.overlay, Overlay::None));
    }

    #[test]
    fn scroll_is_frame_rate_independent_and_stops_at_the_last_card() {
        let mut scroll = Scroll::default();
        scroll.by(900.0, 0.0);
        for frame in 1..60 {
            scroll.step(f64::from(frame) * 16.67, 510.0, false);
        }
        assert_eq!(scroll.offset, 510.0);
        assert!(!scroll.running);
    }

    fn sample_card_tray() -> (Tray, EntryId) {
        let mut tray = Tray::default();
        let mut card = ClipboardSearchCard::default();
        let id = EntryId([7; 16]);
        card.entry.id = id;
        tray.data.page.cards.push(card);
        (tray, id)
    }

    #[test]
    fn card_and_action_hover_press_animate_smoothly_and_settle_to_idle() {
        let (mut tray, id) = sample_card_tray();
        assert!(!tray.scrolling());
        assert!(tray.set_hover(&Hit::Card(id), 0.0));
        assert!(tray.scrolling() && tray.step(60.0, 920.0));
        assert!((0.01..0.99).contains(&tray.card_pose(id).hover));
        tray.begin_press(&Hit::Card(id), 60.0);
        assert!(tray.step(120.0, 920.0));
        assert!((0.01..0.99).contains(&tray.card_pose(id).press));
        assert!(tray.step(260.0, 920.0) && !tray.scrolling());
        assert!((tray.card_pose(id).hover - 1.0).abs() < 1e-6);
        assert!((tray.card_pose(id).press - 1.0).abs() < 1e-6);
        assert!(tray.end_press(260.0) && tray.set_hover(&Hit::CardCopy(id), 260.0));
        tray.begin_press(&Hit::CardCopy(id), 260.0);
        assert!(tray.step(300.0, 920.0));
        let btn = tray.control_pose(&Hit::CardCopy(id));
        assert!(btn.hover > 0.0 && btn.press > 0.0);
        assert!(tray.end_press(400.0) && tray.set_hover(&Hit::Background, 400.0));
        assert!(tray.step(700.0, 920.0));
        assert_eq!(tray.card_pose(id), CardPose::default());
        assert_eq!(
            tray.control_pose(&Hit::CardCopy(id)),
            ControlPose::default()
        );
        assert!(!tray.scrolling() && !tray.step(716.0, 920.0));
    }

    #[test]
    fn context_menu_highlight_glides_between_rows_and_settles_to_idle() {
        let (mut tray, id) = sample_card_tray();
        assert!(tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 0.0));
        assert!(tray.scrolling() && tray.menu_surface().opacity < 1.0);
        assert!(tray.set_hover(&Hit::Copy, 50.0));
        for step in 1..=6 {
            assert!(tray.step(50.0 + f64::from(step) * 16.0, 920.0));
        }
        let first = tray.menu_pill().unwrap();
        assert!(first.opacity > 0.0 && first.danger <= f64::EPSILON);
        assert!(tray.set_hover(&Hit::Delete, 160.0) && tray.step(176.0, 920.0));
        let gliding = tray.menu_pill().unwrap();
        let delete_top = tray.menu_row_rect(id, &Hit::Delete).unwrap().0;
        assert!(gliding.top > 0.01 && gliding.top < delete_top - 0.01);
        assert!((0.01..0.99).contains(&gliding.danger));
        for step in 1..=90 {
            tray.step(176.0 + f64::from(step) * 16.0, 920.0);
        }
        let settled = tray.menu_pill().unwrap();
        assert!((settled.top - delete_top).abs() < 0.01 && (settled.danger - 1.0).abs() < 1e-6);
        assert!((tray.menu_surface().opacity - 1.0).abs() < 1e-6);
        assert!((tray.card_pose(id).menu_angle - 90.0).abs() < 1e-6);
        assert!(!tray.scrolling());
    }

    #[test]
    fn card_action_buttons_copy_pin_and_open_menu_only_on_matching_release() {
        let (mut tray, id) = sample_card_tray();
        assert!(
            tray.press(Hit::CardCopy(id), Modifiers::default())
                .is_none()
        );
        assert!(tray.release(&Hit::Background).is_none());
        assert!(
            tray.press(Hit::CardCopy(id), Modifiers::default())
                .is_none()
        );
        assert!(matches!(
            tray.release(&Hit::CardCopy(id)),
            Some(Command::Copy(ids)) if ids == [id]
        ));
        assert!(tray.press(Hit::CardPin(id), Modifiers::default()).is_none());
        assert!(matches!(
            tray.release(&Hit::CardPin(id)),
            Some(Command::Pin(target, true)) if target == id
        ));
        assert!(
            tray.press(Hit::CardMenu(id), Modifiers::default())
                .is_none()
        );
        assert!(tray.release(&Hit::CardMenu(id)).is_none());
        assert!(matches!(tray.overlay, Overlay::Menu(target, ..) if target == id));
    }

    #[test]
    fn drop_feedback_hover_and_import_badge_spring_settle_to_idle() {
        let mut tray = Tray::default();
        assert_eq!(tray.drop_feedback_pose(), DropFeedbackPose::default());
        assert!(!tray.animating());
        assert!(tray.set_drop_hover(true, 0.0));
        assert!(tray.animating() && tray.step(70.0, 920.0));
        assert!((0.1..0.64).contains(&tray.drop_feedback_pose().glow));
        assert!(tray.step(140.0, 920.0) && !tray.animating());
        assert!((tray.drop_feedback_pose().glow - 0.65).abs() < 1e-6);
        tray.play_drop_feedback(200.0);
        assert!(tray.animating());
        assert!((tray.drop_feedback_pose().glow - 1.0).abs() < 1e-6);
        assert!((tray.drop_feedback_pose().badge_scale - 0.85).abs() < 1e-6);
        tray.step(350.0, 920.0);
        assert!((tray.drop_feedback_pose().badge_scale - 1.035).abs() < 0.01);
        assert!((tray.drop_feedback_pose().badge_opacity - 1.0).abs() < 1e-6);
        tray.step(460.0, 920.0);
        assert!((tray.drop_feedback_pose().badge_scale - 1.0).abs() < 1e-6);
        assert!(tray.drop_feedback_pose().glow.abs() < 1e-6);
        tray.step(850.0, 920.0);
        assert!((tray.drop_feedback_pose().badge_opacity - 1.0).abs() < 1e-6);
        tray.step(940.0, 920.0);
        assert!((0.01..0.99).contains(&tray.drop_feedback_pose().badge_opacity));
        tray.step(1035.0, 920.0);
        assert_eq!(tray.drop_feedback_pose(), DropFeedbackPose::default());
        assert!(!tray.animating());
    }

    #[test]
    fn category_drop_hover_and_locked_personal_queue_flush_and_limits() {
        let mut tray = Tray::default();
        assert_eq!(
            category_reject_reason("Images"),
            "clipboard.categoryOnlyImages"
        );
        assert_eq!(
            category_reject_reason("Links"),
            "clipboard.categoryOnlyLinks"
        );
        assert_eq!(
            category_reject_reason("Files"),
            "clipboard.categoryOnlyFiles"
        );
        assert_eq!(category_reject_reason("Code"), "clipboard.categoryMismatch");
        assert!(tray.set_drop_category_hover(Some("Images"), false, 10.0));
        assert_eq!(tray.status.unwrap().0, "clipboard.categoryOnlyImages");
        assert!(tray.drop_hover_category().is_none());
        assert!(tray.set_drop_category_hover(Some("Pin"), true, 20.0));
        assert_eq!(tray.drop_hover_category(), Some("Pin"));
        assert!(tray.status.is_none());
        let id = EntryId([9; 16]);
        let missing = r"C:\definitely-missing-vnotch-drop-test.bin".to_owned();
        assert!(
            tray.queue_personal_entries(&[id], &[missing], 30.0)
                .is_some()
        );
        assert_eq!(tray.category, "Personal");
        assert!(matches!(tray.overlay, Overlay::Private(..)));
        tray.data.unlocked = true;
        let cmds = tray.take_personal_drop_flush(40.0, false);
        assert_eq!(cmds.len(), 1);
        assert_eq!(tray.status.unwrap().0, "clipboard.missingFilesSkipped");
        let huge = DropPayload {
            raw_image_bytes: vec![1; 193 * 1024 * 1024],
            ..DropPayload::default()
        };
        assert!(tray.queue_personal_payload(huge, 50.0).is_none());
        assert_eq!(tray.status.unwrap().0, "clipboard.approvalQueueFull");
    }

    fn sample_category_slots() -> [CategorySlotGeom; 3] {
        [
            CategorySlotGeom {
                id: "All".into(),
                x: 0.0,
                width: 64.0,
            },
            CategorySlotGeom {
                id: "Pin".into(),
                x: 70.0,
                width: 64.0,
            },
            CategorySlotGeom {
                id: "Links".into(),
                x: 140.0,
                width: 72.0,
            },
        ]
    }

    #[test]
    fn category_pill_drag_reorder_evaluates_shifts_gap_and_commits() {
        let mut tray = Tray {
            width: 420.0,
            ..Tray::default()
        };
        let slots = sample_category_slots();
        tray.begin_category_press(CategoryPress {
            id: "All".into(),
            start: (40.0, 54.0),
            grip_x: 20.0,
            width: 64.0,
            height: 28.0,
        });
        assert!(!tray.try_begin_category_reorder((42.0, 54.0), (4.0, 4.0), 0.0));
        assert!(tray.try_begin_category_reorder((50.0, 54.0), (4.0, 4.0), 10.0));
        assert!(tray.update_category_reorder((210.0, 54.0), &slots, 20.0));
        let active = tray.reorder.active.as_ref().unwrap();
        assert!(active.valid && active.before_id.is_none());
        assert!(tray.step(200.0, 220.0));
        assert!((tray.category_reorder_shift("Pin") + 70.0).abs() < 1e-6);
        let cmd = tray.complete_category_reorder(&slots, 210.0);
        assert!(matches!(
            cmd,
            Some(Command::ReorderCategory { ref id, before_id: None }) if id == "All"
        ));
        assert!(tray.reorder.landing.is_some());
        tray.step(400.0, 220.0);
        assert!(tray.reorder.landing.is_none() && !tray.animating());
    }

    #[test]
    fn icon_hydration_skips_bundled_matches_and_fades_in_over_160ms() {
        let (tx, rx) = crossbeam_channel::bounded(8);
        let mut tray = Tray::default();
        let mut bundled = ClipboardSearchCard::default();
        bundled.entry.source_app = "Chrome".into();
        bundled.entry.source_executable = r"C:\Apps\chrome.exe".into();
        let mut custom = ClipboardSearchCard::default();
        custom.entry.id = EntryId([2; 16]);
        custom.entry.source_app = "CustomApp".into();
        custom.entry.source_executable = r"C:\Apps\custom.exe".into();
        tray.data.page.cards.extend([bundled, custom]);
        tray.sync_icons(&tx);
        assert!(tray.loading_icons());
        let req = rx.try_recv().unwrap();
        assert!(matches!(&req, IconRequest::App { path, .. } if path == r"C:\Apps\custom.exe"));
        assert!(rx.try_recv().is_err());
        if let IconRequest::App { slot, .. } = req {
            let img = Arc::new(RgbaImage::from_pixel(
                16,
                16,
                image::Rgba([20, 80, 240, 255]),
            ));
            let _ = slot.upgrade().unwrap().set(Some(img));
        }
        assert!(tray.poll_icons(100.0));
        assert!(!tray.loading_icons() && tray.animating());
        assert!(tray.step(180.0, 920.0));
        let alpha_mid = tray.source_icon(&tray.data.page.cards[1].entry).unwrap().1;
        assert!((0.1..0.99).contains(&alpha_mid));
        assert!(tray.step(260.0, 920.0));
        assert!(!tray.animating());
        assert!((tray.source_icon(&tray.data.page.cards[1].entry).unwrap().1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn icon_hydration_skips_svchost_and_screenshots() {
        let (tx, rx) = crossbeam_channel::bounded(8);
        let mut tray = Tray::default();
        let mut shot = ClipboardSearchCard::default();
        shot.entry.id = EntryId([1; 16]);
        shot.entry.kind = ClipboardKind::Image;
        shot.entry.source_app = "svchost".into();
        shot.entry.source_executable = r"C:\Windows\System32\svchost.exe".into();
        let mut text = ClipboardSearchCard::default();
        text.entry.id = EntryId([2; 16]);
        text.entry.kind = ClipboardKind::Text;
        text.entry.source_app = "svchost".into();
        text.entry.source_executable = r"C:\Windows\System32\svchost.exe".into();
        let mut custom = ClipboardSearchCard::default();
        custom.entry.id = EntryId([3; 16]);
        custom.entry.source_app = "CustomApp".into();
        custom.entry.source_executable = r"C:\Apps\custom.exe".into();
        tray.data.page.cards.extend([shot, text, custom]);
        tray.sync_icons(&tx);
        let req = rx.try_recv().unwrap();
        assert!(matches!(&req, IconRequest::App { path, .. } if path == r"C:\Apps\custom.exe"));
        assert!(rx.try_recv().is_err());
    }

    fn test_image_card(id: u8) -> ClipboardSearchCard {
        let mut card = ClipboardSearchCard::default();
        card.entry.id = EntryId([id; 16]);
        card.entry.kind = ClipboardKind::Image;
        card.entry.source_app = "CustomApp".into();
        card.entry.source_executable = r"C:\Apps\custom.exe".into();
        card
    }

    #[test]
    fn prepare_open_and_strip_private_cache_keep_normal_and_purge_private() {
        let (jobs, queue) = crossbeam_channel::bounded(8);
        let mut tray = Tray::default();
        tray.data.unlocked = true;
        let normal = test_image_card(1);
        let mut sensitive = test_image_card(2);
        sensitive.entry.is_sensitive = true;
        let mut personal = test_image_card(3);
        personal.entry.is_personal = true;
        tray.data.page.cards.extend([normal, sensitive, personal]);
        let icon = Arc::new(RgbaImage::from_pixel(8, 8, image::Rgba([9, 80, 200, 255])));
        tray.set_source_icon(r"C:\Apps\custom.exe", icon);
        tray.sync_thumbnails(1.0, &jobs);
        let normal_req = queue.try_recv().unwrap();
        let personal_req = queue.try_recv().unwrap();
        assert!(tray.strip_private_cache());
        assert!(!tray.data.unlocked && tray.category == "All" && tray.data.page.cards.len() == 1);
        assert_eq!(tray.data.page.cards[0].entry.id, EntryId([1; 16]));
        assert!(personal_req.slot.upgrade().is_none() && normal_req.slot.upgrade().is_some());
        tray.query = "abc".into();
        tray.search = true;
        tray.cards.offset = 75.0;
        tray.selected.insert(EntryId([1; 16]));
        tray.prepare_open(None);
        assert_eq!(tray.data.page.cards.len(), 1);
        assert!(normal_req.slot.upgrade().is_some());
        assert!(tray.source_icon(&tray.data.page.cards[0].entry).is_some());
        assert!(tray.query.is_empty() && !tray.search && tray.selected.is_empty());
        assert_eq!(tray.cards.offset, 0.0);
    }

    #[test]
    fn poll_thumbnails_fires_once_when_pending_slot_resolves() {
        let (jobs, queue) = crossbeam_channel::bounded(4);
        let mut tray = Tray::default();
        tray.data.page.cards.push(test_image_card(5));
        tray.sync_thumbnails(1.0, &jobs);
        let req = queue.try_recv().unwrap();
        assert!(tray.loading_thumbnails());
        assert!(!tray.poll_thumbnails());
        let _ = req.slot.upgrade().unwrap().set(None);
        assert!(tray.poll_thumbnails());
        assert!(!tray.loading_thumbnails());
        assert!(!tray.poll_thumbnails());
    }

    #[test]
    fn lock_panel_pin_dots_shake_and_retry_countdown_work() {
        let mut tray = Tray::default();
        tray.data.configured = true;
        let _ = tray.press_at(Hit::Category("Personal".into()), Modifiers::default(), 10.0);
        assert!(matches!(tray.overlay, Overlay::Private(..)));
        for ch in ['1', '2', '3'] {
            tray.character_at(ch, 20.0);
        }
        tray.step(80.0, 920.0);
        assert!(tray.lock_pose().dots[0].opacity > 0.1 && tray.lock_pose().dots[3].opacity < 0.01);
        assert!(
            tray.press_at(Hit::Accept, Modifiers::default(), 100.0)
                .is_none()
        );
        assert_eq!(tray.lock_hint(), Some(("clipboard.sixDigits", None)));
        tray.step(155.0, 920.0);
        assert!(tray.lock_pose().shake_x.abs() > 1.0);
        let req = tray.request(Command::Refresh);
        let future = vnotch_core::clipboard::model::UtcTicks(now_utc_ticks() + 30_000_000);
        let fail = ClipboardUnlockResult {
            status: ClipboardUnlockStatus::RateLimited,
            retry_after_utc: future,
        };
        let reply = Reply {
            version: req.version,
            data: None,
            feedback: Feedback::UnlockFailed(fail),
        };
        tray.receive(reply, 200.0);
        assert_eq!(
            tray.lock_hint().map(|(k, _)| k),
            Some("clipboard.pinRetryAfter")
        );
        let _ = tray.press_at(Hit::ForgotPin, Modifiers::default(), 300.0);
        assert!(matches!(tray.overlay, Overlay::ResetPersonal(_)));
        for ch in "DELETE".chars() {
            tray.character_at(ch, 310.0);
        }
        let reset = tray.press_at(Hit::Accept, Modifiers::default(), 320.0);
        assert!(matches!(reset, Some(Command::ResetPersonal)));
    }

    #[test]
    fn lasso_selection_and_cancel_restore_baseline() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let first = tray.data.page.cards[0].entry.id;
        let second = tray.data.page.cards[1].entry.id;
        tray.selected.insert(first);
        let mods = Modifiers {
            control: true,
            shift: false,
        };
        tray.begin_lasso((250.0, 120.0), mods, 10.0);
        assert!(tray.update_lasso((420.0, 220.0), 20.0));
        assert!(tray.lasso_rect().is_some());
        assert!(tray.selected.contains(&first) && tray.selected.contains(&second));
        assert!(tray.cancel_lasso(30.0));
        assert!(tray.selected.contains(&first) && !tray.selected.contains(&second));
        assert!(!tray.lasso_active());
    }

    #[test]
    fn double_click_selects_a_utf8_word_or_punctuation_at_the_caret() {
        let mut field = TextField::default();
        let text = "đếm 05:15";
        for (offset, expected) in [
            (1, "đếm"),
            (6, " "),
            (7, "05"),
            (9, ":"),
            (text.len(), "15"),
        ] {
            field.place(text, (offset, 15.0), false);
            field.select_word(text, 20.0);
            assert_eq!(field.selected_text(text), expected);
        }
        field.select_word("", 25.0);
        assert_eq!(field.selection(""), 0..0);
    }

    #[test]
    fn text_field_editing_selection_words_and_ctrl_a_scope() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        tray.focus_search(0.0);
        for ch in "hello world".chars() {
            tray.character_at(ch, 10.0);
        }
        assert_eq!(tray.query, "hello world");
        let ctrl = Modifiers {
            control: true,
            shift: false,
        };
        tray.search_field
            .move_cursor(&tray.query, (TextMove::Left, ctrl), 20.0);
        assert!(tray.search_field.backspace(&mut tray.query, true, 30.0));
        assert_eq!(tray.query, "world");
        assert!(tray.character_at('\u{1}', 40.0).is_none());
        assert!(tray.selected.is_empty());
        assert_eq!(tray.search_field.selected_text(&tray.query), "world");
        assert_eq!(
            tray.search_field.cut(&mut tray.query, 50.0).as_deref(),
            Some("world")
        );
        assert!(tray.query.is_empty());
    }

    #[test]
    fn direct_tray_reveal_does_not_restart_when_cached_cards_refresh() {
        let mut tray = Tray::default();
        let data = crate::compare::sample_cards();
        tray.data = data.clone();
        let first = data.page.cards[0].entry.id;
        let second = data.page.cards[1].entry.id;
        tray.prepare_open(Some(100.0));
        tray.step(180.0, 920.0);
        let fade = tray.card_anim_pose(first).opacity;
        assert!(fade > 0.0 && fade < 1.0);
        assert_eq!(tray.card_anim_pose(second).opacity, 0.0);
        tray.replace_cards(data.clone(), 180.0);
        assert_eq!(tray.card_anim_pose(first).opacity, fade);
        tray.prepare_open(None);
        tray.replace_cards(data, 240.0);
        assert_eq!(tray.card_anim_pose(first).opacity, 1.0);
        assert_eq!(tray.card_anim_pose(second).y, 0.0);
    }

    #[test]
    fn card_lifecycle_stagger_reflow_and_copied_badge_settle() {
        let mut tray = Tray::default();
        tray.prepare_open(Some(0.0));
        let req = tray.request(Command::Refresh);
        let snap = crate::compare::sample_cards();
        let id0 = snap.page.cards[0].entry.id;
        let id1 = snap.page.cards[1].entry.id;
        let first_reply = Reply {
            version: req.version,
            data: Some(snap.clone()),
            feedback: Feedback::None,
        };
        tray.receive(first_reply, 100.0);
        tray.step(140.0, 920.0);
        assert!(tray.card_anim_pose(id0).y.abs() > 0.1);
        tray.step(900.0, 920.0);
        assert!(tray.card_anim_pose(id0).y.abs() < 1e-4);
        let mut delta = snap;
        delta.page.cards.remove(0);
        let req2 = tray.request(Command::Refresh);
        let second_reply = Reply {
            version: req2.version,
            data: Some(delta),
            feedback: Feedback::None,
        };
        tray.receive(second_reply, 1000.0);
        assert_eq!(tray.departing_cards().len(), 1);
        assert!(tray.card_anim_pose(id1).x_offset.abs() > 10.0);
        tray.mark_copied(&[id1], 1100.0);
        let pose = tray.copied_pose(id1, 1230.0).unwrap();
        assert!(pose.content_opacity < 0.7 && pose.badge_scale > 0.95);
        assert!(tray.copied_pose(id1, 3000.0).is_none());
    }

    #[test]
    fn reduced_motion_snaps_scroll_menu_and_card_transitions() {
        let (mut tray, id) = sample_card_tray();
        tray.set_motion_mode(true);
        assert!(tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 10.0));
        assert!((tray.menu_surface().opacity - 1.0).abs() < 1e-6);
        assert!(tray.close_menu_animated(20.0) && tray.closing_menu().is_none());
        tray.mark_copied(&[id], 30.0);
        assert!((tray.copied_pose(id, 40.0).unwrap().badge_scale - 1.0).abs() < 1e-6);
        assert!(tray.copied_pose(id, 1700.0).is_none());
        tray.scroll_clamped((120.0, 200.0), 920.0, 50.0);
        assert!(!tray.cards.running);
    }

    #[test]
    fn multi_select_menu_and_single_click_copy_guard() {
        let mut tray = Tray::default();
        tray.data = crate::compare::sample_cards();
        let id0 = tray.data.page.cards[0].entry.id;
        let id1 = tray.data.page.cards[1].entry.id;
        tray.selected.extend([id0, id1]);
        assert!(tray.open_menu_at(&Hit::Card(id0), (40.0, 120.0), 10.0));
        let hits = tray.menu_action_hits(&tray.data.page.cards[0].entry);
        assert_eq!(hits, vec![Hit::Copy, Hit::Pin, Hit::Archive, Hit::Delete]);
        assert!(tray.close_menu_animated(20.0));
        tray.press_at(Hit::Card(id0), Modifiers::default(), 30.0);
        assert!(tray.release(&Hit::Card(id0)).is_none());
        tray.selected.clear();
        assert!(tray.open_menu_at(&Hit::Card(id0), (40.0, 120.0), 40.0));
        let cmd = tray.press_at(Hit::MovePersonal, Modifiers::default(), 50.0);
        assert!(matches!(cmd, Some(Command::Refresh)));
        assert!(matches!(tray.overlay, Overlay::Private(..)));
    }

    #[test]
    fn menu_closes_when_target_card_vanishes_and_rejects_reopen_under_overlay() {
        let (mut tray, id) = sample_card_tray();
        assert!(tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 10.0));
        // Opening a second menu while another overlay is active returns false.
        assert!(!tray.open_menu_at(&Hit::Card(id), (60.0, 120.0), 20.0));
        let version = tray.request(Command::Refresh).version;
        tray.receive(
            Reply {
                version,
                data: Some(Snapshot::default()),
                feedback: Feedback::None,
            },
            30.0,
        );
        assert!(matches!(tray.overlay, Overlay::None));
        assert!(tray.closing_menu().is_none());
        // Missing card id cannot open a ghost menu.
        assert!(!tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 40.0));
    }

    #[test]
    fn ct1_label_editor_open_splines_close_exit_and_quad_backdrop_dim() {
        let mut tray = Tray::default();
        assert!(tray.press_at(Hit::Add, Modifiers::default(), 0.0).is_none());
        tray.step(110.0, 920.0);
        assert!((tray.modal_pose().dim - 0.75).abs() < 1e-4);
        tray.step(150.0, 920.0);
        assert!((tray.modal_pose().label_scale - 1.02).abs() < 1e-4);
        tray.step(240.0, 920.0);
        let settled_geom = tray.modal_pose();
        assert!((settled_geom.label_scale - 1.0).abs() < 1e-4 && settled_geom.label_y.abs() < 1e-4);
        tray.step(380.0, 920.0);
        assert!((tray.modal_pose().label_opacity - 1.0).abs() < 1e-4);
        for ch in "Work".chars() {
            tray.character_at(ch, 390.0);
        }
        let v = tray.request(Command::NewLabel("Work".into())).version;
        let fb = Feedback::LabelCreated("label:1".into());
        tray.receive(
            Reply {
                version: v,
                data: None,
                feedback: fb,
            },
            400.0,
        );
        assert_eq!(tray.label_exiting(), Some(("Work", None)));
        tray.step(480.0, 920.0);
        let exit = tray.modal_pose();
        assert!((0.95..0.999).contains(&exit.label_scale) && (0.1..6.0).contains(&exit.label_y));
        assert!((0.01..0.99).contains(&exit.label_opacity));
        tray.step(630.0, 920.0);
        assert!(tray.label_exiting().is_none() && tray.modal_pose().dim < 1e-6);
    }

    #[test]
    fn ct2_delete_confirm_open_close_and_backdrop_undim_settle() {
        let (mut tray, id) = sample_card_tray();
        tray.selected.insert(id);
        assert!(
            tray.press_at(Hit::Delete, Modifiers::default(), 0.0)
                .is_none()
        );
        tray.step(190.0, 920.0);
        let open = tray.modal_pose();
        assert!((open.confirm_opacity - 0.875).abs() < 1e-4);
        assert!((open.confirm_y - 0.75).abs() < 1e-4);
        tray.step(380.0, 920.0);
        assert!((tray.modal_pose().dim - 1.0).abs() < 1e-4);
        let cmd = tray.press_at(Hit::Accept, Modifiers::default(), 400.0);
        assert!(matches!(cmd, Some(Command::Delete(ids)) if ids == [id]));
        assert_eq!(tray.confirm_exiting(), Some((1, false)));
        tray.step(490.0, 920.0);
        let exit = tray.modal_pose();
        assert!((exit.confirm_opacity - 0.125).abs() < 1e-4);
        assert!((exit.confirm_y - 5.25).abs() < 1e-4);
        assert!((0.05..0.95).contains(&exit.dim));
        tray.step(630.0, 920.0);
        assert!(tray.confirm_exiting().is_none() && tray.modal_pose().dim < 1e-6);
    }

    #[test]
    fn ct3_reset_personal_uses_cubic_out_open_and_close() {
        let mut tray = Tray::default();
        tray.data.configured = true;
        let _ = tray.press_at(Hit::Category("Personal".into()), Modifiers::default(), 0.0);
        let _ = tray.press_at(Hit::ForgotPin, Modifiers::default(), 10.0);
        tray.step(200.0, 920.0);
        let open = tray.modal_pose();
        assert!((open.reset_opacity - 0.875).abs() < 1e-4 && (open.reset_y - 0.75).abs() < 1e-4);
        let _ = tray.press_at(Hit::Cancel, Modifiers::default(), 400.0);
        assert!(tray.reset_exiting().is_some());
        tray.step(490.0, 920.0);
        let exit = tray.modal_pose();
        assert!((exit.reset_opacity - 0.125).abs() < 1e-4 && (exit.reset_y - 5.25).abs() < 1e-4);
        tray.step(600.0, 920.0);
        assert!(tray.reset_exiting().is_none());
    }

    #[test]
    fn ct4_details_sheet_uses_cubic_out_open_and_close() {
        let (mut tray, id) = sample_card_tray();
        let cmd = tray.open_details_cmd(id, 10.0);
        let version = tray.request(cmd).version;
        let details = Box::new(DetailsData {
            text: Zeroizing::new("secret".into()),
            image: None,
            flags: 0,
        });
        let fb = Feedback::Details(id, details);
        tray.receive(
            Reply {
                version,
                data: None,
                feedback: fb,
            },
            20.0,
        );
        tray.step(200.0, 920.0);
        let open = tray.modal_pose();
        assert!((open.details_opacity - 0.875).abs() < 1e-4);
        assert!((open.details_y - 0.75).abs() < 1e-4);
        let _ = tray.press_at(Hit::Cancel, Modifiers::default(), 400.0);
        tray.step(490.0, 920.0);
        let exit = tray.modal_pose();
        assert!((exit.details_opacity - 0.125).abs() < 1e-4);
        assert!((exit.details_y - 5.25).abs() < 1e-4);
    }

    #[test]
    fn ct6_menu_anchor_and_mid_open_close_without_flash() {
        let (mut tray, id) = sample_card_tray();
        assert!(tray.open_menu_at(&Hit::Card(id), (40.0, 80.0), 10.0));
        let open = tray.menu_surface();
        assert!((open.scale_x - 0.95).abs() < 1e-4 && (open.scale_y - 0.9675).abs() < 1e-4);
        assert!((open.x + 6.0).abs() < 1e-4 && (open.y + 4.0).abs() < 1e-4);
        tray.step(26.0, 920.0);
        let mid_op = tray.menu_surface().opacity;
        assert!(mid_op < 0.8);
        assert!(tray.close_menu_animated(26.0));
        let closing = tray.closing_menu().unwrap();
        assert!(closing.opacity <= mid_op + 1e-4);
        tray.step(101.0, 920.0);
        let mid_close = tray.closing_menu().unwrap();
        assert!(mid_close.opacity < mid_op && mid_close.scale_x > 0.94);
        tray.step(180.0, 920.0);
        assert!(tray.closing_menu().is_none());
        assert!(tray.open_menu_at(&Hit::Card(id), (900.0, 240.0), 200.0));
        let flipped = tray.menu_surface();
        assert!(flipped.anchor.0 > 0.5 && flipped.x > 0.0 && flipped.y > 0.0);
    }

    #[test]
    fn ct5_groups_submenu_highlight_press_and_close_animation() {
        let (mut tray, id) = sample_card_tray();
        assert!(tray.open_menu_at(&Hit::Card(id), (40.0, 80.0), 10.0));
        tray.set_hover(&Hit::Groups, 20.0);
        assert!(tray.submenu_pose().is_some());
        tray.set_hover(&Hit::Assign("Work".into()), 30.0);
        tray.step(80.0, 920.0);
        let first_top = tray.submenu_pill().unwrap().top;
        tray.set_hover(&Hit::Assign("Ideas".into()), 90.0);
        tray.step(110.0, 920.0);
        assert!(tray.submenu_pill().unwrap().top > first_top);
        tray.begin_press(&Hit::Assign("Ideas".into()), 110.0);
        tray.step(150.0, 920.0);
        assert!(tray.submenu_pill().unwrap().press > 0.1);
        tray.set_hover(&Hit::Copy, 160.0);
        assert!(tray.submenu_pose().is_none() && tray.closing_submenu_pose().is_some());
        tray.step(235.0, 920.0);
        assert!((0.01..0.99).contains(&tray.closing_submenu_pose().unwrap().opacity));
        tray.step(320.0, 920.0);
        assert!(tray.closing_submenu_pose().is_none());
    }

    #[test]
    fn blur_dismiss_animates_menu_and_fades_modal_backdrop_dim() {
        let (mut tray, id) = sample_card_tray();
        assert!(tray.open_menu_at(&Hit::Card(id), (40.0, 80.0), 10.0));
        tray.step(60.0, 920.0);
        tray.dismiss_overlay_animated(60.0);
        assert!(matches!(tray.overlay, Overlay::None));
        assert!(tray.closing_menu().is_some());
        tray.step(240.0, 920.0);
        assert!(tray.closing_menu().is_none());
        let _ = tray.press_at(Hit::Add, Modifiers::default(), 300.0);
        tray.step(600.0, 920.0);
        assert!(tray.modal_pose().dim > 0.9);
        tray.dismiss_overlay_animated(600.0);
        assert!(matches!(tray.overlay, Overlay::None));
        tray.step(900.0, 920.0);
        assert!(!tray.backdrop_dim_exiting());
        let mut mask = Mask::new(0, ClipboardKind::Image, 0.0, false).unwrap();
        mask.requested = true;
        mask.reveal(Zeroizing::new(String::new()), 10.0);
        assert!(mask.revealed());
    }

    #[test]
    fn ct7_lock_pin_dot_190ms_empty_caret_zero_and_confirm_exit_title() {
        let mut tray = Tray::default();
        let _ = tray.press_at(Hit::Category("Personal".into()), Modifiers::default(), 0.0);
        assert!(tray.lock_pose().caret_x.abs() < 1e-6);
        tray.step(190.0, 920.0);
        assert!((tray.lock_pose().panel_opacity - tray_ease_out(0.5)).abs() < 1e-4);
        tray.character_at('1', 400.0);
        tray.step(510.0, 920.0);
        assert!((tray.lock_pose().dots[0].scale - 1.22).abs() < 1e-4);
        tray.step(590.0, 920.0);
        assert!((tray.lock_pose().dots[0].scale - 1.0).abs() < 1e-4);
        for ch in ['2', '3', '4', '5', '6'] {
            tray.character_at(ch, 600.0);
        }
        assert!(
            tray.press_at(Hit::Accept, Modifiers::default(), 610.0)
                .is_none()
        );
        let _ = tray.press_at(Hit::Cancel, Modifiers::default(), 700.0);
        assert!(tray.lock_visible() && tray.lock_exiting_confirm());
        tray.set_motion_mode(true);
        let _ = tray.press_at(
            Hit::Category("Personal".into()),
            Modifiers::default(),
            1000.0,
        );
        tray.step(1040.0, 920.0);
        assert!((0.1..0.99).contains(&tray.lock_pose().panel_opacity));
        assert!(tray.lock_pose().panel_y.abs() < 1e-6);
    }

    #[test]
    fn ct9_card_delete_reflow_waits_160ms_uses_ease_out_and_reduced_fades() {
        let mut tray = Tray::default();
        let snap = crate::compare::sample_cards();
        let id1 = snap.page.cards[1].entry.id;
        let mut delta = snap.clone();
        delta.page.cards.remove(0);
        tray.data = snap.clone();
        tray.fx.lifecycle.record_layout(&tray.data.page.cards);
        tray.replace_cards(delta.clone(), 1000.0);
        tray.step(1080.0, 920.0);
        let ghost = &tray.departing_cards()[0];
        assert!((ghost.opacity - (1.0 - tray_ease_out(0.5))).abs() < 1e-4);
        assert!((tray.card_anim_pose(id1).x_offset - 222.0).abs() < 1e-4);
        tray.step(1280.0, 920.0);
        let expected_x = mix(222.0, 0.0, tray_ease_out(0.5));
        assert!((tray.card_anim_pose(id1).x_offset - expected_x).abs() < 1e-3);
        tray.step(1410.0, 920.0);
        assert!(tray.card_anim_pose(id1).x_offset.abs() < 1e-4);
        tray.set_motion_mode(true);
        tray.data = snap;
        tray.fx.lifecycle.record_layout(&tray.data.page.cards);
        tray.replace_cards(delta, 2000.0);
        tray.step(2040.0, 920.0);
        assert!((0.01..0.99).contains(&tray.departing_cards()[0].opacity));
        assert!(tray.card_anim_pose(id1).x_offset.abs() < 1e-4);
        tray.step(2085.0, 920.0);
        assert!(tray.departing_cards().is_empty());
    }

    #[test]
    fn ct10_ct11_import_progress_and_category_drop_dim_tween() {
        let mut tray = Tray::default();
        tray.set_import_progress(Some(0.45), 0.0);
        tray.step(190.0, 920.0);
        let enter = tray.chrome_pose();
        assert_eq!(enter.import_progress, Some(0.45));
        assert!((enter.import_opacity - 0.875).abs() < 1e-4 && enter.import_y > 0.5);
        tray.step(380.0, 920.0);
        assert!((tray.chrome_pose().import_opacity - 1.0).abs() < 1e-4);
        tray.set_import_progress(None, 400.0);
        tray.step(490.0, 920.0);
        let exit = tray.chrome_pose();
        assert_eq!(exit.import_progress, Some(0.45));
        assert!((exit.import_opacity - 0.125).abs() < 1e-4 && exit.import_y > 4.0);
        tray.step(585.0, 920.0);
        assert!(tray.chrome_pose().import_progress.is_none());
        tray.set_drop_category_hover(Some("Pin"), true, 700.0);
        tray.step(770.0, 920.0);
        assert!((0.701..0.999).contains(&tray.category_pose("Pin").drop_dim));
        tray.step(845.0, 920.0);
        assert!((tray.category_pose("Pin").drop_dim - 0.7).abs() < 1e-4);
        tray.set_drop_category_hover(None, true, 900.0);
        tray.step(1045.0, 920.0);
        assert!((tray.category_pose("Pin").drop_dim - 1.0).abs() < 1e-4);
    }
}

#[derive(Default, Clone, Copy)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Hit {
    #[default]
    Background,
    Backdrop,
    Category(String),
    Card(EntryId),
    Reveal(EntryId),
    CardCopy(EntryId),
    CardPin(EntryId),
    CardMenu(EntryId),
    Search,
    Clear,
    SelectAll,
    Empty,
    Delete,
    Add,
    Accept,
    Cancel,
    Copy,
    Pin,
    Details,
    DetailsCopy,
    DetailsReveal,
    Groups,
    MovePersonal,
    Archive,
    Assign(String),
    PinBack,
    ForgotPin,
    LabelField,
    ResetField,
}

impl Hit {
    pub fn card_id(&self) -> Option<EntryId> {
        match self {
            Self::Card(id)
            | Self::Reveal(id)
            | Self::CardCopy(id)
            | Self::CardPin(id)
            | Self::CardMenu(id) => Some(*id),
            _ => None,
        }
    }

    pub fn is_menu_action(&self) -> bool {
        matches!(
            self,
            Self::Copy
                | Self::Pin
                | Self::Details
                | Self::Groups
                | Self::MovePersonal
                | Self::Archive
                | Self::Delete
                | Self::Reveal(_)
                | Self::Assign(_)
        )
    }
}

#[derive(Default)]
pub enum Overlay {
    #[default]
    None,
    Menu(EntryId, f64, f64),
    Label(String),
    Confirm(Vec<EntryId>, bool),
    Approve(Approval),
    Private(Zeroizing<String>, Option<Zeroizing<String>>),
    Details(EntryId),
    ResetPersonal(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAxis {
    Cards,
    Category,
}

#[derive(Default)]
pub struct Scroll {
    pub offset: f64,
    pub elastic_x: f64,
    target: f64,
    last: f64,
    running: bool,
}

impl Scroll {
    fn constrain(&mut self, limit: f64) {
        let end = limit.max(0.0);
        self.offset = self.offset.clamp(0.0, end);
        self.target = self.target.clamp(0.0, end);
        if (self.offset - self.target).abs() < f64::EPSILON && self.elastic_x.abs() < 0.05 {
            self.elastic_x = 0.0;
            self.running = false;
        }
    }

    #[cfg(test)]
    fn by(&mut self, delta: f64, now: f64) {
        self.target += delta;
        self.last = now;
        self.running = true;
    }

    fn by_clamped(
        &mut self,
        (delta, limit): (f64, f64),
        (axis, now): (ScrollAxis, f64),
        reduced: bool,
    ) {
        let end = limit.max(0.0);
        if self.running {
            // Advance elapsed time before shifting the target so rapid wheel/touchpad
            // bursts never erase elapsed scroll progress.
            if now > self.last {
                self.step_axis((now, end), axis, reduced);
            }
        } else {
            self.target = self.offset;
            self.last = now;
        }
        let next = (self.target + delta).clamp(0.0, end);
        if !self.running && (next - self.offset).abs() < 0.5 && self.elastic_x.abs() < 0.1 {
            return;
        }
        self.target = next;
        if reduced {
            self.offset = next;
            self.elastic_x = 0.0;
            self.running = false;
        } else {
            self.running = true;
        }
    }

    pub fn scroll_to(&mut self, target: f64, now: f64, reduced: bool) {
        self.target = target.max(0.0);
        if !self.running {
            self.last = now;
        }
        if reduced {
            self.offset = self.target;
            self.elastic_x = 0.0;
            self.running = false;
        } else {
            self.running = true;
        }
    }

    pub fn set_overscroll(&mut self, excess: f64, reduced: bool) {
        self.elastic_x = category_overscroll(excess, reduced);
    }

    pub fn release_overscroll(&mut self, now: f64, reduced: bool) {
        if reduced || self.elastic_x.abs() <= 0.1 {
            self.elastic_x = 0.0;
            return;
        }
        self.target = self.offset;
        self.last = now;
        self.running = true;
    }

    #[cfg(test)]
    fn step(&mut self, now: f64, limit: f64, category: bool) {
        let axis = if category {
            ScrollAxis::Category
        } else {
            ScrollAxis::Cards
        };
        self.step_axis((now, limit), axis, false);
    }

    fn step_axis(&mut self, (now, limit): (f64, f64), axis: ScrollAxis, reduced: bool) {
        let input = ScrollStepInput {
            scroll_target: self.target,
            scrollable_width: limit,
            current_offset: self.offset,
            current_elastic_x: self.elastic_x,
            seconds: ((now - self.last) / 1000.0).max(0.0),
            reduce_motion: reduced,
        };
        let step = match axis {
            ScrollAxis::Category => step_category_frame(input),
            ScrollAxis::Cards => step_cards_frame(input),
        };
        self.last = now;
        self.target = step.clamped_target;
        self.offset = step.next_offset;
        self.elastic_x = step.next_elastic_x;
        self.running = !step.stop;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CardPose {
    pub hover: f64,
    pub press: f64,
    pub select: f64,
    pub menu_angle: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextMove {
    Left,
    Right,
    Home,
    End,
}

#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub caret: usize,
    pub anchor: Option<usize>,
    pub scroll_x: f64,
    pub blink_start: f64,
    pub preedit: String,
    pub dragging: bool,
}

impl TextField {
    pub fn caret_pos(&self, text: &str) -> usize {
        if self.caret <= text.len() && text.is_char_boundary(self.caret) {
            self.caret
        } else {
            text.len()
        }
    }

    pub fn selection(&self, text: &str) -> std::ops::Range<usize> {
        let caret = self.caret_pos(text);
        let anchor = self
            .anchor
            .filter(|&at| at <= text.len() && text.is_char_boundary(at))
            .unwrap_or(caret);
        anchor.min(caret)..anchor.max(caret)
    }

    pub fn selected_text<'a>(&self, text: &'a str) -> &'a str {
        &text[self.selection(text)]
    }

    pub fn reset(&mut self, now: f64) {
        self.caret = 0;
        self.anchor = None;
        self.scroll_x = 0.0;
        self.blink_start = now;
        self.preedit.clear();
        self.dragging = false;
    }

    pub fn select_all(&mut self, text: &str, now: f64) {
        self.anchor = Some(0);
        self.caret = text.len();
        self.blink_start = now;
    }

    pub fn select_word(&mut self, text: &str, now: f64) {
        let range = crate::text::word_range(text, self.caret_pos(text));
        self.anchor = Some(range.start);
        self.caret = range.end;
        self.blink_start = now;
    }

    pub fn place(&mut self, text: &str, (byte_pos, now): (usize, f64), extend: bool) {
        let clamped = text.floor_char_boundary(byte_pos.min(text.len()));
        if extend && self.anchor.is_none() {
            self.anchor = Some(self.caret_pos(text));
        } else if !extend {
            self.anchor = None;
        }
        self.caret = clamped;
        self.blink_start = now;
    }

    pub fn move_cursor(&mut self, text: &str, (dir, mods): (TextMove, Modifiers), now: f64) {
        let caret = self.caret_pos(text);
        let sel = self.selection(text);
        let collapse = !mods.shift && !sel.is_empty();
        let next = match dir {
            TextMove::Home => 0,
            TextMove::End => text.len(),
            TextMove::Left if collapse => sel.start,
            TextMove::Right if collapse => sel.end,
            TextMove::Left if mods.control => word_left(text, caret),
            TextMove::Right if mods.control => word_right(text, caret),
            TextMove::Left => text.floor_char_boundary(caret.saturating_sub(1)),
            TextMove::Right => text.ceil_char_boundary((caret + 1).min(text.len())),
        };
        self.place(text, (next, now), mods.shift);
    }

    pub fn insert(&mut self, text: &mut String, input: &str, (limit, now): (usize, f64)) -> bool {
        let range = self.selection(text);
        let kept = text.chars().count() - text[range.clone()].chars().count();
        let avail = limit.saturating_sub(kept);
        let clean: String = input
            .chars()
            .filter(|ch| !ch.is_control())
            .take(avail)
            .collect();
        if clean.is_empty() && range.is_empty() {
            return false;
        }
        let next_caret = range.start + clean.len();
        text.replace_range(range, &clean);
        self.caret = next_caret;
        self.anchor = None;
        self.blink_start = now;
        true
    }

    pub fn backspace(&mut self, text: &mut String, word: bool, now: f64) -> bool {
        let mut range = self.selection(text);
        if range.is_empty() {
            if range.start == 0 {
                return false;
            }
            range.start = if word {
                word_left(text, range.start)
            } else {
                text.floor_char_boundary(range.start.saturating_sub(1))
            };
        }
        text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.blink_start = now;
        true
    }

    pub fn delete(&mut self, text: &mut String, word: bool, now: f64) -> bool {
        let mut range = self.selection(text);
        if range.is_empty() {
            if range.end >= text.len() {
                return false;
            }
            range.end = if word {
                word_right(text, range.end)
            } else {
                text.ceil_char_boundary((range.end + 1).min(text.len()))
            };
        }
        text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.blink_start = now;
        true
    }

    pub fn cut(&mut self, text: &mut String, now: f64) -> Option<String> {
        let range = self.selection(text);
        if range.is_empty() {
            return None;
        }
        let taken = text[range.clone()].to_owned();
        text.replace_range(range.clone(), "");
        self.caret = range.start;
        self.anchor = None;
        self.blink_start = now;
        Some(taken)
    }

    pub fn caret_alpha(&self, now: f64, reduced: bool) -> f64 {
        if reduced {
            return 1.0;
        }
        let elapsed = (now - self.blink_start).max(0.0);
        let phase = (elapsed / 520.0).rem_euclid(2.0);
        if phase < 1.0 { 1.0 } else { 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControlPose {
    pub hover: f64,
    pub press: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CategoryInteractionPose {
    pub hover: f64,
    pub press: f64,
    pub drop_dim: f64,
}

impl Default for CategoryInteractionPose {
    fn default() -> Self {
        Self {
            hover: 0.0,
            press: 0.0,
            drop_dim: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuPill {
    pub top: f64,
    pub height: f64,
    pub width_scale: f64,
    pub opacity: f64,
    pub danger: f64,
    pub press: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuSurfacePose {
    pub scale_x: f64,
    pub scale_y: f64,
    pub opacity: f64,
    pub x: f64,
    pub y: f64,
    pub anchor: (f64, f64),
}

fn cubic_out(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn cubic_in(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    clamped * clamped * clamped
}

fn quad_out(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv
}

fn tray_ease_out(t: f64) -> f64 {
    spline(t, (0.23, 1.0), (0.32, 1.0))
}

fn back_out_amp(t: f64, amplitude: f64) -> f64 {
    let rev = 1.0 - t.clamp(0.0, 1.0);
    1.0 - rev * (rev * rev - amplitude * (rev * std::f64::consts::PI).sin())
}

fn now_utc_ticks() -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    const TICKS_PER_SEC: i64 = 10_000_000;
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(dur.as_secs()).unwrap_or(i64::MAX / TICKS_PER_SEC);
    let sub = i64::from(dur.subsec_nanos() / 100);
    UNIX_EPOCH_TICKS
        .saturating_add(secs.saturating_mul(TICKS_PER_SEC))
        .saturating_add(sub)
}

#[derive(Clone, Copy, Debug, Default)]
enum Ease {
    #[default]
    Tray,
    Quad,
    Cubic,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Tween {
    pub value: f64,
    from: f64,
    target: f64,
    start: f64,
    duration: f64,
    ease: Ease,
    running: bool,
}

impl Tween {
    fn settled(value: f64) -> Self {
        Self {
            value,
            from: value,
            target: value,
            start: 0.0,
            duration: 0.0,
            ease: Ease::Tray,
            running: false,
        }
    }

    fn snap(&mut self, value: f64) {
        *self = Self::settled(value);
    }

    fn retarget(&mut self, target: f64, now: f64, duration: f64) {
        self.retarget_ease(target, (now, duration), Ease::Tray);
    }

    fn retarget_ease(&mut self, target: f64, (now, duration): (f64, f64), ease: Ease) {
        self.step(now);
        if (self.target - target).abs() <= f64::EPSILON && !self.running {
            return;
        }
        if duration <= 0.0 || (self.value - target).abs() <= 0.0005 {
            self.snap(target);
            return;
        }
        self.from = self.value;
        self.target = target;
        self.start = now;
        self.duration = duration;
        self.ease = ease;
        self.running = true;
    }

    fn retarget_mode(&mut self, target: f64, (now, duration): (f64, f64), mode: MotionMode) {
        let dur = if mode == MotionMode::Reduced {
            0.0
        } else {
            duration
        };
        self.retarget(target, now, dur);
    }

    fn step(&mut self, now: f64) -> bool {
        if !self.running {
            return false;
        }
        let elapsed = progress(now - self.start, self.duration);
        let eased = match self.ease {
            Ease::Tray => tray_ease_out(elapsed),
            Ease::Quad => quad_out(elapsed),
            Ease::Cubic => cubic_out(elapsed),
        };
        self.value = mix(self.from, self.target, eased);
        if elapsed >= 1.0 {
            self.value = self.target;
            self.running = false;
        }
        true
    }
}

pub const MENU_ROW_H: f64 = 28.0;
pub const MENU_SEP_H: f64 = 9.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuRow {
    Action(Hit),
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuNavKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
}

#[derive(Clone, Copy, Debug)]
struct ClosingSurface {
    start: f64,
    from_opacity: f64,
    from_scale_x: f64,
    from_scale_y: f64,
    from_x: f64,
    from_y: f64,
    anchor: (f64, f64),
    pose: MenuSurfacePose,
}

impl ClosingSurface {
    fn from_state(surface: &MenuSurfaceMotionState, anchor: (f64, f64), now: f64) -> Self {
        let from_opacity = surface.opacity.clamp(0.0, 1.0);
        let from_scale_x = surface.scale_x.clamp(0.85, 1.05);
        let from_scale_y = surface.scale_y.clamp(0.85, 1.05);
        let pose = MenuSurfacePose {
            scale_x: from_scale_x,
            scale_y: from_scale_y,
            opacity: from_opacity,
            x: surface.x,
            y: surface.y,
            anchor,
        };
        Self {
            start: now,
            from_opacity,
            from_scale_x,
            from_scale_y,
            from_x: surface.x,
            from_y: surface.y,
            anchor,
            pose,
        }
    }

    fn step(&mut self, now: f64) -> bool {
        let t = progress(now - self.start, 150.0);
        let eased = tray_ease_out(t);
        self.pose = MenuSurfacePose {
            scale_x: mix(self.from_scale_x, 0.97, eased),
            scale_y: mix(self.from_scale_y, 0.98, eased),
            opacity: mix(self.from_opacity, 0.0, eased),
            x: mix(self.from_x, (self.anchor.0 - 0.5) * 6.0, eased),
            y: mix(self.from_y, (self.anchor.1 - 0.5) * 6.0, eased),
            anchor: self.anchor,
        };
        t < 1.0
    }
}

#[derive(Clone, Debug)]
pub struct ClosingMenu {
    pub id: EntryId,
    pub x: f64,
    pub y: f64,
    surface: ClosingSurface,
    pub opacity: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub anchor: (f64, f64),
}

impl ClosingMenu {
    fn new((id, x, y): (EntryId, f64, f64), surface: ClosingSurface) -> Self {
        let pose = surface.pose;
        Self {
            id,
            x,
            y,
            surface,
            opacity: pose.opacity,
            scale_x: pose.scale_x,
            scale_y: pose.scale_y,
            offset_x: pose.x,
            offset_y: pose.y,
            anchor: pose.anchor,
        }
    }

    fn step(&mut self, now: f64) -> bool {
        let alive = self.surface.step(now);
        let pose = self.surface.pose;
        self.opacity = pose.opacity;
        self.scale_x = pose.scale_x;
        self.scale_y = pose.scale_y;
        self.offset_x = pose.x;
        self.offset_y = pose.y;
        alive
    }
}

struct HighlightPill {
    shape: NavPillSpringState,
    fade: NavHoverSpringState,
    press: Tween,
    target: (f64, f64),
    state: PillState,
    moving: bool,
}

impl Default for HighlightPill {
    fn default() -> Self {
        Self {
            shape: NavPillSpringState {
                top: 0.0,
                bottom: MENU_ROW_H,
                top_velocity: 0.0,
                bottom_velocity: 0.0,
                width_scale: 1.0,
                width_velocity: 0.0,
            },
            fade: NavHoverSpringState {
                y: 0.0,
                y_velocity: 0.0,
                opacity: 0.0,
                opacity_velocity: 0.0,
                selected_opacity: 0.0,
                selected_velocity: 0.0,
            },
            press: Tween::default(),
            target: (0.0, MENU_ROW_H),
            state: PillState::Unset,
            moving: false,
        }
    }
}

impl HighlightPill {
    fn select(&mut self, row: Option<(f64, f64)>, reduced: bool) {
        if let Some((top, height)) = row {
            if self.state == PillState::Unset || (!self.moving && self.fade.opacity <= f64::EPSILON)
            {
                self.shape = NavPillSpringState {
                    top,
                    bottom: top + height,
                    top_velocity: 0.0,
                    bottom_velocity: 0.0,
                    width_scale: 1.0,
                    width_velocity: 0.0,
                };
            }
            self.target = (top, height);
            self.state = PillState::Visible;
        } else if self.state == PillState::Visible {
            self.state = PillState::Hidden;
        }
        self.step_spring(0.0, reduced);
    }

    fn set_pressed(&mut self, pressed: bool, now: f64, mode: MotionMode) {
        let duration = if pressed { 80.0 } else { 180.0 };
        let target = if pressed { 1.0 } else { 0.0 };
        self.press.retarget_mode(target, (now, duration), mode);
    }

    fn active(&self) -> bool {
        self.moving || self.press.running
    }

    fn step_spring(&mut self, seconds: f64, reduced: bool) {
        let hidden = reduced || (!self.moving && self.fade.opacity <= f64::EPSILON);
        let (_, shape_done) = step_menu_highlight(
            &mut self.shape,
            MenuNavStepInput {
                target_y: self.target.0,
                item_height: self.target.1,
                elapsed_seconds: seconds,
                reduced_motion: hidden,
            },
        );
        let fade_done = step_nav_hover(
            &mut self.fade,
            NavHoverStepInput {
                target_y: 0.0,
                visible: self.state == PillState::Visible,
                selected: false,
                elapsed_seconds: seconds,
                reduced_motion: reduced,
            },
        );
        self.moving = !(shape_done && fade_done);
    }

    fn pill(&self, danger: f64) -> Option<MenuPill> {
        if self.fade.opacity <= 0.001 {
            return None;
        }
        Some(MenuPill {
            top: self.shape.top,
            height: (self.shape.bottom - self.shape.top).max(1.0),
            width_scale: self.shape.width_scale,
            opacity: self.fade.opacity.clamp(0.0, 1.0),
            danger: danger.clamp(0.0, 1.0),
            press: self.press.value.clamp(0.0, 1.0),
        })
    }
}

struct SubmenuMotion {
    surface: MenuSurfaceMotionState,
    anchor: (f64, f64),
    moving: bool,
    highlight: HighlightPill,
}

impl SubmenuMotion {
    fn open(anchor: (f64, f64), mode: MotionMode) -> Self {
        let mut surface = settled_menu_surface();
        let moving = mode != MotionMode::Reduced;
        if moving {
            surface.scale_x = 0.98;
            surface.scale_y = 0.987;
            surface.opacity = 0.0;
            surface.x = (anchor.0 - 0.5) * 6.0;
            surface.y = (anchor.1 - 0.5) * 6.0;
        }
        Self {
            surface,
            anchor,
            moving,
            highlight: HighlightPill::default(),
        }
    }

    fn active(&self) -> bool {
        self.moving || self.highlight.active()
    }

    fn step_springs(&mut self, seconds: f64, reduced: bool) {
        if self.moving {
            self.moving = !step_menu_surface(&mut self.surface, seconds, reduced);
        }
        if self.highlight.moving {
            self.highlight.step_spring(seconds, reduced);
        }
    }

    fn pose(&self) -> MenuSurfacePose {
        MenuSurfacePose {
            scale_x: self.surface.scale_x.clamp(0.85, 1.05),
            scale_y: self.surface.scale_y.clamp(0.85, 1.05),
            opacity: self.surface.opacity.clamp(0.0, 1.0),
            x: self.surface.x,
            y: self.surface.y,
            anchor: self.anchor,
        }
    }
}

fn settled_menu_surface() -> MenuSurfaceMotionState {
    MenuSurfaceMotionState {
        scale_x: 1.0,
        scale_y: 1.0,
        opacity: 1.0,
        x: 0.0,
        y: 0.0,
        x_velocity: 0.0,
        y_velocity: 0.0,
        scale_x_velocity: 0.0,
        scale_y_velocity: 0.0,
        opacity_velocity: 0.0,
    }
}

#[derive(Default, PartialEq, Eq)]
enum PillState {
    #[default]
    Unset,
    Visible,
    Hidden,
}

struct MenuMotion {
    highlight: HighlightPill,
    surface: MenuSurfaceMotionState,
    anchor: (f64, f64),
    danger: Tween,
    surface_moving: bool,
    last: f64,
    closing: Option<ClosingMenu>,
    submenu: Option<SubmenuMotion>,
    closing_submenu: Option<ClosingSurface>,
}

impl Default for MenuMotion {
    fn default() -> Self {
        Self {
            highlight: HighlightPill::default(),
            surface: settled_menu_surface(),
            anchor: (0.0, 0.05),
            danger: Tween::default(),
            surface_moving: false,
            last: 0.0,
            closing: None,
            submenu: None,
            closing_submenu: None,
        }
    }
}

impl MenuMotion {
    fn reset(&mut self, anchor: (f64, f64), animate_open: bool, (now, mode): (f64, MotionMode)) {
        let closing = self.closing.take();
        *self = Self::default();
        self.anchor = anchor;
        self.last = now;
        if animate_open && mode != MotionMode::Reduced {
            self.surface.scale_x = 0.95;
            self.surface.scale_y = 0.9675;
            self.surface.opacity = 0.0;
            self.surface.x = if anchor.0 <= 0.5 { -6.0 } else { 6.0 };
            self.surface.y = if anchor.1 <= 0.5 { -4.0 } else { 4.0 };
            self.surface_moving = true;
        } else if !animate_open {
            self.closing = closing;
        }
    }

    fn start_close(&mut self, menu: (EntryId, f64, f64), now: f64, mode: MotionMode) {
        let reduced = mode == MotionMode::Reduced;
        if self.surface_moving {
            let seconds = ((now - self.last) * 0.001).clamp(0.0, 0.05);
            if seconds > 0.0 || reduced {
                self.surface_moving = !step_menu_surface(&mut self.surface, seconds, reduced);
            }
            self.last = now;
        }
        self.submenu = None;
        self.closing_submenu = None;
        if reduced {
            self.closing = None;
            return;
        }
        let surface = ClosingSurface::from_state(&self.surface, self.anchor, now);
        self.closing = Some(ClosingMenu::new(menu, surface));
    }

    fn open_submenu(&mut self, anchor: (f64, f64), now: f64, mode: MotionMode) {
        if self.submenu.is_some() {
            return;
        }
        self.last = now;
        self.closing_submenu = None;
        self.submenu = Some(SubmenuMotion::open(anchor, mode));
    }

    fn close_submenu(&mut self, now: f64, mode: MotionMode) {
        let Some(mut sub) = self.submenu.take() else {
            return;
        };
        if mode == MotionMode::Reduced {
            self.closing_submenu = None;
            return;
        }
        if sub.moving {
            let seconds = ((now - self.last) * 0.001).clamp(0.0, 0.05);
            if seconds > 0.0 {
                let _ = step_menu_surface(&mut sub.surface, seconds, false);
            }
            self.last = now;
        }
        self.closing_submenu = Some(ClosingSurface::from_state(&sub.surface, sub.anchor, now));
    }

    fn select(&mut self, row: Option<(f64, f64)>, (now, mode): (f64, MotionMode), danger: bool) {
        self.step(now, mode);
        self.last = now;
        if row.is_some() {
            let danger_target = if danger { 1.0 } else { 0.0 };
            self.danger.retarget_mode(danger_target, (now, 140.0), mode);
        }
        self.highlight.select(row, mode == MotionMode::Reduced);
    }

    fn select_submenu(&mut self, row: Option<(f64, f64)>, (now, mode): (f64, MotionMode)) {
        self.step(now, mode);
        self.last = now;
        if let Some(sub) = &mut self.submenu {
            sub.highlight.select(row, mode == MotionMode::Reduced);
        }
    }

    fn set_pressed(&mut self, pressed: bool, now: f64, mode: MotionMode) {
        self.highlight.set_pressed(pressed, now, mode);
    }

    fn set_submenu_pressed(&mut self, pressed: bool, now: f64, mode: MotionMode) {
        if let Some(sub) = &mut self.submenu {
            sub.highlight.set_pressed(pressed, now, mode);
        }
    }

    fn active(&self) -> bool {
        self.highlight.active()
            || self.surface_moving
            || self.danger.running
            || self.closing.is_some()
            || self.closing_submenu.is_some()
            || self.submenu.as_ref().is_some_and(SubmenuMotion::active)
    }

    fn step_springs(&mut self, seconds: f64, reduced: bool) {
        if seconds <= 0.0 && !reduced {
            return;
        }
        if self.highlight.moving {
            self.highlight.step_spring(seconds, reduced);
        }
        if self.surface_moving {
            self.surface_moving = !step_menu_surface(&mut self.surface, seconds, reduced);
        }
        if let Some(sub) = &mut self.submenu {
            sub.step_springs(seconds, reduced);
        }
    }

    fn step_closing(&mut self, now: f64) {
        if let Some(closing) = &mut self.closing
            && !closing.step(now)
        {
            self.closing = None;
        }
        if let Some(sub) = &mut self.closing_submenu
            && !sub.step(now)
        {
            self.closing_submenu = None;
        }
    }

    fn step(&mut self, now: f64, mode: MotionMode) -> bool {
        if !self.active() {
            return false;
        }
        let reduced = mode == MotionMode::Reduced;
        let seconds = ((now - self.last) * 0.001).clamp(0.0, 0.05);
        self.last = now;
        self.step_springs(seconds, reduced);
        self.step_closing(now);
        self.danger.step(now);
        self.highlight.press.step(now);
        if let Some(sub) = &mut self.submenu {
            sub.highlight.press.step(now);
        }
        true
    }

    fn pill(&self) -> Option<MenuPill> {
        self.highlight.pill(self.danger.value)
    }

    fn submenu_pill(&self) -> Option<MenuPill> {
        self.submenu
            .as_ref()
            .and_then(|sub| sub.highlight.pill(0.0))
    }

    fn surface_pose(&self) -> MenuSurfacePose {
        MenuSurfacePose {
            scale_x: self.surface.scale_x.clamp(0.85, 1.05),
            scale_y: self.surface.scale_y.clamp(0.85, 1.05),
            opacity: self.surface.opacity.clamp(0.0, 1.0),
            x: self.surface.x,
            y: self.surface.y,
            anchor: self.anchor,
        }
    }

    fn submenu_pose(&self) -> Option<MenuSurfacePose> {
        self.submenu.as_ref().map(SubmenuMotion::pose)
    }

    fn closing_submenu_pose(&self) -> Option<MenuSurfacePose> {
        self.closing_submenu.as_ref().map(|sub| sub.pose)
    }
}

#[derive(Default)]
struct CategoryInteraction {
    drop_dim: HashMap<String, Tween>,
}

impl CategoryInteraction {
    fn sync_drop_hover(&mut self, target: Option<&str>, now: f64, mode: MotionMode) {
        let dur = if mode == MotionMode::Reduced {
            80.0
        } else {
            140.0
        };
        for (id, tween) in &mut self.drop_dim {
            if target != Some(id.as_str()) {
                tween.retarget(1.0, now, dur);
            }
        }
        if let Some(name) = target {
            self.drop_dim
                .entry(name.to_owned())
                .or_insert_with(|| Tween::settled(1.0))
                .retarget(0.7, now, dur);
        }
    }

    fn active(&self) -> bool {
        self.drop_dim.values().any(|tween| tween.running)
    }

    fn step(&mut self, now: f64) -> bool {
        let mut changed = false;
        for tween in self.drop_dim.values_mut() {
            changed |= tween.step(now);
        }
        self.drop_dim
            .retain(|_, tween| tween.running || (tween.value - 1.0).abs() > 0.0005);
        changed
    }

    fn drop_dim(&self, id: &str) -> f64 {
        self.drop_dim
            .get(id)
            .map_or(1.0, |tween| tween.value.clamp(0.7, 1.0))
    }

    fn clear(&mut self) {
        self.drop_dim.clear();
    }
}

#[derive(Default)]
struct TrayMotion {
    synced_hover: Hit,
    pressed: Option<Hit>,
    card_hover: HashMap<EntryId, Tween>,
    card_press: HashMap<EntryId, Tween>,
    card_select: HashMap<EntryId, Tween>,
    card_menu_angle: HashMap<EntryId, Tween>,
    control_hover: HashMap<Hit, Tween>,
    control_press: HashMap<Hit, Tween>,
    categories: CategoryInteraction,
    search_glow: Tween,
    menu: MenuMotion,
}

impl TrayMotion {
    fn active(&self) -> bool {
        self.search_glow.running
            || self.menu.active()
            || self.categories.active()
            || self.card_hover.values().any(|tween| tween.running)
            || self.card_press.values().any(|tween| tween.running)
            || self.card_select.values().any(|tween| tween.running)
            || self.card_menu_angle.values().any(|tween| tween.running)
            || self.control_hover.values().any(|tween| tween.running)
            || self.control_press.values().any(|tween| tween.running)
    }

    fn step(&mut self, now: f64, mode: MotionMode) -> bool {
        let mut changed =
            self.search_glow.step(now) | self.menu.step(now, mode) | self.categories.step(now);
        for tween in self
            .card_hover
            .values_mut()
            .chain(self.card_press.values_mut())
            .chain(self.card_select.values_mut())
            .chain(self.card_menu_angle.values_mut())
            .chain(self.control_hover.values_mut())
            .chain(self.control_press.values_mut())
        {
            changed |= tween.step(now);
        }
        self.prune();
        changed
    }

    fn prune(&mut self) {
        let keep = |tween: &Tween| tween.running || tween.value > f64::EPSILON;
        self.card_hover.retain(|_, tween| keep(tween));
        self.card_press.retain(|_, tween| keep(tween));
        self.card_select.retain(|_, tween| keep(tween));
        self.card_menu_angle.retain(|_, tween| keep(tween));
        self.control_hover.retain(|_, tween| keep(tween));
        self.control_press.retain(|_, tween| keep(tween));
    }

    fn sync_search(&mut self, target: f64, now: f64, mode: MotionMode) {
        self.search_glow.retarget_mode(target, (now, 160.0), mode);
    }

    fn sync_selection(&mut self, selected: &HashSet<EntryId>, now: f64, mode: MotionMode) {
        for (&id, tween) in &mut self.card_select {
            if !selected.contains(&id) {
                tween.retarget_mode(0.0, (now, 220.0), mode);
            }
        }
        for &id in selected {
            self.card_select
                .entry(id)
                .or_default()
                .retarget_mode(1.0, (now, 180.0), mode);
        }
    }

    fn release_press(&mut self, now: f64, mode: MotionMode) -> bool {
        let Some(prev) = self.pressed.take() else {
            return false;
        };
        if let Hit::Card(id) = prev {
            self.card_press
                .entry(id)
                .or_default()
                .retarget_mode(0.0, (now, 180.0), mode);
        } else {
            self.control_press
                .entry(prev)
                .or_default()
                .retarget_mode(0.0, (now, 180.0), mode);
        }
        self.menu.set_pressed(false, now, mode);
        self.menu.set_submenu_pressed(false, now, mode);
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinDotPose {
    pub opacity: f64,
    pub scale: f64,
}

impl Default for PinDotPose {
    fn default() -> Self {
        Self {
            opacity: 0.0,
            scale: 0.2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LockPose {
    pub panel_opacity: f64,
    pub panel_y: f64,
    pub shake_x: f64,
    pub caret_x: f64,
    pub caret_opacity: f64,
    pub forgot_hover: f64,
    pub dots: [PinDotPose; PASSCODE_LENGTH],
    pub exiting: bool,
}

#[derive(Clone, Copy, Default)]
struct PinDotTrack {
    start: f64,
    state: u8, // 0=empty, 1=filling, 2=filled, 3=clearing
}

impl PinDotTrack {
    fn pose(&self, now: f64, reduced: bool) -> PinDotPose {
        match self.state {
            1 if reduced => PinDotPose {
                opacity: 1.0,
                scale: 1.0,
            },
            1 => {
                let elapsed = (now - self.start).max(0.0);
                let opacity = cubic_out(progress(elapsed, 160.0));
                let scale = if elapsed < 110.0 {
                    mix(0.2, 1.22, cubic_out(progress(elapsed, 110.0)))
                } else {
                    mix(1.22, 1.0, cubic_out(progress(elapsed - 110.0, 80.0)))
                };
                PinDotPose { opacity, scale }
            }
            2 => PinDotPose {
                opacity: 1.0,
                scale: 1.0,
            },
            3 if !reduced => {
                let t = cubic_in(progress(now - self.start, 140.0));
                PinDotPose {
                    opacity: 1.0 - t,
                    scale: mix(1.0, 0.15, t),
                }
            }
            _ => PinDotPose::default(),
        }
    }
}

#[derive(Default)]
struct LockMotion {
    dots: [PinDotTrack; PASSCODE_LENGTH],
    prev_len: usize,
    caret_x: Tween,
    panel_start: Option<f64>,
    panel_state: u8, // 0=settled, 1=entering, 2=exiting
    exiting_confirm_step: bool,
    shake_start: Option<f64>,
    caret_blink_start: f64,
    forgot_hover: Tween,
    hint_key: Option<&'static str>,
    retry_until_ms: Option<f64>,
    last_now: f64,
}

fn pin_caret_target_x(len: usize) -> f64 {
    if len == 0 {
        return 0.0;
    }
    let clamped = i32::try_from(len.min(PASSCODE_LENGTH)).unwrap_or(6);
    f64::from(clamped - 3) * 19.0
}

fn eval_shake(elapsed: f64, keys: &[(f64, f64)]) -> f64 {
    let mut prev = (0.0, 0.0);
    for &(time, pos) in keys {
        if elapsed <= time {
            let span = (time - prev.0).max(1.0);
            return mix(prev.1, pos, ((elapsed - prev.0) / span).clamp(0.0, 1.0));
        }
        prev = (time, pos);
    }
    0.0
}

impl LockMotion {
    fn enter(&mut self, now: f64) {
        self.dots = [PinDotTrack::default(); PASSCODE_LENGTH];
        self.prev_len = 0;
        self.caret_x = Tween::settled(pin_caret_target_x(0));
        self.caret_blink_start = now;
        self.last_now = now;
        self.hint_key = None;
        self.exiting_confirm_step = false;
        self.panel_state = 1;
        self.panel_start = Some(now);
    }

    fn exit(&mut self, confirm_step: bool, now: f64) {
        self.last_now = now;
        self.shake_start = None;
        self.exiting_confirm_step = confirm_step;
        self.panel_state = 2;
        self.panel_start = Some(now);
    }

    fn reset_dots(&mut self, now: f64, mode: MotionMode) {
        self.sync_len(0, now, mode);
    }

    fn sync_len(&mut self, len: usize, now: f64, mode: MotionMode) {
        let clamped = len.min(PASSCODE_LENGTH);
        if clamped != self.prev_len {
            for (idx, dot) in self.dots.iter_mut().enumerate() {
                if idx < clamped && (dot.state == 0 || dot.state == 3) {
                    dot.state = if mode == MotionMode::Reduced { 2 } else { 1 };
                    dot.start = now;
                } else if idx >= clamped && (dot.state == 1 || dot.state == 2) {
                    dot.state = if mode == MotionMode::Reduced { 0 } else { 3 };
                    dot.start = now;
                }
            }
            self.prev_len = clamped;
            self.caret_x
                .retarget_mode(pin_caret_target_x(clamped), (now, 120.0), mode);
            self.caret_blink_start = now;
        }
        self.last_now = now;
    }

    fn trigger_shake(&mut self, key: &'static str, now: f64, mode: MotionMode) {
        self.hint_key = Some(key);
        self.last_now = now;
        self.shake_start = (mode != MotionMode::Reduced).then_some(now);
    }

    fn apply_unlock_failure(&mut self, res: ClipboardUnlockResult, now: f64, mode: MotionMode) {
        let key = match res.status {
            ClipboardUnlockStatus::RateLimited => "clipboard.pinRetryAfter",
            _ => "clipboard.wrongPin",
        };
        if res.retry_after_utc.0 > 0 {
            let rem_ticks = res.retry_after_utc.0.saturating_sub(now_utc_ticks()).max(0);
            let rem_ms = u32::try_from((rem_ticks / 10_000).min(i64::from(u32::MAX))).unwrap_or(0);
            self.retry_until_ms = (rem_ms > 0).then(|| now + f64::from(rem_ms));
        } else {
            self.retry_until_ms = None;
        }
        self.reset_dots(now, mode);
        self.trigger_shake(key, now, mode);
    }

    fn retry_seconds(&self, now: f64) -> Option<u32> {
        let until = self.retry_until_ms?;
        let rem_secs = ((until - now) / 1000.0).ceil();
        if rem_secs <= 0.0 {
            return None;
        }
        u32::try_from(format!("{rem_secs:.0}").parse::<i64>().unwrap_or(1).max(1)).ok()
    }

    fn active(&self) -> bool {
        self.panel_start.is_some()
            || self.shake_start.is_some()
            || self.caret_x.running
            || self.forgot_hover.running
            || self.retry_until_ms.is_some()
            || self.dots.iter().any(|d| d.state == 1 || d.state == 3)
    }

    fn step(&mut self, now: f64, mode: MotionMode) -> bool {
        self.last_now = now;
        let mut changed = self.caret_x.step(now) | self.forgot_hover.step(now);
        let reduced = mode == MotionMode::Reduced;
        for dot in &mut self.dots {
            if dot.state == 1 {
                changed = true;
                if reduced || now - dot.start >= 190.0 {
                    dot.state = 2;
                }
            } else if dot.state == 3 {
                changed = true;
                if reduced || now - dot.start >= 140.0 {
                    dot.state = 0;
                }
            }
        }
        changed |= self.step_panel_and_shake(now, reduced);
        if let Some(until) = self.retry_until_ms {
            changed = true;
            if now >= until {
                self.retry_until_ms = None;
                self.hint_key = None;
            }
        }
        changed
    }

    fn step_panel_and_shake(&mut self, now: f64, reduced: bool) -> bool {
        let mut changed = false;
        if let Some(start) = self.panel_start {
            let dur = if reduced {
                80.0
            } else if self.panel_state == 2 {
                280.0
            } else {
                380.0
            };
            changed = true;
            if now - start >= dur {
                self.panel_start = None;
                self.panel_state = 0;
            }
        }
        if let Some(start) = self.shake_start {
            changed = true;
            if reduced || now - start >= 290.0 {
                self.shake_start = None;
            }
        }
        changed
    }

    fn pose(&self, pin_len: usize, mode: MotionMode) -> LockPose {
        let now = self.last_now;
        let reduced = mode == MotionMode::Reduced;
        let (panel_opacity, panel_y) = self.panel_pose(now, reduced);
        let shake_x = self.shake_start.map_or(0.0, |start| {
            eval_shake(
                (now - start).max(0.0),
                &[
                    (55.0, -7.0),
                    (115.0, 6.0),
                    (175.0, -4.0),
                    (230.0, 2.5),
                    (290.0, 0.0),
                ],
            )
        });
        let caret_opacity = self.caret_opacity(pin_len, now, reduced);
        let dots = self.dot_poses(pin_len, now, reduced);
        LockPose {
            panel_opacity,
            panel_y,
            shake_x,
            caret_x: if self.prev_len == pin_len {
                self.caret_x.value
            } else {
                pin_caret_target_x(pin_len)
            },
            caret_opacity,
            forgot_hover: self.forgot_hover.value.clamp(0.0, 1.0),
            dots,
            exiting: self.panel_state == 2 && self.panel_start.is_some(),
        }
    }

    fn panel_pose(&self, now: f64, reduced: bool) -> (f64, f64) {
        match (self.panel_state, self.panel_start) {
            (1, Some(start)) => {
                let dur = if reduced { 80.0 } else { 380.0 };
                let frac = tray_ease_out(progress(now - start, dur));
                (frac, if reduced { 0.0 } else { mix(6.0, 0.0, frac) })
            }
            (2, Some(start)) => {
                let dur = if reduced { 80.0 } else { 280.0 };
                let frac = tray_ease_out(progress(now - start, dur));
                (1.0 - frac, if reduced { 0.0 } else { mix(0.0, 6.0, frac) })
            }
            _ => (1.0, 0.0),
        }
    }

    fn caret_opacity(&self, pin_len: usize, now: f64, reduced: bool) -> f64 {
        if pin_len >= PASSCODE_LENGTH {
            return 0.0;
        }
        if reduced {
            return 1.0;
        }
        let phase = ((now - self.caret_blink_start).max(0.0) / 520.0) * std::f64::consts::PI;
        0.15 + 0.85 * (0.5 + 0.5 * phase.cos())
    }

    fn dot_poses(&self, pin_len: usize, now: f64, reduced: bool) -> [PinDotPose; PASSCODE_LENGTH] {
        let mut dots = [PinDotPose::default(); PASSCODE_LENGTH];
        for (idx, dst) in dots.iter_mut().enumerate() {
            *dst = if self.dots[idx].state == 0 && idx < pin_len {
                PinDotPose {
                    opacity: 1.0,
                    scale: 1.0,
                }
            } else {
                self.dots[idx].pose(now, reduced)
            };
        }
        dots
    }
}

#[derive(Clone, Debug)]
pub struct DepartingCard {
    pub card: ClipboardSearchCard,
    pub x: f64,
    start: f64,
    pub opacity: f64,
    pub scale: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardAnimPose {
    pub opacity: f64,
    pub y: f64,
    pub x_offset: f64,
    pub scale: f64,
}

impl Default for CardAnimPose {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            y: 0.0,
            x_offset: 0.0,
            scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct CardTrack {
    kind: u8, // 0=none, 1=stagger, 2=arrive, 3=viewport
    start: f64,
    delay: f64,
    from_x: f64,
    reflow_start: f64,
}

impl CardTrack {
    fn new(kind: u8, start: f64, delay: f64) -> Self {
        Self {
            kind,
            start,
            delay,
            from_x: 0.0,
            reflow_start: 0.0,
        }
    }
}

#[derive(Default)]
enum PendingCards {
    #[default]
    Update,
    Opening(Option<f64>),
    Results,
}

#[derive(Default)]
struct CardLifecycle {
    tracks: HashMap<EntryId, CardTrack>,
    departing: Vec<DepartingCard>,
    last_x: HashMap<EntryId, f64>,
    seen_visible: HashSet<EntryId>,
    pending: PendingCards,
    last_now: f64,
}

impl CardLifecycle {
    fn arm_stagger(&mut self) {
        self.pending = PendingCards::Results;
        self.seen_visible.clear();
        self.last_x.clear();
    }

    fn settle(&mut self, cards: &[ClipboardSearchCard], visible_ids: &[EntryId]) {
        self.tracks.clear();
        self.departing.clear();
        self.pending = PendingCards::Update;
        self.record_layout(cards);
        self.seen_visible.clear();
        self.seen_visible.extend(visible_ids.iter().copied());
    }

    // Native cards are already ordered by their visual index.
    fn stagger(&mut self, cards: &[ClipboardSearchCard], now: f64, base: i32) {
        self.last_now = now;
        for (index, card) in (0..16).zip(cards) {
            if base > 0 && self.last_x.contains_key(&card.entry.id) {
                continue;
            }
            let delay = clipboard_motion_card_delay(index, index + 1, base);
            self.tracks
                .insert(card.entry.id, CardTrack::new(1, now, f64::from(delay)));
        }
    }

    fn apply_delta(
        &mut self,
        (old_cards, new_cards): (&[ClipboardSearchCard], &[ClipboardSearchCard]),
        (scroll_offset, width, now): (f64, f64, f64),
        reduced: bool,
    ) {
        self.last_now = now;
        if old_cards.is_empty() {
            self.record_layout(new_cards);
            return;
        }
        let new_ids: HashSet<EntryId> = new_cards.iter().map(|c| c.entry.id).collect();
        for (idx, card) in old_cards.iter().enumerate() {
            let x = 21.0 + layout_count(idx) * 222.0 - scroll_offset;
            if !new_ids.contains(&card.entry.id) && x + 210.0 > 14.0 && x < width - 14.0 {
                self.departing.push(DepartingCard {
                    card: card.clone(),
                    x: x + scroll_offset,
                    start: now,
                    opacity: 1.0,
                    scale: 1.0,
                    y: 0.0,
                });
            }
        }
        self.update_survivors_and_arrivals((old_cards, new_cards), (scroll_offset, now), reduced);
    }

    fn update_survivors_and_arrivals(
        &mut self,
        (old_cards, new_cards): (&[ClipboardSearchCard], &[ClipboardSearchCard]),
        (scroll_offset, now): (f64, f64),
        reduced: bool,
    ) {
        let old_ids: HashSet<EntryId> = old_cards.iter().map(|card| card.entry.id).collect();
        let reflow_start = if self.departing.is_empty() {
            now
        } else {
            now + 160.0
        };
        let mut next_x = HashMap::with_capacity(new_cards.len());
        for (idx, card) in new_cards.iter().enumerate() {
            let layout_x = 21.0 + layout_count(idx) * 222.0;
            let id = card.entry.id;
            if !old_ids.contains(&id) {
                self.tracks.insert(id, CardTrack::new(2, now, 0.0));
            } else if !reduced && let Some(&prev_x) = self.last_x.get(&id) {
                self.apply_reflow_track(id, (layout_x, prev_x, scroll_offset, reflow_start));
            }
            next_x.insert(id, layout_x);
        }
        self.last_x = next_x;
    }

    fn apply_reflow_track(
        &mut self,
        id: EntryId,
        (layout_x, prev_x, scroll_offset, now): (f64, f64, f64, f64),
    ) {
        let reflow = clipboard_motion_compute_reflow_offset(&ClipboardReflowInput {
            origin_x: layout_x - scroll_offset,
            rendered_offset_x: 0.0,
            scroll_offset,
            previous_x: prev_x,
            has_previous_layout: true,
            previous_layout_x: prev_x,
            same_transform: true,
        });
        if reflow.should_animate && reflow.offset_x.abs() > 0.5 {
            let entry = self.tracks.entry(id).or_default();
            entry.from_x = reflow.offset_x;
            entry.reflow_start = now;
        }
    }

    fn record_layout(&mut self, cards: &[ClipboardSearchCard]) {
        self.last_x.clear();
        for (idx, card) in cards.iter().enumerate() {
            self.last_x
                .insert(card.entry.id, 21.0 + layout_count(idx) * 222.0);
        }
    }

    fn sync_viewport(&mut self, visible: &[EntryId], now: f64) {
        self.last_now = now;
        if self.seen_visible.is_empty() {
            self.seen_visible.extend(visible.iter().copied());
            return;
        }
        for &id in visible {
            if self.seen_visible.insert(id) && !self.tracks.contains_key(&id) {
                self.tracks.insert(
                    id,
                    CardTrack {
                        kind: 3,
                        start: now,
                        delay: 0.0,
                        from_x: 0.0,
                        reflow_start: 0.0,
                    },
                );
            }
        }
    }

    fn active(&self) -> bool {
        !self.tracks.is_empty() || !self.departing.is_empty()
    }

    fn step(&mut self, now: f64, reduced: bool) -> bool {
        self.last_now = now;
        if !self.active() {
            return false;
        }
        let depart_dur = if reduced { 80.0 } else { 160.0 };
        self.departing.retain_mut(|ghost| {
            let t = progress(now - ghost.start, depart_dur);
            let eased = tray_ease_out(t);
            ghost.opacity = 1.0 - eased;
            ghost.scale = if reduced { 1.0 } else { mix(1.0, 0.96, eased) };
            ghost.y = if reduced { 0.0 } else { mix(0.0, 6.0, eased) };
            t < 1.0
        });
        self.tracks
            .retain(|_, tr| card_track_alive(tr, now, reduced));
        true
    }

    fn pose(&self, id: EntryId, reduced: bool) -> CardAnimPose {
        let Some(tr) = self.tracks.get(&id) else {
            return CardAnimPose::default();
        };
        let now = self.last_now;
        let (opacity, y, scale) = eval_card_track(tr, now, reduced);
        let x_offset = if !reduced && tr.from_x.abs() > 0.5 {
            let frac = tray_ease_out(progress(now - tr.reflow_start, 240.0));
            mix(tr.from_x, 0.0, frac)
        } else {
            0.0
        };
        CardAnimPose {
            opacity: opacity.clamp(0.0, 1.0),
            y,
            x_offset,
            scale,
        }
    }
}

fn card_track_alive(tr: &CardTrack, now: f64, reduced: bool) -> bool {
    if reduced {
        return matches!(tr.kind, 1..=3) && now - tr.start < 80.0;
    }
    let main_alive = match tr.kind {
        1 => now - tr.start < tr.delay + 400.0,
        2 => now - tr.start < 260.0,
        3 => now - tr.start < 180.0,
        _ => false,
    };
    let reflow_alive = tr.from_x.abs() > 0.5 && now - tr.reflow_start < 240.0;
    main_alive || reflow_alive
}

fn eval_card_track(tr: &CardTrack, now: f64, reduced: bool) -> (f64, f64, f64) {
    if reduced {
        let op = if matches!(tr.kind, 1..=3) {
            tray_ease_out(progress(now - tr.start, 80.0))
        } else {
            1.0
        };
        return (op, 0.0, 1.0);
    }
    match tr.kind {
        1 => {
            let elapsed = (now - tr.start - tr.delay).max(0.0);
            let op = tray_ease_out(progress(elapsed, 280.0));
            let dy = mix(18.0, 0.0, back_out_amp(progress(elapsed, 400.0), 0.28));
            (op, dy, 1.0)
        }
        2 => {
            let frac = tray_ease_out(progress(now - tr.start, 260.0));
            (frac, mix(8.0, 0.0, frac), mix(0.96, 1.0, frac))
        }
        3 => {
            let frac = tray_ease_out(progress(now - tr.start, 180.0));
            (frac, mix(6.0, 0.0, frac), 1.0)
        }
        _ => (1.0, 0.0, 1.0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CategoryPillPose {
    pub x: f64,
    pub width: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub pulse_opacity: f64,
    pub content_scale: f64,
    pub visible: bool,
}

impl Default for CategoryPillPose {
    fn default() -> Self {
        Self {
            x: 0.0,
            width: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            pulse_opacity: 0.0,
            content_scale: 1.0,
            visible: false,
        }
    }
}

#[derive(Default)]
struct CategoryPillState {
    active_id: String,
    from_x: f64,
    target_x: f64,
    width: f64,
    start: f64,
    motion: Option<CategoryPillMotion>,
    last_now: f64,
    initialized: bool,
}

impl CategoryPillState {
    fn sync(
        &mut self,
        active_id: &str,
        (content_x, width): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) {
        self.last_now = now;
        if width <= 0.0 {
            return;
        }
        if !self.initialized || mode == MotionMode::Reduced {
            active_id.clone_into(&mut self.active_id);
            (self.from_x, self.target_x, self.width) = (content_x, content_x, width);
            self.motion = None;
            self.initialized = true;
            return;
        }
        if self.active_id == active_id && (self.target_x - content_x).abs() < 0.5 {
            self.width = width;
            return;
        }
        let cur = self.pose();
        self.motion = category_pill_motion(&CategoryPillMotionInput {
            current_x: cur.x,
            current_width: (cur.width * cur.scale_x).max(1.0),
            target_x: content_x,
            target_width: width,
            motion_mode: CoreMotionMode::Normal,
        })
        .ok();
        active_id.clone_into(&mut self.active_id);
        (self.from_x, self.target_x, self.width, self.start) = (cur.x, content_x, width, now);
    }

    fn active(&self) -> bool {
        self.motion.is_some()
    }

    fn step(&mut self, now: f64) -> bool {
        self.last_now = now;
        let Some(m) = self.motion else {
            return false;
        };
        let dur = f64::from(m.duration_ms.max(1));
        if now - self.start >= dur {
            self.motion = None;
            self.from_x = self.target_x;
        }
        true
    }

    fn pose(&self) -> CategoryPillPose {
        if !self.initialized {
            return CategoryPillPose::default();
        }
        let Some(motion) = self.motion else {
            return CategoryPillPose {
                x: self.target_x,
                width: self.width,
                visible: true,
                ..CategoryPillPose::default()
            };
        };
        let elapsed = (self.last_now - self.start).max(0.0);
        let dur = f64::from(motion.duration_ms.max(1));
        let peak = f64::from(motion.peak_time_ms.max(1));
        let settle = f64::from(motion.settle_overshoot_time_ms.max(motion.peak_time_ms + 1));
        let (scale_x, scale_y) = eval_pill_scales(elapsed, motion, (peak, settle, dur));
        let (pulse_opacity, content_scale) = eval_pill_pulse(elapsed, motion, dur);
        CategoryPillPose {
            x: mix(
                self.from_x,
                self.target_x,
                cubic_out(progress(elapsed, dur)),
            ),
            width: self.width,
            scale_x,
            scale_y,
            pulse_opacity,
            content_scale,
            visible: true,
        }
    }
}

fn eval_pill_pulse(elapsed: f64, motion: CategoryPillMotion, dur: f64) -> (f64, f64) {
    let pulse = if elapsed < 70.0 {
        mix(
            0.0,
            motion.glow_peak_opacity,
            cubic_out(progress(elapsed, 70.0)),
        )
    } else {
        let tail = (dur - 70.0).max(1.0);
        mix(
            motion.glow_peak_opacity,
            0.0,
            cubic_out(progress(elapsed - 70.0, tail)),
        )
    };
    let content = if elapsed < 115.0 {
        mix(
            0.92,
            motion.content_pop_scale,
            cubic_out(progress(elapsed, 115.0)),
        )
    } else {
        mix(
            motion.content_pop_scale,
            1.0,
            cubic_out(progress(elapsed - 115.0, 130.0)),
        )
    };
    (pulse.clamp(0.0, 1.0), content)
}

fn eval_pill_scales(
    elapsed: f64,
    m: CategoryPillMotion,
    (peak, settle, dur): (f64, f64, f64),
) -> (f64, f64) {
    if elapsed < peak {
        let t = cubic_out(progress(elapsed, peak));
        (
            mix(m.start_scale_x, m.peak_scale_x, t),
            mix(1.0, m.dip_scale_y, t),
        )
    } else if elapsed < settle {
        let t = cubic_out(progress(elapsed - peak, settle - peak));
        (
            mix(m.peak_scale_x, m.settle_overshoot_scale_x, t),
            mix(m.dip_scale_y, m.rebound_scale_y, t),
        )
    } else {
        let t = cubic_out(progress(elapsed - settle, (dur - settle).max(1.0)));
        (
            mix(m.settle_overshoot_scale_x, 1.0, t),
            mix(m.rebound_scale_y, 1.0, t),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopiedPose {
    pub content_opacity: f64,
    pub scrim_opacity: f64,
    pub badge_opacity: f64,
    pub badge_scale: f64,
}

fn eval_copied_pose(elapsed: f64, reduced: bool) -> Option<CopiedPose> {
    if elapsed < 0.0 || elapsed >= 1840.0 {
        return None;
    }
    if reduced {
        return (elapsed < 1600.0).then_some(CopiedPose {
            content_opacity: 0.45,
            scrim_opacity: 1.0,
            badge_opacity: 1.0,
            badge_scale: 1.0,
        });
    }
    if elapsed < 1600.0 {
        let scrim = cubic_out(progress(elapsed, 200.0));
        let badge_scale = if elapsed < 130.0 {
            mix(0.70, 1.10, cubic_out(progress(elapsed, 130.0)))
        } else {
            mix(1.10, 1.0, cubic_out(progress(elapsed - 130.0, 90.0)))
        };
        return Some(CopiedPose {
            content_opacity: mix(1.0, 0.45, scrim),
            scrim_opacity: scrim,
            badge_opacity: scrim,
            badge_scale,
        });
    }
    let out = cubic_in(progress(elapsed - 1600.0, 240.0));
    Some(CopiedPose {
        content_opacity: mix(0.45, 1.0, out),
        scrim_opacity: 1.0 - out,
        badge_opacity: 1.0 - out,
        badge_scale: mix(1.0, 0.70, out),
    })
}

#[derive(Default)]
struct LassoState {
    active: bool,
    swept: bool,
    origin_content_x: f64,
    origin_y: f64,
    current_x: f64,
    current_y: f64,
    baseline: HashSet<EntryId>,
    scroll_speed: f64,
    last_scroll: f64,
}

impl LassoState {
    fn rect(&self, scroll_offset: f64, width: f64) -> Option<Rect> {
        if !self.active || !self.swept {
            return None;
        }
        let ox = (self.origin_content_x - scroll_offset).clamp(14.0, (width - 14.0).max(14.0));
        let cx = self.current_x.clamp(14.0, (width - 14.0).max(14.0));
        let oy = self.origin_y.clamp(78.0, 294.0);
        let cy = self.current_y.clamp(78.0, 294.0);
        let left = ox.min(cx);
        let top = oy.min(cy);
        Some([
            left,
            top,
            (ox.max(cx) - left).max(1.0),
            (oy.max(cy) - top).max(1.0),
        ])
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ModalPose {
    pub dim: f64,
    pub rim_pulse: f64,
    pub confirm_opacity: f64,
    pub confirm_y: f64,
    pub label_opacity: f64,
    pub label_scale: f64,
    pub label_y: f64,
    pub label_shake_x: f64,
    pub reset_opacity: f64,
    pub reset_y: f64,
    pub approve_opacity: f64,
    pub approve_y: f64,
    pub status_opacity: f64,
    pub status_y: f64,
    pub empty_opacity: f64,
    pub empty_y: f64,
    pub details_opacity: f64,
    pub details_y: f64,
}

struct LabelExit {
    start: f64,
    name: String,
    error: Option<&'static str>,
}

struct ConfirmExit {
    start: f64,
    count: usize,
    all: bool,
}

struct ResetExit {
    start: f64,
    text: String,
    error: Option<&'static str>,
}

struct ModalMotion {
    confirm_dim: Tween,
    confirm_pulse_start: Option<f64>,
    confirm_open: Option<f64>,
    confirm_exit: Option<ConfirmExit>,
    label_start: Option<f64>,
    label_exit: Option<LabelExit>,
    label_shake: Option<f64>,
    reset_open: Option<f64>,
    reset_exit: Option<ResetExit>,
    pub label_error: Option<&'static str>,
    pub details: Option<(EntryId, Box<DetailsData>)>,
    pub details_scroll: f64,
    details_start: Option<f64>,
    details_exit: Option<(f64, Box<DetailsData>)>,
    status_start: f64,
    status_end: f64,
    empty_opacity: Tween,
    approve_start: Option<f64>,
    last_now: f64,
}

impl Default for ModalMotion {
    fn default() -> Self {
        Self {
            confirm_dim: Tween::default(),
            confirm_pulse_start: None,
            confirm_open: None,
            confirm_exit: None,
            label_start: None,
            label_exit: None,
            label_shake: None,
            reset_open: None,
            reset_exit: None,
            label_error: None,
            details: None,
            details_scroll: 0.0,
            details_start: None,
            details_exit: None,
            status_start: 0.0,
            status_end: 0.0,
            empty_opacity: Tween::settled(1.0),
            approve_start: None,
            last_now: 0.0,
        }
    }
}

impl ModalMotion {
    fn retarget_dim(&mut self, target: f64, now: f64, mode: MotionMode) {
        let dur = if mode == MotionMode::Reduced {
            80.0
        } else {
            220.0
        };
        self.confirm_dim
            .retarget_ease(target, (now, dur), Ease::Quad);
    }

    fn open_confirm(&mut self, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.confirm_exit = None;
        self.confirm_open = Some(now);
        self.confirm_pulse_start = (mode != MotionMode::Reduced).then_some(now);
        self.retarget_dim(1.0, now, mode);
    }

    fn close_confirm(&mut self, (count, all): (usize, bool), now: f64, mode: MotionMode) {
        self.last_now = now;
        self.confirm_open = None;
        self.confirm_pulse_start = None;
        self.confirm_exit = Some(ConfirmExit {
            start: now,
            count,
            all,
        });
        if !self.confirm_dim.running && self.confirm_dim.value <= f64::EPSILON {
            self.confirm_dim.snap(1.0);
        }
        self.retarget_dim(0.0, now, mode);
    }

    fn open_label(&mut self, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.label_error = None;
        self.label_exit = None;
        self.label_shake = None;
        self.label_start = Some(now);
        self.retarget_dim(1.0, now, mode);
    }

    fn close_label(&mut self, name: String, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.label_start = None;
        self.label_shake = None;
        self.label_exit = Some(LabelExit {
            start: now,
            name,
            error: self.label_error.take(),
        });
        if !self.confirm_dim.running && self.confirm_dim.value <= f64::EPSILON {
            self.confirm_dim.snap(1.0);
        }
        self.retarget_dim(0.0, now, mode);
    }

    fn open_reset(&mut self, now: f64) {
        self.last_now = now;
        self.label_error = None;
        self.label_shake = None;
        self.reset_exit = None;
        self.reset_open = Some(now);
    }

    fn close_reset(&mut self, text: String, now: f64) {
        self.last_now = now;
        self.reset_open = None;
        self.label_shake = None;
        self.reset_exit = Some(ResetExit {
            start: now,
            text,
            error: self.label_error.take(),
        });
    }

    fn open_details(&mut self, now: f64) {
        self.last_now = now;
        self.details = None;
        self.details_scroll = 0.0;
        self.details_exit = None;
        self.details_start = Some(now);
    }

    fn shake_label(&mut self, key: &'static str, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.label_error = Some(key);
        self.label_shake = (mode != MotionMode::Reduced).then_some(now);
    }

    fn close_details(&mut self, now: f64) {
        self.last_now = now;
        self.details_start = None;
        if let Some((_, data)) = self.details.take() {
            self.details_exit = Some((now, data));
        }
        self.details_scroll = 0.0;
    }

    fn active(&self) -> bool {
        self.confirm_dim.running
            || self.confirm_pulse_start.is_some()
            || self.confirm_open.is_some()
            || self.confirm_exit.is_some()
            || self.label_start.is_some()
            || self.label_exit.is_some()
            || self.label_shake.is_some()
            || self.reset_open.is_some()
            || self.reset_exit.is_some()
            || self.details_start.is_some()
            || self.details_exit.is_some()
            || self.approve_start.is_some()
            || self.empty_opacity.running
            || (self.status_end > self.status_start && self.last_now < self.status_end)
    }

    fn step(&mut self, now: f64, reduced: bool) -> bool {
        self.last_now = now;
        let open_dur = if reduced { 80.0 } else { 380.0 };
        let exit_dur = if reduced { 80.0 } else { 180.0 };
        let mut changed = self.confirm_dim.step(now) | self.empty_opacity.step(now);
        changed |= expire_timer(&mut self.confirm_pulse_start, now, 520.0, reduced);
        changed |= expire_timer(&mut self.label_shake, now, 260.0, reduced);
        changed |= expire_timer(&mut self.approve_start, now, 380.0, reduced);
        changed |= expire_fade_timer(&mut self.confirm_open, now, open_dur);
        changed |= expire_fade_timer(&mut self.label_start, now, open_dur);
        changed |= expire_fade_timer(&mut self.reset_open, now, open_dur);
        changed |= expire_fade_timer(&mut self.details_start, now, open_dur);
        changed |= expire_exit(&mut self.confirm_exit, |e| e.start, (now, exit_dur));
        changed |= expire_exit(&mut self.label_exit, |e| e.start, (now, exit_dur));
        changed |= expire_exit(&mut self.reset_exit, |e| e.start, (now, exit_dur));
        changed |= expire_exit(&mut self.details_exit, |(s, _)| *s, (now, exit_dur));
        if self.status_end > self.status_start && now < self.status_end {
            changed = true;
        }
        changed
    }

    fn eval_dim(&self, has_backdrop_overlay: bool) -> f64 {
        if self.confirm_dim.running || self.confirm_dim.value > 0.0 {
            self.confirm_dim.value.clamp(0.0, 1.0)
        } else if has_backdrop_overlay {
            1.0
        } else {
            0.0
        }
    }

    fn eval_sheet_fades(&self, now: f64, reduced: bool) -> ((f64, f64), (f64, f64), (f64, f64)) {
        let confirm = eval_fade_slide(
            self.confirm_open,
            self.confirm_exit.as_ref().map(|e| e.start),
            now,
            reduced,
        );
        let reset = eval_fade_slide(
            self.reset_open,
            self.reset_exit.as_ref().map(|e| e.start),
            now,
            reduced,
        );
        let details = eval_fade_slide(
            self.details_start,
            self.details_exit.as_ref().map(|(s, _)| *s),
            now,
            reduced,
        );
        (confirm, reset, details)
    }

    fn pose(&self, has_backdrop_overlay: bool, mode: MotionMode) -> ModalPose {
        let (now, reduced) = (self.last_now, mode == MotionMode::Reduced);
        let ((confirm_opacity, confirm_y), (reset_opacity, reset_y), (details_opacity, details_y)) =
            self.eval_sheet_fades(now, reduced);
        let (label_opacity, label_scale, label_y) = self.eval_label(now, reduced);
        let (approve_opacity, approve_y) = self.eval_approve(now);
        let (status_opacity, status_y) = self.eval_status(now, reduced);
        let empty_opacity = self.empty_opacity.value.clamp(0.0, 1.0);
        ModalPose {
            dim: self.eval_dim(has_backdrop_overlay),
            rim_pulse: self.eval_rim_pulse(now),
            confirm_opacity,
            confirm_y,
            label_opacity,
            label_scale,
            label_y,
            label_shake_x: self.eval_label_shake(now),
            reset_opacity,
            reset_y,
            approve_opacity,
            approve_y,
            status_opacity,
            status_y,
            empty_opacity,
            empty_y: mix(6.0, 0.0, empty_opacity),
            details_opacity,
            details_y,
        }
    }

    fn eval_rim_pulse(&self, now: f64) -> f64 {
        self.confirm_pulse_start.map_or(0.0, |start| {
            let elapsed = (now - start).max(0.0);
            if elapsed < 260.0 {
                cubic_out(progress(elapsed, 260.0))
            } else {
                1.0 - cubic_out(progress(elapsed - 260.0, 260.0))
            }
        })
    }

    fn eval_label_shake(&self, now: f64) -> f64 {
        self.label_shake.map_or(0.0, |start| {
            eval_shake(
                (now - start).max(0.0),
                &[
                    (55.0, -7.0),
                    (110.0, 6.0),
                    (165.0, -4.0),
                    (215.0, 2.0),
                    (260.0, 0.0),
                ],
            )
        })
    }

    fn eval_approve(&self, now: f64) -> (f64, f64) {
        self.approve_start.map_or((1.0, 0.0), |start| {
            let frac = cubic_out(progress(now - start, 380.0));
            (frac, mix(6.0, 0.0, frac))
        })
    }

    fn eval_label(&self, now: f64, reduced: bool) -> (f64, f64, f64) {
        if let Some(start) = self.label_start {
            return eval_label_open((now - start).max(0.0), reduced);
        }
        if let Some(exit) = &self.label_exit {
            let e = (now - exit.start).max(0.0);
            if reduced {
                return (1.0 - cubic_out(progress(e, 80.0)), 1.0, 0.0);
            }
            let geom = tray_ease_out(progress(e, 160.0));
            let opacity = 1.0 - cubic_out(progress(e, 180.0));
            return (opacity, mix(1.0, 0.95, geom), mix(0.0, 6.0, geom));
        }
        (1.0, 1.0, 0.0)
    }

    fn eval_status(&self, now: f64, reduced: bool) -> (f64, f64) {
        if reduced || self.status_end <= self.status_start {
            return (1.0, 0.0);
        }
        let elapsed = (now - self.status_start).max(0.0);
        let total = (self.status_end - self.status_start).max(1.0);
        if elapsed < 380.0 {
            let t = cubic_out(progress(elapsed, 380.0));
            (t, mix(6.0, 0.0, t))
        } else if total - elapsed < 180.0 {
            let t = cubic_in(progress(180.0 - (total - elapsed), 180.0));
            (1.0 - t, mix(0.0, 6.0, t))
        } else {
            (1.0, 0.0)
        }
    }
}

fn eval_label_open(elapsed: f64, reduced: bool) -> (f64, f64, f64) {
    if reduced {
        return (cubic_out(progress(elapsed, 80.0)), 1.0, 0.0);
    }
    let scale = if elapsed < 150.0 {
        let t = spline(progress(elapsed, 150.0), (0.2, 0.85), (0.35, 1.0));
        mix(0.92, 1.02, t)
    } else {
        let t = spline(progress(elapsed - 150.0, 90.0), (0.4, 0.0), (0.2, 1.0));
        mix(1.02, 1.0, t)
    };
    let y = mix(10.0, 0.0, tray_ease_out(progress(elapsed, 220.0)));
    (cubic_out(progress(elapsed, 380.0)), scale, y)
}

fn eval_fade_slide(open: Option<f64>, exit: Option<f64>, now: f64, reduced: bool) -> (f64, f64) {
    if let Some(start) = open {
        let dur = if reduced { 80.0 } else { 380.0 };
        let frac = cubic_out(progress(now - start, dur));
        return (frac, if reduced { 0.0 } else { mix(6.0, 0.0, frac) });
    }
    if let Some(start) = exit {
        let dur = if reduced { 80.0 } else { 180.0 };
        let frac = cubic_out(progress(now - start, dur));
        return (1.0 - frac, if reduced { 0.0 } else { mix(0.0, 6.0, frac) });
    }
    (1.0, 0.0)
}

fn expire_timer(slot: &mut Option<f64>, now: f64, duration: f64, reduced: bool) -> bool {
    let Some(start) = *slot else {
        return false;
    };
    if reduced || now - start >= duration {
        *slot = None;
    }
    true
}

fn expire_fade_timer(slot: &mut Option<f64>, now: f64, duration: f64) -> bool {
    let Some(start) = *slot else {
        return false;
    };
    if now - start >= duration {
        *slot = None;
    }
    true
}

fn expire_exit<T>(
    slot: &mut Option<T>,
    start: impl FnOnce(&T) -> f64,
    (now, duration): (f64, f64),
) -> bool {
    let Some(item) = slot.as_ref() else {
        return false;
    };
    if now - start(item) >= duration {
        *slot = None;
    }
    true
}

#[derive(Clone, Copy, Debug)]
pub struct ChromePose {
    pub drop_border: f64,
    pub search_hint: f64,
    pub clear_opacity: f64,
    pub clear_y: f64,
    pub cards_fade: (f64, f64),
    pub cats_fade: (f64, f64),
    pub search_fade: (f64, f64),
    pub import_progress: Option<f64>,
    pub import_opacity: f64,
    pub import_y: f64,
}

struct ChromeMotion {
    drop_border: Tween,
    search_hint: Tween,
    clear_btn: Tween,
    cards_fade_l: Tween,
    cards_fade_r: Tween,
    cats_fade_l: Tween,
    cats_fade_r: Tween,
    search_fade_l: Tween,
    search_fade_r: Tween,
    import_progress: Option<f64>,
    import_fade: Tween,
    import_active: bool,
    pub scroll_categories_end: bool,
    edges_ready: u8,
}

impl Default for ChromeMotion {
    fn default() -> Self {
        Self {
            drop_border: Tween::settled(1.0),
            search_hint: Tween::settled(1.0),
            clear_btn: Tween::settled(0.0),
            cards_fade_l: Tween::settled(0.0),
            cards_fade_r: Tween::settled(0.0),
            cats_fade_l: Tween::settled(0.0),
            cats_fade_r: Tween::settled(0.0),
            search_fade_l: Tween::settled(0.0),
            search_fade_r: Tween::settled(0.0),
            import_progress: None,
            import_fade: Tween::settled(0.0),
            import_active: false,
            scroll_categories_end: false,
            edges_ready: 0,
        }
    }
}

impl ChromeMotion {
    fn set_import_progress(&mut self, value: Option<f64>, now: f64, mode: MotionMode) {
        if let Some(ratio) = value {
            self.import_progress = Some(ratio.clamp(0.0, 1.0));
            if !self.import_active {
                self.import_active = true;
                let dur = if mode == MotionMode::Reduced {
                    80.0
                } else {
                    380.0
                };
                self.import_fade.retarget_ease(1.0, (now, dur), Ease::Cubic);
            }
        } else if self.import_active {
            self.import_active = false;
            let dur = if mode == MotionMode::Reduced {
                80.0
            } else {
                180.0
            };
            self.import_fade.retarget_ease(0.0, (now, dur), Ease::Cubic);
        }
    }

    fn active(&self) -> bool {
        self.drop_border.running
            || self.search_hint.running
            || self.clear_btn.running
            || self.cards_fade_l.running
            || self.cards_fade_r.running
            || self.cats_fade_l.running
            || self.cats_fade_r.running
            || self.search_fade_l.running
            || self.search_fade_r.running
            || self.import_fade.running
    }

    fn step(&mut self, now: f64) -> bool {
        let changed = self.drop_border.step(now)
            | self.search_hint.step(now)
            | self.clear_btn.step(now)
            | self.cards_fade_l.step(now)
            | self.cards_fade_r.step(now)
            | self.cats_fade_l.step(now)
            | self.cats_fade_r.step(now)
            | self.search_fade_l.step(now)
            | self.search_fade_r.step(now)
            | self.import_fade.step(now);
        if !self.import_active && !self.import_fade.running && self.import_fade.value <= 0.001 {
            self.import_progress = None;
        }
        changed
    }

    fn sync_edges(
        &mut self,
        (cards_off, cards_lim): (f64, f64),
        (cats_off, cats_lim): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) {
        let dur = if self.edges_ready == 0 { 0.0 } else { 160.0 };
        self.edges_ready = 1;
        let target = |show: bool| if show { 1.0 } else { 0.0 };
        self.cards_fade_l
            .retarget_mode(target(cards_off > 1.0), (now, dur), mode);
        self.cards_fade_r.retarget_mode(
            target(cards_lim > 1.0 && cards_off < cards_lim - 1.0),
            (now, dur),
            mode,
        );
        self.cats_fade_l
            .retarget_mode(target(cats_off > 1.0), (now, dur), mode);
        self.cats_fade_r.retarget_mode(
            target(cats_lim > 1.0 && cats_off < cats_lim - 1.0),
            (now, dur),
            mode,
        );
    }

    fn pose(&self, query_non_empty: bool, mode: MotionMode) -> ChromePose {
        let clear_v = self.clear_btn.value.clamp(0.0, 1.0);
        let clear_y = mix(if query_non_empty { 3.0 } else { 6.0 }, 0.0, clear_v);
        let import_opacity = self.import_fade.value.clamp(0.0, 1.0);
        let import_y = if mode == MotionMode::Reduced {
            0.0
        } else {
            mix(6.0, 0.0, import_opacity)
        };
        let pair = |l: &Tween, r: &Tween| (l.value.clamp(0.0, 1.0), r.value.clamp(0.0, 1.0));
        ChromePose {
            drop_border: self.drop_border.value.clamp(0.0, 1.0),
            search_hint: self.search_hint.value.clamp(0.0, 1.0),
            clear_opacity: clear_v,
            clear_y,
            cards_fade: pair(&self.cards_fade_l, &self.cards_fade_r),
            cats_fade: pair(&self.cats_fade_l, &self.cats_fade_r),
            search_fade: pair(&self.search_fade_l, &self.search_fade_r),
            import_progress: self
                .import_progress
                .filter(|_| self.import_active || import_opacity > 0.001),
            import_opacity,
            import_y,
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum MotionMode {
    #[default]
    Full,
    Reduced,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropFeedbackPose {
    pub glow: f64,
    pub badge_opacity: f64,
    pub badge_scale: f64,
}

impl Default for DropFeedbackPose {
    fn default() -> Self {
        Self {
            glow: 0.0,
            badge_opacity: 0.0,
            badge_scale: 1.0,
        }
    }
}

#[derive(Default)]
struct DropFeedback {
    hover: bool,
    reduced: bool,
    glow: Tween,
    badge_start: Option<f64>,
    badge_opacity: f64,
    badge_scale: f64,
}

fn badge_scale_at(elapsed: f64, reduced: bool) -> f64 {
    if reduced {
        return 1.0;
    }
    if elapsed < 150.0 {
        let t = spline(progress(elapsed, 150.0), (0.2, 0.8), (0.25, 1.0));
        mix(0.85, 1.035, t)
    } else if elapsed < 260.0 {
        let t = spline(progress(elapsed - 150.0, 110.0), (0.25, 1.0), (0.5, 1.0));
        mix(1.035, 1.0, t)
    } else {
        1.0
    }
}

fn badge_opacity_at(elapsed: f64, reduced: bool) -> Option<f64> {
    let fade = if reduced { 80.0 } else { 180.0 };
    if elapsed < 650.0 {
        Some(1.0)
    } else if elapsed < 650.0 + fade {
        let t = spline(progress(elapsed - 650.0, fade), (0.23, 1.0), (0.32, 1.0));
        Some(1.0 - t)
    } else {
        None
    }
}

impl DropFeedback {
    fn set_hover(&mut self, active: bool, now: f64, mode: MotionMode) -> bool {
        if self.hover == active {
            return false;
        }
        self.hover = active;
        let reduced = mode == MotionMode::Reduced;
        let duration = if reduced { 80.0 } else { 140.0 };
        self.glow
            .retarget(if active { 0.65 } else { 0.0 }, now, duration);
        if active {
            self.badge_start = None;
            self.badge_opacity = 0.0;
            self.badge_scale = 1.0;
        }
        true
    }

    fn play(&mut self, now: f64, mode: MotionMode) {
        self.hover = false;
        self.reduced = mode == MotionMode::Reduced;
        let glow_dur = if self.reduced { 80.0 } else { 250.0 };
        self.glow = Tween {
            value: 1.0,
            from: 1.0,
            target: 0.0,
            start: now,
            duration: glow_dur,
            ease: Ease::Tray,
            running: true,
        };
        self.badge_start = Some(now);
        self.badge_opacity = 1.0;
        self.badge_scale = if self.reduced { 1.0 } else { 0.85 };
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn active(&self) -> bool {
        self.glow.running || self.badge_start.is_some()
    }

    fn step(&mut self, now: f64) -> bool {
        let mut changed = self.glow.step(now);
        if let Some(start) = self.badge_start {
            let elapsed = (now - start).max(0.0);
            if let Some(opacity) = badge_opacity_at(elapsed, self.reduced) {
                self.badge_opacity = opacity;
                self.badge_scale = badge_scale_at(elapsed, self.reduced);
            } else {
                self.badge_opacity = 0.0;
                self.badge_scale = 1.0;
                self.badge_start = None;
            }
            changed = true;
        }
        changed
    }

    fn pose(&self) -> DropFeedbackPose {
        DropFeedbackPose {
            glow: self.glow.value.clamp(0.0, 1.0),
            badge_opacity: self.badge_opacity.clamp(0.0, 1.0),
            badge_scale: if self.badge_opacity > 0.0 {
                self.badge_scale
            } else {
                1.0
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct CategorySlotGeom {
    pub id: String,
    pub x: f64,
    pub width: f64,
}

#[derive(Clone, Debug)]
pub struct CategoryPress {
    pub id: String,
    pub start: (f64, f64),
    pub grip_x: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug)]
pub struct ActiveReorder {
    pub id: String,
    pub source_index: usize,
    pub width: f64,
    pub height: f64,
    pub grip_x: f64,
    pub ghost_x: f64,
    pub ghost_y: f64,
    pub ghost_opacity: f64,
    pub valid: bool,
    pub before_id: Option<String>,
    pub pointer: (f64, f64),
}

#[derive(Clone, Debug)]
pub struct CategoryLanding {
    pub id: String,
    pub from_x: f64,
    pub to_x: f64,
    pub width: f64,
    pub start: f64,
    pub x: f64,
    pub scale: f64,
}

#[derive(Default)]
pub struct CategoryReorder {
    pub pressed: Option<CategoryPress>,
    pub active: Option<ActiveReorder>,
    shifts: HashMap<String, Tween>,
    pub gap_x: Tween,
    gap_placed: bool,
    pub ghost_scale: Tween,
    pub landing: Option<CategoryLanding>,
    last_scroll: f64,
}

impl CategoryReorder {
    pub fn animating(&self) -> bool {
        self.active.is_some()
            || self.landing.is_some()
            || self.gap_x.running
            || self.ghost_scale.running
            || self.shifts.values().any(|t| t.running)
    }

    pub fn shift_for(&self, id: &str) -> f64 {
        self.shifts.get(id).map_or(0.0, |tween| tween.value)
    }

    pub fn ghost_scale_value(&self) -> f64 {
        if self.active.is_some() {
            self.ghost_scale.value.max(1.0)
        } else {
            1.0
        }
    }

    fn cancel(&mut self) {
        self.pressed = None;
        self.active = None;
        self.shifts.clear();
        self.gap_x = Tween::default();
        self.gap_placed = false;
        self.ghost_scale = Tween::default();
        self.landing = None;
    }

    fn step_tweens(&mut self, now: f64) -> bool {
        let mut changed = self.gap_x.step(now) | self.ghost_scale.step(now);
        for tween in self.shifts.values_mut() {
            changed |= tween.step(now);
        }
        if let Some(land) = &mut self.landing {
            let t = progress(now - land.start, 150.0);
            let eased = spline(t, (0.23, 1.0), (0.32, 1.0));
            land.x = mix(land.from_x, land.to_x, eased);
            land.scale = mix(1.04, 1.0, eased);
            changed = true;
            if t >= 1.0 {
                self.landing = None;
            }
        }
        changed
    }
}

#[derive(Default)]
struct PendingPersonalDrop {
    entries: Vec<EntryId>,
    files: Vec<String>,
    payloads: Vec<DropPayload>,
}

impl PendingPersonalDrop {
    fn has_pending(&self) -> bool {
        !self.entries.is_empty() || !self.files.is_empty() || !self.payloads.is_empty()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.files.clear();
        self.payloads.clear();
    }

    fn payload_bytes(&self) -> usize {
        self.payloads
            .iter()
            .fold(0usize, |sum, p| sum.saturating_add(p.estimated_bytes()))
    }
}

pub fn category_reject_reason(category: &str) -> &'static str {
    match category {
        "Images" => "clipboard.categoryOnlyImages",
        "Links" => "clipboard.categoryOnlyLinks",
        "Files" => "clipboard.categoryOnlyFiles",
        _ => "clipboard.categoryMismatch",
    }
}

#[derive(Default)]
struct DropHoverState {
    category: Option<String>,
    last_reject: Option<String>,
    scroll_speed: f64,
    scroll_last: f64,
}

impl DropHoverState {
    fn clear(&mut self) {
        self.category = None;
        self.last_reject = None;
        self.scroll_speed = 0.0;
    }
}

static NEXT_ICON_REV: AtomicU64 = AtomicU64::new(1);

enum IconSlot {
    Pending(Arc<OnceLock<Option<Arc<RgbaImage>>>>),
    Ready(Arc<RgbaImage>, Tween, u64),
    Missing,
}

enum ThumbSlot {
    Pending(Arc<OnceLock<Option<Thumbnail>>>),
    Settled(Arc<OnceLock<Option<Thumbnail>>>, Tween),
}

impl ThumbSlot {
    fn cell(&self) -> &Arc<OnceLock<Option<Thumbnail>>> {
        match self {
            Self::Pending(cell) | Self::Settled(cell, _) => cell,
        }
    }

    fn is_pending(&self) -> bool {
        matches!(self, Self::Pending(cell) if cell.get().is_none())
    }

    fn fade_value(&self) -> f64 {
        match self {
            Self::Pending(_) => 1.0,
            Self::Settled(_, fade) => fade.value.clamp(0.0, 1.0),
        }
    }
}

const PAGE_LIMIT: i32 = 500;

#[derive(Default, PartialEq, Eq)]
enum Refresh {
    #[default]
    Idle,
    History,
    Query,
}

#[derive(Default)]
struct TrayThumbs {
    slots: HashMap<(EntryId, bool), ThumbSlot>,
    size: (i32, i32),
    loading: bool,
}

#[derive(Default)]
struct TrayIcons {
    source: HashMap<String, IconSlot>,
    file: HashMap<String, IconSlot>,
    loading: u8,
}

#[derive(Default)]
struct TrayDrops {
    feedback: DropFeedback,
    hover: DropHoverState,
    pending_personal: PendingPersonalDrop,
}

#[derive(Default)]
struct TrayFx {
    pill: CategoryPillState,
    copied_cards: HashMap<EntryId, f64>,
    pending_copy_ids: Vec<EntryId>,
    pending_move_personal: Option<EntryId>,
    lifecycle: CardLifecycle,
    entrance_start: Option<f64>,
    chrome: ChromeMotion,
}

#[derive(Default)]
struct TraySync {
    refresh: Refresh,
    version: u64,
}

pub struct Tray {
    pub masks: HashMap<EntryId, Mask>,
    thumbs: TrayThumbs,
    icons: TrayIcons,
    pub width: f64,
    pub data: Snapshot,
    pub query: String,
    pub search: bool,
    pub search_field: TextField,
    pub modal_field: TextField,
    pub category: String,
    pub overlay: Overlay,
    approvals: VecDeque<Approval>,
    pub selected: HashSet<EntryId>,
    pub hover: Hit,
    pub categories: Scroll,
    pub cards: Scroll,
    pub status: Option<(&'static str, f64)>,
    pub partial_counts: (i32, i32),
    pub pending: bool,
    sync: TraySync,
    anchor: Option<usize>,
    held: Option<EntryId>,
    held_action: Option<Hit>,
    motion: TrayMotion,
    motion_mode: MotionMode,
    drops: TrayDrops,
    pub reorder: CategoryReorder,
    lock: LockMotion,
    lasso: LassoState,
    modal: ModalMotion,
    fx: TrayFx,
    last_now: f64,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            width: 920.0,
            masks: HashMap::new(),
            thumbs: TrayThumbs::default(),
            icons: TrayIcons::default(),
            data: Snapshot::default(),
            query: String::new(),
            search: false,
            search_field: TextField::default(),
            modal_field: TextField::default(),
            category: "All".into(),
            overlay: Overlay::None,
            approvals: VecDeque::new(),
            selected: HashSet::new(),
            hover: Hit::Background,
            categories: Scroll::default(),
            cards: Scroll::default(),
            status: None,
            partial_counts: (0, 0),
            pending: false,
            sync: TraySync::default(),
            anchor: None,
            held: None,
            held_action: None,
            motion: TrayMotion::default(),
            motion_mode: MotionMode::Full,
            drops: TrayDrops::default(),
            reorder: CategoryReorder::default(),
            lock: LockMotion::default(),
            lasso: LassoState::default(),
            modal: ModalMotion::default(),
            fx: TrayFx::default(),
            last_now: 0.0,
        }
    }
}

impl Tray {
    pub fn hide_secrets(&mut self) {
        self.masks.clear();
    }

    pub fn animating_masks(&self) -> bool {
        self.masks.values().any(Mask::animating)
    }

    pub fn animating_mask_transitions(&self) -> bool {
        self.masks.values().any(Mask::active_transition)
    }

    pub fn sync_masks(&mut self, now: f64, reduced: bool) -> crate::Result<bool> {
        if self.masks.is_empty()
            && !self
                .visible_cards()
                .any(|(card, _)| card.entry.is_sensitive)
        {
            return Ok(false);
        }
        let visible = self
            .visible_cards()
            .filter_map(|(card, _)| {
                let entry = &card.entry;
                (entry.is_sensitive && (!entry.is_personal || self.data.unlocked)).then_some((
                    entry.id,
                    entry.byte_size,
                    entry.kind,
                ))
            })
            .collect::<Vec<_>>();
        let mut changed = self.masks.len() != visible.len();
        self.masks
            .retain(|id, _| visible.iter().any(|(key, ..)| key == id));
        for (id, bytes, kind) in visible {
            if let std::collections::hash_map::Entry::Vacant(slot) = self.masks.entry(id) {
                slot.insert(Mask::new(bytes, kind, now, reduced)?);
                changed = true;
            }
        }
        for mask in self.masks.values_mut() {
            changed |= mask.advance(now, reduced)?;
        }
        Ok(changed)
    }

    fn toggle_mask(&mut self, id: EntryId) -> Option<Command> {
        let mask = self.masks.get_mut(&id)?;
        if mask.revealed() {
            mask.hide();
            None
        } else {
            Some(Command::Reveal(id))
        }
    }

    pub fn visible_cards(&self) -> impl Iterator<Item = (&ClipboardSearchCard, f64)> {
        let mut x = 21.0 - self.cards.offset;
        self.data
            .page
            .cards
            .iter()
            .map(move |card| {
                let left = x;
                x += 222.0;
                (card, left)
            })
            .take_while(|(_, left)| *left < self.width - 14.0)
            .filter(|(_, left)| *left + 210.0 > 14.0)
    }

    fn retain_thumbnail_slots(&mut self, visible: &[(EntryId, bool)]) {
        const MAX_RETAINED_THUMBS: usize = 48;
        let page_cards = &self.data.page.cards;
        self.thumbs.slots.retain(|key, slot| {
            if visible.contains(key) {
                return true;
            }
            if key.1 || !matches!(slot, ThumbSlot::Settled(..)) {
                return false;
            }
            page_cards
                .iter()
                .any(|c| c.entry.id == key.0 && !c.entry.is_sensitive)
        });
        while self.thumbs.slots.len() > MAX_RETAINED_THUMBS {
            let victim = self
                .thumbs
                .slots
                .keys()
                .copied()
                .find(|key| !visible.contains(key));
            let Some(victim) = victim else {
                break;
            };
            self.thumbs.slots.remove(&victim);
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Card dimensions in physical pixels at monitor DPI"
    )]
    pub fn sync_thumbnails(
        &mut self,
        scale: f64,
        jobs: &crossbeam_channel::Sender<ThumbnailRequest>,
    ) {
        let size = ((210.0 * scale).ceil() as i32, (158.0 * scale).ceil() as i32);
        if self.thumbs.size != size {
            self.thumbs.slots.clear();
            self.thumbs.size = size;
        }
        let visible = self.visible_images();
        self.retain_thumbnail_slots(&visible);
        self.thumbs.loading = false;
        for (id, personal) in visible {
            if let Some(slot) = self.thumbs.slots.get(&(id, personal)) {
                self.thumbs.loading |= slot.is_pending();
                continue;
            }
            let slot = Arc::new(OnceLock::new());
            let request = ThumbnailRequest {
                id,
                size,
                scale,
                personal,
                slot: Arc::downgrade(&slot),
            };
            match jobs.try_send(request) {
                Ok(()) => {
                    self.thumbs
                        .slots
                        .insert((id, personal), ThumbSlot::Pending(slot));
                    self.thumbs.loading = true;
                }
                Err(crossbeam_channel::TrySendError::Full(_)) => self.thumbs.loading = true,
                Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                    super::media::report(format_args!("Clipboard thumbnail worker stopped"));
                    break;
                }
            }
        }
    }

    #[cfg(test)]
    pub fn poll_thumbnails(&mut self) -> bool {
        self.poll_thumbnails_at(0.0)
    }

    pub fn poll_thumbnails_at(&mut self, now: f64) -> bool {
        let mut transitioned = false;
        let mut pending = false;
        let animate = now > 0.0 && self.motion_mode != MotionMode::Reduced;
        for slot in self.thumbs.slots.values_mut() {
            if let ThumbSlot::Pending(cell) = slot {
                if let Some(loaded) = cell.get() {
                    let mut fade = Tween::settled(1.0);
                    if animate && loaded.is_some() {
                        fade = Tween::default();
                        fade.retarget(1.0, now, 180.0);
                    }
                    *slot = ThumbSlot::Settled(Arc::clone(cell), fade);
                    transitioned = true;
                } else {
                    pending = true;
                }
            }
        }
        self.thumbs.loading = pending;
        transitioned
    }

    pub fn thumbnail_fade(&self, entry: &ClipboardEntry) -> f64 {
        self.thumbs
            .slots
            .get(&(entry.id, entry.is_personal))
            .map_or(1.0, ThumbSlot::fade_value)
    }

    fn thumbnail_fading(&self) -> bool {
        self.thumbs
            .slots
            .values()
            .any(|slot| matches!(slot, ThumbSlot::Settled(_, fade) if fade.running))
    }

    fn step_thumbnails(&mut self, now: f64) -> bool {
        let mut changed = false;
        for slot in self.thumbs.slots.values_mut() {
            if let ThumbSlot::Settled(_, fade) = slot {
                changed |= fade.step(now);
            }
        }
        changed
    }

    pub fn cards_scrolling(&self) -> bool {
        self.cards.running
    }

    pub fn is_mask_revealed(&self, id: EntryId) -> bool {
        self.masks.get(&id).is_some_and(Mask::revealed)
    }

    pub fn mask_fade(&self, id: EntryId) -> f64 {
        self.masks
            .get(&id)
            .filter(|mask| mask.revealed())
            .map_or(0.0, Mask::fade)
    }

    fn visible_images(&self) -> Vec<(EntryId, bool)> {
        self.visible_cards()
            .filter_map(|(card, _)| {
                let e = &card.entry;
                (e.kind == ClipboardKind::Image
                    && (!e.is_sensitive || self.is_mask_revealed(e.id))
                    && (!e.is_personal || self.data.unlocked))
                    .then_some((e.id, e.is_personal))
            })
            .collect()
    }

    pub fn loading_thumbnails(&self) -> bool {
        self.thumbs.loading
    }

    pub fn loading_icons(&self) -> bool {
        self.icons.loading != 0
    }

    fn visible_icon_needs(&self) -> (Vec<String>, Vec<(String, String)>) {
        let mut apps = Vec::new();
        let mut files = Vec::new();
        for (card, _) in self.visible_cards() {
            let entry = &card.entry;
            if entry.is_personal && !self.data.unlocked {
                continue;
            }
            let exe = entry.source_executable.trim();
            if !exe.is_empty() && resolve_entry_source_icon(entry).is_none() {
                apps.push(exe.to_owned());
            }
            if entry.kind == ClipboardKind::File
                && (!entry.is_sensitive || self.is_mask_revealed(entry.id))
            {
                let (path, ext) = file_icon_parts(card);
                if match_tray_icon_extension(ext).is_none() && (!path.is_empty() || !ext.is_empty())
                {
                    files.push((path.to_owned(), ext.to_owned()));
                }
            }
        }
        (apps, files)
    }

    pub fn sync_icons(&mut self, jobs: &crossbeam_channel::Sender<IconRequest>) {
        let (apps, files) = self.visible_icon_needs();
        let mut loading = false;
        for exe in apps {
            let key = exe.to_ascii_lowercase();
            loading |= enqueue_icon(&mut self.icons.source, key, jobs, |slot| IconRequest::App {
                path: exe,
                slot,
            });
        }
        for (file_path, extension) in files {
            let key = file_icon_key(&file_path, &extension);
            loading |= enqueue_icon(&mut self.icons.file, key, jobs, |slot| IconRequest::File {
                file_path,
                extension,
                slot,
            });
        }
        self.icons.loading = u8::from(loading);
    }

    pub fn poll_icons(&mut self, now: f64) -> bool {
        let reduced = self.motion_mode == MotionMode::Reduced;
        let (app_changed, app_pending) = advance_icon_map(&mut self.icons.source, now, reduced);
        let (file_changed, file_pending) = advance_icon_map(&mut self.icons.file, now, reduced);
        self.icons.loading = u8::from(app_pending || file_pending);
        app_changed || file_changed
    }

    fn icon_fading(&self) -> bool {
        self.icons
            .source
            .values()
            .chain(self.icons.file.values())
            .any(|slot| matches!(slot, IconSlot::Ready(_, fade, _) if fade.running))
    }

    pub fn source_icon(&self, entry: &ClipboardEntry) -> Option<(&RgbaImage, f64)> {
        if (entry.is_personal && !self.data.unlocked) || resolve_entry_source_icon(entry).is_some()
        {
            return None;
        }
        let key = entry.source_executable.trim().to_ascii_lowercase();
        match self.icons.source.get(&key)? {
            IconSlot::Ready(image, fade, _) => Some((image.as_ref(), fade.value)),
            _ => None,
        }
    }

    pub fn source_icon_rev(&self, entry: &ClipboardEntry) -> u64 {
        if (entry.is_personal && !self.data.unlocked) || resolve_entry_source_icon(entry).is_some()
        {
            return 0;
        }
        let key = entry.source_executable.trim().to_ascii_lowercase();
        match self.icons.source.get(&key) {
            Some(IconSlot::Ready(_, _, rev)) => *rev,
            _ => 0,
        }
    }

    pub fn file_icon(&self, card: &ClipboardSearchCard) -> Option<(&RgbaImage, f64)> {
        if (card.entry.is_sensitive && !self.is_mask_revealed(card.entry.id))
            || (card.entry.is_personal && !self.data.unlocked)
        {
            return None;
        }
        let (path, ext) = file_icon_parts(card);
        let key = file_icon_key(path, ext);
        match self.icons.file.get(&key)? {
            IconSlot::Ready(image, fade, _) => Some((image.as_ref(), fade.value)),
            _ => None,
        }
    }

    pub fn file_icon_rev(&self, card: &ClipboardSearchCard) -> u64 {
        if (card.entry.is_sensitive && !self.is_mask_revealed(card.entry.id))
            || (card.entry.is_personal && !self.data.unlocked)
        {
            return 0;
        }
        let (path, ext) = file_icon_parts(card);
        let key = file_icon_key(path, ext);
        match self.icons.file.get(&key) {
            Some(IconSlot::Ready(_, _, rev)) => *rev,
            _ => 0,
        }
    }

    #[cfg(test)]
    pub fn set_source_icon(&mut self, executable: &str, icon: Arc<RgbaImage>) {
        let mut fade = Tween::default();
        fade.retarget(1.0, 0.0, 0.0);
        let rev = NEXT_ICON_REV.fetch_add(1, Ordering::Relaxed);
        self.icons.source.insert(
            executable.trim().to_ascii_lowercase(),
            IconSlot::Ready(icon, fade, rev),
        );
    }

    pub fn thumbnail(&self, entry: &vnotch_core::clipboard::ClipboardEntry) -> Option<&Thumbnail> {
        if (entry.is_sensitive && !self.is_mask_revealed(entry.id))
            || (entry.is_personal && !self.data.unlocked)
        {
            return None;
        }
        self.thumbs
            .slots
            .get(&(entry.id, entry.is_personal))?
            .cell()
            .get()?
            .as_ref()
    }

    // Collect consecutive WM_CHAR edits until the next UI tick. Only a single
    // search can be in flight and each new request carries the latest query.
    pub fn defer_search(&mut self, command: Option<Command>) -> Option<Command> {
        if matches!(command, Some(Command::Refresh)) {
            self.sync.refresh = Refresh::Query;
            return None;
        }
        command
    }

    pub fn history_changed(&mut self) {
        // Imports and retention refresh the same query. They must not cancel a
        // pending Copy or unlock like an edit to the query would.
        if self.sync.refresh == Refresh::Idle {
            self.sync.refresh = Refresh::History;
        }
    }

    pub fn search_ready(&self) -> bool {
        self.sync.refresh != Refresh::Idle && !self.pending
    }

    pub fn request(&mut self, command: Command) -> Request {
        let mut offset = 0;
        match &command {
            Command::Lock => {
                self.hide_secrets();
                self.fx.pending_move_personal = None;
            }
            Command::Reveal(id) => {
                if let Some(mask) = self.masks.get_mut(id) {
                    mask.requested = true;
                }
            }
            Command::Copy(ids) => self.fx.pending_copy_ids.clone_from(ids),
            Command::LoadMore => offset = self.data.page.next_offset,
            _ => {}
        }
        self.sync.refresh = Refresh::Idle;
        self.sync.version += 1;
        self.pending = true;
        Request {
            version: self.sync.version,
            search: SearchPageRequest {
                category: self.category.clone(),
                query: self.query.clone(),
                offset,
                limit: PAGE_LIMIT,
                ..Default::default()
            },
            command,
        }
    }

    pub fn partial_import(&mut self, saved: i32, failed: i32, now: f64) {
        self.partial_counts = (saved, failed);
        self.message("clipboard.partialImport", now);
    }

    pub fn message(&mut self, key: &'static str, now: f64) {
        let hold = if self.motion_mode == MotionMode::Reduced {
            2000.0
        } else {
            2560.0
        };
        if let Some((prev, end)) = self.status
            && prev == key
            && now < end
        {
            let next_end = now + 2180.0;
            self.modal.status_end = next_end;
            self.status = Some((key, next_end));
            return;
        }
        self.modal.status_start = now;
        self.modal.status_end = now + hold;
        self.status = Some((key, now + hold));
    }

    fn apply_pending_cards(
        &mut self,
        old_cards: &[ClipboardSearchCard],
        cards: &[ClipboardSearchCard],
        now: f64,
    ) {
        let reduced = self.motion_mode == MotionMode::Reduced;
        let lifecycle = &mut self.fx.lifecycle;
        match std::mem::take(&mut lifecycle.pending) {
            PendingCards::Opening(start) => {
                // Keep the running tracks of cached cards when the initial search returns.
                if start.is_some_and(|start| now - start < 800.0) && !reduced {
                    lifecycle.stagger(cards, now, 60);
                }
                lifecycle.record_layout(cards);
                lifecycle
                    .tracks
                    .retain(|id, _| lifecycle.last_x.contains_key(id));
                lifecycle.seen_visible.clear();
            }
            PendingCards::Results => {
                lifecycle.settle(cards, &[]);
                if !reduced || now > 0.0 {
                    lifecycle.stagger(cards, now, 0);
                }
            }
            PendingCards::Update if now > 0.0 => lifecycle.apply_delta(
                (old_cards, cards),
                (self.cards.offset, self.width, now),
                reduced,
            ),
            PendingCards::Update => {}
        }
    }

    fn replace_cards(&mut self, data: Snapshot, now: f64) {
        let old_cards = std::mem::take(&mut self.data.page.cards);
        self.masks.retain(|id, _| {
            data.page.cards.iter().any(|new| {
                new.entry.id == *id
                    && (!new.entry.is_personal || data.unlocked)
                    && old_cards.iter().any(|old| old.entry == new.entry)
            })
        });
        self.apply_pending_cards(&old_cards, &data.page.cards, now);
        self.data = data;
        self.selected
            .retain(|id| self.data.page.cards.iter().any(|card| card.entry.id == *id));
        if matches!(
            self.overlay,
            Overlay::Menu(id, ..) if !self.data.page.cards.iter().any(|card| card.entry.id == id)
        ) {
            self.overlay = Overlay::None;
            self.motion.menu.closing = None;
            self.sync_overlay_motion(now);
        }
        self.sync_empty_opacity(now);
    }

    fn sync_empty_opacity(&mut self, now: f64) {
        let empty = self.data.page.cards.is_empty();
        let target = if empty { 1.0 } else { 0.0 };
        let dur = if empty { 380.0 } else { 180.0 };
        self.modal
            .empty_opacity
            .retarget_mode(target, (now, dur), self.motion_mode);
    }

    pub fn receive(&mut self, reply: Reply, now: f64) -> Option<Payload> {
        if reply.version != self.sync.version {
            // These outcomes belong to completed commands, independent of the search snapshot.
            if matches!(
                reply.feedback,
                Feedback::Approval(_)
                    | Feedback::Message(_)
                    | Feedback::PartialImport(..)
                    | Feedback::DropImported
            ) {
                self.apply_feedback(reply.feedback, now);
            }
            return None;
        }
        self.pending = false;
        self.last_now = now;
        if let Some(data) = reply.data
            && self.sync.refresh != Refresh::Query
        {
            self.replace_cards(data, now);
            self.finish_personal_unlock(now);
        }
        self.apply_feedback(reply.feedback, now)
    }

    fn finish_personal_unlock(&mut self, now: f64) {
        if self.category == "Personal"
            && self.data.unlocked
            && matches!(
                self.overlay,
                Overlay::Private(..) | Overlay::ResetPersonal(_)
            )
        {
            let prev = std::mem::take(&mut self.overlay);
            let confirm = matches!(prev, Overlay::Private(_, Some(_)));
            if let Overlay::ResetPersonal(text) = prev {
                self.modal.close_reset(text, now);
            }
            self.status = None;
            self.lock.hint_key = None;
            self.lock.retry_until_ms = None;
            self.lock.exit(confirm, now);
            self.sync_chrome_motion(now);
        }
    }

    fn apply_feedback(&mut self, feedback: Feedback, now: f64) -> Option<Payload> {
        match feedback {
            Feedback::None => {}
            Feedback::Message(key) => self.message(key, now),
            Feedback::PartialImport(saved, failed) => self.partial_import(saved, failed, now),
            Feedback::Copy(payload) => {
                return (self.sync.refresh != Refresh::Query).then_some(payload);
            }
            Feedback::Approval(item) => self.enqueue_approval(item, now),
            Feedback::DropImported => self.play_drop_feedback(now),
            Feedback::Reveal(id, text) => {
                if let Some(mask) = self.masks.get_mut(&id) {
                    mask.reveal(text, now);
                }
            }
            Feedback::Details(id, details) => {
                if matches!(self.overlay, Overlay::Details(cur) if cur == id) {
                    self.modal.details = Some((id, details));
                    self.modal.details_scroll = 0.0;
                }
            }
            Feedback::UnlockFailed(res) => self.handle_unlock_failed(res, now),
            Feedback::LabelCreated(id) => self.handle_label_created(id, now),
            Feedback::LabelInvalid(key) => self.modal.shake_label(key, now, self.motion_mode),
            Feedback::PageAppended(page) => self.append_page(page),
        }
        None
    }

    fn handle_unlock_failed(&mut self, res: ClipboardUnlockResult, now: f64) {
        if let Overlay::Private(pin, _) = &mut self.overlay {
            pin.clear();
        }
        self.lock.apply_unlock_failure(res, now, self.motion_mode);
    }

    fn handle_label_created(&mut self, id: String, now: f64) {
        if let Overlay::Label(name) = std::mem::take(&mut self.overlay) {
            self.modal.close_label(name, now, self.motion_mode);
        } else {
            self.modal.label_error = None;
        }
        self.modal_field.reset(now);
        self.category = id;
        self.fx.chrome.scroll_categories_end = true;
        self.fx.lifecycle.arm_stagger();
        self.sync_chrome_motion(now);
    }

    fn append_page(&mut self, page: vnotch_core::clipboard::ClipboardSearchPage) {
        let existing: HashSet<EntryId> = self
            .data
            .page
            .cards
            .iter()
            .map(|card| card.entry.id)
            .collect();
        for card in page.cards {
            if !existing.contains(&card.entry.id) {
                self.data.page.cards.push(card);
            }
        }
        self.data.page.has_more = page.has_more;
        self.data.page.next_offset = page.next_offset;
    }

    fn has_pending_payload_room(&self, incoming_bytes: usize) -> bool {
        let active = match &self.overlay {
            Overlay::Approve(approval) => Some(approval),
            _ => None,
        };
        let count = self.approvals.len()
            + usize::from(active.is_some())
            + self.drops.pending_personal.payloads.len();
        let bytes = self.approvals.iter().chain(active).fold(
            incoming_bytes.saturating_add(self.drops.pending_personal.payload_bytes()),
            |sum, a| sum.saturating_add(a.memory_bytes),
        );
        count < 4 && bytes <= 192 * 1024 * 1024
    }

    pub fn enqueue_approval(&mut self, item: Approval, now: f64) {
        if !self.has_pending_payload_room(item.memory_bytes) {
            self.message("clipboard.approvalQueueFull", now);
            return;
        }
        self.approvals.push_back(item);
    }

    pub fn clear_approvals(&mut self) {
        self.approvals.clear();
        if matches!(self.overlay, Overlay::Approve(_)) {
            self.overlay = Overlay::None;
        }
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn show_approval(&mut self) {
        self.show_approval_inner(None);
    }

    pub fn show_approval_at(&mut self, now: f64) {
        self.show_approval_inner(Some(now));
    }

    fn show_approval_inner(&mut self, now: Option<f64>) {
        if !self.pending
            && self.sync.refresh != Refresh::Query
            && matches!(self.overlay, Overlay::None)
            && let Some(item) = self.approvals.pop_front()
        {
            self.held = None;
            self.held_action = None;
            self.overlay = Overlay::Approve(item);
            if let Some(ts) = now
                && self.motion_mode != MotionMode::Reduced
            {
                self.modal.approve_start = Some(ts);
            }
        }
    }

    pub fn count_label(&self, name: &str) -> String {
        let count = self
            .data
            .page
            .category_counts
            .iter()
            .find(|(key, _)| key == name)
            .map_or(0, |pair| pair.1);
        if count > 99 {
            "99+".into()
        } else {
            count.to_string()
        }
    }

    pub fn resize(&mut self, width: f64, category_width: f64) {
        self.width = width;
        self.categories.constrain(category_width - width + 40.0);
        self.cards.constrain(self.card_limit());
    }

    fn card_limit(&self) -> f64 {
        let count = f64::from(u32::try_from(self.data.page.cards.len()).unwrap_or_default());
        222.0 * count - self.width + 32.0
    }

    fn caret_blinking(&self) -> bool {
        if self.motion_mode == MotionMode::Reduced {
            return false;
        }
        self.search
            || matches!(
                self.overlay,
                Overlay::Private(..) | Overlay::Label(_) | Overlay::ResetPersonal(_)
            )
    }

    pub fn animating(&self) -> bool {
        self.categories.running
            || self.cards.running
            || self.motion.active()
            || self.drops.feedback.active()
            || self.reorder.animating()
            || self.drops.hover.scroll_speed.abs() > f64::EPSILON
            || self.icon_fading()
            || self.thumbnail_fading()
            || self.lock.active()
            || self.fx.lifecycle.active()
            || self.fx.entrance_start.is_some()
            || self.fx.pill.active()
            || !self.fx.copied_cards.is_empty()
            || self.lasso.scroll_speed.abs() > f64::EPSILON
            || self.modal.active()
            || self.fx.chrome.active()
            || self.caret_blinking()
    }

    // `window.rs::animation_active` polls `scrolling()` to keep the animation timer live.
    pub fn scrolling(&self) -> bool {
        self.animating()
    }

    pub fn step(&mut self, now: f64, category_width: f64) -> bool {
        self.last_now = now;
        let reduced = self.motion_mode == MotionMode::Reduced;
        let cat_limit = (category_width - self.width + 40.0).max(0.0);
        let card_limit = self.card_limit().max(0.0);
        let mut changed = self.categories.running || self.cards.running;
        self.categories
            .step_axis((now, cat_limit), ScrollAxis::Category, reduced);
        self.cards
            .step_axis((now, card_limit), ScrollAxis::Cards, reduced);
        changed |= self.motion.step(now, self.motion_mode);
        changed |= self.drops.feedback.step(now);
        changed |= self.reorder.step_tweens(now);
        changed |= self.step_drop_category_scroll(now, category_width);
        changed |= self.poll_icons(now);
        changed |= self.step_thumbnails(now);
        changed |= self.step_extra_motion(now, (card_limit, cat_limit), reduced);
        if self.status.is_some_and(|(_, end)| now >= end) {
            self.status = None;
            return true;
        }
        changed
    }

    fn step_extra_motion(
        &mut self,
        now: f64,
        (card_limit, cat_limit): (f64, f64),
        reduced: bool,
    ) -> bool {
        let mut changed = self.lock.step(now, self.motion_mode);
        changed |= self.fx.lifecycle.step(now, reduced);
        if let Some(start) = self.fx.entrance_start {
            changed = true;
            if now - start >= if reduced { 80.0 } else { 420.0 } {
                self.fx.entrance_start = None;
            }
        }
        changed |= self.fx.pill.step(now);
        changed |= self.modal.step(now, reduced);
        self.fx.chrome.sync_edges(
            (self.cards.offset, card_limit),
            (self.categories.offset, cat_limit),
            (now, self.motion_mode),
        );
        changed |= self.fx.chrome.step(now);
        changed |= self.step_lasso_scroll(now);
        if !self.fx.copied_cards.is_empty() {
            let max_ms = if reduced { 1600.0 } else { 1840.0 };
            self.fx
                .copied_cards
                .retain(|_, start| now - *start < max_ms);
            changed = true;
        }
        changed || self.caret_blinking()
    }

    pub fn entrance_elapsed(&self, now: f64) -> Option<f64> {
        self.fx.entrance_start.map(|start| now - start)
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn settle_motion(&mut self) {
        self.fx.entrance_start = None;
        let visible: Vec<EntryId> = self.visible_cards().map(|(c, _)| c.entry.id).collect();
        self.fx.lifecycle.settle(&self.data.page.cards, &visible);
        self.motion = TrayMotion::default();
        self.lock = LockMotion::default();
        self.fx.pill.motion = None;
        self.fx.copied_cards.clear();
        self.modal = ModalMotion::default();
        self.fx.chrome = ChromeMotion::default();
        for slot in self.thumbs.slots.values_mut() {
            if let ThumbSlot::Settled(_, fade) = slot {
                fade.snap(1.0);
            }
        }
    }

    pub fn reduced_motion(&self) -> bool {
        self.motion_mode == MotionMode::Reduced
    }

    pub fn now(&self) -> f64 {
        self.last_now
    }

    pub fn set_motion_mode(&mut self, reduced: bool) {
        self.motion_mode = if reduced {
            MotionMode::Reduced
        } else {
            MotionMode::Full
        };
    }

    pub fn set_drop_hover(&mut self, active: bool, now: f64) -> bool {
        self.drops.feedback.set_hover(active, now, self.motion_mode)
    }

    pub fn play_drop_feedback(&mut self, now: f64) {
        self.drops.feedback.play(now, self.motion_mode);
    }

    pub fn reset_drop_feedback(&mut self) {
        self.drops.feedback.reset();
        self.drops.hover.clear();
        self.motion.categories.clear();
    }

    #[cfg(test)]
    pub fn drop_hover_category(&self) -> Option<&str> {
        self.drops.hover.category.as_deref()
    }

    pub fn drop_feedback_pose(&self) -> DropFeedbackPose {
        self.drops.feedback.pose()
    }

    pub fn set_drop_category_hover(
        &mut self,
        category: Option<&str>,
        supported: bool,
        now: f64,
    ) -> bool {
        let changed = self.apply_drop_category_hover(category, supported, now);
        self.motion.categories.sync_drop_hover(
            self.drops.hover.category.as_deref(),
            now,
            self.motion_mode,
        );
        changed
    }

    fn apply_drop_category_hover(
        &mut self,
        category: Option<&str>,
        supported: bool,
        now: f64,
    ) -> bool {
        let Some(name) = category else {
            let had = self.drops.hover.category.take().is_some();
            if self.drops.hover.last_reject.take().is_some() {
                self.status = None;
                return true;
            }
            return had;
        };
        if supported {
            let changed = self.drops.hover.category.as_deref() != Some(name);
            self.drops.hover.category = Some(name.to_owned());
            if self.drops.hover.last_reject.take().is_some() {
                self.status = None;
                return true;
            }
            return changed;
        }
        self.drops.hover.category = None;
        self.drops.hover.last_reject = Some(name.to_owned());
        self.message(category_reject_reason(name), now);
        true
    }

    pub fn set_drop_category_scroll(&mut self, viewport_x: Option<f64>, now: f64) {
        let width = (self.width - 40.0).max(0.0);
        let speed = viewport_x.map_or(0.0, |x| category_drop_speed(x, width));
        self.drops.hover.scroll_speed = speed;
        self.drops.hover.scroll_last = now;
        if speed.abs() > f64::EPSILON {
            self.categories.running = false;
        }
    }

    fn step_drop_category_scroll(&mut self, now: f64, category_width: f64) -> bool {
        if self.drops.hover.scroll_speed.abs() <= f64::EPSILON {
            return false;
        }
        if now - self.drops.hover.scroll_last > 250.0 {
            self.drops.hover.scroll_speed = 0.0;
            return true;
        }
        let limit = (category_width - self.width + 40.0).max(0.0);
        let next = (self.categories.offset + self.drops.hover.scroll_speed * 0.5).clamp(0.0, limit);
        self.categories.offset = next;
        self.categories.target = next;
        true
    }

    pub fn cancel_pending_personal_drop(&mut self) {
        self.drops.pending_personal.clear();
    }

    pub fn has_pending_personal_drop(&self) -> bool {
        self.category == "Personal"
            && self.data.unlocked
            && self.drops.pending_personal.has_pending()
    }

    pub fn queue_personal_entries(
        &mut self,
        entries: &[EntryId],
        files: &[String],
        now: f64,
    ) -> Option<Command> {
        let max_items = usize::try_from(DEFAULT_MAX_IMPORT_ITEMS).unwrap_or(512) * 4;
        let mut next_entries = self.drops.pending_personal.entries.clone();
        for &id in entries {
            if !next_entries.contains(&id) {
                next_entries.push(id);
            }
        }
        let mut next_files = self.drops.pending_personal.files.clone();
        for file in files {
            if !next_files.iter().any(|p| p.eq_ignore_ascii_case(file)) {
                next_files.push(file.clone());
            }
        }
        if next_entries.len() + next_files.len() > max_items {
            self.message("clipboard.approvalQueueFull", now);
            return None;
        }
        self.drops.pending_personal.entries = next_entries;
        self.drops.pending_personal.files = next_files;
        Some(self.select_category_direct("Personal"))
    }

    pub fn queue_personal_payload(&mut self, payload: DropPayload, now: f64) -> Option<Command> {
        if !self.has_pending_payload_room(payload.estimated_bytes()) {
            self.message("clipboard.approvalQueueFull", now);
            return None;
        }
        self.drops.pending_personal.payloads.push(payload);
        Some(self.select_category_direct("Personal"))
    }

    fn flush_personal_files(&mut self, files: &[String], now: f64, commands: &mut Vec<Command>) {
        let valid: Vec<String> = files
            .iter()
            .filter(|path| Path::new(path).exists())
            .cloned()
            .collect();
        if valid.len() < files.len() {
            self.message("clipboard.missingFilesSkipped", now);
        }
        let chunk_size = usize::try_from(DEFAULT_MAX_IMPORT_ITEMS).unwrap_or(512);
        for chunk in valid.chunks(chunk_size) {
            commands.push(Command::ImportDrop {
                payload: Box::new(DropPayload {
                    file_paths: chunk.to_vec(),
                    ..DropPayload::default()
                }),
                category: Some("Personal".into()),
                allow_network: false,
            });
        }
    }

    pub fn take_personal_drop_flush(&mut self, now: f64, allow_network: bool) -> Vec<Command> {
        if self.category != "Personal" || !self.data.unlocked {
            self.cancel_pending_personal_drop();
            return Vec::new();
        }
        let mut commands = Vec::new();
        let entries = std::mem::take(&mut self.drops.pending_personal.entries);
        if !entries.is_empty() {
            commands.push(Command::AssignCategory {
                ids: entries,
                category: "Personal".into(),
            });
        }
        let files = std::mem::take(&mut self.drops.pending_personal.files);
        self.flush_personal_files(&files, now, &mut commands);
        for payload in std::mem::take(&mut self.drops.pending_personal.payloads) {
            commands.push(Command::ImportDrop {
                payload: Box::new(payload),
                category: Some("Personal".into()),
                allow_network,
            });
        }
        commands
    }

    pub fn select_category_direct(&mut self, category: &str) -> Command {
        if self.category == category {
            if self.category == "Personal" && !self.data.unlocked {
                if !matches!(self.overlay, Overlay::Private(..)) {
                    self.lock.enter(self.last_now);
                }
                self.overlay = Overlay::Private(Zeroizing::default(), None);
            }
            Command::Refresh
        } else {
            self.change_category(category.to_owned())
        }
    }

    pub fn selected_entries(&self) -> Vec<(EntryId, ClipboardKind)> {
        self.data
            .page
            .cards
            .iter()
            .filter(|card| self.selected.contains(&card.entry.id))
            .map(|card| (card.entry.id, card.entry.kind))
            .collect()
    }

    pub fn selected_has_personal(&self) -> bool {
        self.data
            .page
            .cards
            .iter()
            .any(|card| self.selected.contains(&card.entry.id) && card.entry.is_personal)
    }

    pub fn clear_held(&mut self) {
        self.held = None;
        self.held_action = None;
    }

    pub fn category_order(&self) -> Vec<String> {
        categories::order(&self.data.order, &self.data.labels)
    }

    pub fn category_reorder_shift(&self, id: &str) -> f64 {
        self.reorder.shift_for(id)
    }

    pub fn begin_category_press(&mut self, press: CategoryPress) {
        self.reorder.cancel();
        self.reorder.pressed = Some(press);
    }

    fn activate_category_reorder(
        &mut self,
        press: CategoryPress,
        pointer: (f64, f64),
        (source_index, now): (usize, f64),
    ) {
        self.categories.running = false;
        self.reorder.landing = None;
        self.reorder.gap_placed = false;
        self.reorder.shifts.clear();
        self.reorder.last_scroll = now;
        self.reorder.ghost_scale = Tween {
            value: 1.0,
            from: 1.0,
            target: 1.0,
            start: now,
            duration: 0.0,
            ease: Ease::Tray,
            running: false,
        };
        if self.motion_mode != MotionMode::Reduced {
            self.reorder.ghost_scale.retarget(1.04, now, 130.0);
        }
        self.reorder.active = Some(ActiveReorder {
            id: press.id,
            source_index,
            width: press.width,
            height: press.height,
            grip_x: press.grip_x,
            ghost_x: (pointer.0 - 20.0) - press.grip_x,
            ghost_y: 0.0,
            ghost_opacity: 1.0,
            valid: true,
            before_id: None,
            pointer,
        });
    }

    pub fn try_begin_category_reorder(
        &mut self,
        pointer: (f64, f64),
        threshold: (f64, f64),
        now: f64,
    ) -> bool {
        let Some(press) = &self.reorder.pressed else {
            return false;
        };
        if (pointer.0 - press.start.0).abs() < threshold.0
            && (pointer.1 - press.start.1).abs() < threshold.1
        {
            return false;
        }
        let Some(press) = self.reorder.pressed.take() else {
            return false;
        };
        let Some(source_index) = self.category_order().iter().position(|n| n == &press.id) else {
            return false;
        };
        self.activate_category_reorder(press, pointer, (source_index, now));
        true
    }

    pub fn update_category_reorder(
        &mut self,
        pointer: (f64, f64),
        slots: &[CategorySlotGeom],
        now: f64,
    ) -> bool {
        let Some(active) = &mut self.reorder.active else {
            return false;
        };
        let vx = pointer.0 - 20.0;
        let vy = pointer.1 - 40.0;
        let scroll_width = (self.width - 40.0).max(0.0);
        let eval = eval_category_ghost(CategoryGhostInput {
            point_x: vx,
            point_y: vy,
            grip_x: active.grip_x,
            scroll_width,
            scroll_height: 28.0,
            source_height: active.height,
            state_valid: true,
        });
        active.ghost_x = eval.ghost_left;
        active.ghost_y = eval.ghost_top;
        active.ghost_opacity = eval.ghost_opacity;
        active.valid = eval.reorder_valid;
        active.pointer = pointer;
        if !active.valid {
            return true;
        }
        active.before_id = slots
            .iter()
            .find(|slot| slot.id != active.id && vx < slot.x + slot.width * 0.5)
            .map(|slot| slot.id.clone());
        self.apply_reorder_preview(slots, now);
        true
    }

    fn update_neighbor_shifts(
        &mut self,
        slots: &[CategorySlotGeom],
        (source_i, dest_i): (i32, i32),
        (span, dur, now): (f64, f64, f64),
    ) {
        let active_id = self
            .reorder
            .active
            .as_ref()
            .map_or("", |drag| drag.id.as_str());
        for (idx, slot) in slots.iter().enumerate() {
            if slot.id == active_id {
                continue;
            }
            let item_i = i32::try_from(idx).unwrap_or(-1);
            let shift = compute_category_preview_shift(item_i, source_i, dest_i, span);
            self.reorder
                .shifts
                .entry(slot.id.clone())
                .or_default()
                .retarget(shift, now, dur);
        }
    }

    fn apply_reorder_preview(&mut self, slots: &[CategorySlotGeom], now: f64) {
        let Some(active) = &self.reorder.active else {
            return;
        };
        let count = i32::try_from(slots.len()).unwrap_or(i32::MAX);
        let source_i = i32::try_from(active.source_index).unwrap_or(-1);
        let before_i = active.before_id.as_deref().map_or(-1, |target| {
            slots
                .iter()
                .position(|slot| slot.id == target)
                .and_then(|idx| i32::try_from(idx).ok())
                .unwrap_or(count)
        });
        let (dest_i, _) = resolve_category_move(count, source_i, before_i);
        let span = active.width + 6.0;
        let dur = if self.motion_mode == MotionMode::Reduced {
            0.0
        } else {
            170.0
        };
        self.update_neighbor_shifts(slots, (source_i, dest_i), (span, dur, now));
        let gap_x = category_gap_target(slots, (source_i, before_i), span);
        let gap_dur = if self.reorder.gap_placed { dur } else { 0.0 };
        self.reorder.gap_x.retarget(gap_x, now, gap_dur);
        self.reorder.gap_placed = true;
    }

    pub fn step_category_reorder_scroll(
        &mut self,
        slots: &[CategorySlotGeom],
        category_width: f64,
        now: f64,
    ) -> bool {
        let Some(active) = &self.reorder.active else {
            return false;
        };
        let pointer = active.pointer;
        let valid = active.valid;
        let elapsed = ((now - self.reorder.last_scroll) * 0.001).clamp(0.0, 0.05);
        self.reorder.last_scroll = now;
        let scroll_width = (self.width - 40.0).max(0.0);
        let speed = if valid {
            category_drop_speed(pointer.0 - 20.0, scroll_width)
        } else {
            0.0
        };
        let limit = (category_width - scroll_width).max(0.0);
        let prev = self.categories.offset;
        let next = (prev + speed * 50.0 * elapsed).clamp(0.0, limit);
        if (next - prev).abs() <= f64::EPSILON {
            return false;
        }
        self.categories.offset = next;
        self.categories.target = next;
        let delta = next - prev;
        let shifted: Vec<CategorySlotGeom> = slots
            .iter()
            .map(|s| CategorySlotGeom {
                id: s.id.clone(),
                x: s.x - delta,
                width: s.width,
            })
            .collect();
        self.update_category_reorder(pointer, &shifted, now)
    }

    pub fn complete_category_reorder(
        &mut self,
        slots: &[CategorySlotGeom],
        now: f64,
    ) -> Option<Command> {
        let Some(active) = self.reorder.active.take() else {
            self.reorder.pressed = None;
            return None;
        };
        let to_x = self.reorder.gap_x.target;
        self.reorder.shifts.clear();
        self.reorder.gap_placed = false;
        if !active.valid {
            self.start_category_landing_at(&active, slot_x_or(&active, slots), now);
            return None;
        }
        let changed = self.apply_optimistic_category_order(&active.id, active.before_id.as_deref());
        let dest_x = if changed {
            to_x
        } else {
            slot_x_or(&active, slots)
        };
        self.start_category_landing_at(&active, dest_x, now);
        changed.then_some(Command::ReorderCategory {
            id: active.id,
            before_id: active.before_id,
        })
    }

    pub fn cancel_category_reorder_animated(&mut self, slots: &[CategorySlotGeom], now: f64) {
        let active = self.reorder.active.take();
        self.reorder.pressed = None;
        self.reorder.shifts.clear();
        self.reorder.gap_placed = false;
        if let Some(drag) = active {
            self.start_category_landing_at(&drag, slot_x_or(&drag, slots), now);
        }
    }

    fn start_category_landing_at(&mut self, drag: &ActiveReorder, to_x: f64, now: f64) {
        if self.motion_mode == MotionMode::Reduced {
            self.reorder.landing = None;
            return;
        }
        self.reorder.landing = Some(CategoryLanding {
            id: drag.id.clone(),
            from_x: drag.ghost_x,
            to_x,
            width: drag.width,
            start: now,
            x: drag.ghost_x,
            scale: 1.04,
        });
    }

    fn apply_optimistic_category_order(&mut self, id: &str, before_id: Option<&str>) -> bool {
        let mut order = self.category_order();
        let Some(src_idx) = order.iter().position(|item| item == id) else {
            return false;
        };
        let count = i32::try_from(order.len()).unwrap_or(i32::MAX);
        let src_i = i32::try_from(src_idx).unwrap_or(-1);
        let before_i = before_id.map_or(-1, |target| {
            order
                .iter()
                .position(|item| item == target)
                .and_then(|idx| i32::try_from(idx).ok())
                .unwrap_or(count)
        });
        let (dest_i, changed) = resolve_category_move(count, src_i, before_i);
        if !changed {
            return false;
        }
        let moved = order.remove(src_idx);
        let dest = usize::try_from(dest_i)
            .unwrap_or(order.len())
            .min(order.len());
        order.insert(dest, moved);
        self.data.order = order;
        true
    }

    pub fn reorder_active_category_by(&mut self, delta: i32) -> Option<Command> {
        if self.reorder.active.is_some() || !matches!(self.overlay, Overlay::None) {
            return None;
        }
        let order = self.category_order();
        let idx = order.iter().position(|item| item == &self.category)?;
        let target = i32::try_from(idx).ok()?.checked_add(delta)?;
        let dest = usize::try_from(target).ok()?;
        if dest >= order.len() {
            return None;
        }
        let before_id = if delta < 0 {
            order.get(dest).cloned()
        } else {
            order.get(dest + 1).cloned()
        };
        let id = self.category.clone();
        self.reorder.cancel();
        self.apply_optimistic_category_order(&id, before_id.as_deref())
            .then_some(Command::ReorderCategory { id, before_id })
    }

    pub fn is_multi_menu(&self, id: EntryId) -> bool {
        self.selected.len() > 1 && self.selected.contains(&id)
    }

    pub fn menu_rows(&self, entry: &ClipboardEntry) -> Vec<MenuRow> {
        if self.is_multi_menu(entry.id) {
            return vec![
                MenuRow::Action(Hit::Copy),
                MenuRow::Action(Hit::Pin),
                MenuRow::Separator,
                MenuRow::Action(Hit::Archive),
                MenuRow::Action(Hit::Delete),
            ];
        }
        let mut rows = vec![
            MenuRow::Action(Hit::Copy),
            MenuRow::Action(Hit::Pin),
            MenuRow::Action(Hit::Details),
        ];
        if self.masks.contains_key(&entry.id) {
            rows.push(MenuRow::Action(Hit::Reveal(entry.id)));
        }
        rows.extend([
            MenuRow::Separator,
            MenuRow::Action(Hit::Groups),
            MenuRow::Action(Hit::MovePersonal),
            MenuRow::Action(Hit::Archive),
            MenuRow::Separator,
            MenuRow::Action(Hit::Delete),
        ]);
        rows
    }

    pub fn menu_layout_rows(&self, entry: &ClipboardEntry) -> Vec<(MenuRow, f64, f64)> {
        let mut y = 0.0;
        self.menu_rows(entry)
            .into_iter()
            .map(|row| {
                let h = match row {
                    MenuRow::Action(_) => MENU_ROW_H,
                    MenuRow::Separator => MENU_SEP_H,
                };
                let top = y;
                y += h;
                (row, top, h)
            })
            .collect()
    }

    pub fn menu_action_hits(&self, entry: &ClipboardEntry) -> Vec<Hit> {
        self.menu_rows(entry)
            .into_iter()
            .filter_map(|row| match row {
                MenuRow::Action(hit) => Some(hit),
                MenuRow::Separator => None,
            })
            .collect()
    }

    pub fn menu_group_items(&self, entry: &ClipboardEntry) -> Vec<(String, String, bool)> {
        categories::labels(&self.data.labels)
            .into_iter()
            .filter(|label| !label.id.eq_ignore_ascii_case("Personal"))
            .map(|label| {
                let assigned = entry
                    .groups
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(&label.id));
                (label.id, label.name, assigned)
            })
            .collect()
    }

    fn menu_row_rect(&self, id: EntryId, hit: &Hit) -> Option<(f64, f64, bool)> {
        let card = self.data.page.cards.iter().find(|c| c.entry.id == id)?;
        self.menu_layout_rows(&card.entry)
            .into_iter()
            .find_map(|(row, top, h)| match row {
                MenuRow::Action(ref action) if action == hit => Some((top, h, *hit == Hit::Delete)),
                _ => None,
            })
    }

    fn menu_anchor(&self, id: EntryId, (x, y): (f64, f64)) -> (f64, f64) {
        let height = self
            .data
            .page
            .cards
            .iter()
            .find(|c| c.entry.id == id)
            .map_or(180.0, |c| {
                let rows = self.menu_layout_rows(&c.entry);
                10.0 + rows.last().map_or(0.0, |(_, t, h)| t + h)
            });
        let left = x.clamp(15.0, (self.width - 215.0).max(15.0));
        let top = y.clamp(6.0, (262.0 - height).max(6.0));
        (
            ((x - left) / 200.0).clamp(0.0, 1.0),
            ((y - top) / height.max(1.0)).clamp(0.0, 1.0),
        )
    }

    fn submenu_anchor(&self, id: EntryId, (x, y): (f64, f64)) -> (f64, f64) {
        let menu_left = x.clamp(15.0, (self.width - 215.0).max(15.0));
        let ax = if menu_left + 204.0 + 166.0 <= self.width - 8.0 {
            0.0
        } else {
            1.0
        };
        let ay = self
            .menu_row_rect(id, &Hit::Groups)
            .map_or(0.15, |(t, h, _)| {
                let count = self
                    .data
                    .page
                    .cards
                    .iter()
                    .find(|c| c.entry.id == id)
                    .map_or(1, |c| self.menu_group_items(&c.entry).len().max(1));
                let row_h = (232.0 / layout_count(count)).min(26.0);
                let sub_h = (10.0 + row_h * layout_count(count)).max(1.0);
                let menu_top = y.clamp(6.0, (262.0 - sub_h).max(6.0));
                ((y + 5.0 + t + h * 0.5 - menu_top) / sub_h).clamp(0.0, 1.0)
            });
        (ax, ay)
    }

    fn submenu_row_rect(&self, id: EntryId, hit: &Hit) -> Option<(f64, f64)> {
        let Hit::Assign(label_id) = hit else {
            return None;
        };
        let card = self.data.page.cards.iter().find(|c| c.entry.id == id)?;
        let items = self.menu_group_items(&card.entry);
        let row_h = (232.0 / layout_count(items.len().max(1))).min(26.0);
        items
            .iter()
            .position(|(item_id, ..)| item_id == label_id)
            .map(|idx| (row_h * layout_count(idx), row_h))
    }

    pub fn submenu_pose(&self) -> Option<MenuSurfacePose> {
        self.motion.menu.submenu_pose()
    }

    pub fn closing_submenu_pose(&self) -> Option<MenuSurfacePose> {
        self.motion.menu.closing_submenu_pose()
    }

    pub fn submenu_pill(&self) -> Option<MenuPill> {
        self.motion.menu.submenu_pill()
    }

    pub fn open_submenu(&mut self, now: f64) {
        let anchor = match self.overlay {
            Overlay::Menu(id, x, y) => self.submenu_anchor(id, (x, y)),
            _ => (0.0, 0.15),
        };
        self.motion.menu.open_submenu(anchor, now, self.motion_mode);
    }

    pub fn close_submenu(&mut self, now: f64) {
        self.motion.menu.close_submenu(now, self.motion_mode);
    }

    pub fn closing_menu(&self) -> Option<&ClosingMenu> {
        self.motion.menu.closing.as_ref()
    }

    pub fn clear_closing_menu(&mut self) {
        self.motion.menu.closing = None;
    }

    pub fn close_menu_animated(&mut self, now: f64) -> bool {
        let Overlay::Menu(id, x, y) = self.overlay else {
            return false;
        };
        self.overlay = Overlay::None;
        self.motion
            .menu
            .start_close((id, x, y), now, self.motion_mode);
        self.sync_overlay_motion(now);
        true
    }

    pub fn menu_key(&mut self, key: MenuNavKey, now: f64) -> Option<Command> {
        let Overlay::Menu(id, ..) = self.overlay else {
            return None;
        };
        let entry = self
            .data
            .page
            .cards
            .iter()
            .find(|card| card.entry.id == id)?
            .entry
            .clone();
        if self.motion.menu.submenu.is_some() {
            return self.menu_submenu_key(&entry, key, now);
        }
        let hits = self.menu_action_hits(&entry);
        if hits.is_empty() {
            return None;
        }
        match key {
            MenuNavKey::Up | MenuNavKey::Down => {
                let next = cycle_hit(&hits, &self.hover, key == MenuNavKey::Up);
                self.set_hover(&next, now);
                None
            }
            MenuNavKey::Right | MenuNavKey::Enter if self.hover == Hit::Groups => {
                self.enter_groups_submenu(&entry, now);
                None
            }
            MenuNavKey::Enter if self.hover.is_menu_action() => {
                let hit = self.hover.clone();
                self.modal_at(hit, now)
            }
            _ => None,
        }
    }

    fn enter_groups_submenu(&mut self, entry: &ClipboardEntry, now: f64) {
        self.open_submenu(now);
        if let Some((first_id, ..)) = self.menu_group_items(entry).into_iter().next() {
            self.set_hover(&Hit::Assign(first_id), now);
        }
    }

    fn menu_submenu_key(
        &mut self,
        entry: &ClipboardEntry,
        key: MenuNavKey,
        now: f64,
    ) -> Option<Command> {
        let items: Vec<Hit> = self
            .menu_group_items(entry)
            .into_iter()
            .map(|(label_id, ..)| Hit::Assign(label_id))
            .collect();
        match key {
            MenuNavKey::Left => {
                self.close_submenu(now);
                self.set_hover(&Hit::Groups, now);
                None
            }
            MenuNavKey::Up | MenuNavKey::Down if !items.is_empty() => {
                let next = cycle_hit(&items, &self.hover, key == MenuNavKey::Up);
                self.set_hover(&next, now);
                None
            }
            MenuNavKey::Enter if matches!(self.hover, Hit::Assign(_)) => {
                let hit = self.hover.clone();
                self.modal_at(hit, now)
            }
            _ => None,
        }
    }

    fn search_glow_target(&self) -> f64 {
        if self.search {
            1.0
        } else if self.hover == Hit::Search {
            0.55
        } else {
            0.0
        }
    }

    pub fn set_hover(&mut self, hit: &Hit, now: f64) -> bool {
        if &self.hover == hit && &self.motion.synced_hover == hit {
            return false;
        }
        let previous = std::mem::replace(&mut self.hover, hit.clone());
        self.motion.synced_hover = hit.clone();
        self.update_hover_tracks(&previous, hit, now);
        if self.motion.pressed.as_ref().is_some_and(|p| p != hit) {
            self.motion.release_press(now, self.motion_mode);
        }
        self.motion
            .sync_search(self.search_glow_target(), now, self.motion_mode);
        let forgot_target = if *hit == Hit::ForgotPin { 1.0 } else { 0.0 };
        let forgot_dur = if *hit == Hit::ForgotPin { 180.0 } else { 220.0 };
        self.lock
            .forgot_hover
            .retarget_mode(forgot_target, (now, forgot_dur), self.motion_mode);
        self.sync_menu_hover(hit, now);
        true
    }

    fn sync_menu_hover(&mut self, hit: &Hit, now: f64) {
        let Overlay::Menu(menu_id, ..) = self.overlay else {
            return;
        };
        if *hit == Hit::Groups {
            self.open_submenu(now);
        } else if !matches!(hit, Hit::Assign(_)) && hit.is_menu_action() {
            self.close_submenu(now);
        }
        let row = self.menu_row_rect(menu_id, hit);
        let danger = row.is_some_and(|entry| entry.2);
        self.motion.menu.select(
            row.map(|(top, height, _)| (top, height)),
            (now, self.motion_mode),
            danger,
        );
        let sub_row = self.submenu_row_rect(menu_id, hit);
        self.motion
            .menu
            .select_submenu(sub_row, (now, self.motion_mode));
    }

    fn update_hover_tracks(&mut self, previous: &Hit, next: &Hit, now: f64) {
        self.update_card_hover(previous.card_id(), next.card_id(), now);
        self.update_control_hover(previous, next, now);
    }

    fn update_card_hover(&mut self, previous: Option<EntryId>, next: Option<EntryId>, now: f64) {
        if previous == next {
            return;
        }
        let menu_card = match self.overlay {
            Overlay::Menu(id, ..) => Some(id),
            _ => None,
        };
        if let Some(old_id) = previous
            && menu_card != Some(old_id)
        {
            self.motion
                .card_hover
                .entry(old_id)
                .or_default()
                .retarget_mode(0.0, (now, 220.0), self.motion_mode);
        }
        if let Some(new_id) = next {
            self.motion
                .card_hover
                .entry(new_id)
                .or_default()
                .retarget_mode(1.0, (now, 180.0), self.motion_mode);
        }
    }

    fn update_control_hover(&mut self, previous: &Hit, next: &Hit, now: f64) {
        let is_control = |hit: &Hit| {
            !matches!(
                hit,
                Hit::Background | Hit::Backdrop | Hit::Card(_) | Hit::Reveal(_)
            )
        };
        if is_control(previous) {
            self.motion
                .control_hover
                .entry(previous.clone())
                .or_default()
                .retarget_mode(0.0, (now, 180.0), self.motion_mode);
        }
        if is_control(next) {
            self.motion
                .control_hover
                .entry(next.clone())
                .or_default()
                .retarget_mode(1.0, (now, 140.0), self.motion_mode);
        }
    }

    fn press_control(&mut self, hit: &Hit, now: f64) {
        self.motion
            .control_press
            .entry(hit.clone())
            .or_default()
            .retarget_mode(1.0, (now, 80.0), self.motion_mode);
    }

    pub fn begin_press(&mut self, hit: &Hit, now: f64) {
        self.motion.release_press(now, self.motion_mode);
        if matches!(hit, Hit::Background | Hit::Backdrop) {
            return;
        }
        self.motion.pressed = Some(hit.clone());
        if matches!(self.overlay, Overlay::Menu(..)) && hit.is_menu_action() {
            if matches!(hit, Hit::Assign(_)) {
                self.motion
                    .menu
                    .set_submenu_pressed(true, now, self.motion_mode);
                self.press_control(hit, now);
            } else {
                self.motion.menu.set_pressed(true, now, self.motion_mode);
            }
        } else if let Hit::Card(id) = hit {
            self.motion
                .card_press
                .entry(*id)
                .or_default()
                .retarget_mode(1.0, (now, 120.0), self.motion_mode);
        } else {
            self.press_control(hit, now);
        }
    }

    pub fn end_press(&mut self, now: f64) -> bool {
        self.motion.release_press(now, self.motion_mode)
    }

    pub fn animate_menu_open(&mut self, now: f64) {
        let anchor = match self.overlay {
            Overlay::Menu(id, x, y) => self.menu_anchor(id, (x, y)),
            _ => (0.0, 0.05),
        };
        self.motion
            .menu
            .reset(anchor, true, (now, self.motion_mode));
        self.sync_overlay_motion(now);
    }

    fn sync_card_menu_motion(&mut self, menu_id: Option<EntryId>, now: f64) {
        let hovered_card = self.hover.card_id();
        for (&id, tween) in &mut self.motion.card_menu_angle {
            if menu_id != Some(id) {
                tween.retarget_mode(0.0, (now, 180.0), self.motion_mode);
            }
        }
        for (&id, tween) in &mut self.motion.card_hover {
            if menu_id != Some(id) && hovered_card != Some(id) {
                tween.retarget_mode(0.0, (now, 220.0), self.motion_mode);
            }
        }
    }

    pub fn sync_overlay_motion(&mut self, now: f64) {
        self.motion
            .sync_search(self.search_glow_target(), now, self.motion_mode);
        self.sync_chrome_motion(now);
        let menu_id = match self.overlay {
            Overlay::Menu(id, ..) => Some(id),
            _ => None,
        };
        if let Some(id) = menu_id {
            self.motion.card_hover.entry(id).or_default().retarget_mode(
                1.0,
                (now, 180.0),
                self.motion_mode,
            );
            self.motion
                .card_menu_angle
                .entry(id)
                .or_default()
                .retarget_mode(90.0, (now, 180.0), self.motion_mode);
        } else {
            self.motion
                .menu
                .reset((0.0, 0.05), false, (now, self.motion_mode));
        }
        self.sync_card_menu_motion(menu_id, now);
    }

    fn sync_chrome_motion(&mut self, now: f64) {
        let locked = self.category == "Personal" && !self.data.unlocked;
        self.fx.chrome.drop_border.retarget_mode(
            if locked { 0.0 } else { 1.0 },
            (now, 180.0),
            self.motion_mode,
        );
        let hide_hint = self.search || !self.query.is_empty();
        self.fx.chrome.search_hint.retarget_mode(
            if hide_hint { 0.0 } else { 1.0 },
            (now, 140.0),
            self.motion_mode,
        );
        self.fx.chrome.clear_btn.retarget_mode(
            if self.query.is_empty() { 0.0 } else { 1.0 },
            (now, 180.0),
            self.motion_mode,
        );
    }

    pub fn card_pose(&self, id: EntryId) -> CardPose {
        let hovered_now =
            self.hover.card_id() == Some(id) && self.motion.synced_hover != self.hover;
        let hover = self
            .motion
            .card_hover
            .get(&id)
            .map_or(f64::from(u8::from(hovered_now)), |tween| tween.value);
        let press = self
            .motion
            .card_press
            .get(&id)
            .map_or(0.0, |tween| tween.value);
        let select = self
            .motion
            .card_select
            .get(&id)
            .map_or(f64::from(u8::from(self.selected.contains(&id))), |t| {
                t.value
            });
        let menu_angle = self
            .motion
            .card_menu_angle
            .get(&id)
            .map_or(0.0, |tween| tween.value);
        CardPose {
            hover,
            press,
            select,
            menu_angle,
        }
    }

    pub fn control_pose(&self, hit: &Hit) -> ControlPose {
        let hover = self.motion.control_hover.get(hit).map_or_else(
            || {
                if &self.hover == hit && self.motion.synced_hover != self.hover {
                    1.0
                } else {
                    0.0
                }
            },
            |tween| tween.value,
        );
        let press = self
            .motion
            .control_press
            .get(hit)
            .map_or(0.0, |tween| tween.value);
        ControlPose { hover, press }
    }

    pub fn category_pose(&self, id: &str) -> CategoryInteractionPose {
        let hover = self
            .motion
            .control_hover
            .iter()
            .find_map(|(key, tween)| {
                matches!(key, Hit::Category(name) if name == id).then_some(tween.value)
            })
            .unwrap_or_else(|| {
                if matches!(&self.hover, Hit::Category(name) if name == id)
                    && self.motion.synced_hover != self.hover
                {
                    1.0
                } else {
                    0.0
                }
            });
        let press = self
            .motion
            .control_press
            .iter()
            .find_map(|(key, tween)| {
                matches!(key, Hit::Category(name) if name == id).then_some(tween.value)
            })
            .unwrap_or(0.0);
        CategoryInteractionPose {
            hover,
            press,
            drop_dim: self.motion.categories.drop_dim(id),
        }
    }

    pub fn search_pose(&self) -> f64 {
        if self.search && !self.motion.search_glow.running && self.motion.search_glow.target < 0.99
        {
            1.0
        } else {
            self.motion.search_glow.value
        }
    }

    pub fn menu_pill(&self) -> Option<MenuPill> {
        self.motion.menu.pill()
    }

    pub fn menu_surface(&self) -> MenuSurfacePose {
        self.motion.menu.surface_pose()
    }

    fn wheel_axis(&self, y: f64, category_width: f64) -> (ScrollAxis, f64) {
        if y < 76.0 {
            (
                ScrollAxis::Category,
                (category_width - self.width + 40.0).max(0.0),
            )
        } else {
            (ScrollAxis::Cards, self.card_limit().max(0.0))
        }
    }

    pub fn can_scroll_at(&self, y: f64, wheel: i16, category_width: f64) -> bool {
        let (axis, limit) = self.wheel_axis(y, category_width);
        let scroll = match axis {
            ScrollAxis::Category => &self.categories,
            ScrollAxis::Cards => &self.cards,
        };
        scroll.running || (wheel > 0 && scroll.offset > 0.0) || (wheel < 0 && scroll.offset < limit)
    }

    pub fn scroll_clamped(&mut self, (y, delta): (f64, f64), category_width: f64, now: f64) {
        if let Overlay::Details(_) = self.overlay {
            self.scroll_details(delta);
            return;
        }
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        self.held = None;
        self.held_action = None;
        let reduced = self.reduced_motion();
        let (axis, limit) = self.wheel_axis(y, category_width);
        let scroll = match axis {
            ScrollAxis::Category => &mut self.categories,
            ScrollAxis::Cards => &mut self.cards,
        };
        scroll.by_clamped((delta, limit), (axis, now), reduced);
    }

    pub fn lock_pose(&self) -> LockPose {
        let len = match &self.overlay {
            Overlay::Private(pin, _) => pin.len(),
            _ => 0,
        };
        self.lock.pose(len, self.motion_mode)
    }

    pub fn lock_hint(&self) -> Option<(&'static str, Option<u32>)> {
        let retry = self.lock.retry_seconds(self.last_now);
        if retry.is_some() {
            return Some(("clipboard.pinRetryAfter", retry));
        }
        self.lock.hint_key.map(|key| (key, None))
    }

    pub fn lock_visible(&self) -> bool {
        matches!(self.overlay, Overlay::Private(..))
            || (self.lock.panel_state == 2 && self.lock.panel_start.is_some())
    }

    pub fn lock_exiting_confirm(&self) -> bool {
        self.lock.exiting_confirm_step
    }

    pub fn sync_pin_input(&mut self, now: f64) {
        if let Overlay::Private(pin, _) = &self.overlay {
            self.lock.sync_len(pin.len(), now, self.motion_mode);
        }
    }

    pub fn card_anim_pose(&self, id: EntryId) -> CardAnimPose {
        self.fx.lifecycle.pose(id, self.reduced_motion())
    }

    pub fn departing_cards(&self) -> &[DepartingCard] {
        &self.fx.lifecycle.departing
    }

    pub fn sync_viewport_cards(&mut self, now: f64) {
        let ids: Vec<EntryId> = self.visible_cards().map(|(c, _)| c.entry.id).collect();
        self.fx.lifecycle.sync_viewport(&ids, now);
    }

    pub fn category_pill(&self) -> CategoryPillPose {
        self.fx.pill.pose()
    }

    pub fn category_pill_active(&self) -> bool {
        self.fx.pill.active()
    }

    pub fn sync_category_pill(&mut self, slots: &[CategorySlotGeom], now: f64) {
        if let Some(slot) = slots.iter().find(|slot| slot.id == self.category) {
            let content_x = slot.x + self.categories.offset;
            let mode = if self.reorder.animating() {
                MotionMode::Reduced
            } else {
                self.motion_mode
            };
            self.fx
                .pill
                .sync(&self.category, (content_x, slot.width), (now, mode));
        }
    }

    pub fn ensure_category_visible(
        &mut self,
        slots: &[CategorySlotGeom],
        category_width: f64,
        now: f64,
    ) {
        let Some(slot) = slots.iter().find(|slot| slot.id == self.category) else {
            return;
        };
        let viewport_w = (self.width - 40.0).max(0.0);
        let limit = (category_width - viewport_w).max(0.0);
        let content_x = slot.x + self.categories.offset;
        let pad = 24.0;
        let mut target = self.categories.offset;
        if content_x - pad < target {
            target = (content_x - pad).max(0.0);
        } else if content_x + slot.width + pad > target + viewport_w {
            target = (content_x + slot.width + pad - viewport_w).min(limit);
        }
        if (target - self.categories.offset).abs() > 0.5 {
            self.categories
                .scroll_to(target, now, self.reduced_motion());
        }
    }

    pub fn take_scroll_categories_end(&mut self) -> bool {
        std::mem::take(&mut self.fx.chrome.scroll_categories_end)
    }

    pub fn copied_pose(&self, id: EntryId, now: f64) -> Option<CopiedPose> {
        let &start = self.fx.copied_cards.get(&id)?;
        eval_copied_pose(now - start, self.reduced_motion())
    }

    pub fn mark_copied(&mut self, ids: &[EntryId], now: f64) {
        for &id in ids {
            self.fx.copied_cards.insert(id, now);
        }
        self.last_now = now;
    }

    pub fn take_pending_copy_ids(&mut self) -> Vec<EntryId> {
        std::mem::take(&mut self.fx.pending_copy_ids)
    }

    pub fn lasso_active(&self) -> bool {
        self.lasso.active
    }

    pub fn lasso_rect(&self) -> Option<Rect> {
        self.lasso.rect(self.cards.offset, self.width)
    }

    pub fn begin_lasso(&mut self, pointer: (f64, f64), mods: Modifiers, now: f64) {
        self.held = None;
        self.held_action = None;
        let baseline = if mods.control || mods.shift {
            self.selected.clone()
        } else {
            HashSet::new()
        };
        self.lasso = LassoState {
            active: true,
            swept: false,
            origin_content_x: pointer.0 + self.cards.offset,
            origin_y: pointer.1,
            current_x: pointer.0,
            current_y: pointer.1,
            baseline,
            scroll_speed: 0.0,
            last_scroll: now,
        };
    }

    pub fn update_lasso(&mut self, pointer: (f64, f64), now: f64) -> bool {
        if !self.lasso.active {
            return false;
        }
        self.lasso.current_x = pointer.0;
        self.lasso.current_y = pointer.1;
        let ox = self.lasso.origin_content_x - self.cards.offset;
        if (pointer.0 - ox).hypot(pointer.1 - self.lasso.origin_y) >= 4.0 {
            self.lasso.swept = true;
        }
        let viewport_w = (self.width - 28.0).max(0.0);
        self.lasso.scroll_speed = if self.lasso.swept {
            compute_scroll_speed(pointer.0 - 14.0, viewport_w)
        } else {
            0.0
        };
        self.lasso.last_scroll = now;
        self.apply_lasso_selection(now);
        self.lasso.swept
    }

    fn lasso_input(&self, [rx, ry, rw, rh]: Rect) -> LassoRangeInput {
        LassoRangeInput {
            card_count: i32::try_from(self.data.page.cards.len()).unwrap_or(0),
            ref_index: 0,
            container_width: 210.0,
            margin_left: 0.0,
            margin_right: 12.0,
            origin_x: 21.0 - self.cards.offset,
            origin_y: 90.0,
            container_height: 196.0,
            scroll_offset: self.cards.offset,
            rect_left: rx,
            rect_top: ry,
            rect_right: rx + rw,
            rect_bottom: ry + rh,
            row_top: 90.0,
            row_bottom: 286.0,
            swept: self.lasso.swept,
        }
    }

    fn apply_lasso_selection(&mut self, now: f64) {
        let Some(rect) = self.lasso.rect(self.cards.offset, self.width) else {
            return;
        };
        let range = compute_lasso_range(self.lasso_input(rect));
        let mut next = self.lasso.baseline.clone();
        if range.hits_row && range.last >= range.first {
            for idx in range.first..=range.last {
                let card = usize::try_from(idx)
                    .ok()
                    .and_then(|i| self.data.page.cards.get(i));
                if let Some(item) = card {
                    next.insert(item.entry.id);
                }
            }
        }
        self.selected = next;
        self.motion
            .sync_selection(&self.selected, now, self.motion_mode);
    }

    fn step_lasso_scroll(&mut self, now: f64) -> bool {
        if !self.lasso.active || self.lasso.scroll_speed.abs() <= f64::EPSILON {
            return false;
        }
        let dt = ((now - self.lasso.last_scroll) * 0.001).clamp(0.0, 0.05);
        self.lasso.last_scroll = now;
        let limit = self.card_limit().max(0.0);
        let prev = self.cards.offset;
        let next = (prev + self.lasso.scroll_speed * dt).clamp(0.0, limit);
        if (next - prev).abs() <= f64::EPSILON {
            return false;
        }
        self.cards.offset = next;
        self.cards.target = next;
        self.apply_lasso_selection(now);
        true
    }

    pub fn finish_lasso(&mut self) -> bool {
        let swept = self.lasso.active && self.lasso.swept;
        self.lasso = LassoState::default();
        swept
    }

    pub fn cancel_lasso(&mut self, now: f64) -> bool {
        if !self.lasso.active {
            return false;
        }
        self.selected = std::mem::take(&mut self.lasso.baseline);
        self.lasso = LassoState::default();
        self.motion
            .sync_selection(&self.selected, now, self.motion_mode);
        true
    }

    pub fn modal_pose(&self) -> ModalPose {
        let has_backdrop = matches!(
            self.overlay,
            Overlay::Confirm(..) | Overlay::Label(_) | Overlay::ResetPersonal(_)
        );
        self.modal.pose(has_backdrop, self.motion_mode)
    }

    pub fn label_error(&self) -> Option<&'static str> {
        self.modal.label_error
    }

    pub fn label_exiting(&self) -> Option<(&str, Option<&'static str>)> {
        self.modal
            .label_exit
            .as_ref()
            .map(|exit| (exit.name.as_str(), exit.error))
    }

    pub fn confirm_exiting(&self) -> Option<(usize, bool)> {
        self.modal
            .confirm_exit
            .as_ref()
            .map(|exit| (exit.count, exit.all))
    }

    pub fn reset_exiting(&self) -> Option<(&str, Option<&'static str>)> {
        self.modal
            .reset_exit
            .as_ref()
            .map(|exit| (exit.text.as_str(), exit.error))
    }

    pub fn backdrop_dim_exiting(&self) -> bool {
        self.modal.confirm_dim.running || self.modal.confirm_dim.value > 0.001
    }

    pub fn details_data(&self) -> Option<(EntryId, &DetailsData)> {
        self.modal
            .details
            .as_ref()
            .map(|(id, data)| (*id, data.as_ref()))
    }

    pub fn details_exiting(&self) -> Option<&DetailsData> {
        self.modal.details_exit.as_ref().map(|(_, d)| d.as_ref())
    }

    pub fn details_scroll(&self) -> f64 {
        self.modal.details_scroll
    }

    pub fn scroll_details(&mut self, delta: f64) {
        self.modal.details_scroll = (self.modal.details_scroll + delta).max(0.0);
    }

    pub fn chrome_pose(&self) -> ChromePose {
        let mut pose = self
            .fx
            .chrome
            .pose(!self.query.is_empty(), self.motion_mode);
        let clear_idle = !self.fx.chrome.clear_btn.running;
        if clear_idle && !self.query.is_empty() && pose.clear_opacity < 0.01 {
            pose.clear_opacity = 1.0;
            pose.clear_y = 0.0;
        }
        if !self.fx.chrome.search_hint.running && (self.search || !self.query.is_empty()) {
            pose.search_hint = 0.0;
        }
        pose
    }

    pub fn set_import_progress(&mut self, value: Option<f64>, now: f64) {
        self.fx
            .chrome
            .set_import_progress(value, now, self.motion_mode);
    }

    pub fn set_search_edge_fades(&mut self, mask: u8, now: f64) {
        let left = if (mask & 1) != 0 { 1.0 } else { 0.0 };
        let right = if (mask & 2) != 0 { 1.0 } else { 0.0 };
        self.fx
            .chrome
            .search_fade_l
            .retarget_mode(left, (now, 160.0), self.motion_mode);
        self.fx
            .chrome
            .search_fade_r
            .retarget_mode(right, (now, 160.0), self.motion_mode);
    }

    pub fn navigate_cards(&mut self, dir: TextMove, shift: bool, now: f64) -> bool {
        if !matches!(self.overlay, Overlay::None) || self.search || self.data.page.cards.is_empty()
        {
            return false;
        }
        let len = self.data.page.cards.len();
        let cur = self
            .anchor
            .or_else(|| {
                self.data
                    .page
                    .cards
                    .iter()
                    .position(|c| self.selected.contains(&c.entry.id))
            })
            .unwrap_or(0)
            .min(len - 1);
        let next = match dir {
            TextMove::Left => cur.saturating_sub(1),
            TextMove::Right => (cur + 1).min(len - 1),
            TextMove::Home => 0,
            TextMove::End => len - 1,
        };
        self.apply_card_nav_selection((cur, next), shift, now);
        self.scroll_card_into_view(next, now);
        true
    }

    fn apply_card_nav_selection(&mut self, (cur, next): (usize, usize), shift: bool, now: f64) {
        if shift {
            let anchor = self.anchor.unwrap_or(cur);
            self.anchor = Some(anchor);
            self.selected.clear();
            let lo = anchor.min(next);
            let hi = anchor.max(next);
            for card in &self.data.page.cards[lo..=hi] {
                self.selected.insert(card.entry.id);
            }
        } else {
            self.anchor = Some(next);
            self.selected.clear();
            self.selected.insert(self.data.page.cards[next].entry.id);
        }
        self.motion
            .sync_selection(&self.selected, now, self.motion_mode);
    }

    fn scroll_card_into_view(&mut self, idx: usize, now: f64) {
        let card_x = 21.0 + layout_count(idx) * 222.0;
        let limit = self.card_limit().max(0.0);
        let mut target = self.cards.offset;
        if card_x - 14.0 < target {
            target = (card_x - 14.0).max(0.0);
        } else if card_x + 210.0 + 14.0 > target + self.width {
            target = (card_x + 224.0 - self.width).min(limit);
        }
        if (target - self.cards.offset).abs() > 0.5 {
            self.cards.scroll_to(target, now, self.reduced_motion());
        }
    }

    pub fn toggle_focused_card(&mut self, now: f64) -> bool {
        if !matches!(self.overlay, Overlay::None) || self.search || self.data.page.cards.is_empty()
        {
            return false;
        }
        let idx = self.anchor.unwrap_or(0).min(self.data.page.cards.len() - 1);
        let id = self.data.page.cards[idx].entry.id;
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        self.anchor = Some(idx);
        self.motion
            .sync_selection(&self.selected, now, self.motion_mode);
        true
    }

    pub fn focus_search(&mut self, now: f64) {
        self.search = true;
        self.search_field.select_all(&self.query, now);
        self.sync_overlay_motion(now);
    }

    pub fn clear_search_focus(&mut self, now: f64) {
        self.search = false;
        self.search_field.anchor = None;
        self.search_field.dragging = false;
        self.search_field.preedit.clear();
        self.sync_overlay_motion(now);
    }

    pub fn should_load_more(&self) -> bool {
        self.data.page.has_more
            && !self.pending
            && self.sync.refresh == Refresh::Idle
            && matches!(self.overlay, Overlay::None)
            && self.card_limit() - self.cards.offset < 400.0
    }

    pub fn take_pending_move_personal(&mut self) -> Option<Command> {
        if !self.data.unlocked {
            return None;
        }
        self.fx
            .pending_move_personal
            .take()
            .map(|id| Command::MovePersonal(id, true))
    }

    pub fn active_text_field(&mut self) -> Option<(&mut String, &mut TextField, usize)> {
        match &mut self.overlay {
            Overlay::Label(name) => Some((name, &mut self.modal_field, 64)),
            Overlay::ResetPersonal(text) => Some((text, &mut self.modal_field, 16)),
            Overlay::None if self.search => Some((&mut self.query, &mut self.search_field, 160)),
            _ => None,
        }
    }

    fn reset_drag_state(&mut self) {
        self.reset_drop_feedback();
        self.drops.pending_personal.clear();
        self.reorder.cancel();
        self.lasso = LassoState::default();
    }

    fn reset_transient_ui(&mut self) {
        self.hide_secrets();
        self.query.clear();
        self.search_field.reset(0.0);
        self.modal_field.reset(0.0);
        self.sync.refresh = Refresh::Idle;
        self.search = false;
        self.overlay = Overlay::None;
        self.selected.clear();
        self.hover = Hit::Background;
        self.held = None;
        self.held_action = None;
        self.motion = TrayMotion::default();
        self.lock = LockMotion::default();
        self.fx.copied_cards.clear();
        self.fx.pending_copy_ids.clear();
        self.fx.pending_move_personal = None;
        self.modal = ModalMotion::default();
        self.fx.chrome = ChromeMotion::default();
        self.reset_drag_state();
        self.status = None;
        self.anchor = None;
        self.categories = Scroll::default();
        self.cards = Scroll::default();
        self.sync.version += 1;
        self.pending = false;
    }

    fn purge_private_entries(&mut self) {
        self.data
            .page
            .cards
            .retain(|card| !card.entry.is_personal && !card.entry.is_sensitive);
        self.thumbs.slots.retain(|&(id, personal), _| {
            !personal && self.data.page.cards.iter().any(|card| card.entry.id == id)
        });
        self.selected
            .retain(|id| self.data.page.cards.iter().any(|card| card.entry.id == *id));
        self.thumbs.loading = self.thumbs.slots.values().any(ThumbSlot::is_pending);
    }

    pub fn prepare_open(&mut self, entrance: Option<f64>) {
        self.reset_transient_ui();
        self.clear_approvals();
        if self.category == "All" && !self.data.unlocked {
            self.purge_private_entries();
        } else {
            self.category = "All".into();
            self.data = Snapshot::default();
            self.thumbs.slots.clear();
            self.thumbs.loading = false;
        }
        self.fx.entrance_start = entrance;
        let reduced = self.reduced_motion();
        let lifecycle = &mut self.fx.lifecycle;
        lifecycle.settle(&[], &[]);
        lifecycle.pending = PendingCards::Opening(entrance);
        if let Some(start) = entrance
            && !reduced
        {
            lifecycle.stagger(&self.data.page.cards, start, 60);
        }
        lifecycle.record_layout(&self.data.page.cards);
        self.icons.loading = u8::from(
            self.icons
                .source
                .values()
                .chain(self.icons.file.values())
                .any(|slot| matches!(slot, IconSlot::Pending(_))),
        );
    }

    pub fn strip_private_cache(&mut self) -> bool {
        self.hide_secrets();
        self.clear_approvals();
        let was_private = self.data.unlocked
            || self.category == "Personal"
            || matches!(
                self.overlay,
                Overlay::Private(..) | Overlay::ResetPersonal(_)
            );
        self.purge_private_entries();
        if was_private {
            self.category = "All".into();
            self.data.unlocked = false;
            self.overlay = Overlay::None;
            self.search = false;
            self.lock = LockMotion::default();
            self.fx.pending_move_personal = None;
            self.cancel_pending_personal_drop();
        }
        was_private
    }

    pub fn dismiss(&mut self) {
        self.reset_transient_ui();
        self.fx = TrayFx::default();
        self.thumbs.slots.clear();
        self.thumbs.loading = false;
        self.icons = TrayIcons::default();
        self.category = "All".into();
        self.data = Snapshot::default();
    }

    fn refresh(&mut self) -> Command {
        self.hide_secrets();
        self.cards = Scroll::default();
        self.selected.clear();
        self.anchor = None;
        self.held = None;
        self.held_action = None;
        self.fx.lifecycle.arm_stagger();
        Command::Refresh
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn press(&mut self, hit: Hit, keys: Modifiers) -> Option<Command> {
        let now = self.last_now;
        self.press_at(hit, keys, now)
    }

    pub fn press_at(&mut self, hit: Hit, keys: Modifiers, now: f64) -> Option<Command> {
        self.last_now = now;
        self.held = None;
        self.held_action = None;
        if (self.pending || self.sync.refresh == Refresh::Query)
            && !matches!(
                hit,
                Hit::Search | Hit::Clear | Hit::Category(_) | Hit::Cancel | Hit::Backdrop
            )
        {
            return None;
        }
        if !matches!(self.overlay, Overlay::None) {
            return self.modal_at(hit, now);
        }
        self.search = hit == Hit::Search || hit == Hit::Clear;
        let cmd = self.action_at(hit, keys, now);
        self.motion
            .sync_selection(&self.selected, now, self.motion_mode);
        self.sync_chrome_motion(now);
        cmd
    }

    fn change_category(&mut self, category: String) -> Command {
        let now = self.last_now;
        if category != "Personal" {
            self.cancel_pending_personal_drop();
            self.fx.pending_move_personal = None;
            if matches!(
                self.overlay,
                Overlay::Private(..) | Overlay::ResetPersonal(_)
            ) {
                let prev = std::mem::take(&mut self.overlay);
                let confirm = matches!(prev, Overlay::Private(_, Some(_)));
                if let Overlay::ResetPersonal(text) = prev {
                    self.modal.close_reset(text, now);
                }
                self.lock.exit(confirm, now);
            }
        }
        self.category = category;
        if self.category == "Personal" && !self.data.unlocked {
            self.overlay = Overlay::Private(Zeroizing::default(), None);
            self.lock.enter(now);
        }
        self.data.page.cards.clear();
        self.sync_chrome_motion(now);
        self.refresh()
    }

    fn action_at(&mut self, hit: Hit, keys: Modifiers, now: f64) -> Option<Command> {
        match hit {
            Hit::Category(category) => return Some(self.change_category(category)),
            Hit::Card(id) => self.select(id, keys),
            Hit::Reveal(id) => return self.toggle_mask(id),
            Hit::CardCopy(_) | Hit::CardPin(_) | Hit::CardMenu(_) => self.held_action = Some(hit),
            Hit::Clear => {
                self.query.clear();
                self.search_field.reset(now);
                return Some(self.refresh());
            }
            Hit::SelectAll => {
                self.selected.clear();
                self.selected
                    .extend(self.data.page.cards.iter().map(|card| card.entry.id));
            }
            Hit::Delete if !self.selected.is_empty() => {
                self.overlay = Overlay::Confirm(self.selection(), false);
                self.modal.open_confirm(now, self.motion_mode);
            }
            Hit::Empty if !self.data.clearable.is_empty() => {
                self.overlay = Overlay::Confirm(self.data.clearable.clone(), true);
                self.modal.open_confirm(now, self.motion_mode);
            }
            Hit::Add => {
                self.overlay = Overlay::Label(String::new());
                self.modal_field.reset(now);
                self.modal.open_label(now, self.motion_mode);
            }
            Hit::Background => self.selected.clear(),
            _ => {}
        }
        None
    }

    fn select(&mut self, id: EntryId, keys: Modifiers) {
        let cards = &self.data.page.cards;
        let Some(index) = cards.iter().position(|c| c.entry.id == id) else {
            return;
        };
        let prev_selected_len = self.selected.len();
        let input = SelectActionInput {
            shift: keys.shift,
            control: keys.control,
            has_anchor: self.anchor.is_some(),
            anchor_index: self
                .anchor
                .and_then(|i| i32::try_from(i).ok())
                .unwrap_or(-1),
            item_index: i32::try_from(index).unwrap_or(-1),
            already_in_targets: self.selected.contains(&id),
        };
        let action = resolve_select_action(input);
        if !keys.shift {
            self.anchor = Some(index);
        }
        self.apply_selection(id, keys, action);
        if !keys.control && !keys.shift && prev_selected_len <= 1 && self.selected.len() == 1 {
            self.held = Some(id);
        }
    }

    fn apply_selection(
        &mut self,
        id: EntryId,
        keys: Modifiers,
        action: vnotch_core::clipboard::selection::SelectActionResult,
    ) {
        let cards = &self.data.page.cards;
        match action.action {
            SelectionAction::NoOp => {}
            SelectionAction::IncludeRange => {
                if !keys.control {
                    self.selected.clear();
                }
                for i in action.start..=action.end {
                    if let Ok(i) = usize::try_from(i)
                        && let Some(card) = cards.get(i)
                    {
                        self.selected.insert(card.entry.id);
                    }
                }
            }
            SelectionAction::ToggleSingle => {
                if !self.selected.remove(&id) {
                    self.selected.insert(id);
                }
            }
            SelectionAction::ReplaceSingle => {
                self.selected.clear();
                self.selected.insert(id);
            }
        }
    }

    fn selection(&self) -> Vec<EntryId> {
        self.data
            .page
            .cards
            .iter()
            .map(|c| c.entry.id)
            .filter(|id| self.selected.contains(id))
            .collect()
    }

    pub fn release(&mut self, hit: &Hit) -> Option<Command> {
        if let Some(action) = self.held_action.take() {
            return self.release_card_action(&action, hit);
        }
        let held = self.held.take()?;
        if self.pending
            || self.sync.refresh == Refresh::Query
            || !matches!(self.overlay, Overlay::None)
        {
            return None;
        }
        (*hit == Hit::Card(held)).then(|| Command::Copy(vec![held]))
    }

    fn release_card_action(&mut self, action: &Hit, hit: &Hit) -> Option<Command> {
        if self.pending
            || self.sync.refresh == Refresh::Query
            || !matches!(self.overlay, Overlay::None)
            || action != hit
        {
            return None;
        }
        match *action {
            Hit::CardCopy(id) => Some(Command::Copy(vec![id])),
            Hit::CardPin(id) => {
                let card = self.data.page.cards.iter().find(|c| c.entry.id == id)?;
                Some(Command::Pin(id, !card.entry.is_pinned))
            }
            Hit::CardMenu(id) => {
                let left = self
                    .visible_cards()
                    .find(|(card, _)| card.entry.id == id)
                    .map_or(15.0, |(_, x)| x + 10.0);
                self.open_menu_at(&Hit::Card(id), (left, 120.0), self.last_now);
                None
            }
            _ => None,
        }
    }

    fn modal_at(&mut self, hit: Hit, now: f64) -> Option<Command> {
        match &self.overlay {
            Overlay::Private(..) => self.modal_private(hit, now),
            Overlay::ResetPersonal(_) => self.modal_reset(&hit, now),
            Overlay::Details(_) => self.modal_details(&hit, now),
            Overlay::Menu(..) => self.modal_menu(hit, now),
            Overlay::Label(_) => self.modal_label(&hit, now),
            Overlay::Confirm(..) | Overlay::Approve(_) => self.modal_confirm_or_approve(&hit, now),
            Overlay::None => None,
        }
    }

    fn modal_private(&mut self, hit: Hit, now: f64) -> Option<Command> {
        match hit {
            Hit::Category(category) => Some(self.change_category(category)),
            Hit::Cancel => self.cancel_at(now),
            Hit::Add => {
                if let Overlay::Private(_, first) = &self.overlay {
                    self.lock.exit(first.is_some(), now);
                }
                self.overlay = Overlay::Label(String::new());
                self.modal_field.reset(now);
                self.modal.open_label(now, self.motion_mode);
                None
            }
            Hit::PinBack => {
                if matches!(self.overlay, Overlay::Private(_, Some(_))) {
                    self.overlay = Overlay::Private(Zeroizing::default(), None);
                    self.lock.reset_dots(now, self.motion_mode);
                    self.lock.hint_key = None;
                }
                None
            }
            Hit::ForgotPin if self.data.configured => {
                self.overlay = Overlay::ResetPersonal(String::new());
                self.modal_field.reset(now);
                self.modal.open_reset(now);
                None
            }
            Hit::Accept => {
                let Overlay::Private(pin, first) = std::mem::take(&mut self.overlay) else {
                    return None;
                };
                self.unlock_at(pin, first, now)
            }
            _ => None,
        }
    }

    fn close_reset_to_private(&mut self, now: f64) {
        if let Overlay::ResetPersonal(text) = std::mem::take(&mut self.overlay) {
            self.modal.close_reset(text, now);
        }
        self.overlay = Overlay::Private(Zeroizing::default(), None);
        self.lock.reset_dots(now, self.motion_mode);
    }

    fn modal_reset(&mut self, hit: &Hit, now: f64) -> Option<Command> {
        match hit {
            Hit::Cancel | Hit::Backdrop => {
                self.close_reset_to_private(now);
                None
            }
            Hit::Accept => {
                let valid = matches!(
                    &self.overlay,
                    Overlay::ResetPersonal(t) if t.trim() == "DELETE"
                );
                if !valid {
                    self.modal
                        .shake_label("clipboard.typeDelete", now, self.motion_mode);
                    return None;
                }
                self.close_reset_to_private(now);
                Some(Command::ResetPersonal)
            }
            _ => None,
        }
    }

    fn modal_details(&mut self, hit: &Hit, now: f64) -> Option<Command> {
        let Overlay::Details(id) = self.overlay else {
            return None;
        };
        match hit {
            Hit::Cancel | Hit::Backdrop => {
                self.modal.close_details(now);
                self.overlay = Overlay::None;
                None
            }
            Hit::DetailsCopy => Some(Command::Copy(vec![id])),
            Hit::DetailsReveal => self.toggle_mask(id),
            _ => None,
        }
    }

    fn modal_label(&mut self, hit: &Hit, now: f64) -> Option<Command> {
        match hit {
            Hit::Cancel | Hit::Backdrop => self.cancel_at(now),
            Hit::Accept => {
                let Overlay::Label(name) = &self.overlay else {
                    return None;
                };
                Some(Command::NewLabel(name.clone()))
            }
            _ => None,
        }
    }

    fn modal_confirm_or_approve(&mut self, hit: &Hit, now: f64) -> Option<Command> {
        if matches!(hit, Hit::Cancel | Hit::Backdrop) {
            return self.cancel_at(now);
        }
        if *hit != Hit::Accept {
            return None;
        }
        match std::mem::take(&mut self.overlay) {
            Overlay::Confirm(ids, true) => {
                self.modal
                    .close_confirm((ids.len(), true), now, self.motion_mode);
                Some(Command::Empty(ids))
            }
            Overlay::Confirm(ids, false) => {
                self.modal
                    .close_confirm((ids.len(), false), now, self.motion_mode);
                Some(Command::Delete(ids))
            }
            Overlay::Approve(item) => Some(Command::Import(item.capture, true)),
            _ => None,
        }
    }

    fn modal_menu(&mut self, hit: Hit, now: f64) -> Option<Command> {
        if hit == Hit::Groups {
            if self.motion.menu.submenu.is_some() {
                self.close_submenu(now);
            } else {
                self.open_submenu(now);
            }
            return None;
        }
        let Overlay::Menu(id, x, y) = self.overlay else {
            return None;
        };
        let multi = self.is_multi_menu(id);
        self.overlay = Overlay::None;
        if self.motion.menu.last > 0.0 || self.motion.menu.surface_moving {
            self.motion
                .menu
                .start_close((id, x, y), now, self.motion_mode);
        } else {
            self.motion.menu.closing = None;
        }
        self.sync_overlay_motion(now);
        if matches!(hit, Hit::Cancel | Hit::Backdrop) {
            return None;
        }
        if hit == Hit::Reveal(id) {
            return self.toggle_mask(id);
        }
        self.dispatch_menu_action((id, multi), hit, now)
    }

    fn dispatch_menu_action(
        &mut self,
        (id, multi): (EntryId, bool),
        hit: Hit,
        now: f64,
    ) -> Option<Command> {
        let entry = self
            .data
            .page
            .cards
            .iter()
            .find(|c| c.entry.id == id)?
            .entry
            .clone();
        match hit {
            Hit::Copy => Some(Command::Copy(self.menu_target_ids(id, multi))),
            Hit::Pin => Some(self.menu_pin_cmd(&entry, multi)),
            Hit::Details => Some(self.open_details_cmd(id, now)),
            Hit::MovePersonal => Some(self.menu_move_personal(id, entry.is_personal)),
            Hit::Archive => Some(self.menu_archive_cmd(&entry, multi)),
            Hit::Delete => {
                self.overlay = Overlay::Confirm(self.menu_target_ids(id, multi), false);
                self.modal.open_confirm(now, self.motion_mode);
                None
            }
            Hit::Assign(label) => {
                let assigned = entry
                    .groups
                    .iter()
                    .any(|item| item.eq_ignore_ascii_case(&label));
                Some(Command::ToggleGroup(id, label, !assigned))
            }
            _ => None,
        }
    }

    fn menu_target_ids(&self, id: EntryId, multi: bool) -> Vec<EntryId> {
        if multi { self.selection() } else { vec![id] }
    }

    fn open_details_cmd(&mut self, id: EntryId, now: f64) -> Command {
        self.overlay = Overlay::Details(id);
        self.modal.open_details(now);
        Command::ReadDetails(id)
    }

    fn menu_pin_cmd(&self, entry: &ClipboardEntry, multi: bool) -> Command {
        if !multi {
            return Command::Pin(entry.id, !entry.is_pinned);
        }
        let ids = self.selection();
        let all_pinned = self
            .data
            .page
            .cards
            .iter()
            .filter(|c| self.selected.contains(&c.entry.id))
            .all(|c| c.entry.is_pinned);
        Command::PinMany(ids, !all_pinned)
    }

    fn menu_archive_cmd(&self, entry: &ClipboardEntry, multi: bool) -> Command {
        if !multi {
            return Command::Archive(entry.id, !entry.is_archived);
        }
        let ids = self.selection();
        let all_archived = self
            .data
            .page
            .cards
            .iter()
            .filter(|c| self.selected.contains(&c.entry.id))
            .all(|c| c.entry.is_archived);
        Command::ArchiveMany(ids, !all_archived)
    }

    fn menu_move_personal(&mut self, id: EntryId, is_personal: bool) -> Command {
        if !is_personal && !self.data.unlocked {
            self.fx.pending_move_personal = Some(id);
            return self.select_category_direct("Personal");
        }
        Command::MovePersonal(id, !is_personal)
    }

    fn unlock_at(
        &mut self,
        pin: Zeroizing<String>,
        first: Option<Zeroizing<String>>,
        now: f64,
    ) -> Option<Command> {
        if pin.len() != PASSCODE_LENGTH {
            self.overlay = Overlay::Private(pin, first);
            self.lock
                .trigger_shake("clipboard.sixDigits", now, self.motion_mode);
            return None;
        }
        if !self.data.configured {
            if first.is_none() {
                self.overlay = Overlay::Private(Zeroizing::default(), Some(pin));
                self.lock.reset_dots(now, self.motion_mode);
                self.lock.hint_key = Some("clipboard.confirmStep");
                return None;
            }
            if first.as_deref() != Some(&*pin) {
                self.overlay = Overlay::Private(Zeroizing::default(), None);
                self.lock.reset_dots(now, self.motion_mode);
                self.lock
                    .trigger_shake("clipboard.pinMismatch", now, self.motion_mode);
                self.status = Some(("clipboard.pinMismatch", f64::INFINITY));
                return None;
            }
        }
        self.overlay = Overlay::Private(Zeroizing::default(), None);
        self.lock.reset_dots(now, self.motion_mode);
        Some(Command::Unlock(pin, !self.data.configured))
    }

    fn cancel_private(&mut self, confirm_step: bool, now: f64) -> Command {
        self.cancel_pending_personal_drop();
        self.fx.pending_move_personal = None;
        self.lock.exit(confirm_step, now);
        self.category = "All".into();
        self.sync_chrome_motion(now);
        self.refresh();
        Command::Lock
    }

    pub fn dismiss_overlay_animated(&mut self, now: f64) {
        match std::mem::take(&mut self.overlay) {
            Overlay::Private(_, first) => self.lock.exit(first.is_some(), now),
            Overlay::ResetPersonal(text) => self.modal.close_reset(text, now),
            Overlay::Label(name) => self.modal.close_label(name, now, self.motion_mode),
            Overlay::Confirm(ids, all) => {
                self.modal
                    .close_confirm((ids.len(), all), now, self.motion_mode);
            }
            Overlay::Details(_) => self.modal.close_details(now),
            Overlay::Menu(id, x, y) => {
                self.motion
                    .menu
                    .start_close((id, x, y), now, self.motion_mode);
            }
            Overlay::None | Overlay::Approve(_) => {}
        }
        self.sync_overlay_motion(now);
    }

    fn cancel_at(&mut self, now: f64) -> Option<Command> {
        self.status = None;
        match std::mem::take(&mut self.overlay) {
            Overlay::Private(_, first) => return Some(self.cancel_private(first.is_some(), now)),
            Overlay::ResetPersonal(text) => {
                self.modal.close_reset(text, now);
                self.overlay = Overlay::Private(Zeroizing::default(), None);
                self.lock.reset_dots(now, self.motion_mode);
            }
            Overlay::Label(name) => self.modal.close_label(name, now, self.motion_mode),
            Overlay::Confirm(ids, all) => {
                self.modal
                    .close_confirm((ids.len(), all), now, self.motion_mode);
            }
            Overlay::Details(_) => self.modal.close_details(now),
            Overlay::Menu(id, x, y) => {
                self.motion
                    .menu
                    .start_close((id, x, y), now, self.motion_mode);
                self.sync_overlay_motion(now);
            }
            _ => {
                self.modal.label_error = None;
                self.search = false;
                self.sync_chrome_motion(now);
            }
        }
        None
    }

    pub fn open_menu(&mut self, hit: &Hit, (x, y): (f64, f64)) -> bool {
        self.held = None;
        self.held_action = None;
        if !matches!(self.overlay, Overlay::None)
            || self.pending
            || self.sync.refresh == Refresh::Query
        {
            return false;
        }
        let Some(id) = hit.card_id() else {
            return false;
        };
        if !self.data.page.cards.iter().any(|card| card.entry.id == id) {
            return false;
        }
        self.search = false;
        self.motion
            .menu
            .reset((0.0, 0.05), false, (0.0, self.motion_mode));
        self.overlay = Overlay::Menu(id, x, y);
        true
    }

    pub fn open_menu_at(&mut self, hit: &Hit, pos: (f64, f64), now: f64) -> bool {
        let fresh = matches!(self.overlay, Overlay::None);
        let handled = self.open_menu(hit, pos);
        if fresh && matches!(self.overlay, Overlay::Menu(..)) {
            self.animate_menu_open(now);
        }
        handled
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn character(&mut self, ch: char) -> Option<Command> {
        let now = self.last_now;
        self.character_at(ch, now)
    }

    pub fn character_at(&mut self, ch: char, now: f64) -> Option<Command> {
        self.last_now = now;
        if self.pending && ch != '\u{1b}' && !matches!(self.overlay, Overlay::None) {
            return None;
        }
        match ch {
            '\u{1b}'
                if matches!(self.overlay, Overlay::None)
                    && self.search
                    && !self.query.is_empty() =>
            {
                self.query.clear();
                self.search_field.reset(now);
                self.sync_chrome_motion(now);
                return Some(self.refresh());
            }
            '\u{1b}' => return self.cancel_at(now),
            '\r' if !matches!(self.overlay, Overlay::None) => {
                return self.modal_at(Hit::Accept, now);
            }
            '\u{1}' => return self.handle_ctrl_a(now),
            '\u{3}' | '\r'
                if !self.search
                    && !self.pending
                    && matches!(self.overlay, Overlay::None)
                    && !self.selected.is_empty() =>
            {
                return Some(Command::Copy(self.selection()));
            }
            _ => {}
        }
        self.edit_field_at(ch, now)
    }

    fn handle_ctrl_a(&mut self, now: f64) -> Option<Command> {
        if let Some((text, field, _)) = self.active_text_field() {
            field.select_all(text, now);
            return None;
        }
        if matches!(self.overlay, Overlay::None) {
            return self.press_at(Hit::SelectAll, Modifiers::default(), now);
        }
        None
    }

    fn edit_field_at(&mut self, ch: char, now: f64) -> Option<Command> {
        let mut buf = [0u8; 4];
        let text_in = ch.encode_utf8(&mut buf);
        match &mut self.overlay {
            Overlay::Label(name) => {
                self.modal.label_error = None;
                edit_text_field(name, &mut self.modal_field, (ch, text_in, 64), now);
            }
            Overlay::ResetPersonal(text) => {
                self.modal.label_error = None;
                edit_text_field(text, &mut self.modal_field, (ch, text_in, 16), now);
            }
            Overlay::Private(pin, _) if ch.is_ascii_digit() || ch == '\u{8}' => {
                self.status = None;
                self.lock.hint_key = None;
                edit(pin, ch, PASSCODE_LENGTH);
                self.sync_pin_input(now);
            }
            Overlay::None if ch == '\r' => self.clear_search_focus(now),
            Overlay::None if !ch.is_control() || ch == '\u{8}' => {
                self.search = true;
                edit_text_field(
                    &mut self.query,
                    &mut self.search_field,
                    (ch, text_in, 160),
                    now,
                );
                self.sync_chrome_motion(now);
                return Some(self.refresh());
            }
            _ => {}
        }
        None
    }

    pub fn paste(&self, sequence: u32) -> Option<Command> {
        if self.pending
            || self.sync.refresh == Refresh::Query
            || !matches!(self.overlay, Overlay::None)
        {
            return None;
        }
        Some(Command::Paste {
            sequence,
            category: (self.category != "All").then(|| self.category.clone()),
        })
    }

    pub fn import(&self, capture: ClipboardCapture) -> Option<Command> {
        if self.pending
            || self.sync.refresh == Refresh::Query
            || !matches!(self.overlay, Overlay::None)
        {
            return None;
        }
        let target_category = (self.category != "All").then(|| self.category.clone());
        Some(Command::Import(
            Box::new(ClipboardCapture {
                target_category,
                ..capture
            }),
            false,
        ))
    }
}

fn category_gap_target(
    slots: &[CategorySlotGeom],
    (source_i, before_i): (i32, i32),
    span: f64,
) -> f64 {
    let before_origin_x = usize::try_from(before_i)
        .ok()
        .and_then(|idx| slots.get(idx))
        .map_or(0.0, |slot| slot.x);
    let (last_origin_x, last_width) = slots.last().map_or((0.0, 0.0), |slot| (slot.x, slot.width));
    let before_index = if usize::try_from(before_i).is_ok_and(|idx| idx < slots.len()) {
        before_i
    } else {
        -1
    };
    compute_category_gap_x(CategoryGapInput {
        source_index: source_i,
        before_index,
        before_origin_x,
        last_origin_x,
        last_width,
        last_margin_right: 6.0,
        span,
    })
}

fn slot_x_or(drag: &ActiveReorder, slots: &[CategorySlotGeom]) -> f64 {
    slots
        .iter()
        .find(|slot| slot.id == drag.id)
        .map_or(drag.ghost_x, |slot| slot.x)
}

fn cycle_hit(hits: &[Hit], current: &Hit, up: bool) -> Hit {
    let idx = hits.iter().position(|item| item == current);
    let next = match (idx, up) {
        (Some(0) | None, true) => hits.len() - 1,
        (Some(i), true) => i - 1,
        (Some(i), false) => (i + 1) % hits.len(),
        (None, false) => 0,
    };
    hits[next].clone()
}

fn edit_text_field(
    text: &mut String,
    field: &mut TextField,
    (ch, text_in, limit): (char, &str, usize),
    now: f64,
) {
    if ch == '\u{8}' {
        field.backspace(text, false, now);
    } else if !ch.is_control() {
        field.insert(text, text_in, (limit, now));
    }
}

fn edit(text: &mut String, ch: char, limit: usize) {
    if ch == '\u{8}' {
        text.pop();
    } else if !ch.is_control() && text.chars().count() < limit {
        text.push(ch);
    }
}

fn file_icon_parts(card: &ClipboardSearchCard) -> (&str, &str) {
    let ext = if card.presentation.file_extension.trim().is_empty() {
        card.entry.primary_extension.trim()
    } else {
        card.presentation.file_extension.trim()
    };
    let path = if can_probe_local_filesystem_path(&card.entry.title) {
        card.entry.title.trim()
    } else {
        ""
    };
    (path, ext)
}

fn file_icon_key(file_path: &str, ext: &str) -> String {
    format!(
        "{}\0{}",
        file_path.trim().to_ascii_lowercase(),
        ext.trim().to_ascii_lowercase()
    )
}

fn enqueue_icon(
    slots: &mut HashMap<String, IconSlot>,
    key: String,
    jobs: &crossbeam_channel::Sender<IconRequest>,
    build: impl FnOnce(Weak<OnceLock<Option<Arc<RgbaImage>>>>) -> IconRequest,
) -> bool {
    if let Some(existing) = slots.get(&key) {
        return matches!(existing, IconSlot::Pending(_));
    }
    if slots.len() >= 128 {
        slots.retain(|_, slot| matches!(slot, IconSlot::Pending(_)));
    }
    let cell = Arc::new(OnceLock::new());
    match jobs.try_send(build(Arc::downgrade(&cell))) {
        Ok(()) => {
            slots.insert(key, IconSlot::Pending(cell));
            true
        }
        Err(crossbeam_channel::TrySendError::Full(_)) => true,
        Err(crossbeam_channel::TrySendError::Disconnected(_)) => false,
    }
}

fn advance_icon_map(
    slots: &mut HashMap<String, IconSlot>,
    now: f64,
    reduced: bool,
) -> (bool, bool) {
    let mut changed = false;
    let mut pending = false;
    let duration = if reduced { 0.0 } else { 160.0 };
    for slot in slots.values_mut() {
        match slot {
            IconSlot::Pending(cell) => {
                if let Some(result) = cell.get() {
                    if let Some(image) = result {
                        let mut fade = Tween::default();
                        fade.retarget(1.0, now, duration);
                        let rev = NEXT_ICON_REV.fetch_add(1, Ordering::Relaxed);
                        *slot = IconSlot::Ready(Arc::clone(image), fade, rev);
                        changed = true;
                    } else {
                        *slot = IconSlot::Missing;
                    }
                } else {
                    pending = true;
                }
            }
            IconSlot::Ready(_, fade, _) => changed |= fade.step(now),
            IconSlot::Missing => {}
        }
    }
    (changed, pending)
}
