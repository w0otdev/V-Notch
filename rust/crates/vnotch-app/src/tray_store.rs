//! Serial M08 operations for the standalone tray. The prototype has a
//! separate store so its edits never target the installed application's data.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, OnceLock, Weak,
    atomic::{AtomicBool, AtomicIsize, Ordering},
};
use std::thread;
use std::time::Duration;

use crate::tray_capture::{Captured, Notice, Reader};
use crate::tray_image::Thumbnail;
use crossbeam_channel::{Receiver, Sender, bounded};
use image::RgbaImage;
use vnotch_core::VnCoreError;
use vnotch_core::clipboard::classifier::DropPayloadEvalInput;
use vnotch_core::clipboard::model::ClipboardUnlockResult;
use vnotch_core::clipboard::store::{BatchEntryUpdate, SearchPageRequest};
use vnotch_core::clipboard::tray_ui::resolve_category_move;
use vnotch_core::clipboard::{
    ClipboardCapture, ClipboardContent, ClipboardEntry, ClipboardKind, ClipboardLabel,
    ClipboardPolicy, ClipboardSearchPage, EntryId, UtcTicks, categories,
};
use vnotch_core::seam::Clock;
use vnotch_rust::events::{
    EventQueue, SharedSlice, SharedStr, WM_VNOTCH_WAKE, share_slice, share_str,
};
use vnotch_rust::sys::m03::win32::Win32Clock;
use vnotch_rust::sys::m08::store_host::{
    AbiUpdateRequest, ClipboardStoreHost, ClipboardUpdateCommand, DropResolveInput,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
mod tests {
    use super::*;

    fn sensitive_settings(enabled: bool) -> HistorySettings {
        HistorySettings {
            auto_delete_sensitive: enabled,
            ..HistorySettings::default()
        }
    }

    #[test]
    fn masked_card_can_be_revealed_through_the_history_worker_then_removed() -> crate::Result<()> {
        use crate::tray::{Hit, Modifiers, Tray};
        let root = std::env::temp_dir().join(format!(
            "vnotch-masked-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let mut tray = Tray::default();
        let history = History::start_at(root.clone(), HistorySettings::default(), 0)?;
        let sample = ClipboardCapture {
            text: "test card: 4111 1111 1111 1111".into(),
            ..Default::default()
        };
        let timeout = Duration::from_secs(10);
        assert!(history.send(tray.request(Command::Import(Box::new(sample), true))));
        tray.receive(history.rx.recv_timeout(timeout)?, 0.0);
        tray.sync_masks(0.0, false)?;
        let id = tray.data.page.cards[0].entry.id;
        assert!(!tray.masks[&id].revealed());
        let command = tray.press(Hit::Reveal(id), Modifiers::default()).unwrap();
        assert!(history.send(tray.request(command)));
        assert!(
            tray.receive(history.rx.recv_timeout(timeout)?, 20.0)
                .is_none()
        );
        assert!(tray.masks[&id].revealed());
        assert!(history.send(tray.request(Command::Delete(vec![id]))));
        tray.receive(history.rx.recv_timeout(timeout)?, 40.0);
        assert!(tray.masks.is_empty());
        let replies = history.rx.clone();
        drop(history);
        assert!(matches!(
            replies.recv_timeout(timeout),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected)
        ));
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn revealing_a_sensitive_card_returns_only_its_text_and_expires_with_it() -> crate::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-reveal-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let mut store = open(root.clone())?;
        let sample = "test card: 4111 1111 1111 1111";
        let entry = store
            .host
            .capture(
                ClipboardCapture {
                    text: sample.into(),
                    ..Default::default()
                },
                true,
            )?
            .entry
            .unwrap();
        assert!(entry.is_sensitive);
        let Feedback::Reveal(id, text) = apply(&mut store, Command::Reveal(entry.id))? else {
            panic!("Expected a reveal reply");
        };
        assert_eq!(id, entry.id);
        assert_eq!(text.as_str(), sample);
        store.host.delete_batch(0, vec![id])?;
        assert!(apply(&mut store, Command::Reveal(id)).is_err());
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn passive_import_during_copy_keeps_the_requested_payload_and_refreshes_once()
    -> crate::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-copy-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let history = History::start_at(root.clone(), HistorySettings::default(), 0)?;
        let timeout = Duration::from_secs(5);
        let mut monitor = crate::tray_capture::Monitor::default();
        monitor.configure(&vnotch_core::settings::NotchSettings::default());
        let mut capture = |sequence, text: &str| {
            let item = Captured {
                notice: monitor.notice(sequence, false).unwrap(),
                clip: Box::new(ClipboardCapture {
                    text: text.into(),
                    ..Default::default()
                }),
            };
            assert!(history.snapshots.send(item).is_ok());
            assert!(history.events.wait_non_empty(timeout));
            let mut events = Vec::new();
            history.drain_captures(&mut events);
            assert!(matches!(events.as_slice(), [Feedback::None]));
        };
        capture(1, "First selection");
        let mut tray = crate::tray::Tray::default();
        assert!(history.send(tray.request(Command::Refresh)));
        tray.receive(history.rx.recv_timeout(timeout)?, 0.0);
        let id = tray.data.page.cards[0].entry.id;
        assert!(history.send(tray.request(Command::Copy(vec![id]))));
        for seq in 2..=3 {
            capture(seq, &format!("Background item {seq}"));
            tray.history_changed();
        }
        assert!(!tray.search_ready());
        let payload = tray
            .receive(history.rx.recv_timeout(timeout)?, 1.0)
            .ok_or("A passive capture discarded the in-flight copy")?;
        assert_eq!(&*payload.text, "First selection");
        assert!(tray.search_ready());
        assert!(history.send(tray.request(Command::Refresh)));
        tray.receive(history.rx.recv_timeout(timeout)?, 2.0);
        assert_eq!(tray.data.page.cards.len(), 3);
        assert!(!tray.search_ready());
        let replies = history.rx.clone();
        drop(history);
        assert!(matches!(
            replies.recv_timeout(timeout),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected)
        ));
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn passive_capture_refreshes_history_without_consuming_a_search_reply() -> crate::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-capture-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let mut monitor = crate::tray_capture::Monitor::default();
        let mut settings = vnotch_core::settings::NotchSettings::default();
        monitor.configure(&settings);
        let mut store = None;
        let revoked = monitor.notice(3, false).unwrap();
        settings.clipboard_capture_images = false;
        monitor.configure(&settings);
        let capture = |notice| Captured {
            notice,
            clip: Box::new(ClipboardCapture {
                text: "Review notes".into(),
                source_app: "Editor".into(),
                ..Default::default()
            }),
        };
        assert!(
            save_snapshot(
                &mut store,
                &root,
                HistorySettings::default(),
                capture(revoked)
            )?
            .is_none()
        );
        assert!(store.is_none());
        let ready = monitor.notice(4, false).unwrap();
        assert!(matches!(
            save_snapshot(
                &mut store,
                &root,
                HistorySettings::default(),
                capture(ready)
            )?,
            Some(Feedback::None)
        ));
        drop(store);
        let reopened = open(root.clone())?;
        let page = snapshot(
            &reopened,
            &SearchPageRequest {
                category: "All".into(),
                query: "Review".into(),
                ..Default::default()
            },
        )?;
        assert_eq!(page.page.cards.len(), 1);
        assert_eq!(page.page.cards[0].entry.source_app, "Editor");
        drop(reopened);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn single_rich_clips_survive_reopen_and_multi_selection_uses_plain_text() -> crate::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-rich-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let store = open(root.clone())?;
        let html = "<p>Xin chào</p>";
        let rtf = r"{\rtf1\ansi\b hello}";
        let mut ids = Vec::new();
        for text in ["", "Hello", "World"] {
            let input = ClipboardCapture {
                text: text.into(),
                html: html.into(),
                rtf: rtf.into(),
                ..Default::default()
            };
            ids.push(store.host.capture(input, true)?.entry.unwrap().id);
        }
        drop(store);
        let store = open(root.clone())?;
        for id in &ids {
            let Feedback::Copy(clip) = selection(&store, &[*id])? else {
                panic!("missing rich clip")
            };
            assert_eq!(*clip.html, html);
            assert_eq!(*clip.rtf, rtf);
        }
        let Feedback::Copy(clip) = selection(&store, &ids[1..])? else {
            panic!("missing multi selection")
        };
        assert!(clip.html.is_empty() && clip.rtf.is_empty());
        assert_eq!(*clip.text, "Hello\r\n\r\nWorld");
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn single_image_returns_pixels_instead_of_creating_a_file_lease() -> crate::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-image-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let store = open(root.clone())?;
        let png = vnotch_core::clipboard::preview::encode_bgra32_to_png(
            &[12, 34, 56, 255, 10, 20, 30, 120],
            vnotch_core::clipboard::preview::BgraImageDims {
                width: 1,
                height: 2,
                stride: 4,
            },
            1024,
        )?;
        let input = ClipboardCapture {
            image_png: Some(png.clone()),
            ..Default::default()
        };
        let id = store.host.capture(input, true)?.entry.unwrap().id;
        let bytes = store.host.read_content_abi(id, 6, (210, 158))?;
        let thumb = crate::tray_image::Thumbnail::new(bytes)?;
        assert!(thumb.pixels().is_some());
        let Feedback::Copy(clip) = selection(&store, &[id])? else {
            panic!("missing image clip")
        };
        assert!(clip.files.is_empty());
        let image = clip.image.as_ref().unwrap();
        let recovered = crate::tray_image::from_dib(&mut image.dib.clone())?;
        assert_eq!(
            image::load_from_memory(&recovered)?.to_rgba8(),
            image::load_from_memory(&png)?.to_rgba8()
        );
        assert_eq!(
            image::load_from_memory(&image.png)?.to_rgba8(),
            image::load_from_memory(&png)?.to_rgba8()
        );
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn sensitive_expiry_follows_the_committed_preference_in_an_open_store()
    -> super::super::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-expiry-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let store = open(root.clone())?;
        let capture = ClipboardCapture {
            text: "test card: 4111 1111 1111 1111".into(),
            ..Default::default()
        };
        let entry = store.host.capture(capture, true)?.entry.unwrap();
        assert!(entry.is_sensitive);
        let future = Win32Clock.utc_ticks() + 120 * 10_000_000;
        assert!(!store.retain_at(future, true)?);
        store.configure(sensitive_settings(true))?;
        store.configure(sensitive_settings(false))?;
        assert!(!store.retain_at(future, true)?);
        store.configure(sensitive_settings(true))?;
        assert!(store.retain_at(future, true)?);
        assert!(!store.retain_at(future, true)?);
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn expiry_ticker_stays_unarmed_until_store_opens() -> super::super::Result<()> {
        let (_tx, _changed, mut policy) = build_retention(sensitive_settings(true))?;
        policy.configure(None, sensitive_settings(true))?;
        assert!(policy.settings.auto_delete_sensitive && !policy.armed);
        policy.sync_expiry(true);
        assert!(policy.armed);
        policy.configure(None, HistorySettings::default())?;
        assert!(!policy.settings.auto_delete_sensitive && !policy.armed);
        Ok(())
    }

    #[test]
    fn sensitive_expiry_signals_change_and_wake_callback() -> super::super::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-expiry-wake-{}",
            EntryId::new_random()?.to_n_string()
        ));
        let store = open(root.clone())?;
        store.configure(sensitive_settings(true))?;
        let capture = ClipboardCapture {
            text: "test card: 4111 1111 1111 1111".into(),
            ..Default::default()
        };
        let entry = store.host.capture(capture, true)?.entry.unwrap();
        assert!(entry.is_sensitive);
        let mut wakes = 0usize;
        let now = Win32Clock.utc_ticks();
        retain_with(Some(&store), now, true, || wakes += 1);
        assert_eq!(wakes, 0);
        retain_with(Some(&store), now + 120 * 10_000_000, true, || wakes += 1);
        assert_eq!(wakes, 1);
        retain_with(Some(&store), now + 120 * 10_000_000, true, || wakes += 1);
        assert_eq!(wakes, 1);
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn mixed_selection_retains_text_order_and_exports_a_copy_of_the_file()
    -> super::super::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-export-{}",
            EntryId::new_random()?.to_n_string()
        ));
        std::fs::create_dir(&root)?;
        let source = root.join("notes 📝.txt");
        std::fs::write(&source, b"file attachment")?;
        let mut store = open(root.join("history"))?;
        let mut ids = Vec::new();
        for capture in [
            ClipboardCapture {
                text: "first".into(),
                ..Default::default()
            },
            ClipboardCapture {
                file_paths: vec![source.to_string_lossy().into_owned()],
                ..Default::default()
            },
            ClipboardCapture {
                text: "second".into(),
                ..Default::default()
            },
        ] {
            let result = store.host.capture(capture, true)?;
            ids.push(result.entry.unwrap().id);
        }
        let Feedback::Copy(payload) = apply(&mut store, Command::Copy(ids))? else {
            panic!("expected clipboard selection")
        };
        assert_eq!(*payload.text, "first\r\n\r\nsecond");
        assert_eq!(payload.files.len(), 1);
        assert_ne!(PathBuf::from(&payload.files[0]), source);
        assert_eq!(std::fs::read(&payload.files[0])?, b"file attachment");
        drop(payload);
        store.release_exports()?;
        drop(store);
        assert_eq!(std::fs::read(&source)?, b"file attachment");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn captured_items_use_the_same_store_for_search_pin_archive_and_confirmed_deletion()
    -> super::super::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-tray-{}",
            EntryId::new_random()?.to_n_string()
        ));
        std::fs::create_dir(&root)?;
        let mut store = open(root.clone())?;
        let mut req = SearchPageRequest {
            category: "All".into(),
            ..Default::default()
        };
        for text in ["Project notes", "Meeting at noon"] {
            apply(
                &mut store,
                Command::Import(
                    Box::new(ClipboardCapture {
                        text: text.into(),
                        ..Default::default()
                    }),
                    false,
                ),
            )?;
        }
        let page = snapshot(&store, &req)?;
        assert_eq!(page.page.cards.len(), 2);
        let first = page.page.cards[0].entry.id;
        apply(&mut store, Command::NewLabel("Review".into()))?;
        let label = snapshot(&store, &req)?
            .labels
            .into_iter()
            .find(|label| label.name == "Review")
            .unwrap();
        apply(&mut store, Command::ToggleGroup(first, label.id, true))?;
        apply(&mut store, Command::Pin(first, true))?;
        apply(&mut store, Command::Empty(page.clearable))?;
        req.category = "Pin".into();
        assert_eq!(snapshot(&store, &req)?.page.cards.len(), 1);
        apply(&mut store, Command::Archive(first, true))?;
        req.category = "Archive".into();
        assert_eq!(snapshot(&store, &req)?.page.cards.len(), 1);
        apply(&mut store, Command::Delete(vec![first]))?;
        assert!(snapshot(&store, &req)?.page.cards.is_empty());
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn category_reorder_persists_across_store_reopen() -> super::super::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-reorder-{}",
            EntryId::new_random()?.to_n_string()
        ));
        std::fs::create_dir(&root)?;
        let mut store = open(root.clone())?;
        apply(
            &mut store,
            Command::ReorderCategory {
                id: "Images".into(),
                before_id: Some("Pin".into()),
            },
        )?;
        drop(store);
        let reopened = open(root.clone())?;
        let data = snapshot(&reopened, &SearchPageRequest::default())?;
        let pos = |name: &str| data.order.iter().position(|item| item == name).unwrap();
        assert!(pos("Images") < pos("Pin"));
        drop(reopened);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn drop_import_and_assign_category_many_apply_targets() -> super::super::Result<()> {
        let root = std::env::temp_dir().join(format!(
            "vnotch-drop-{}",
            EntryId::new_random()?.to_n_string()
        ));
        std::fs::create_dir(&root)?;
        let mut store = open(root.clone())?;
        let cmd = Command::ImportDrop {
            payload: Box::new(DropPayload {
                text: Some("Dropped note".into()),
                ..DropPayload::default()
            }),
            category: Some("Pin".into()),
            allow_network: false,
        };
        assert!(matches!(apply(&mut store, cmd)?, Feedback::DropImported));
        let pin = SearchPageRequest {
            category: "Pin".into(),
            ..Default::default()
        };
        let cards = snapshot(&store, &pin)?.page.cards;
        assert_eq!(cards.len(), 1);
        apply(
            &mut store,
            Command::AssignCategory {
                ids: vec![cards[0].entry.id],
                category: "Archive".into(),
            },
        )?;
        let arch = SearchPageRequest {
            category: "Archive".into(),
            ..Default::default()
        };
        assert_eq!(snapshot(&store, &arch)?.page.cards.len(), 1);
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn partial_import_keeps_the_target_and_reports_both_counts() -> crate::Result<()> {
        let root = std::env::temp_dir().join(EntryId::new_random()?.to_n_string());
        std::fs::create_dir(&root)?;
        let store = open(root.clone())?;
        let file = root.join("one.txt");
        std::fs::write(&file, b"body")?;
        let capture = ClipboardCapture {
            file_paths: vec![
                file.to_string_lossy().into_owned(),
                root.join("gone").to_string_lossy().into_owned(),
            ],
            target_category: Some("Pin".into()),
            separate_files: true,
            ..Default::default()
        };
        assert!(matches!(
            import(&store, Box::new(capture), true)?,
            Feedback::PartialImport(1, 1)
        ));
        let req = SearchPageRequest {
            category: "Pin".into(),
            ..Default::default()
        };
        assert_eq!(snapshot(&store, &req)?.page.cards.len(), 1);
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn passive_refresh_bursts_leave_space_for_approval() -> crate::Result<()> {
        let (history, inbox, _) = build_channels(0, HistorySettings::default())?;
        for _ in 0..32 {
            inbox.notify(Ok(Some(Feedback::None)));
        }
        inbox.notify(Ok(Some(Feedback::Approval(Approval::new(
            Box::default(),
            100,
        )))));
        let mut events = Vec::new();
        history.drain_captures(&mut events);
        assert!(matches!(
            events.as_slice(),
            [Feedback::None, Feedback::Approval(_)]
        ));
        Ok(())
    }

    #[test]
    fn drag_export_returns_before_worker_processes_query() -> crate::Result<()> {
        let (history, inbox, _) = build_channels(0, HistorySettings::default())?;
        let reply = history.export_selection(vec![EntryId::default()]).unwrap();
        assert!(reply.is_empty());
        handle_drag_query(None, inbox.drag.try_recv()?);
        assert!(reply.try_recv()?.is_none());
        Ok(())
    }

    #[test]
    fn bounded_history_channel_is_nonblocking_when_full() -> crate::Result<()> {
        let (history, _inbox, _policy) = build_channels(0, HistorySettings::default())?;
        let make_req = |version| Request {
            version,
            search: SearchPageRequest::default(),
            command: Command::Refresh,
        };
        for version in 0..32_u64 {
            assert!(history.send(make_req(version)));
        }
        // Capacity is 32: the 33rd send must return false immediately without blocking.
        assert!(!history.send(make_req(32)));
        Ok(())
    }

    #[test]
    fn preview_and_snapshot_share_zero_copy_arc_pointers() {
        let image = Arc::new(RgbaImage::new(2, 2));
        let details = DetailsData {
            text: Zeroizing::new("clipboard preview".into()),
            image: Some(Arc::clone(&image)),
            flags: 0,
        };
        let preview = details.preview_snapshot().unwrap();
        let preview_clone = preview.clone();
        assert_eq!(preview.text.as_ptr(), preview_clone.text.as_ptr());
        assert_eq!(
            Arc::as_ptr(preview.image.as_ref().unwrap()),
            Arc::as_ptr(&image)
        );

        // Sensitive entries stay strictly inside Zeroizing<String> and do not leak to Arc<str>.
        let sensitive = DetailsData {
            text: Zeroizing::new("secret".into()),
            image: None,
            flags: DetailsData::SENSITIVE,
        };
        assert!(sensitive.preview_snapshot().is_none());

        let snap = Snapshot {
            order: vec!["All".into(), "Pinned".into()],
            ..Snapshot::default()
        }
        .share();
        let snap_clone = Arc::clone(&snap);
        assert_eq!(Arc::as_ptr(&snap), Arc::as_ptr(&snap_clone));
        let order = snap.order_shared();
        assert_eq!(order.len(), 2);
        assert_eq!(&*order[0], "All");
    }
}

#[allow(
    dead_code,
    reason = "Additive zero-copy snapshot alias for shared clipboard UI views"
)]
pub type SharedSnapshot = Arc<Snapshot>;

