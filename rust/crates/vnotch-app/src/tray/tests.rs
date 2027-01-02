use super::animation::tray_ease_out;
use super::lock::now_utc_ticks;
use super::*;
use crate::motion::mix;
use crate::tray_image::IconRequest;
use crate::tray_store::{DetailsData, DropPayload};
use image::RgbaImage;
use std::sync::Arc;
use vnotch_core::clipboard::model::{ClipboardUnlockResult, ClipboardUnlockStatus};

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
            "blur" => tray.masks.clear(),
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
    tray.strip.scroll.offset = 1150.0;
    tray.strip.scroll.target = 1150.0;
    tray.resize(920.0, 1540.0);
    assert_eq!(tray.cards.offset, 222.0);
    assert_eq!(tray.strip.scroll.offset, 660.0);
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
    assert!(!tray.thumbs.loading());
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
    assert!(tray.poll_thumbnails_at(0.0));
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
    assert!(tray.sync.pending());
    assert_eq!(tray.dialogs.partial_counts, (2, 1));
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
    assert_eq!(
        tray.dialogs.status.unwrap().0,
        "clipboard.approvalQueueFull"
    );
    tray.character('\u{1b}');
    tray.show_approval();
    tray.enqueue_approval(approval("overflow"), 2.0);
    assert_eq!(
        tray.dialogs.status.unwrap().0,
        "clipboard.approvalQueueFull"
    );
    tray.character('\u{1b}');
    tray.show_approval();
    let Some(Command::Import(item, true)) = tray.character('\r') else {
        panic!("missing approved capture")
    };
    assert_eq!(item.file_paths, ["two"]);
    tray.drops.clear_approvals(&mut tray.overlay);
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
    assert_eq!(tray.filter.query, "a");
    assert!(matches!(tray.overlay, Overlay::None));
    let mut huge = approval("large");
    huge.memory_bytes = 192 * 1024 * 1024;
    tray.enqueue_approval(huge, 3.0);
    tray.enqueue_approval(approval("another"), 3.0);
    assert_eq!(tray.drops.approvals.len(), 1);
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
        assert!(tray.sync.defer_search(cmd).is_none());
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
    assert_eq!(tray.selection.ids().len(), 2);
    tray.press(Hit::Delete, Modifiers::default());
    tray.selection.ids_mut().clear();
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
    assert!(tray.selection.is_empty());
    assert!(!tray.sync.pending());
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
    assert!((0.01..0.99).contains(&tray.viewport().card_pose(id).hover));
    tray.card_input().begin_press(&Hit::Card(id), 60.0);
    assert!(tray.step(120.0, 920.0));
    assert!((0.01..0.99).contains(&tray.viewport().card_pose(id).press));
    assert!(tray.step(260.0, 920.0) && !tray.scrolling());
    assert!((tray.viewport().card_pose(id).hover - 1.0).abs() < 1e-6);
    assert!((tray.viewport().card_pose(id).press - 1.0).abs() < 1e-6);
    assert!(tray.card_input().end_press(260.0) && tray.set_hover(&Hit::CardCopy(id), 260.0));
    tray.card_input().begin_press(&Hit::CardCopy(id), 260.0);
    assert!(tray.step(300.0, 920.0));
    let btn = tray.motion.control_pose(&Hit::CardCopy(id));
    assert!(btn.hover > 0.0 && btn.press > 0.0);
    assert!(btn.transform.scale < 1.0);
    assert!(tray.card_input().end_press(400.0) && tray.set_hover(&Hit::Background, 400.0));
    assert!(tray.step(700.0, 920.0));
    assert_eq!(tray.viewport().card_pose(id), CardPose::default());
    assert_eq!(
        tray.motion.control_pose(&Hit::CardCopy(id)),
        ControlPose::default()
    );
    assert!(!tray.scrolling() && !tray.step(716.0, 920.0));
}

