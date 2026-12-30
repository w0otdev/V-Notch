mod animation;
mod cards;
mod category_strip;
mod chrome;
mod dialogs;
mod drops;
mod effects;
mod image_cache;
mod input;
mod lock;
mod menu;
mod menu_motion;
mod modal;
mod motion;
mod reorder;
mod scroll;
mod selection;
mod snapshot;
mod sync;
mod text_input;

#[cfg(test)]
mod tests;

use crate::canvas::Rect;
pub use crate::text_field::{Modifiers, TextField, TextMove};
use crate::tray_dust::Mask;
use crate::tray_store::{Approval, Command, Feedback, Payload, Reply, Request, Snapshot};
pub use animation::{MotionMode, Tween};
pub use cards::CardPose;
pub(crate) use cards::{CardInput, CardViewport};
pub use category_strip::CategoryPillPose;
use category_strip::CategoryPillState;
pub(crate) use category_strip::CategoryStrip;
pub(crate) use chrome::ChromeMotion;
pub use chrome::ChromePose;
pub use dialogs::Overlay;
pub(crate) use dialogs::TrayDialogs;
use dialogs::toggle_mask;
pub use drops::*;
pub use effects::*;
use image_cache::{TrayIcons, TrayThumbs};
pub use input::Hit;
pub use lock::*;
pub use menu::*;
pub use menu_motion::*;
pub(crate) use modal::ModalMotion;
pub use modal::ModalPose;
pub(crate) use motion::TrayMotion;
pub use motion::{CategoryInteractionPose, ControlPose};
pub use reorder::*;
pub use scroll::{Scroll, ScrollAxis};
use selection::CardSelection;
use std::collections::HashMap;
use sync::{ReplyDisposition, TraySync};
pub(crate) use text_input::{TextInput, TraySearch};
use vnotch_core::clipboard::{
    ClipboardCapture, ClipboardEntry, ClipboardKind, ClipboardSearchCard, EntryId,
};
use zeroize::Zeroizing;

pub struct Tray {
    pub masks: HashMap<EntryId, Mask>,
    pub(crate) thumbs: TrayThumbs,
    pub(crate) icons: TrayIcons,
    pub width: f64,
    pub data: Snapshot,
    pub search: bool,
    pub(crate) filter: TraySearch,
    pub(crate) strip: CategoryStrip,
    pub overlay: Overlay,
    pub(crate) dialogs: TrayDialogs,
    pub(crate) selection: CardSelection,
    pub cards: Scroll,
    pub(crate) sync: TraySync,
    pub(crate) motion: TrayMotion,
    pub(crate) motion_mode: MotionMode,
    pub(crate) drops: TrayDrops,
    pub(crate) fx: TrayFx,
    pub(crate) last_now: f64,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            width: 920.0,
            masks: HashMap::new(),
            thumbs: TrayThumbs::default(),
            icons: TrayIcons::default(),
            data: Snapshot::default(),
            search: false,
            filter: TraySearch::default(),
            strip: CategoryStrip::default(),
            overlay: Overlay::None,
            dialogs: TrayDialogs::default(),
            selection: CardSelection::default(),
            cards: Scroll::default(),
            sync: TraySync::default(),
            motion: TrayMotion::default(),
            motion_mode: MotionMode::Full,
            drops: TrayDrops::default(),
            fx: TrayFx::default(),
            last_now: 0.0,
        }
    }
}