#[derive(Default, Clone)]
pub struct Snapshot {
    pub page: ClipboardSearchPage,
    pub clearable: Vec<EntryId>,
    pub labels: Vec<ClipboardLabel>,
    pub order: Vec<String>,
    pub configured: bool,
    pub unlocked: bool,
}

impl Snapshot {
    #[allow(
        dead_code,
        reason = "Additive zero-copy snapshot sharing helper for clipboard UI views"
    )]
    pub fn share(self) -> SharedSnapshot {
        Arc::new(self)
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy category order snapshot helper"
    )]
    pub fn order_shared(&self) -> SharedSlice<SharedStr> {
        share_slice(
            self.order
                .iter()
                .map(|item| share_str(item.as_str()))
                .collect(),
        )
    }
}

#[derive(Default, Clone, Debug)]
pub struct DropPayload {
    pub file_paths: Vec<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub rtf: Option<String>,
    pub download_url: Option<String>,
    pub uri_list: Option<String>,
    pub image_url: Option<String>,
    pub raw_image_bytes: Vec<u8>,
    pub raw_width: i32,
    pub raw_height: i32,
    pub raw_stride: i32,
}

impl DropPayload {
    pub fn has_content(&self) -> bool {
        let non_ws = |opt: &Option<String>| opt.as_deref().is_some_and(|s| !s.trim().is_empty());
        !self.file_paths.is_empty()
            || non_ws(&self.text)
            || non_ws(&self.html)
            || non_ws(&self.rtf)
            || non_ws(&self.download_url)
            || non_ws(&self.uri_list)
            || non_ws(&self.image_url)
            || !self.raw_image_bytes.is_empty()
    }