#[test]
fn context_menu_highlight_glides_between_rows_and_settles_to_idle() {
    let (mut tray, id) = sample_card_tray();
    assert!(tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 0.0));
    assert!(tray.scrolling() && tray.motion.menu.surface_pose().opacity < 1.0);
    assert!(tray.set_hover(&Hit::Copy, 50.0));
    for step in 1..=6 {
        assert!(tray.step(50.0 + f64::from(step) * 16.0, 920.0));
    }
    let first = tray.motion.menu.pill().unwrap();
    assert!(first.opacity > 0.0 && first.danger <= f64::EPSILON);
    assert!(tray.set_hover(&Hit::Delete, 160.0) && tray.step(176.0, 920.0));
    let gliding = tray.motion.menu.pill().unwrap();
    let delete_top = tray
        .viewport()
        .card_menu(id)
        .row_rect(&Hit::Delete)
        .unwrap()
        .0;
    assert!(gliding.top > 0.01 && gliding.top < delete_top - 0.01);
    assert!((0.01..0.99).contains(&gliding.danger));
    for step in 1..=90 {
        tray.step(176.0 + f64::from(step) * 16.0, 920.0);
    }
    let settled = tray.motion.menu.pill().unwrap();
    assert!((settled.top - delete_top).abs() < 0.01 && (settled.danger - 1.0).abs() < 1e-6);
    assert!((tray.motion.menu.surface_pose().opacity - 1.0).abs() < 1e-6);
    assert!((tray.viewport().card_pose(id).menu_angle - 90.0).abs() < 1e-6);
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
    assert!(!tray.scrolling());
    assert!(tray.drops.feedback.set_hover(true, 0.0, tray.motion_mode));
    assert!(tray.scrolling() && tray.step(70.0, 920.0));
    assert!((0.1..0.64).contains(&tray.drop_feedback_pose().glow));
    assert!(tray.step(140.0, 920.0) && !tray.scrolling());
    assert!((tray.drop_feedback_pose().glow - 0.65).abs() < 1e-6);
    tray.play_drop_feedback(200.0);
    assert!(tray.scrolling());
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
    assert!(!tray.scrolling());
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
    assert_eq!(
        tray.dialogs.status.unwrap().0,
        "clipboard.categoryOnlyImages"
    );
    assert!(tray.strip.drop_hover.category.as_deref().is_none());
    assert!(tray.set_drop_category_hover(Some("Pin"), true, 20.0));
    assert_eq!(tray.strip.drop_hover.category.as_deref(), Some("Pin"));
    assert!(tray.dialogs.status.is_none());
    let id = EntryId([9; 16]);
    let missing = r"C:\definitely-missing-vnotch-drop-test.bin".to_owned();
    assert!(
        tray.queue_personal_drop(PersonalDrop::Items(&[id], &[missing]), 30.0)
            .is_some()
    );
    assert_eq!(tray.strip.category, "Personal");
    assert!(matches!(tray.overlay, Overlay::Private(..)));
    tray.data.unlocked = true;
    let cmds = tray.take_personal_drop_flush(40.0, false);
    assert_eq!(cmds.len(), 1);
    assert_eq!(
        tray.dialogs.status.unwrap().0,
        "clipboard.missingFilesSkipped"
    );
    let huge = DropPayload {
        raw_image_bytes: vec![1; 193 * 1024 * 1024],
        ..DropPayload::default()
    };
    assert!(
        tray.queue_personal_drop(PersonalDrop::Payload(Box::new(huge)), 50.0)
            .is_none()
    );
    assert_eq!(
        tray.dialogs.status.unwrap().0,
        "clipboard.approvalQueueFull"
    );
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
    let active = tray.strip.reorder.active.as_ref().unwrap();
    assert!(active.valid && active.before_id.is_none());
    assert!(tray.step(200.0, 220.0));
    assert!((tray.strip.reorder.shift_for("Pin") + 70.0).abs() < 1e-6);
    let cmd = tray
        .strip
        .reorder
        .complete((&slots, 210.0), &mut tray.data, tray.motion_mode);
    assert!(matches!(
        cmd,
        Some(Command::ReorderCategory { ref id, before_id: None }) if id == "All"
    ));
    assert!(tray.strip.reorder.landing.is_some());
    tray.step(400.0, 220.0);
    assert!(tray.strip.reorder.landing.is_none() && !tray.scrolling());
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
    assert!(tray.icons.loading());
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
    assert!(!tray.icons.loading() && tray.scrolling());
    assert!(tray.step(180.0, 920.0));
    let alpha_mid = tray.source_icon(&tray.data.page.cards[1].entry).unwrap().1;
    assert!((0.1..0.99).contains(&alpha_mid));
    assert!(tray.step(260.0, 920.0));
    assert!(!tray.scrolling());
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
    tray.icons.set_source_icon(r"C:\Apps\custom.exe", icon);
    tray.sync_thumbnails(1.0, &jobs);
    let normal_req = queue.try_recv().unwrap();
    let personal_req = queue.try_recv().unwrap();
    assert!(tray.strip_private_cache());
    assert!(!tray.data.unlocked && tray.strip.category == "All" && tray.data.page.cards.len() == 1);
    assert_eq!(tray.data.page.cards[0].entry.id, EntryId([1; 16]));
    assert!(personal_req.slot.upgrade().is_none() && normal_req.slot.upgrade().is_some());
    tray.filter.query = "abc".into();
    tray.search = true;
    tray.cards.offset = 75.0;
    tray.selection.ids_mut().insert(EntryId([1; 16]));
    tray.prepare_open(None);
    assert_eq!(tray.data.page.cards.len(), 1);
    assert!(normal_req.slot.upgrade().is_some());
    assert!(tray.source_icon(&tray.data.page.cards[0].entry).is_some());
    assert!(tray.filter.query.is_empty() && !tray.search && tray.selection.is_empty());
    assert_eq!(tray.cards.offset, 0.0);
}

