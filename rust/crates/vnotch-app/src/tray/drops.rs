use super::animation::Ease;
use super::{MotionMode, Overlay, Tween};
use crate::motion::{mix, progress, spline};
use crate::tray_store::{Approval, Command, DropPayload};
use std::collections::VecDeque;
use std::path::Path;
use vnotch_core::clipboard::EntryId;
use vnotch_core::clipboard::model::DEFAULT_MAX_IMPORT_ITEMS;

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
pub(crate) struct DropFeedback {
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
    pub(crate) fn set_hover(&mut self, active: bool, now: f64, mode: MotionMode) -> bool {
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

    pub(super) fn play(&mut self, now: f64, mode: MotionMode) {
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

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn active(&self) -> bool {
        self.glow.running || self.badge_start.is_some()
    }

    pub(super) fn step(&mut self, now: f64) -> bool {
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

    pub(super) fn pose(&self) -> DropFeedbackPose {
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

#[derive(Default)]
pub(super) struct PendingPersonalDrop {
    entries: Vec<EntryId>,
    files: Vec<String>,
    payloads: Vec<DropPayload>,
}

impl PendingPersonalDrop {
    pub(super) fn into_commands(self, allow_network: bool, missing: impl FnOnce()) -> Vec<Command> {
        let mut commands = Vec::new();
        let entries = self.entries;
        if !entries.is_empty() {
            commands.push(Command::AssignCategory {
                ids: entries,
                category: "Personal".into(),
            });
        }
        Self::flush_files(&self.files, &mut commands, missing);
        for payload in self.payloads {
            commands.push(Command::ImportDrop {
                payload: Box::new(payload),
                category: Some("Personal".into()),
                allow_network,
            });
        }
        commands
    }

    fn flush_files(files: &[String], commands: &mut Vec<Command>, missing: impl FnOnce()) {
        let valid: Vec<String> = files
            .iter()
            .filter(|path| Path::new(path).exists())
            .cloned()
            .collect();
        if valid.len() < files.len() {
            missing();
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

    fn queue(&mut self, entries: &[EntryId], files: &[String]) -> bool {
        let max_items = usize::try_from(DEFAULT_MAX_IMPORT_ITEMS).unwrap_or(512) * 4;
        let mut next_entries = self.entries.clone();
        for &id in entries {
            if !next_entries.contains(&id) {
                next_entries.push(id);
            }
        }
        let mut next_files = self.files.clone();
        for file in files {
            if !next_files.iter().any(|p| p.eq_ignore_ascii_case(file)) {
                next_files.push(file.clone());
            }
        }
        if next_entries.len() + next_files.len() > max_items {
            return false;
        }
        self.entries = next_entries;
        self.files = next_files;
        true
    }

    fn has_pending(&self) -> bool {
        !self.entries.is_empty() || !self.files.is_empty() || !self.payloads.is_empty()
    }

    pub(super) fn clear(&mut self) {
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

pub(crate) enum PersonalDrop<'a> {
    Items(&'a [EntryId], &'a [String]),
    Payload(Box<DropPayload>),
}

#[derive(Default)]
pub(crate) struct TrayDrops {
    pub(crate) feedback: DropFeedback,
    pub(super) pending_personal: PendingPersonalDrop,
    pub(super) approvals: VecDeque<Approval>,
}

impl TrayDrops {
    pub(crate) fn ready_to_flush(&self, category: &str, unlocked: bool) -> bool {
        category == "Personal" && unlocked && self.pending_personal.has_pending()
    }

    pub(super) fn take_personal(&mut self, category: &str, unlocked: bool) -> PendingPersonalDrop {
        if category != "Personal" || !unlocked {
            self.pending_personal.clear();
            return PendingPersonalDrop::default();
        }
        std::mem::take(&mut self.pending_personal)
    }

    fn has_pending_payload_room(&self, overlay: &Overlay, incoming_bytes: usize) -> bool {
        let active = match overlay {
            Overlay::Approve(approval) => Some(approval),
            _ => None,
        };
        let count = self.approvals.len()
            + usize::from(active.is_some())
            + self.pending_personal.payloads.len();
        let bytes = self.approvals.iter().chain(active).fold(
            incoming_bytes.saturating_add(self.pending_personal.payload_bytes()),
            |sum, a| sum.saturating_add(a.memory_bytes),
        );
        count < 4 && bytes <= 192 * 1024 * 1024
    }

    pub(super) fn enqueue_approval(&mut self, overlay: &Overlay, item: Approval) -> bool {
        if !self.has_pending_payload_room(overlay, item.memory_bytes) {
            return false;
        }
        self.approvals.push_back(item);
        true
    }

    pub(super) fn queue_personal(&mut self, overlay: &Overlay, drop: PersonalDrop<'_>) -> bool {
        match drop {
            PersonalDrop::Items(entries, files) => self.pending_personal.queue(entries, files),
            PersonalDrop::Payload(payload) if !payload.file_paths.is_empty() => {
                self.pending_personal.queue(&[], &payload.file_paths)
            }
            PersonalDrop::Payload(payload) => {
                if !self.has_pending_payload_room(overlay, payload.estimated_bytes()) {
                    return false;
                }
                self.pending_personal.payloads.push(*payload);
                true
            }
        }
    }

    pub(super) fn clear_approvals(&mut self, overlay: &mut Overlay) {
        self.approvals.clear();
        if matches!(overlay, Overlay::Approve(_)) {
            *overlay = Overlay::None;
        }
    }

    pub(super) fn next_approval(&mut self, overlay: &Overlay) -> Option<Approval> {
        if matches!(overlay, Overlay::None) {
            self.approvals.pop_front()
        } else {
            None
        }
    }
}