    pub fn estimated_bytes(&self) -> usize {
        let text_bytes = [
            &self.text,
            &self.html,
            &self.rtf,
            &self.download_url,
            &self.uri_list,
            &self.image_url,
        ]
        .into_iter()
        .flatten()
        .fold(0usize, |sum, s| {
            sum.saturating_add(s.len().saturating_mul(2))
        });
        let path_bytes = self.file_paths.iter().fold(0usize, |sum, p| {
            sum.saturating_add(p.len().saturating_mul(2))
        });
        self.raw_image_bytes
            .len()
            .saturating_add(text_bytes)
            .saturating_add(path_bytes)
    }

    pub fn eval_input(&self) -> DropPayloadEvalInput<'_> {
        DropPayloadEvalInput {
            file_paths: &self.file_paths,
            text: self.text.as_deref(),
            html: self.html.as_deref(),
            download_url: self.download_url.as_deref(),
            uri_list: self.uri_list.as_deref(),
            image_url: self.image_url.as_deref(),
            has_raw_image: !self.raw_image_bytes.is_empty(),
        }
    }
}

pub enum Command {
    Refresh,
    LoadMore,
    Paste {
        sequence: u32,
        category: Option<String>,
    },
    Import(Box<ClipboardCapture>, bool),
    ImportDrop {
        payload: Box<DropPayload>,
        category: Option<String>,
        allow_network: bool,
    },
    Copy(Vec<EntryId>),
    Reveal(EntryId),
    ReadDetails(EntryId),
    Empty(Vec<EntryId>),
    Delete(Vec<EntryId>),
    Pin(EntryId, bool),
    PinMany(Vec<EntryId>, bool),
    Archive(EntryId, bool),
    ArchiveMany(Vec<EntryId>, bool),
    MovePersonal(EntryId, bool),
    NewLabel(String),
    ToggleGroup(EntryId, String, bool),
    AssignCategory {
        ids: Vec<EntryId>,
        category: String,
    },
    ReorderCategory {
        id: String,
        before_id: Option<String>,
    },
    Unlock(Zeroizing<String>, bool),
    Lock,
    ResetPersonal,
}