#[test]
fn poll_thumbnails_fires_once_when_pending_slot_resolves() {
    let (jobs, queue) = crossbeam_channel::bounded(4);
    let mut tray = Tray::default();
    tray.data.page.cards.push(test_image_card(5));
    tray.sync_thumbnails(1.0, &jobs);
    let req = queue.try_recv().unwrap();
    assert!(tray.thumbs.loading());
    assert!(!tray.poll_thumbnails_at(0.0));
    let _ = req.slot.upgrade().unwrap().set(None);
    assert!(tray.poll_thumbnails_at(0.0));
    assert!(!tray.thumbs.loading());
    assert!(!tray.poll_thumbnails_at(0.0));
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
    assert!(
        tray.dialogs.lock_pose(&tray.overlay, tray.motion_mode).dots[0].opacity > 0.1
            && tray.dialogs.lock_pose(&tray.overlay, tray.motion_mode).dots[3].opacity < 0.01
    );
    assert!(
        tray.press_at(Hit::Accept, Modifiers::default(), 100.0)
            .is_none()
    );
    assert_eq!(
        tray.dialogs.lock_hint(tray.last_now),
        Some(("clipboard.sixDigits", None))
    );
    tray.step(155.0, 920.0);
    assert!(
        tray.dialogs
            .lock_pose(&tray.overlay, tray.motion_mode)
            .shake_x
            .abs()
            > 1.0
    );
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
        tray.dialogs.lock_hint(tray.last_now).map(|(k, _)| k),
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
    tray.selection.ids_mut().insert(first);
    let mods = Modifiers {
        control: true,
        shift: false,
    };
    tray.card_input().begin_lasso((250.0, 120.0), mods, 10.0);
    assert!(tray.card_input().update_lasso((420.0, 220.0), 20.0));
    assert!(tray.viewport().lasso_rect().is_some());
    assert!(tray.selection.contains(&first) && tray.selection.contains(&second));
    assert!(tray.card_input().cancel_lasso(30.0));
    assert!(tray.selection.contains(&first) && !tray.selection.contains(&second));
    assert!(!tray.selection.lasso_active());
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
    tray.set_search_focus(true, 0.0);
    for ch in "hello world".chars() {
        tray.character_at(ch, 10.0);
    }
    assert_eq!(tray.filter.query, "hello world");
    let ctrl = Modifiers {
        control: true,
        shift: false,
    };
    tray.filter
        .field
        .move_cursor(&tray.filter.query, (TextMove::Left, ctrl), 20.0);
    assert!(
        tray.filter
            .field
            .backspace(&mut tray.filter.query, true, 30.0)
    );
    assert_eq!(tray.filter.query, "world");
    assert!(tray.character_at('\u{1}', 40.0).is_none());
    assert!(tray.selection.is_empty());
    assert_eq!(tray.filter.field.selected_text(&tray.filter.query), "world");
    assert_eq!(
        tray.filter
            .field
            .cut(&mut tray.filter.query, 50.0)
            .as_deref(),
        Some("world")
    );
    assert!(tray.filter.query.is_empty());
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
    let fade = tray.viewport().card_anim_pose(first).opacity;
    assert!(fade > 0.0 && fade < 1.0);
    assert_eq!(tray.viewport().card_anim_pose(second).opacity, 0.0);
    tray.replace_cards(data.clone(), 180.0);
    assert_eq!(tray.viewport().card_anim_pose(first).opacity, fade);
    tray.prepare_open(None);
    tray.replace_cards(data, 240.0);
    assert_eq!(tray.viewport().card_anim_pose(first).opacity, 1.0);
    assert_eq!(tray.viewport().card_anim_pose(second).y, 0.0);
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
    assert!(tray.viewport().card_anim_pose(id0).y.abs() > 0.1);
    tray.step(900.0, 920.0);
    assert!(tray.viewport().card_anim_pose(id0).y.abs() < 1e-4);
    let mut delta = snap;
    delta.page.cards.remove(0);
    let req2 = tray.request(Command::Refresh);
    let second_reply = Reply {
        version: req2.version,
        data: Some(delta),
        feedback: Feedback::None,
    };
    tray.receive(second_reply, 1000.0);
    assert_eq!(tray.fx.departing_cards().len(), 1);
    assert!(tray.viewport().card_anim_pose(id1).x_offset.abs() > 10.0);
    tray.mark_copied(&[id1], 1100.0);
    let pose = tray.viewport().copied_pose(id1, 1230.0).unwrap();
    assert!(pose.content_opacity < 0.7 && pose.badge_scale > 0.95);
    assert!(tray.viewport().copied_pose(id1, 3000.0).is_none());
}