impl Tray {
    pub(crate) fn card_input(&mut self) -> CardInput<'_> {
        CardInput {
            cards: &self.data.page.cards,
            selection: &mut self.selection,
            scroll: &mut self.cards,
            motion: &mut self.motion,
            overlay: &self.overlay,
            search: self.search,
            width: self.width,
            motion_mode: self.motion_mode,
        }
    }

    pub(crate) fn viewport(&self) -> CardViewport<'_> {
        CardViewport {
            fx: &self.fx,
            motion: &self.motion,
            reduced: self.reduced_motion(),
            width: self.width,
            offset: self.cards.offset,
            data: &self.data,
            selection: &self.selection,
            masks: &self.masks,
        }
    }

    fn sync_chrome_motion(&mut self, now: f64) {
        let locked = self.strip.category == "Personal" && !self.data.unlocked;
        self.fx.chrome.sync_controls(
            (locked, self.search, !self.filter.query.is_empty()),
            (now, self.motion_mode),
        );
    }

    pub fn close_private(&mut self, now: f64) -> bool {
        let needs_lock = self.strip_private_cache();
        self.dismiss_overlay_animated(now);
        self.search = false;
        self.card_input().end_press(now);
        self.release(&Hit::Background);
        needs_lock
    }

    pub fn animating_masks(&self) -> bool {
        self.masks.values().any(Mask::animating)
    }

    pub fn animating_mask_transitions(&self) -> bool {
        self.masks.values().any(Mask::active_transition)
    }

    pub fn sync_masks(&mut self, now: f64, reduced: bool) -> crate::Result<bool> {
        self.data.sync_masks(
            &mut self.masks,
            (self.cards.offset, self.width),
            (now, reduced),
        )
    }

    pub fn visible_cards(&self) -> impl Iterator<Item = (&ClipboardSearchCard, f64)> {
        self.viewport().visible_cards()
    }

    pub fn history_changed(&mut self) {
        self.sync.history_changed();
    }

    pub fn search_ready(&self) -> bool {
        self.sync.search_ready()
    }

    pub fn request(&mut self, command: Command) -> Request {
        match &command {
            Command::Lock => self.masks.clear(),
            Command::Reveal(id) => {
                if let Some(mask) = self.masks.get_mut(id) {
                    mask.requested = true;
                }
            }
            _ => {}
        }
        self.sync.request(
            command,
            (&self.strip.category, &self.filter.query),
            self.data.page.next_offset,
        )
    }

    pub fn message(&mut self, key: &'static str, now: f64) {
        self.dialogs.message(key, now, self.motion_mode);
    }

    fn replace_cards(&mut self, data: Snapshot, now: f64) {
        let old_cards = std::mem::take(&mut self.data.page.cards);
        data.retain_masks(&mut self.masks, &old_cards);
        self.fx.lifecycle.apply_pending(
            (&old_cards, &data.page.cards),
            (self.cards.offset, self.width, now),
            self.motion_mode == MotionMode::Reduced,
        );
        self.data = data;
        self.selection.retain_cards(&self.data.page.cards);
        if matches!(
            self.overlay,
            Overlay::Menu(id, ..) if self.data.entry(id).is_none()
        ) {
            self.overlay = Overlay::None;
            self.motion.menu.clear_closing();
            self.sync_overlay_motion(now);
        }
        self.dialogs.modal.sync_empty_opacity(
            self.data.page.cards.is_empty(),
            now,
            self.motion_mode,
        );
    }

    pub fn receive(&mut self, reply: Reply, now: f64) -> Option<Payload> {
        match self.sync.accept(&reply) {
            ReplyDisposition::Ignore => return None,
            ReplyDisposition::FeedbackOnly => {
                self.apply_feedback(reply.feedback, now);
                return None;
            }
            ReplyDisposition::Current => {}
        }
        self.last_now = now;
        if let Some(data) = reply.data
            && !self.sync.query_changed()
        {
            self.replace_cards(data, now);
            if self.strip.category == "Personal"
                && self.data.unlocked
                && self.dialogs.finish_unlock(&mut self.overlay, now)
            {
                self.sync_chrome_motion(now);
            }
        }
        self.apply_feedback(reply.feedback, now)
    }

    fn apply_feedback(&mut self, feedback: Feedback, now: f64) -> Option<Payload> {
        match feedback {
            Feedback::None => {}
            Feedback::Message(key) => self.message(key, now),
            Feedback::PartialImport(saved, failed) => {
                self.dialogs
                    .partial_import((saved, failed), now, self.motion_mode);
            }
            Feedback::Copy(payload) => {
                return (!self.sync.query_changed()).then_some(payload);
            }
            Feedback::Approval(item) => self.enqueue_approval(item, now),
            Feedback::DropImported => self.play_drop_feedback(now),
            Feedback::Reveal(id, text) => {
                if let Some(mask) = self.masks.get_mut(&id) {
                    mask.reveal(text, now);
                }
            }
            Feedback::Details(id, details) => {
                self.dialogs.modal.apply_details(&self.overlay, id, details);
            }
            Feedback::UnlockFailed(res) => self.dialogs.lock.apply_unlock_failure(
                &mut self.overlay,
                res,
                (now, self.motion_mode),
            ),
            Feedback::LabelCreated(id) => self.handle_label_created(id, now),
            Feedback::LabelInvalid(key) => {
                self.dialogs.modal.shake_label(key, now, self.motion_mode);
            }
            Feedback::PageAppended(page) => self.data.append_page(page),
        }
        None
    }

    fn handle_label_created(&mut self, id: String, now: f64) {
        self.dialogs
            .label_created(&mut self.overlay, now, self.motion_mode);
        self.strip.category = id;
        self.fx.chrome.scroll_categories_end = true;
        self.fx.lifecycle.arm_stagger();
        self.sync_chrome_motion(now);
    }

    pub fn enqueue_approval(&mut self, item: Approval, now: f64) {
        if !self.drops.enqueue_approval(&self.overlay, item) {
            self.message("clipboard.approvalQueueFull", now);
        }
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn show_approval(&mut self) {
        self.show_approval_at(None);
    }

    pub(crate) fn show_approval_at(&mut self, now: Option<f64>) {
        if !self.sync.blocks_input()
            && let Some(item) = self.drops.next_approval(&self.overlay)
        {
            self.selection.clear_held();
            self.dialogs
                .approve(&mut self.overlay, item, (now, self.motion_mode));
        }
    }

    pub fn resize(&mut self, width: f64, category_width: f64) {
        self.width = width;
        self.strip.scroll.constrain(category_width - width + 40.0);
        self.cards.constrain(self.viewport().card_limit());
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

    pub fn scrolling(&self) -> bool {
        self.strip.active()
            || self.cards.running
            || self.motion.active()
            || self.drops.feedback.active()
            || self.icons.fading()
            || self.thumbs.fading()
            || self.dialogs.active()
            || self.fx.active()
            || self.selection.scrolling()
            || self.caret_blinking()
    }

    pub fn step(&mut self, now: f64, category_width: f64) -> bool {
        self.last_now = now;
        let reduced = self.motion_mode == MotionMode::Reduced;
        let cat_limit = (category_width - self.width + 40.0).max(0.0);
        let card_limit = self.viewport().card_limit().max(0.0);
        let mut changed = self.strip.scroll.running || self.cards.running;
        self.strip
            .scroll
            .step_axis((now, cat_limit), ScrollAxis::Category, reduced);
        self.cards
            .step_axis((now, card_limit), ScrollAxis::Cards, reduced);
        changed |= self.motion.step(now, self.motion_mode);
        changed |= self.drops.feedback.step(now);
        changed |= self.strip.step_drag(now, category_width, self.width);
        changed |= self.poll_icons(now);
        changed |= self.thumbs.step(now);
        changed |= self.dialogs.lock.step(now, self.motion_mode);
        changed |= self.fx.step_cards(now, reduced);
        changed |= self.strip.pill.step(now);
        changed |= self.dialogs.modal.step(now, reduced);
        self.fx.chrome.sync_edges(
            (self.cards.offset, card_limit),
            (self.strip.scroll.offset, cat_limit),
            (now, self.motion_mode),
        );
        changed |= self.fx.chrome.step(now);
        changed |= self.card_input().step_lasso(card_limit, now);
        changed |= self.fx.step_copied(now, reduced);
        changed |= self.dialogs.expire_status(now);
        changed || self.caret_blinking()
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn settle_motion(&mut self) {
        self.fx.entrance_start = None;
        let visible: Vec<EntryId> = self.visible_cards().map(|(c, _)| c.entry.id).collect();
        self.fx.lifecycle.settle(&self.data.page.cards, &visible);
        self.motion.settle();
        self.dialogs.lock = LockMotion::default();
        self.strip.pill.motion = None;
        self.fx.copied_cards.clear();
        self.dialogs.modal = ModalMotion::default();
        self.fx.chrome = ChromeMotion::default();
        self.thumbs.settle();
    }

    pub fn reduced_motion(&self) -> bool {
        self.motion_mode == MotionMode::Reduced
    }

    pub fn set_motion_mode(&mut self, reduced: bool) {
        self.motion_mode = if reduced {
            MotionMode::Reduced
        } else {
            MotionMode::Full
        };
    }

    pub fn play_drop_feedback(&mut self, now: f64) {
        self.drops.feedback.play(now, self.motion_mode);
    }

    pub fn reset_drop_feedback(&mut self) {
        self.drops.feedback.reset();
        self.strip.drop_hover.clear();
        self.motion.categories.clear();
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
        let changed = self.strip.drop_hover.update(
            (category, supported),
            &mut self.dialogs,
            (now, self.motion_mode),
        );
        self.motion.categories.sync_drop_hover(
            self.strip.drop_hover.category.as_deref(),
            now,
            self.motion_mode,
        );
        changed
    }

    pub(crate) fn queue_personal_drop(
        &mut self,
        drop: PersonalDrop<'_>,
        now: f64,
    ) -> Option<Command> {
        if !self.drops.queue_personal(&self.overlay, drop) {
            self.message("clipboard.approvalQueueFull", now);
            return None;
        }
        Some(self.select_category_direct("Personal"))
    }

    pub fn take_personal_drop_flush(&mut self, now: f64, allow_network: bool) -> Vec<Command> {
        let pending = self
            .drops
            .take_personal(&self.strip.category, self.data.unlocked);
        pending.into_commands(allow_network, || {
            self.message("clipboard.missingFilesSkipped", now);
        })
    }

    pub fn select_category_direct(&mut self, category: &str) -> Command {
        if self.strip.category == category {
            if self.strip.category == "Personal" && !self.data.unlocked {
                if !matches!(self.overlay, Overlay::Private(..)) {
                    self.dialogs.lock.enter(self.last_now);
                }
                self.overlay = Overlay::Private(Zeroizing::default(), None);
            }
            Command::Refresh
        } else {
            self.change_category(category.to_owned())
        }
    }

    pub fn begin_category_press(&mut self, press: CategoryPress) {
        self.strip.reorder.begin_press(press);
    }

    pub fn try_begin_category_reorder(
        &mut self,
        pointer: (f64, f64),
        threshold: (f64, f64),
        now: f64,
    ) -> bool {
        self.strip.reorder.try_activate(
            (pointer, threshold),
            (&self.data, &mut self.strip.scroll),
            (now, self.motion_mode),
        )
    }

    pub fn update_category_reorder(
        &mut self,
        pointer: (f64, f64),
        slots: &[CategorySlotGeom],
        now: f64,
    ) -> bool {
        self.strip
            .reorder
            .update_drag((pointer, slots), (now, self.width, self.motion_mode))
    }

    pub fn close_menu_animated(&mut self, now: f64) -> bool {
        if !matches!(self.overlay, Overlay::Menu(..)) {
            return false;
        }
        self.dismiss_overlay_animated(now);
        true
    }

    pub fn menu_key(&mut self, key: MenuNavKey, now: f64) -> Option<Command> {
        let Overlay::Menu(id, x, y) = self.overlay else {
            return None;
        };
        let menu = CardMenu::new(id, (&self.data, &self.selection, &self.masks), self.width);
        menu.entry?;
        let hover = &self.motion.hover;
        if key == MenuNavKey::Enter {
            let activate = if self.motion.menu.submenu_open() {
                matches!(hover, Hit::Assign(_))
            } else {
                *hover != Hit::Groups && hover.is_menu_action()
            };
            if activate {
                return self.modal_at(hover.clone(), now);
            }
        }
        let next =
            self.motion
                .menu
                .navigate((&menu, (x, y)), (hover, key), (now, self.motion_mode))?;
        self.set_hover(&next, now);
        None
    }

    pub fn set_hover(&mut self, hit: &Hit, now: f64) -> bool {
        if !self
            .motion
            .sync_hover(hit, (&self.overlay, self.search), (now, self.motion_mode))
        {
            return false;
        }
        self.dialogs
            .lock
            .sync_forgot_hover(hit, now, self.motion_mode);
        if let Overlay::Menu(id, x, y) = self.overlay {
            let menu = CardMenu::new(id, (&self.data, &self.selection, &self.masks), self.width);
            self.motion
                .menu
                .sync_hover((&menu, (x, y)), hit, (now, self.motion_mode));
        }
        true
    }

    pub fn animate_menu_open(&mut self, now: f64) {
        let anchor = match self.overlay {
            Overlay::Menu(id, x, y) => self.viewport().card_menu(id).anchor((x, y)),
            _ => (0.0, 0.05),
        };
        self.motion
            .menu
            .reset(anchor, true, (now, self.motion_mode));
        self.sync_overlay_motion(now);
    }

    pub fn sync_overlay_motion(&mut self, now: f64) {
        self.motion.sync_search(self.search, now, self.motion_mode);
        self.sync_chrome_motion(now);
        self.motion
            .sync_card_menu_motion(&self.overlay, now, self.motion_mode);
    }

    pub fn scroll_clamped(&mut self, (y, delta): (f64, f64), category_width: f64, now: f64) {
        if let Overlay::Details(_) = self.overlay {
            self.dialogs.modal.scroll_details(delta);
            return;
        }
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        self.selection.clear_held();
        let reduced = self.reduced_motion();
        let (axis, limit) = self.viewport().wheel_axis(y, category_width);
        let scroll = match axis {
            ScrollAxis::Category => &mut self.strip.scroll,
            ScrollAxis::Cards => &mut self.cards,
        };
        scroll.by_clamped((delta, limit), (axis, now), reduced);
    }

    pub fn sync_viewport_cards(&mut self, now: f64) {
        let ids: Vec<EntryId> = self.visible_cards().map(|(c, _)| c.entry.id).collect();
        self.fx.lifecycle.sync_viewport(&ids, now);
    }

    pub fn mark_copied(&mut self, ids: &[EntryId], now: f64) {
        self.fx.mark_copied(ids, now);
        self.last_now = now;
    }

    pub(crate) fn set_search_focus(&mut self, focused: bool, now: f64) {
        self.search = focused;
        self.filter.set_focus(focused, now);
        self.sync_overlay_motion(now);
    }

    pub fn should_load_more(&self) -> bool {
        self.data.page.has_more
            && self.sync.idle()
            && matches!(self.overlay, Overlay::None)
            && self.viewport().card_limit() - self.cards.offset < 400.0
    }

    pub fn take_pending_move_personal(&mut self) -> Option<Command> {
        if !self.data.unlocked {
            return None;
        }
        self.sync
            .pending_move_personal
            .take()
            .map(|id| Command::MovePersonal(id, true))
    }

    pub(crate) fn active_text_field(&mut self) -> Option<TextInput<'_>> {
        self.text_field(self.search && matches!(self.overlay, Overlay::None))
    }

    pub(crate) fn text_field(&mut self, search: bool) -> Option<TextInput<'_>> {
        if search {
            return Some(self.filter.input());
        }
        let (text, limit) = self.overlay.editable()?;
        Some(TextInput {
            text,
            field: &mut self.dialogs.modal_field,
            limit,
            search,
        })
    }

    fn reset_transient_ui(&mut self) {
        self.masks.clear();
        self.filter.clear(0.0);
        self.dialogs.reset_transient();
        self.search = false;
        self.overlay = Overlay::None;
        self.selection.reset();
        self.motion = TrayMotion::default();
        self.fx.reset_transient();
        self.reset_drop_feedback();
        self.drops.pending_personal.clear();
        self.strip.reorder.cancel();
        self.selection.finish_lasso();
        self.strip.scroll = Scroll::default();
        self.cards = Scroll::default();
        self.sync.invalidate();
    }

    fn purge_private_entries(&mut self) {
        self.data
            .page
            .cards
            .retain(|card| !card.entry.is_personal && !card.entry.is_sensitive);
        self.thumbs.retain_public(&self.data.page.cards);
        self.selection.retain_cards(&self.data.page.cards);
    }

    pub fn prepare_open(&mut self, entrance: Option<f64>) {
        self.reset_transient_ui();
        self.drops.clear_approvals(&mut self.overlay);
        if self.strip.category == "All" && !self.data.unlocked {
            self.purge_private_entries();
        } else {
            self.strip.category = "All".into();
            self.data = Snapshot::default();
            self.thumbs.clear();
        }
        self.fx
            .prepare_open(&self.data.page.cards, entrance, self.reduced_motion());
        self.icons.refresh_loading();
    }

    pub fn strip_private_cache(&mut self) -> bool {
        self.masks.clear();
        self.drops.clear_approvals(&mut self.overlay);
        let was_private = self.data.unlocked
            || self.strip.category == "Personal"
            || matches!(
                self.overlay,
                Overlay::Private(..) | Overlay::ResetPersonal(_)
            );
        self.purge_private_entries();
        if was_private {
            self.strip.category = "All".into();
            self.data.unlocked = false;
            self.overlay = Overlay::None;
            self.search = false;
            self.dialogs.lock = LockMotion::default();
            self.sync.pending_move_personal = None;
            self.drops.pending_personal.clear();
        }
        was_private
    }

    pub fn dismiss(&mut self) {
        self.reset_transient_ui();
        self.fx = TrayFx::default();
        self.strip.pill = CategoryPillState::default();
        self.thumbs.clear();
        self.icons = TrayIcons::default();
        self.strip.category = "All".into();
        self.data = Snapshot::default();
    }

    fn refresh(&mut self) -> Command {
        self.masks.clear();
        self.cards = Scroll::default();
        self.selection.reset();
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
        self.selection.clear_held();
        if self.sync.blocks_input()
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
let cmd=self.press_content(hit,keys,now);
        self.card_input().sync_selection(now);
        self.sync_chrome_motion(now);
        cmd
    }

    fn press_content(&mut self,hit:Hit,keys:Modifiers,now:f64)->Option<Command> {
            self.search = hit == Hit::Search || hit == Hit::Clear;
            let cmd = match hit {
                Hit::Category(category) => Some(self.change_category(category)),
                Hit::Reveal(id) => toggle_mask(&mut self.masks, id),
                Hit::Clear => {
                    self.filter.clear(now);
                    Some(self.refresh())
                }
                Hit::Delete | Hit::Empty | Hit::Add => {
                    self.dialogs.toolbar_action(
                        (&mut self.overlay, &self.selection, &self.data),
                        &hit,
                        (now, self.motion_mode),
                    );
                    None
                }
                _ => {
                    self.card_input().press(hit, keys);
                    None
                }
            };
    cmd
    }

    fn change_category(&mut self, category: String) -> Command {
        let now = self.last_now;
        if category != "Personal" {
            self.drops.pending_personal.clear();
            self.sync.pending_move_personal = None;
            if let Some(confirm) = self.overlay.take_private(&mut self.dialogs.modal, now) {
                self.dialogs.lock.exit(confirm, now);
            }
        }
        self.strip.category = category;
        if self.strip.category == "Personal" && !self.data.unlocked {
            self.overlay = Overlay::Private(Zeroizing::default(), None);
            self.dialogs.lock.enter(now);
        }
        self.data.page.cards.clear();
        self.sync_chrome_motion(now);
        self.refresh()
    }

    pub fn release(&mut self, hit: &Hit) -> Option<Command> {
        let action = self.selection.release(hit)?;
        if self.sync.blocks_input() || !matches!(self.overlay, Overlay::None) {
            return None;
        }
        match action {
            Hit::Card(id) | Hit::CardCopy(id) => Some(Command::Copy(vec![id])),
            Hit::CardPin(id) => {
                let entry = self.data.entry(id)?;
                Some(Command::Pin(id, !entry.is_pinned))
            }
            Hit::CardMenu(id) => {
                let left = self.viewport().menu_left(id);
                self.open_menu_at(&Hit::Card(id), (left, 120.0), self.last_now);
                None
            }
            _ => None,
        }
    }

    fn modal_at(&mut self, hit: Hit, now: f64) -> Option<Command> {
        match (&self.overlay, hit) {
            (Overlay::Menu(..), hit) => self.modal_menu(hit, now),
            (Overlay::Private(..), Hit::Category(category)) => Some(self.change_category(category)),
            (Overlay::Private(..), Hit::Cancel)
            | (
                Overlay::Label(_) | Overlay::Confirm(..) | Overlay::Approve(_),
                Hit::Cancel | Hit::Backdrop,
            ) => self.cancel_at(now),
            (_, hit) => self.dialogs.action(
                (&mut self.overlay, &mut self.masks),
                (&hit, self.data.configured),
                (now, self.motion_mode),
            ),
        }
    }

    fn modal_menu(&mut self, hit: Hit, now: f64) -> Option<Command> {
        let Overlay::Menu(id, x, y) = self.overlay else {
            return None;
        };
        if hit == Hit::Groups {
            if self.motion.menu.submenu_open() {
                self.motion.menu.close_submenu(now, self.motion_mode);
            } else {
                let anchor = self.viewport().card_menu(id).submenu_anchor((x, y));
                self.motion.menu.open_submenu(anchor, now, self.motion_mode);
            }
            return None;
        }
        self.overlay = Overlay::None;
        self.motion
            .menu
            .finish_action((id, x, y), now, self.motion_mode);
        self.sync_overlay_motion(now);
        if matches!(hit, Hit::Cancel | Hit::Backdrop) {
            return None;
        }
self.menu_command(id,hit,now)
    }

    fn menu_command(&mut self,id:EntryId,hit:Hit,now:f64)->Option<Command> {
            if hit == Hit::Reveal(id) {
                return toggle_mask(&mut self.masks, id);
            }
            let menu = CardMenu::new(id, (&self.data, &self.selection, &self.masks), self.width);
            let entry = menu.entry?;
            match hit {
                Hit::Details => Some(self.dialogs.open_details(&mut self.overlay, id, now)),
                Hit::MovePersonal if !entry.is_personal && !self.data.unlocked => {
                    self.sync.pending_move_personal = Some(id);
                    Some(self.select_category_direct("Personal"))
                }
                Hit::MovePersonal => Some(Command::MovePersonal(id, !entry.is_personal)),
                Hit::Delete => {
                    let ids = self
                        .selection
                        .menu_target_ids(&self.data.page.cards, id, menu.multi);
                    self.dialogs
                        .confirm(&mut self.overlay, (ids, false), (now, self.motion_mode));
                    None
                }
                _ => menu.command(&self.selection, hit),
            }
    
    }

    fn cancel_private(&mut self, confirm_step: bool, now: f64) -> Command {
        self.drops.pending_personal.clear();
        self.sync.pending_move_personal = None;
        self.dialogs.lock.exit(confirm_step, now);
        self.strip.category = "All".into();
        self.sync_chrome_motion(now);
        self.refresh();
        Command::Lock
    }

    pub fn dismiss_overlay_animated(&mut self, now: f64) {
        match std::mem::take(&mut self.overlay) {
            Overlay::Menu(id, x, y) => {
                self.motion
                    .menu
                    .start_close((id, x, y), now, self.motion_mode);
            }
            overlay => self.dialogs.close(overlay, now, self.motion_mode),
        }
        self.sync_overlay_motion(now);
    }

    fn cancel_at(&mut self, now: f64) -> Option<Command> {
        self.dialogs.status = None;
        match std::mem::take(&mut self.overlay) {
            Overlay::Private(_, first) => return Some(self.cancel_private(first.is_some(), now)),
            Overlay::ResetPersonal(text) => {
                self.dialogs.modal.close_reset(text, now);
                self.overlay = Overlay::Private(Zeroizing::default(), None);
                self.dialogs.lock.reset_dots(now, self.motion_mode);
            }
            overlay @ (Overlay::Label(_) | Overlay::Confirm(..) | Overlay::Details(_)) => {
                self.dialogs.close(overlay, now, self.motion_mode);
            }
            Overlay::Menu(id, x, y) => {
                self.motion
                    .menu
                    .start_close((id, x, y), now, self.motion_mode);
                self.sync_overlay_motion(now);
            }
            _ => {
                self.dialogs.modal.label_error = None;
                self.search = false;
                self.sync_chrome_motion(now);
            }
        }
        None
    }

    pub fn open_menu(&mut self, hit: &Hit, (x, y): (f64, f64)) -> bool {
        self.selection.clear_held();
        if !matches!(self.overlay, Overlay::None) || self.sync.blocks_input() {
            return false;
        }
        let Some(id) = hit.card_id() else {
            return false;
        };
        if self.data.entry(id).is_none() {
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
        if !self.open_menu(hit, pos) {
            return false;
        }
        self.animate_menu_open(now);
        true
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn character(&mut self, ch: char) -> Option<Command> {
        let now = self.last_now;
        self.character_at(ch, now)
    }

    pub fn character_at(&mut self, ch: char, now: f64) -> Option<Command> {
        self.last_now = now;
        if self.sync.pending() && ch != '\u{1b}' && !matches!(self.overlay, Overlay::None) {
            return None;
        }
        match ch {
            '\u{1b}'
                if matches!(self.overlay, Overlay::None)
                    && self.search
                    && !self.filter.query.is_empty() =>
            {
                self.filter.clear(now);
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
                    && !self.sync.pending()
                    && matches!(self.overlay, Overlay::None)
                    && !self.selection.is_empty() =>
            {
                return Some(Command::Copy(self.selection.ordered(&self.data.page.cards)));
            }
            _ => {}
        }
        self.edit_field_at(ch, now)
    }

    fn handle_ctrl_a(&mut self, now: f64) -> Option<Command> {
        if let Some(input) = self.active_text_field() {
            input.field.select_all(input.text, now);
            return None;
        }
        if matches!(self.overlay, Overlay::None) {
            return self.press_at(Hit::SelectAll, Modifiers::default(), now);
        }
        None
    }

    fn edit_field_at(&mut self, ch: char, now: f64) -> Option<Command> {
        if !matches!(self.overlay, Overlay::None) {
            self.dialogs
                .edit(&mut self.overlay, ch, (now, self.motion_mode));
        } else if ch == '\r' {
            self.set_search_focus(false, now);
        } else if !ch.is_control() || ch == '\u{8}' {
            self.search = true;
            self.filter.edit(ch, now);
            self.sync_chrome_motion(now);
            return Some(self.refresh());
        }
        None
    }

    pub fn paste(&self, sequence: u32) -> Option<Command> {
        if self.sync.blocks_input() || !matches!(self.overlay, Overlay::None) {
            return None;
        }
        Some(Command::Paste {
            sequence,
            category: (self.strip.category != "All").then(|| self.strip.category.clone()),
        })
    }

    pub fn import(&self, capture: ClipboardCapture) -> Option<Command> {
        if self.sync.blocks_input() || !matches!(self.overlay, Overlay::None) {
            return None;
        }
        let target_category = (self.strip.category != "All").then(|| self.strip.category.clone());
        Some(Command::Import(
            Box::new(ClipboardCapture {
                target_category,
                ..capture
            }),
            false,
        ))
    }
}