#[derive(Clone)]
#[allow(
    dead_code,
    reason = "Additive zero-copy immutable preview payload for non-sensitive tray details"
)]
pub struct PreviewSnapshot {
    pub text: SharedStr,
    pub image: Option<Arc<RgbaImage>>,
    pub flags: u8,
}

pub struct DetailsData {
    pub text: Zeroizing<String>,
    pub image: Option<Arc<RgbaImage>>,
    pub flags: u8,
}

impl DetailsData {
    pub const SENSITIVE: u8 = 1;

    pub fn is_sensitive(&self) -> bool {
        self.flags & Self::SENSITIVE != 0
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy preview snapshot accessor; excludes sensitive cards"
    )]
    pub fn preview_snapshot(&self) -> Option<PreviewSnapshot> {
        if self.is_sensitive() {
            return None;
        }
        Some(PreviewSnapshot {
            text: share_str(self.text.as_str()),
            image: self.image.as_ref().map(Arc::clone),
            flags: self.flags,
        })
    }
}

pub struct Approval {
    pub capture: Box<ClipboardCapture>,
    pub file_bytes: i64,
    pub memory_bytes: usize,
}

impl Approval {
    pub fn new(capture: Box<ClipboardCapture>, file_bytes: i64) -> Self {
        let fields = [
            capture.text.as_str(),
            &capture.html,
            &capture.rtf,
            &capture.source_app,
            &capture.source_executable,
            capture.target_category.as_deref().unwrap_or_default(),
            capture
                .image_pixel_fingerprint
                .as_deref()
                .unwrap_or_default(),
        ];
        let chars: usize = fields
            .into_iter()
            .chain(capture.file_paths.iter().map(String::as_str))
            .map(|s| s.encode_utf16().count())
            .sum();
        let memory_bytes = chars * size_of::<u16>()
            + capture.file_paths.len() * size_of::<usize>()
            + capture.image_png.as_ref().map_or(0, Vec::len);
        Self {
            capture,
            file_bytes,
            memory_bytes,
        }
    }
}