#[test]
fn reduced_motion_snaps_scroll_menu_and_card_transitions() {
    let (mut tray, id) = sample_card_tray();
    tray.set_motion_mode(true);
    assert!(tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 10.0));
    assert!((tray.motion.menu.surface_pose().opacity - 1.0).abs() < 1e-6);
    assert!(tray.close_menu_animated(20.0) && tray.motion.menu.closing_menu().is_none());
    tray.mark_copied(&[id], 30.0);
    assert!((tray.viewport().copied_pose(id, 40.0).unwrap().badge_scale - 1.0).abs() < 1e-6);
    assert!(tray.viewport().copied_pose(id, 1700.0).is_none());
    tray.scroll_clamped((120.0, 200.0), 920.0, 50.0);
    assert!(!tray.cards.running);
}

#[test]
fn multi_select_menu_and_single_click_copy_guard() {
    let mut tray = Tray::default();
    tray.data = crate::compare::sample_cards();
    let id0 = tray.data.page.cards[0].entry.id;
    let id1 = tray.data.page.cards[1].entry.id;
    tray.selection.ids_mut().extend([id0, id1]);
    assert!(tray.open_menu_at(&Hit::Card(id0), (40.0, 120.0), 10.0));
    let hits = tray.viewport().card_menu(id0).action_hits();
    assert_eq!(hits, vec![Hit::Copy, Hit::Pin, Hit::Archive, Hit::Delete]);
    assert!(tray.close_menu_animated(20.0));
    tray.press_at(Hit::Card(id0), Modifiers::default(), 30.0);
    assert!(tray.release(&Hit::Card(id0)).is_none());
    tray.selection.ids_mut().clear();
    assert!(tray.open_menu_at(&Hit::Card(id0), (40.0, 120.0), 40.0));
    let cmd = tray.press_at(Hit::MovePersonal, Modifiers::default(), 50.0);
    assert!(matches!(cmd, Some(Command::Refresh)));
    assert!(matches!(tray.overlay, Overlay::Private(..)));
}

