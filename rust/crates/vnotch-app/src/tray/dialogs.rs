use super::lock::LockMotion;
use super::selection::CardSelection;
use super::{Hit, LockPose, ModalMotion, ModalPose, MotionMode, TextField};
use crate::tray_dust::Mask;
use crate::tray_store::{Approval, Command, Snapshot};
use std::collections::HashMap;
use vnotch_core::clipboard::EntryId;
use vnotch_core::clipboard::vault::PASSCODE_LENGTH;
use zeroize::Zeroizing;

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

pub(super) fn toggle_mask(masks: &mut HashMap<EntryId, Mask>, id: EntryId) -> Option<Command> {
    let mask = masks.get_mut(&id)?;
    if mask.revealed() {
        mask.hide();
        None
    } else {
        Some(Command::Reveal(id))
    }
}

impl Overlay {
    fn accept_pin(
        &mut self,
        configured: bool,
        (lock, status): (&mut LockMotion, &mut Option<(&'static str, f64)>),
        (now, mode): (f64, MotionMode),
    ) -> Option<Command> {
        let Self::Private(pin, first) = std::mem::take(self) else {
            return None;
        };
        if pin.len() != PASSCODE_LENGTH {
            *self = Self::Private(pin, first);
            lock.trigger_shake("clipboard.sixDigits", now, mode);
            return None;
        }
        if !configured {
            if first.is_none() {
                *self = Self::Private(Zeroizing::default(), Some(pin));
                lock.reset_dots(now, mode);
                lock.hint_key = Some("clipboard.confirmStep");
                return None;
            }
            if first.as_deref() != Some(&*pin) {
                *self = Self::Private(Zeroizing::default(), None);
                lock.reset_dots(now, mode);
                lock.trigger_shake("clipboard.pinMismatch", now, mode);
                *status = Some(("clipboard.pinMismatch", f64::INFINITY));
                return None;
            }
        }
        *self = Self::Private(Zeroizing::default(), None);
        lock.reset_dots(now, mode);
        Some(Command::Unlock(pin, !configured))
    }

    pub(super) fn take_private(&mut self, modal: &mut ModalMotion, now: f64) -> Option<bool> {
        if !matches!(self, Self::Private(..) | Self::ResetPersonal(_)) {
            return None;
        }
        let prev = std::mem::take(self);
        let confirm = matches!(prev, Self::Private(_, Some(_)));
        if let Self::ResetPersonal(text) = prev {
            modal.close_reset(text, now);
        }
        Some(confirm)
    }

    pub(super) fn editable(&mut self) -> Option<(&mut String, usize)> {
        match self {
            Self::Label(name) => Some((name, 64)),
            Self::ResetPersonal(text) => Some((text, 16)),
            _ => None,
        }
    }

    fn has_backdrop(&self) -> bool {
        matches!(
            self,
            Self::Confirm(..) | Self::Label(_) | Self::ResetPersonal(_)
        )
    }

    fn reset_confirmed(&self) -> bool {
        matches!(self, Self::ResetPersonal(text) if text.trim() == "DELETE")
    }

    fn accept(&mut self, modal: &mut ModalMotion, now: f64, mode: MotionMode) -> Option<Command> {
        match self {
            Self::Label(name) => return Some(Command::NewLabel(name.clone())),
            Self::Confirm(..) | Self::Approve(_) => {}
            _ => return None,
        }
        match std::mem::take(self) {
            Self::Confirm(ids, all) => {
                modal.close_confirm((ids.len(), all), now, mode);
                Some(if all {
                    Command::Empty(ids)
                } else {
                    Command::Delete(ids)
                })
            }
            Self::Approve(item) => Some(Command::Import(item.capture, true)),
            _ => None,
        }
    }

    fn reset_action(
        &mut self,
        hit: &Hit,
        (modal, lock): (&mut ModalMotion, &mut LockMotion),
        (now, mode): (f64, MotionMode),
    ) -> Option<Command> {
        let command = match hit {
            Hit::Cancel | Hit::Backdrop => None,
            Hit::Accept if self.reset_confirmed() => Some(Command::ResetPersonal),
            Hit::Accept => {
                modal.shake_label("clipboard.typeDelete", now, mode);
                return None;
            }
            _ => return None,
        };
        if let Self::ResetPersonal(text) = std::mem::take(self) {
            modal.close_reset(text, now);
        }
        *self = Self::Private(Zeroizing::default(), None);
        lock.reset_dots(now, mode);
        command
    }
}

#[derive(Default)]
pub(crate) struct TrayDialogs {
    pub(crate) modal_field: TextField,
    pub(crate) status: Option<(&'static str, f64)>,
    pub(crate) partial_counts: (i32, i32),
    pub(super) lock: LockMotion,
    pub(crate) modal: ModalMotion,
}

impl TrayDialogs {
    pub(super) fn toolbar_action(
        &mut self,
        (overlay, selection, data): (&mut Overlay, &CardSelection, &Snapshot),
        hit: &Hit,
        (now, mode): (f64, MotionMode),
    ) {
        match hit {
            Hit::Delete if !selection.is_empty() => {
                self.confirm(
                    overlay,
                    (selection.ordered(&data.page.cards), false),
                    (now, mode),
                );
            }
            Hit::Empty if !data.clearable.is_empty() => {
                self.confirm(overlay, (data.clearable.clone(), true), (now, mode));
            }
            Hit::Add => self.open_label(overlay, now, mode),
            _ => {}
        }
    }

    pub(super) fn reset_transient(&mut self) {
        self.modal_field.reset(0.0);
        self.lock = LockMotion::default();
        self.modal = ModalMotion::default();
        self.status = None;
    }

    pub(super) fn approve(
        &mut self,
        overlay: &mut Overlay,
        item: Approval,
        (now, mode): (Option<f64>, MotionMode),
    ) {
        *overlay = Overlay::Approve(item);
        if let Some(ts) = now
            && mode != MotionMode::Reduced
        {
            self.modal.approve_start = Some(ts);
        }
    }

    pub(super) fn action(
        &mut self,
        (overlay, masks): (&mut Overlay, &mut HashMap<EntryId, Mask>),
        (hit, configured): (&Hit, bool),
        (now, mode): (f64, MotionMode),
    ) -> Option<Command> {
        match overlay {
            Overlay::Private(..) => self.private_action(overlay, (hit, configured), (now, mode)),
            Overlay::ResetPersonal(_) => {
                overlay.reset_action(hit, (&mut self.modal, &mut self.lock), (now, mode))
            }
            Overlay::Details(_) => self.details_action((overlay, masks), hit, now),
            Overlay::Label(_) | Overlay::Confirm(..) | Overlay::Approve(_)
                if *hit == Hit::Accept =>
            {
                overlay.accept(&mut self.modal, now, mode)
            }
            _ => None,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.lock.active() || self.modal.active()
    }

    pub(super) fn expire_status(&mut self, now: f64) -> bool {
        if self.status.is_some_and(|(_, end)| now >= end) {
            self.status = None;
            return true;
        }
        false
    }

    pub(super) fn finish_unlock(&mut self, overlay: &mut Overlay, now: f64) -> bool {
        let Some(confirm) = overlay.take_private(&mut self.modal, now) else {
            return false;
        };
        self.status = None;
        self.lock.hint_key = None;
        self.lock.retry_until_ms = None;
        self.lock.exit(confirm, now);
        true
    }

    pub(crate) fn pose(&self, overlay: &Overlay, mode: MotionMode) -> ModalPose {
        self.modal.pose(overlay.has_backdrop(), mode)
    }

    pub(super) fn confirm(
        &mut self,
        overlay: &mut Overlay,
        (ids, all): (Vec<EntryId>, bool),
        (now, mode): (f64, MotionMode),
    ) {
        *overlay = Overlay::Confirm(ids, all);
        self.modal.open_confirm(now, mode);
    }

    fn open_label(&mut self, overlay: &mut Overlay, now: f64, mode: MotionMode) {
        *overlay = Overlay::Label(String::new());
        self.modal_field.reset(now);
        self.modal.open_label(now, mode);
    }

    fn private_action(
        &mut self,
        overlay: &mut Overlay,
        (hit, configured): (&Hit, bool),
        (now, mode): (f64, MotionMode),
    ) -> Option<Command> {
        match hit {
            Hit::Add => {
                if let Overlay::Private(_, first) = &*overlay {
                    self.lock.exit(first.is_some(), now);
                }
                self.open_label(overlay, now, mode);
                None
            }
            Hit::PinBack => {
                if matches!(&*overlay, Overlay::Private(_, Some(_))) {
                    *overlay = Overlay::Private(Zeroizing::default(), None);
                    self.lock.reset_dots(now, mode);
                    self.lock.hint_key = None;
                }
                None
            }
            Hit::ForgotPin if configured => {
                *overlay = Overlay::ResetPersonal(String::new());
                self.modal_field.reset(now);
                self.modal.open_reset(now);
                None
            }
            Hit::Accept => {
                overlay.accept_pin(configured, (&mut self.lock, &mut self.status), (now, mode))
            }
            _ => None,
        }
    }

    fn details_action(
        &mut self,
        (overlay, masks): (&mut Overlay, &mut HashMap<EntryId, Mask>),
        hit: &Hit,
        now: f64,
    ) -> Option<Command> {
        let Overlay::Details(id) = *overlay else {
            return None;
        };
        match hit {
            Hit::Cancel | Hit::Backdrop => {
                self.modal.close_details(now);
                *overlay = Overlay::None;
                None
            }
            Hit::DetailsCopy => Some(Command::Copy(vec![id])),
            Hit::DetailsReveal => toggle_mask(masks, id),
            _ => None,
        }
    }

    pub(super) fn open_details(&mut self, overlay: &mut Overlay, id: EntryId, now: f64) -> Command {
        *overlay = Overlay::Details(id);
        self.modal.open_details(now);
        Command::ReadDetails(id)
    }

    pub(super) fn close(&mut self, overlay: Overlay, now: f64, mode: MotionMode) {
        match overlay {
            Overlay::Private(_, first) => self.lock.exit(first.is_some(), now),
            Overlay::ResetPersonal(text) => self.modal.close_reset(text, now),
            Overlay::Label(name) => self.modal.close_label(name, now, mode),
            Overlay::Confirm(ids, all) => {
                self.modal.close_confirm((ids.len(), all), now, mode);
            }
            Overlay::Details(_) => self.modal.close_details(now),
            Overlay::None | Overlay::Approve(_) | Overlay::Menu(..) => {}
        }
    }

    pub(super) fn label_created(&mut self, overlay: &mut Overlay, now: f64, mode: MotionMode) {
        if let Overlay::Label(name) = std::mem::take(overlay) {
            self.modal.close_label(name, now, mode);
        } else {
            self.modal.label_error = None;
        }
        self.modal_field.reset(now);
    }

    pub(super) fn edit(&mut self, overlay: &mut Overlay, ch: char, (now, mode): (f64, MotionMode)) {
        if let Some((text, limit)) = overlay.editable() {
            self.modal.label_error = None;
            self.modal_field.edit_char(text, (ch, limit), now);
        } else if let Overlay::Private(pin, _) = overlay
            && (ch.is_ascii_digit() || ch == '\u{8}')
        {
            self.status = None;
            self.lock.edit_pin(pin, ch, (now, mode));
        }
    }

    pub(crate) fn lock_pose(&self, overlay: &Overlay, mode: MotionMode) -> LockPose {
        let len = match overlay {
            Overlay::Private(pin, _) => pin.len(),
            _ => 0,
        };
        self.lock.pose(len, mode)
    }

    pub(crate) fn lock_hint(&self, now: f64) -> Option<(&'static str, Option<u32>)> {
        self.lock.hint(now)
    }

    pub(crate) fn lock_visible(&self, overlay: &Overlay) -> bool {
        matches!(overlay, Overlay::Private(..))
            || (self.lock.panel_state == 2 && self.lock.panel_start.is_some())
    }

    pub(crate) fn lock_exiting_confirm(&self) -> bool {
        self.lock.exiting_confirm_step
    }

    pub(super) fn message(&mut self, key: &'static str, now: f64, mode: MotionMode) {
        let end = self.modal.show_status(self.status, key, (now, mode));
        self.status = Some((key, end));
    }

    pub(crate) fn partial_import(
        &mut self,
        (saved, failed): (i32, i32),
        now: f64,
        mode: MotionMode,
    ) {
        self.partial_counts = (saved, failed);
        self.message("clipboard.partialImport", now, mode);
    }
}