pub enum Feedback {
    None,
    Copy(Payload),
    Reveal(EntryId, Zeroizing<String>),
    Details(EntryId, Box<DetailsData>),
    Approval(Approval),
    DropImported,
    PartialImport(i32, i32),
    UnlockFailed(ClipboardUnlockResult),
    LabelCreated(String),
    LabelInvalid(&'static str),
    PageAppended(ClipboardSearchPage),
    Message(&'static str),
}

pub struct Request {
    pub version: u64,
    pub search: SearchPageRequest,
    pub command: Command,
}

pub struct Reply {
    pub version: u64,
    pub data: Option<Snapshot>,
    pub feedback: Feedback,
}

// The UI holds a lease only while Windows owns this file list. Superseded
// replies and failed writes release it on the worker as well.
#[derive(Default)]
pub struct Payload {
    pub text: Zeroizing<String>,
    pub html: Zeroizing<String>,
    pub rtf: Zeroizing<String>,
    pub image: Option<crate::tray_image::Bitmap>,
    pub files: Vec<String>,
    pub private: bool,
    release: Option<Sender<Vec<String>>>,
}

impl Payload {
    pub fn has_text(&self) -> bool {
        !self.text.is_empty() || !self.html.is_empty() || !self.rtf.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_text() && self.image.is_none() && self.files.is_empty()
    }
}

impl Drop for Payload {
    fn drop(&mut self) {
        if !self.files.is_empty()
            && let Some(tx) = &self.release
        {
            let _ = tx.send(std::mem::take(&mut self.files));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HistorySettings {
    pub auto_delete_sensitive: bool,
    pub retention_days: i32,
    pub encrypt_files: bool,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            auto_delete_sensitive: false,
            retention_days: vnotch_core::clipboard::model::DEFAULT_RETENTION_DAYS,
            encrypt_files: false,
        }
    }
}

impl HistorySettings {
    fn policy(self) -> ClipboardPolicy {
        ClipboardPolicy {
            auto_delete_sensitive: self.auto_delete_sensitive,
            retention_days: self.retention_days,
            allow_network_artwork: false,
            ..Default::default()
        }
    }
}

struct Store {
    host: ClipboardStoreHost,
    root: PathBuf,
    unlocked: bool,
    release: Sender<Vec<String>>,
    released: Receiver<Vec<String>>,
}

impl Store {
    fn configure(&self, settings: HistorySettings) -> Result<(), VnCoreError> {
        self.host.set_policy(settings.policy())
    }

    fn retain_at(&self, ticks: i64, sensitive_only: bool) -> Result<bool, VnCoreError> {
        let changed = self.host.update_abi(AbiUpdateRequest {
            op: 15,
            id: EntryId::default(),
            flag: sensitive_only,
            payload: postcard::to_allocvec(&ticks).map_err(|e| codec_error(&e))?,
        })?;
        Ok(changed == [1])
    }

    #[cfg(test)]
    fn release_exports(&self) -> Result<(), VnCoreError> {
        for files in self.released.try_iter() {
            self.host.export_batch(1, &[], &files)?;
        }
        Ok(())
    }

    fn update(&self, op: u32, id: EntryId, flag: bool) -> Result<Vec<u8>, VnCoreError> {
        self.host.update_abi(AbiUpdateRequest {
            op,
            id,
            flag,
            payload: Vec::new(),
        })
    }

    fn label(
        &self,
        entry: Option<(EntryId, String)>,
        name: Option<String>,
    ) -> Result<Vec<u8>, VnCoreError> {
        self.host.update(ClipboardUpdateCommand {
            op: if entry.is_some() {
                "assignLabel"
            } else {
                "createLabel"
            }
            .into(),
            entry_id: entry.as_ref().map(|(id, _)| id.to_n_string()),
            label_id: entry.map(|(_, label)| label),
            name,
            category_order: None,
        })
    }

    fn toggle_label(&self, id: EntryId, label: String, assign: bool) -> Result<(), VnCoreError> {
        self.host.update(ClipboardUpdateCommand {
            op: if assign {
                "assignLabel"
            } else {
                "unassignLabel"
            }
            .into(),
            entry_id: Some(id.to_n_string()),
            label_id: Some(label),
            name: None,
            category_order: None,
        })?;
        Ok(())
    }

    fn create_label(&self, name: String) -> Result<ClipboardLabel, VnCoreError> {
        let bytes = self.label(None, Some(name))?;
        serde_json::from_slice(&bytes).map_err(|err| VnCoreError::Failure(err.to_string()))
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if let Err(err) = self.host.lock(false) {
            let _ = writeln!(std::io::stderr().lock(), "Clipboard cleanup failed: {err}");
        }
    }
}

#[cfg(any(test, feature = "frame-compare"))]
fn open(root: PathBuf) -> Result<Store, VnCoreError> {
    open_with_settings(root, HistorySettings::default())
}

fn open_with_settings(root: PathBuf, settings: HistorySettings) -> Result<Store, VnCoreError> {
    let host = ClipboardStoreHost::open(root.clone(), settings.policy(), false, 0)?;
    if settings.encrypt_files {
        host.set_history_encryption(true)?;
    }
    let (release, released) = crossbeam_channel::unbounded();
    Ok(Store {
        host,
        root,
        unlocked: false,
        release,
        released,
    })
}

fn codec_error(err: &postcard::Error) -> VnCoreError {
    VnCoreError::Failure(format!("M08 clipboard data: {err}"))
}

fn snapshot(store: &Store, req: &SearchPageRequest) -> Result<Snapshot, VnCoreError> {
    let metadata = store.update(9, EntryId::default(), false)?;
    let (labels, order) = postcard::from_bytes(&metadata).map_err(|e| codec_error(&e))?;
    let ids = store.update(12, EntryId::default(), false)?;
    Ok(Snapshot {
        page: store.host.search(req)?.1,
        clearable: postcard::from_bytes(&ids).map_err(|e| codec_error(&e))?,
        labels,
        order,
        configured: store.root.join("personal-key.json").is_file(),
        unlocked: store.unlocked,
    })
}

/// Exercise the real store and thumbnail pipeline before advancing the capture clock.
#[cfg(any(test, feature = "frame-compare"))]
pub(super) fn load_fixture(
    tray: &mut super::tray::Tray,
    captures: Vec<ClipboardCapture>,
    scale: f64,
) -> super::Result<()> {
    let root = std::env::temp_dir().join(format!(
        "vnotch-frame-{}",
        EntryId::new_random()?.to_n_string()
    ));
    std::fs::create_dir(&root)?;
    let result = (|| -> super::Result<()> {
        let mut store = open(root.clone())?;
        for capture in captures {
            let reply = execute(
                &mut store,
                tray.request(Command::Import(Box::new(capture), true)),
            )?;
            if !matches!(reply.feedback, Feedback::None) {
                return Err("Clipboard fixture import failed".into());
            }
            tray.receive(reply, 0.0);
        }
        let (jobs, queue) = bounded(5);
        tray.sync_thumbnails(scale, &jobs);
        for request in queue.try_iter() {
            let _ = request.load(&store);
        }
        tray.sync_thumbnails(scale, &jobs);
        tray.settle_motion();
        Ok(())
    })();
    std::fs::remove_dir_all(root)?;
    result
}

fn read_card(store: &Store, id: EntryId) -> Result<ClipboardContent, VnCoreError> {
    let bytes = Zeroizing::new(store.host.read_content_abi(id, 0, (0, 0))?);
    postcard::from_bytes(&bytes).map_err(|e| codec_error(&e))
}

fn reveal(store: &Store, id: EntryId) -> Result<Feedback, VnCoreError> {
    let mut content = read_card(store, id)?;
    content.html.zeroize();
    content.rtf.zeroize();
    let mut text = Zeroizing::new(content.text);
    let names = content.entry.kind == ClipboardKind::File || text.is_empty();
    if names {
        text.zeroize();
        text.reserve(content.files.iter().map(|file| file.name.len() + 2).sum());
    }
    for file in &mut content.files {
        if names {
            if !text.is_empty() {
                text.push_str("\r\n");
            }
            text.push_str(&file.name);
        }
        file.name.zeroize();
    }
    let has_content = !text.is_empty() || content.entry.kind == ClipboardKind::Image;
    if content.entry.id != id
        || !content.entry.is_sensitive
        || !has_content
        || (content.entry.is_personal && !store.unlocked)
    {
        return Err(VnCoreError::InvalidArg("Sensitive card unavailable"));
    }
    Ok(Feedback::Reveal(id, text))
}

fn selection(store: &Store, ids: &[EntryId]) -> Result<Feedback, VnCoreError> {
    let mut payload = Payload::default();
    let mut attachments = Vec::new();
    for &id in ids {
        let content = read_card(store, id)?;
        payload.private |= content.entry.is_personal || content.entry.is_sensitive;
        let text = Zeroizing::new(content.text);
        if ids.len() == 1 && content.files.is_empty() && content.entry.kind == ClipboardKind::Image
        {
            let png = store.host.read_content_abi(id, 2, (0, 0))?;
            payload.image = Some(crate::tray_image::Bitmap::new(png)?);
        } else if !content.files.is_empty() || content.entry.kind == ClipboardKind::Image {
            attachments.push(id);
        } else if ids.len() == 1 {
            payload.text = text;
            payload.html = Zeroizing::new(content.html);
            payload.rtf = Zeroizing::new(content.rtf);
        } else if !text.is_empty() {
            if !payload.text.is_empty() {
                payload.text.push_str("\r\n\r\n");
            }
            payload.text.push_str(&text);
        }
    }
    if !attachments.is_empty() {
        payload.files = store.host.export_batch(0, &attachments, &[])?;
        payload.release = Some(store.release.clone());
    }
    if payload.is_empty() {
        return Ok(Feedback::Message("clipboard.error"));
    }
    Ok(Feedback::Copy(payload))
}

fn import(
    store: &Store,
    mut capture: Box<ClipboardCapture>,
    approved: bool,
) -> Result<Feedback, VnCoreError> {
    capture.copied_utc = UtcTicks(Win32Clock.utc_ticks());
    let result = match store.host.capture((*capture).clone(), approved) {
        Ok(result) => result,
        Err(VnCoreError::LimitExceeded("clipboard history quota")) => {
            return Ok(Feedback::Message("clipboard.quotaExceeded"));
        }
        Err(VnCoreError::LimitExceeded(
            "clipboard import exceeds max item limit" | "directory import exceeds max contents",
        )) => {
            return Ok(Feedback::Message("clipboard.tooManyFiles"));
        }
        Err(error) => return Err(error),
    };
    if result.needs_approval {
        return Ok(Feedback::Approval(Approval::new(capture, result.byte_size)));
    }
    if result.failed_count > 0 && result.imported_count > 0 {
        return Ok(Feedback::PartialImport(
            result.imported_count,
            result.failed_count,
        ));
    }
    if result.entry.is_none() && result.imported_count == 0 {
        return Ok(Feedback::Message("clipboard.saveError"));
    }
    Ok(Feedback::None)
}

fn paste(
    store: &mut Store,
    sequence: u32,
    category: Option<String>,
) -> Result<Feedback, VnCoreError> {
    let mut clip = match crate::window::read_history_clip(sequence) {
        Ok(capture) => capture,
        Err(err) => {
            super::media::report(format_args!("Clipboard paste: {err}"));
            return Ok(Feedback::Message("clipboard.readError"));
        }
    };
    clip.target_category = category;
    import(store, Box::new(clip), false)
}

fn entry_is_personal(store: &Store, id: EntryId) -> bool {
    let Ok(bytes) = store.update(8, id, false) else {
        return false;
    };
    postcard::from_bytes::<Option<ClipboardEntry>>(&bytes)
        .ok()
        .flatten()
        .is_some_and(|entry| entry.is_personal)
}

fn category_batch_update(
    ids: Vec<EntryId>,
    category: &str,
    demote_personal: bool,
) -> Option<BatchEntryUpdate> {
    let mut batch = BatchEntryUpdate {
        ids,
        demote_personal,
        ..BatchEntryUpdate::default()
    };
    match category {
        "Pin" => batch.pinned = Some(true),
        "Archive" => batch.archived = Some(true),
        "All" => batch.archived = Some(false),
        other if categories::is_label(other) => {
            batch.archived = Some(false);
            batch.add_group = Some(other.to_owned());
        }
        _ if demote_personal => {}
        _ => return None,
    }
    Some(batch)
}

fn assign_category_many(store: &Store, ids: &[EntryId], category: &str) -> Result<(), VnCoreError> {
    if ids.is_empty() {
        return Ok(());
    }
    if category.eq_ignore_ascii_case("Personal") {
        if !store.unlocked {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        let mut result = Ok(());
        for &id in ids {
            result = result.and(store.update(3, id, true).map(|_| ()));
        }
        return result;
    }
    let demote = ids.iter().any(|&id| entry_is_personal(store, id));
    let Some(batch) = category_batch_update(ids.to_vec(), category, demote) else {
        return Ok(());
    };
    let payload = postcard::to_allocvec(&batch).map_err(|e| codec_error(&e))?;
    store.host.update_abi(AbiUpdateRequest {
        op: 10,
        id: EntryId::default(),
        flag: false,
        payload,
    })?;
    Ok(())
}

fn reorder_category(store: &Store, id: &str, before_id: Option<&str>) -> Result<(), VnCoreError> {
    let metadata = store.update(9, EntryId::default(), false)?;
    let (labels, raw_order): (Vec<ClipboardLabel>, Vec<String>) =
        postcard::from_bytes(&metadata).map_err(|e| codec_error(&e))?;
    let mut order = categories::order(&raw_order, &labels);
    let Some(source_idx) = order.iter().position(|item| item == id) else {
        return Ok(());
    };
    let count = i32::try_from(order.len()).unwrap_or(i32::MAX);
    let source = i32::try_from(source_idx).unwrap_or(-1);
    let before = before_id.map_or(-1, |target| {
        order
            .iter()
            .position(|item| item == target)
            .and_then(|idx| i32::try_from(idx).ok())
            .unwrap_or(count)
    });
    let (dest, changed) = resolve_category_move(count, source, before);
    if !changed {
        return Ok(());
    }
    let moved = order.remove(source_idx);
    let dest_idx = usize::try_from(dest)
        .unwrap_or(order.len())
        .min(order.len());
    order.insert(dest_idx, moved);
    let payload = postcard::to_allocvec(&order).map_err(|e| codec_error(&e))?;
    store.host.update_abi(AbiUpdateRequest {
        op: 5,
        id: EntryId::default(),
        flag: false,
        payload,
    })?;
    Ok(())
}

fn resolve_drop_capture(
    store: &Store,
    payload: &DropPayload,
    allow_network: bool,
) -> Result<ClipboardCapture, &'static str> {
    let req = DropResolveInput {
        text: payload.text.as_deref(),
        html: payload.html.as_deref(),
        download_url: payload.download_url.as_deref(),
        uri_list: payload.uri_list.as_deref(),
        image_url: payload.image_url.as_deref(),
        raw_image_bytes: &payload.raw_image_bytes,
        raw_width: payload.raw_width,
        raw_height: payload.raw_height,
        raw_stride: payload.raw_stride,
        file_paths: payload.file_paths.clone(),
        allow_network,
    };
    let mut capture = store.host.drop_resolve_capture(&req).map_err(|err| {
        if matches!(err, VnCoreError::LimitExceeded(_)) {
            "clipboard.tooManyFiles"
        } else {
            "clipboard.readError"
        }
    })?;
    if let Some(rtf) = &payload.rtf
        && rtf.encode_utf16().count() <= 2 * 1024 * 1024
    {
        capture.rtf.clone_from(rtf);
    }
    Ok(capture)
}

fn import_drop(
    store: &Store,
    payload: &DropPayload,
    category: Option<String>,
    allow_network: bool,
) -> Result<Feedback, VnCoreError> {
    let target = category.map(|c| {
        if c.eq_ignore_ascii_case("Personal") {
            "Personal".to_owned()
        } else {
            c
        }
    });
    if target.as_deref() == Some("Personal") && !store.unlocked {
        return Ok(Feedback::Message("clipboard.saveError"));
    }
    let mut capture = match resolve_drop_capture(store, payload, allow_network) {
        Ok(cap) => cap,
        Err(key) => return Ok(Feedback::Message(key)),
    };
    capture.separate_files = capture.file_paths.len() > 1;
    capture.target_category = target;
    match import(store, Box::new(capture), false)? {
        Feedback::None => Ok(Feedback::DropImported),
        feedback => Ok(feedback),
    }
}

fn decode_details_preview(
    store: &Store,
    id: EntryId,
) -> Result<Option<Arc<RgbaImage>>, VnCoreError> {
    let mut png = Zeroizing::new(store.host.read_content_abi(id, 2, (0, 0))?);
    let decoded = crate::tray_image::decode_details_image(&png, 1200).ok();
    png.zeroize();
    Ok(decoded.map(Arc::new))
}

fn read_details(store: &Store, id: EntryId) -> Result<Feedback, VnCoreError> {
    let mut content = read_card(store, id)?;
    content.html.zeroize();
    content.rtf.zeroize();
    let (is_sensitive, is_personal) = (content.entry.is_sensitive, content.entry.is_personal);
    if is_personal && !store.unlocked {
        return Err(VnCoreError::Unauthorized("Personal vault is locked"));
    }
    let image = if content.entry.kind == ClipboardKind::Image && !is_sensitive {
        decode_details_preview(store, id)?
    } else {
        None
    };
    let raw = if content.text.is_empty() {
        content
            .files
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        content.text
    };
    let flags = u8::from(is_sensitive) | (u8::from(is_personal) << 1);
    let data = DetailsData {
        text: truncate_details_text(raw),
        image,
        flags,
    };
    Ok(Feedback::Details(id, Box::new(data)))
}

fn truncate_details_text(raw: String) -> Zeroizing<String> {
    if raw.chars().count() <= 16_000 {
        return Zeroizing::new(raw);
    }
    let mut clipped: String = raw.chars().take(16_000).collect();
    clipped.push_str("\n…");
    Zeroizing::new(clipped)
}

#[derive(Clone, Copy)]
enum BatchField {
    Pin,
    Archive,
}

fn batch_flag_update(
    store: &Store,
    ids: Vec<EntryId>,
    field: BatchField,
    value: bool,
) -> Result<(), VnCoreError> {
    if ids.is_empty() {
        return Ok(());
    }
    let batch = BatchEntryUpdate {
        ids,
        pinned: matches!(field, BatchField::Pin).then_some(value),
        archived: matches!(field, BatchField::Archive).then_some(value),
        ..BatchEntryUpdate::default()
    };
    let payload = postcard::to_allocvec(&batch).map_err(|e| codec_error(&e))?;
    store.host.update_abi(AbiUpdateRequest {
        op: 10,
        id: EntryId::default(),
        flag: false,
        payload,
    })?;
    Ok(())
}

fn apply_vault_cmd(store: &mut Store, command: Command) -> Result<Feedback, VnCoreError> {
    match command {
        Command::Unlock(pin, create) => {
            let res = store.host.unlock(&pin, create)?;
            store.unlocked = res.succeeded();
            if !store.unlocked {
                return Ok(Feedback::UnlockFailed(res));
            }
        }
        Command::Lock => {
            store.host.lock(false)?;
            store.unlocked = false;
        }
        Command::ResetPersonal => {
            store.host.lock(true)?;
            store.unlocked = false;
        }
        _ => {}
    }
    Ok(Feedback::None)
}

fn apply_mutation(store: &mut Store, command: Command) -> Result<Feedback, VnCoreError> {
    match command {
        Command::Empty(ids) => store.host.delete_batch(2, ids)?,
        Command::Delete(ids) => store.host.delete_batch(0, ids)?,
        Command::Pin(id, value) => {
            store.update(0, id, value)?;
        }
        Command::PinMany(ids, value) => batch_flag_update(store, ids, BatchField::Pin, value)?,
        Command::Archive(id, value) => {
            store.update(1, id, value)?;
        }
        Command::ArchiveMany(ids, value) => {
            batch_flag_update(store, ids, BatchField::Archive, value)?;
        }
        Command::MovePersonal(id, to_personal) => {
            if to_personal && !store.unlocked {
                return Err(VnCoreError::Unauthorized("Personal vault is locked"));
            }
            store.update(3, id, to_personal)?;
        }
        Command::NewLabel(name) => return Ok(create_label_feedback(store, name)),
        Command::ToggleGroup(id, label, assign) => store.toggle_label(id, label, assign)?,
        Command::AssignCategory { ids, category } => assign_category_many(store, &ids, &category)?,
        Command::ReorderCategory { id, before_id } => {
            reorder_category(store, &id, before_id.as_deref())?;
        }
        other => return apply_vault_cmd(store, other),
    }
    Ok(Feedback::None)
}

fn create_label_feedback(store: &Store, name: String) -> Feedback {
    match store.create_label(name) {
        Ok(label) => Feedback::LabelCreated(label.id),
        Err(VnCoreError::InvalidArg(_)) => Feedback::LabelInvalid("clipboard.invalidLabel"),
        Err(_) => Feedback::LabelInvalid("clipboard.error"),
    }
}

fn apply(store: &mut Store, command: Command) -> Result<Feedback, VnCoreError> {
    match command {
        Command::Refresh | Command::LoadMore => Ok(Feedback::None),
        Command::Paste { sequence, category } => paste(store, sequence, category),
        Command::Import(capture, approved) => import(store, capture, approved),
        Command::ImportDrop {
            payload,
            category,
            allow_network,
        } => import_drop(store, &payload, category, allow_network),
        Command::Copy(ids) => selection(store, &ids),
        Command::Reveal(id) => reveal(store, id),
        Command::ReadDetails(id) => read_details(store, id),
        other => apply_mutation(store, other),
    }
}

fn execute(store: &mut Store, mut request: Request) -> Result<Reply, VnCoreError> {
    request.search.now_ticks = Win32Clock.utc_ticks();
    if matches!(request.command, Command::LoadMore) {
        let page = store.host.search(&request.search)?.1;
        return Ok(Reply {
            version: request.version,
            data: None,
            feedback: Feedback::PageAppended(page),
        });
    }
    let refresh = matches!(request.command, Command::Refresh | Command::Unlock(..));
    let mut feedback = apply(store, request.command)
        .unwrap_or_else(|error| error_reply(request.version, &error).feedback);
    if refresh && matches!(feedback, Feedback::None) && store.host.refresh_incomplete_history()? {
        feedback = Feedback::Message("clipboard.historyIncomplete");
    }
    let data = match snapshot(store, &request.search) {
        Ok(data) => Some(data),
        Err(error)
            if matches!(
                feedback,
                Feedback::Approval(_) | Feedback::Message(_) | Feedback::PartialImport(..)
            ) =>
        {
            super::media::report(format_args!("Refreshing clipboard: {error}"));
            None
        }
        Err(error) => return Err(error),
    };
    Ok(Reply {
        version: request.version,
        data,
        feedback,
    })
}

fn error_reply(version: u64, error: &VnCoreError) -> Reply {
    let _ = writeln!(
        std::io::stderr().lock(),
        "Clipboard operation failed: {error}"
    );
    Reply {
        version,
        data: None,
        feedback: Feedback::Message("clipboard.error"),
    }
}

struct Retention {
    updates: Receiver<HistorySettings>,
    changed: Arc<AtomicBool>,
    expiry: Receiver<std::time::Instant>,
    settings: HistorySettings,
    armed: bool,
}

impl Retention {
    fn sync_expiry(&mut self, store_open: bool) {
        let want = store_open && self.settings.auto_delete_sensitive;
        if self.armed == want {
            return;
        }
        self.armed = want;
        self.expiry = if want {
            crossbeam_channel::tick(Duration::from_secs(1))
        } else {
            crossbeam_channel::never()
        };
    }

    fn configure(
        &mut self,
        store: Option<&Store>,
        settings: HistorySettings,
    ) -> Result<(), VnCoreError> {
        if let Some(active) = store {
            active.configure(settings)?;
        }
        let encryption_changed = settings.encrypt_files != self.settings.encrypt_files;
        self.settings = settings;
        self.sync_expiry(store.is_some());
        if encryption_changed && let Some(active) = store {
            active.host.set_history_encryption(settings.encrypt_files)?;
        }
        Ok(())
    }
}

pub struct ThumbnailRequest {
    pub id: EntryId,
    pub size: (i32, i32),
    pub scale: f64,
    pub personal: bool,
    pub slot: Weak<OnceLock<Option<Thumbnail>>>,
}

impl ThumbnailRequest {
    fn load(&self, store: &Store) -> bool {
        if self.slot.strong_count() == 0 {
            return false;
        }
        let image = if self.personal && !store.unlocked {
            None
        } else {
            store
                .host
                .read_content_abi(self.id, 6, self.size)
                .and_then(Thumbnail::new)
                .map(|thumb| thumb.fit_for_card(self.size, self.scale))
                .map_err(|error| {
                    super::media::report(format_args!("Loading clipboard thumbnail: {error}"));
                })
                .ok()
        };
        // A scroll, DPI change, or lock may have disposed of the slot during decoding.
        if let Some(slot) = self.slot.upgrade() {
            let _ = slot.set(image);
            return true;
        }
        false
    }
}

type DragQuery = (Vec<EntryId>, Sender<Option<Payload>>);

#[derive(Default)]
struct CaptureFlags {
    refresh_pending: AtomicBool,
    overflowed: AtomicBool,
}

struct Inbox {
    capture_flags: Arc<CaptureFlags>,
    requests: Receiver<Request>,
    replies: Sender<Reply>,
    captures: Receiver<Captured>,
    events: Arc<EventQueue<Feedback>>,
    thumbnails: Receiver<ThumbnailRequest>,
    drag: Receiver<DragQuery>,
    hwnd: Arc<AtomicIsize>,
    wake: Arc<AtomicBool>,
}

impl Inbox {
    fn wake_ui(&self) {
        let target = self.hwnd.load(Ordering::Acquire);
        if target != 0 && !self.wake.swap(true, Ordering::AcqRel) {
            // SAFETY: Posts integer zeros to wake the owning UI thread's message pump.
            unsafe { PostMessageW(target as HWND, WM_VNOTCH_WAKE, 0, 0) };
        }
    }

    fn notify(&self, result: Result<Option<Feedback>, VnCoreError>) {
        let feedback = result.unwrap_or_else(|error| {
            super::media::report(format_args!("Saving clipboard snapshot: {error}"));
            Some(Feedback::Message("clipboard.saveError"))
        });
        let Some(event) = feedback else { return };
        // Many captures can share one refresh. Keep queue slots for interactive results.
        if matches!(event, Feedback::None)
            && self
                .capture_flags
                .refresh_pending
                .swap(true, Ordering::AcqRel)
        {
            return;
        }
        if let Err(error) = self.events.push(event) {
            self.capture_flags.overflowed.store(true, Ordering::Release);
            self.wake_ui();
            super::media::report(format_args!("Clipboard notification: {error}"));
        }
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep channel priority and the store lifetime visible in one select loop"
)]
fn serve(root: &Path, inbox: &Inbox, mut policy: Retention) {
    let mut store: Option<Store> = None;
    let idle = crossbeam_channel::never();
    let hourly = crossbeam_channel::tick(Duration::from_secs(3600));
    loop {
        let released = store.as_ref().map_or(&idle, |s| &s.released);
        crossbeam_channel::select_biased! {
            recv(policy.updates) -> msg => {
                let Ok(value) = msg else { break };
                let days_changed = value.retention_days != policy.settings.retention_days;
                if let Err(error) = policy.configure(store.as_ref(), value) {
                    super::media::report(format_args!("Updating clipboard history: {error}"));
                    inbox.notify(Ok(Some(Feedback::Message("clipboard.saveError"))));
                }
                if days_changed && policy.settings.retention_days == value.retention_days {
                    retain(store.as_ref(), inbox, &policy.changed, false);
                }
            }
            recv(hourly) -> _ => retain(store.as_ref(), inbox, &policy.changed, false),
            recv(policy.expiry) -> _ => retain(store.as_ref(), inbox, &policy.changed, true),
            recv(inbox.drag) -> msg => {
                let Ok(query) = msg else { break };
                handle_drag_query(store.as_ref(), query);
                inbox.wake_ui();
            }
            recv(inbox.requests) -> msg => {
                let Ok(request) = msg else { break };
                let version = request.version;
                let was_open = store.is_some();
                let reply = active_store(&mut store, root, policy.settings)
                    .and_then(|s| execute(s, request))
                    .unwrap_or_else(|err| error_reply(version, &err));
                if !was_open && store.is_some() {
                    policy.sync_expiry(true);
                }
                if inbox.replies.send(reply).is_err() {
                    break;
                }
                inbox.wake_ui();
            }
            recv(inbox.captures) -> msg => {
                let Ok(capture) = msg else { break };
                let was_open = store.is_some();
                inbox.notify(save_snapshot(&mut store, root, policy.settings, capture));
                if !was_open && store.is_some() {
                    policy.sync_expiry(true);
                }
            }
            recv(released) -> files => {
                if let (Some(s), Ok(paths)) = (&store, files)
                    && let Err(err) = s.host.export_batch(1, &[], &paths)
                {
                    super::media::report(format_args!("Clipboard release failed: {err}"));
                }
            }
            recv(inbox.thumbnails) -> msg => {
                let Ok(request) = msg else { break };
                drain_thumbnails(&request, inbox, store.as_ref());
            }
        }
    }
}

fn drain_thumbnails(first: &ThumbnailRequest, inbox: &Inbox, store: Option<&Store>) {
    let Some(active) = store else {
        return;
    };
    let mut resolved = first.load(active);
    while inbox.requests.is_empty()
        && inbox.drag.is_empty()
        && let Ok(next) = inbox.thumbnails.try_recv()
    {
        resolved |= next.load(active);
    }
    if resolved {
        inbox.wake_ui();
    }
}

fn handle_drag_query(store: Option<&Store>, (ids, reply): DragQuery) {
    let payload = store
        .and_then(|active| selection(active, &ids).ok())
        .and_then(|feedback| match feedback {
            Feedback::Copy(data) => Some(data),
            _ => None,
        });
    let _ = reply.send(payload);
}

fn active_store<'a>(
    store: &'a mut Option<Store>,
    root: &Path,
    settings: HistorySettings,
) -> Result<&'a mut Store, VnCoreError> {
    if let Some(active) = store {
        return Ok(active);
    }
    // Initialization prunes immediately, so it must receive the committed duration.
    let active = open_with_settings(root.to_path_buf(), settings)?;
    Ok(store.insert(active))
}

fn save_snapshot(
    store: &mut Option<Store>,
    root: &Path,
    settings: HistorySettings,
    capture: Captured,
) -> Result<Option<Feedback>, VnCoreError> {
    if !capture.notice.valid() {
        return Ok(None);
    }
    let active = active_store(store, root, settings)?;
    // Opening M08 may perform retention work while the user changes a filter.
    if !capture.notice.valid() {
        return Ok(None);
    }
    import(active, capture.clip, false).map(Some)
}

fn retain_with(store: Option<&Store>, ticks: i64, sensitive_only: bool, on_change: impl FnOnce()) {
    if let Some(s) = store {
        match s.retain_at(ticks, sensitive_only) {
            Ok(true) => on_change(),
            Ok(false) => {}
            Err(error) => super::media::report(format_args!("Tray retention: {error}")),
        }
    }
}

fn retain(store: Option<&Store>, inbox: &Inbox, changed: &AtomicBool, sensitive_only: bool) {
    retain_with(store, Win32Clock.utc_ticks(), sensitive_only, || {
        changed.store(true, Ordering::Release);
        inbox.wake_ui();
    });
}

pub struct History {
    capture_flags: Arc<CaptureFlags>,
    pub thumbnails: Sender<ThumbnailRequest>,
    reader: Option<Reader>,
    snapshots: Sender<Captured>,
    events: Arc<EventQueue<Feedback>>,
    settings: Sender<HistorySettings>,
    changed: Arc<AtomicBool>,
    hwnd: Arc<AtomicIsize>,
    wake: Arc<AtomicBool>,
    tx: Sender<Request>,
    rx: Receiver<Reply>,
    drag: Sender<DragQuery>,
}

impl Drop for History {
    fn drop(&mut self) {
        self.hwnd.store(0, Ordering::Release);
        self.events.set_target_hwnd(0);
    }
}

fn build_retention(
    initial: HistorySettings,
) -> super::Result<(Sender<HistorySettings>, Arc<AtomicBool>, Retention)> {
    let (settings, updates) = crossbeam_channel::unbounded();
    settings.send(initial)?;
    let changed = Arc::new(AtomicBool::new(false));
    let policy = Retention {
        updates,
        changed: changed.clone(),
        expiry: crossbeam_channel::never(),
        settings: HistorySettings::default(),
        armed: false,
    };
    Ok((settings, changed, policy))
}

fn build_channels(
    hwnd: isize,
    initial: HistorySettings,
) -> super::Result<(History, Inbox, Retention)> {
    let ((tx, requests), (replies, rx)) = (bounded::<Request>(32), bounded(32));
    let ((snapshots, captures), (thumbnail_tx, thumbnails)) = (bounded(8), bounded(16));
    let (drag_tx, drag) = bounded::<DragQuery>(2);
    let events = Arc::new(EventQueue::new(8, hwnd, WM_VNOTCH_WAKE));
    let hwnd_cell = Arc::new(AtomicIsize::new(hwnd));
    let wake = Arc::new(AtomicBool::new(false));
    let capture_flags = Arc::new(CaptureFlags::default());
    let inbox = Inbox {
        capture_flags: capture_flags.clone(),
        thumbnails,
        requests,
        replies,
        captures,
        events: Arc::clone(&events),
        drag,
        hwnd: Arc::clone(&hwnd_cell),
        wake: Arc::clone(&wake),
    };
    let (settings, changed, policy) = build_retention(initial)?;
    let history = History {
        capture_flags,
        thumbnails: thumbnail_tx,
        reader: None,
        snapshots,
        events,
        settings,
        changed,
        hwnd: hwnd_cell,
        wake,
        tx,
        rx,
        drag: drag_tx,
    };
    Ok((history, inbox, policy))
}

impl History {
    pub fn start(settings: HistorySettings, hwnd: isize) -> super::Result<Self> {
        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Missing local app data")?)
            .join("V-Notch")
            .join("NativePreview")
            .join("Clipboard");
        Self::start_at(root, settings, hwnd)
    }