#[test]
fn menu_closes_when_target_card_vanishes_and_rejects_reopen_under_overlay() {
    let (mut tray, id) = sample_card_tray();
    assert!(tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 10.0));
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
    assert!(tray.motion.menu.closing_menu().is_none());
    assert!(!tray.open_menu_at(&Hit::Card(id), (50.0, 110.0), 40.0));
}

#[test]
fn ct1_label_editor_open_splines_close_exit_and_quad_backdrop_dim() {
    let mut tray = Tray::default();
    assert!(tray.press_at(Hit::Add, Modifiers::default(), 0.0).is_none());
    tray.step(110.0, 920.0);
    assert!((tray.dialogs.pose(&tray.overlay, tray.motion_mode).dim - 0.75).abs() < 1e-4);
    tray.step(150.0, 920.0);
    assert!(
        (tray
            .dialogs
            .pose(&tray.overlay, tray.motion_mode)
            .label_scale
            - 1.02)
            .abs()
            < 1e-4
    );
    tray.step(240.0, 920.0);
    let settled_geom = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((settled_geom.label_scale - 1.0).abs() < 1e-4 && settled_geom.label_y.abs() < 1e-4);
    tray.step(380.0, 920.0);
    assert!(
        (tray
            .dialogs
            .pose(&tray.overlay, tray.motion_mode)
            .label_opacity
            - 1.0)
            .abs()
            < 1e-4
    );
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
    assert_eq!(tray.dialogs.modal.label_exiting(), Some(("Work", None)));
    tray.step(480.0, 920.0);
    let exit = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((0.95..0.999).contains(&exit.label_scale) && (0.1..6.0).contains(&exit.label_y));
    assert!((0.01..0.99).contains(&exit.label_opacity));
    tray.step(630.0, 920.0);
    assert!(
        tray.dialogs.modal.label_exiting().is_none()
            && tray.dialogs.pose(&tray.overlay, tray.motion_mode).dim < 1e-6
    );
}

#[test]
fn ct2_delete_confirm_open_close_and_backdrop_undim_settle() {
    let (mut tray, id) = sample_card_tray();
    tray.selection.ids_mut().insert(id);
    assert!(
        tray.press_at(Hit::Delete, Modifiers::default(), 0.0)
            .is_none()
    );
    tray.step(190.0, 920.0);
    let open = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((open.confirm_opacity - 0.875).abs() < 1e-4);
    assert!((open.confirm_y - 0.75).abs() < 1e-4);
    tray.step(380.0, 920.0);
    assert!((tray.dialogs.pose(&tray.overlay, tray.motion_mode).dim - 1.0).abs() < 1e-4);
    let cmd = tray.press_at(Hit::Accept, Modifiers::default(), 400.0);
    assert!(matches!(cmd, Some(Command::Delete(ids)) if ids == [id]));
    assert_eq!(tray.dialogs.modal.confirm_exiting(), Some((1, false)));
    tray.step(490.0, 920.0);
    let exit = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((exit.confirm_opacity - 0.125).abs() < 1e-4);
    assert!((exit.confirm_y - 5.25).abs() < 1e-4);
    assert!((0.05..0.95).contains(&exit.dim));
    tray.step(630.0, 920.0);
    assert!(
        tray.dialogs.modal.confirm_exiting().is_none()
            && tray.dialogs.pose(&tray.overlay, tray.motion_mode).dim < 1e-6
    );
}

#[test]
fn ct3_reset_personal_uses_cubic_out_open_and_close() {
    let mut tray = Tray::default();
    tray.data.configured = true;
    let _ = tray.press_at(Hit::Category("Personal".into()), Modifiers::default(), 0.0);
    let _ = tray.press_at(Hit::ForgotPin, Modifiers::default(), 10.0);
    tray.step(200.0, 920.0);
    let open = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((open.reset_opacity - 0.875).abs() < 1e-4 && (open.reset_y - 0.75).abs() < 1e-4);
    let _ = tray.press_at(Hit::Cancel, Modifiers::default(), 400.0);
    assert!(tray.dialogs.modal.reset_exiting().is_some());
    tray.step(490.0, 920.0);
    let exit = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((exit.reset_opacity - 0.125).abs() < 1e-4 && (exit.reset_y - 5.25).abs() < 1e-4);
    tray.step(600.0, 920.0);
    assert!(tray.dialogs.modal.reset_exiting().is_none());
}

#[test]
fn ct4_details_sheet_uses_cubic_out_open_and_close() {
    let (mut tray, id) = sample_card_tray();
    let cmd = tray.dialogs.open_details(&mut tray.overlay, id, 10.0);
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
    let open = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((open.details_opacity - 0.875).abs() < 1e-4);
    assert!((open.details_y - 0.75).abs() < 1e-4);
    let _ = tray.press_at(Hit::Cancel, Modifiers::default(), 400.0);
    tray.step(490.0, 920.0);
    let exit = tray.dialogs.pose(&tray.overlay, tray.motion_mode);
    assert!((exit.details_opacity - 0.125).abs() < 1e-4);
    assert!((exit.details_y - 5.25).abs() < 1e-4);
}

#[test]
fn ct6_menu_anchor_and_mid_open_close_without_flash() {
    let (mut tray, id) = sample_card_tray();
    assert!(tray.open_menu_at(&Hit::Card(id), (40.0, 80.0), 10.0));
    let open = tray.motion.menu.surface_pose();
    assert!((open.scale_x - 0.95).abs() < 1e-4 && (open.scale_y - 0.9675).abs() < 1e-4);
    assert!((open.x + 6.0).abs() < 1e-4 && (open.y + 4.0).abs() < 1e-4);
    tray.step(26.0, 920.0);
    let mid_op = tray.motion.menu.surface_pose().opacity;
    assert!(mid_op < 0.8);
    assert!(tray.close_menu_animated(26.0));
    let closing = tray.motion.menu.closing_menu().unwrap();
    assert!(closing.opacity <= mid_op + 1e-4);
    tray.step(101.0, 920.0);
    let mid_close = tray.motion.menu.closing_menu().unwrap();
    assert!(mid_close.opacity < mid_op && mid_close.scale_x > 0.94);
    tray.step(180.0, 920.0);
    assert!(tray.motion.menu.closing_menu().is_none());
    assert!(tray.open_menu_at(&Hit::Card(id), (900.0, 240.0), 200.0));
    let flipped = tray.motion.menu.surface_pose();
    assert!(flipped.anchor.0 > 0.5 && flipped.x > 0.0 && flipped.y > 0.0);
}

#[test]
fn glass_groups_reopens_from_the_visible_frame() {
    let (mut tray, id) = sample_card_tray();
    tray.motion.menu.liquid = true;
    assert!(tray.open_menu_at(&Hit::Card(id), (40., 80.), 10.));
    tray.set_hover(&Hit::Groups, 20.);
    tray.step(70., 920.);
    tray.set_hover(&Hit::Copy, 80.);
    tray.step(110., 920.);
    let visible = tray.motion.menu.closing_submenu_pose().unwrap();
    assert!(visible.opacity > 0.);
    tray.set_hover(&Hit::Groups, 110.);
    assert_eq!(
        tray.motion.menu.submenu_pose().unwrap().opacity,
        visible.opacity
    );
}