    fn start_at(root: PathBuf, settings: HistorySettings, hwnd: isize) -> super::Result<Self> {
        let (history, inbox, policy) = build_channels(hwnd, settings)?;
        thread::Builder::new()
            .name("MainView.Clipboard".into())
            .stack_size(384 * 1024)
            .spawn(move || serve(&root, &inbox, policy))?;
        Ok(history)
    }

    pub fn ack_wake(&self) {
        self.wake.store(false, Ordering::Release);
    }

    pub fn export_selection(&self, ids: Vec<EntryId>) -> Option<Receiver<Option<Payload>>> {
        let (reply_tx, reply_rx) = bounded(1);
        self.drag.try_send((ids, reply_tx)).ok()?;
        Some(reply_rx)
    }

    pub fn capture(&mut self, notice: Notice) -> std::io::Result<()> {
        let worker = match &self.reader {
            Some(worker) => worker,
            None => self.reader.insert(Reader::start(self.snapshots.clone())?),
        };
        worker.update(notice);
        Ok(())
    }

    pub fn drain_captures(&self, output: &mut Vec<Feedback>) {
        self.events.drain_into(output, 8);
        // Observe a capture racing the drain before allowing the next wake.
        if self
            .capture_flags
            .refresh_pending
            .swap(false, Ordering::AcqRel)
            && !output.iter().any(|event| matches!(event, Feedback::None))
        {
            output.push(Feedback::None);
        }
        if self.capture_flags.overflowed.swap(false, Ordering::AcqRel) {
            output.push(Feedback::None);
            output.push(Feedback::Message("clipboard.approvalQueueFull"));
        }
    }

    pub fn configure(&self, settings: HistorySettings) {
        if self.settings.send(settings).is_err() {
            super::media::report(format_args!("Tray worker stopped during settings update"));
        }
    }

    pub fn expired(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }

    pub fn send(&self, request: Request) -> bool {
        self.tx.try_send(request).is_ok()
    }

    pub fn receive(&self) -> impl Iterator<Item = Reply> + '_ {
        self.rx.try_iter()
    }
}