#[test]
fn ct5_groups_submenu_highlight_press_and_close_animation() {
    let (mut tray, id) = sample_card_tray();
    assert!(tray.open_menu_at(&Hit::Card(id), (40.0, 80.0), 10.0));
    tray.set_hover(&Hit::Groups, 20.0);
    assert!(tray.motion.menu.submenu_pose().is_some());
    tray.set_hover(&Hit::Assign("Work".into()), 30.0);
    tray.step(80.0, 920.0);
    let first_top = tray.motion.menu.submenu_pill().unwrap().top;
    tray.set_hover(&Hit::Assign("Ideas".into()), 90.0);
    tray.step(110.0, 920.0);
    assert!(tray.motion.menu.submenu_pill().unwrap().top > first_top);
    tray.card_input()
        .begin_press(&Hit::Assign("Ideas".into()), 110.0);
    tray.step(150.0, 920.0);
    assert!(tray.motion.menu.submenu_pill().unwrap().press > 0.1);
    tray.set_hover(&Hit::Copy, 160.0);
    assert!(
        tray.motion.menu.submenu_pose().is_none()
            && tray.motion.menu.closing_submenu_pose().is_some()
    );
    tray.step(235.0, 920.0);
    assert!((0.01..0.99).contains(&tray.motion.menu.closing_submenu_pose().unwrap().opacity));
    tray.step(320.0, 920.0);
    assert!(tray.motion.menu.closing_submenu_pose().is_none());
}

#[test]
fn blur_dismiss_animates_menu_and_fades_modal_backdrop_dim() {
    let (mut tray, id) = sample_card_tray();
    assert!(tray.open_menu_at(&Hit::Card(id), (40.0, 80.0), 10.0));
    tray.step(60.0, 920.0);
    tray.dismiss_overlay_animated(60.0);
    assert!(matches!(tray.overlay, Overlay::None));
    assert!(tray.motion.menu.closing_menu().is_some());
    tray.step(240.0, 920.0);
    assert!(tray.motion.menu.closing_menu().is_none());
    let _ = tray.press_at(Hit::Add, Modifiers::default(), 300.0);
    tray.step(600.0, 920.0);
    assert!(tray.dialogs.pose(&tray.overlay, tray.motion_mode).dim > 0.9);
    tray.dismiss_overlay_animated(600.0);
    assert!(matches!(tray.overlay, Overlay::None));
    tray.step(900.0, 920.0);
    assert!(!tray.dialogs.modal.backdrop_dim_exiting());
    let mut mask = Mask::new(0, ClipboardKind::Image, 0.0, false).unwrap();
    mask.requested = true;
    mask.reveal(Zeroizing::new(String::new()), 10.0);
    assert!(mask.revealed());
}

#[test]
fn ct7_lock_pin_dot_190ms_empty_caret_zero_and_confirm_exit_title() {
    let mut tray = Tray::default();
    let _ = tray.press_at(Hit::Category("Personal".into()), Modifiers::default(), 0.0);
    assert!(
        tray.dialogs
            .lock_pose(&tray.overlay, tray.motion_mode)
            .caret_x
            .abs()
            < 1e-6
    );
    tray.step(190.0, 920.0);
    assert!(
        (tray
            .dialogs
            .lock_pose(&tray.overlay, tray.motion_mode)
            .panel_opacity
            - tray_ease_out(0.5))
        .abs()
            < 1e-4
    );
    tray.character_at('1', 400.0);
    tray.step(510.0, 920.0);
    assert!(
        (tray.dialogs.lock_pose(&tray.overlay, tray.motion_mode).dots[0].scale - 1.22).abs() < 1e-4
    );
    tray.step(590.0, 920.0);
    assert!(
        (tray.dialogs.lock_pose(&tray.overlay, tray.motion_mode).dots[0].scale - 1.0).abs() < 1e-4
    );
    for ch in ['2', '3', '4', '5', '6'] {
        tray.character_at(ch, 600.0);
    }
    assert!(
        tray.press_at(Hit::Accept, Modifiers::default(), 610.0)
            .is_none()
    );
    let _ = tray.press_at(Hit::Cancel, Modifiers::default(), 700.0);
    assert!(tray.dialogs.lock_visible(&tray.overlay) && tray.dialogs.lock_exiting_confirm());
    tray.set_motion_mode(true);
    let _ = tray.press_at(
        Hit::Category("Personal".into()),
        Modifiers::default(),
        1000.0,
    );
    tray.step(1040.0, 920.0);
    assert!(
        (0.1..0.99).contains(
            &tray
                .dialogs
                .lock_pose(&tray.overlay, tray.motion_mode)
                .panel_opacity
        )
    );
    assert!(
        tray.dialogs
            .lock_pose(&tray.overlay, tray.motion_mode)
            .panel_y
            .abs()
            < 1e-6
    );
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
    let ghost = &tray.fx.departing_cards()[0];
    assert!((ghost.opacity - (1.0 - tray_ease_out(0.5))).abs() < 1e-4);
    assert!((tray.viewport().card_anim_pose(id1).x_offset - 222.0).abs() < 1e-4);
    tray.step(1280.0, 920.0);
    let expected_x = mix(222.0, 0.0, tray_ease_out(0.5));
    assert!((tray.viewport().card_anim_pose(id1).x_offset - expected_x).abs() < 1e-3);
    tray.step(1410.0, 920.0);
    assert!(tray.viewport().card_anim_pose(id1).x_offset.abs() < 1e-4);
    tray.set_motion_mode(true);
    tray.data = snap;
    tray.fx.lifecycle.record_layout(&tray.data.page.cards);
    tray.replace_cards(delta, 2000.0);
    tray.step(2040.0, 920.0);
    assert!((0.01..0.99).contains(&tray.fx.departing_cards()[0].opacity));
    assert!(tray.viewport().card_anim_pose(id1).x_offset.abs() < 1e-4);
    tray.step(2085.0, 920.0);
    assert!(tray.fx.departing_cards().is_empty());
}

#[test]
fn ct10_ct11_import_progress_and_category_drop_dim_tween() {
    let mut tray = Tray::default();
    tray.fx
        .chrome
        .set_import_progress(Some(0.45), 0.0, tray.motion_mode);
    tray.step(190.0, 920.0);
    let enter = tray.fx.chrome.display_pose(
        (tray.search, !tray.filter.query.is_empty()),
        tray.motion_mode,
    );
    assert_eq!(enter.import_progress, Some(0.45));
    assert!((enter.import_opacity - 0.875).abs() < 1e-4 && enter.import_y > 0.5);
    tray.step(380.0, 920.0);
    assert!(
        (tray
            .fx
            .chrome
            .display_pose(
                (tray.search, !tray.filter.query.is_empty()),
                tray.motion_mode
            )
            .import_opacity
            - 1.0)
            .abs()
            < 1e-4
    );
    tray.fx
        .chrome
        .set_import_progress(None, 400.0, tray.motion_mode);
    tray.step(490.0, 920.0);
    let exit = tray.fx.chrome.display_pose(
        (tray.search, !tray.filter.query.is_empty()),
        tray.motion_mode,
    );
    assert_eq!(exit.import_progress, Some(0.45));
    assert!((exit.import_opacity - 0.125).abs() < 1e-4 && exit.import_y > 4.0);
    tray.step(585.0, 920.0);
    assert!(
        tray.fx
            .chrome
            .display_pose(
                (tray.search, !tray.filter.query.is_empty()),
                tray.motion_mode
            )
            .import_progress
            .is_none()
    );
    tray.set_drop_category_hover(Some("Pin"), true, 700.0);
    tray.step(770.0, 920.0);
    assert!((0.701..0.999).contains(&tray.motion.category_pose("Pin").drop_dim));
    tray.step(845.0, 920.0);
    assert!((tray.motion.category_pose("Pin").drop_dim - 0.7).abs() < 1e-4);
    tray.set_drop_category_hover(None, true, 900.0);
    tray.step(1045.0, 920.0);
    assert!((tray.motion.category_pose("Pin").drop_dim - 1.0).abs() < 1e-4);
}
