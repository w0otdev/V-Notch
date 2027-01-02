use super::{
    ClipboardEntry, ClipboardKind, ClipboardSearchCard, EntryId, Mask, MotionMode, Tray, Tween,
};
use crate::tray_image::{IconRequest, Thumbnail};
use crate::tray_store::ThumbnailRequest;
use image::RgbaImage;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use vnotch_core::clipboard::tray_ui::{match_tray_icon_extension, resolve_entry_source_icon};
use vnotch_core::platform::can_probe_local_filesystem_path;

static NEXT_ICON_REV: AtomicU64 = AtomicU64::new(1);

enum IconSlot {
    Pending(Arc<OnceLock<Option<Arc<RgbaImage>>>>),
    Ready(Arc<RgbaImage>, Tween, u64),
    Missing,
}

impl IconSlot {
    fn image(&self) -> Option<(&RgbaImage, f64)> {
        match self {
            Self::Ready(image, fade, _) => Some((image.as_ref(), fade.value)),
            _ => None,
        }
    }

    fn revision(&self) -> u64 {
        match self {
            Self::Ready(_, _, rev) => *rev,
            _ => 0,
        }
    }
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

#[derive(Default)]
pub(crate) struct TrayThumbs {
    slots: HashMap<(EntryId, bool), ThumbSlot>,
    size: (i32, i32),
    loading: bool,
}

#[derive(Default)]
pub(crate) struct TrayIcons {
    source: HashMap<String, IconSlot>,
    file: HashMap<String, IconSlot>,
    loading: bool,
}

impl TrayThumbs {
    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn fade(&self, entry: &ClipboardEntry) -> f64 {
        self.slots
            .get(&(entry.id, entry.is_personal))
            .map_or(1.0, ThumbSlot::fade_value)
    }

    fn get(&self, entry: &ClipboardEntry) -> Option<&Thumbnail> {
        self.slots
            .get(&(entry.id, entry.is_personal))?
            .cell()
            .get()?
            .as_ref()
    }

    pub(super) fn clear(&mut self) {
        self.slots.clear();
        self.loading = false;
    }

    pub(super) fn retain_public(&mut self, cards: &[ClipboardSearchCard]) {
        self.slots
            .retain(|&(id, personal), _| !personal && cards.iter().any(|card| card.entry.id == id));
        self.loading = self.slots.values().any(ThumbSlot::is_pending);
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub(super) fn settle(&mut self) {
        for slot in self.slots.values_mut() {
            if let ThumbSlot::Settled(_, fade) = slot {
                fade.snap(1.0);
            }
        }
    }

    fn visible_images<'a>(
        cards: impl Iterator<Item = (&'a ClipboardSearchCard, f64)>,
        unlocked: bool,
        masks: &HashMap<EntryId, Mask>,
    ) -> Vec<(EntryId, bool)> {
        cards
            .filter_map(|(card, _)| {
                let e = &card.entry;
                (e.kind == ClipboardKind::Image && can_preview(e, unlocked, masks))
                    .then_some((e.id, e.is_personal))
            })
            .collect()
    }

    fn retain_thumbnail_slots(
        &mut self,
        visible: &[(EntryId, bool)],
        page_cards: &[ClipboardSearchCard],
    ) {
        const MAX_RETAINED_THUMBS: usize = 48;
        self.slots.retain(|key, slot| {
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
        while self.slots.len() > MAX_RETAINED_THUMBS {
            let victim = self
                .slots
                .keys()
                .copied()
                .find(|key| !visible.contains(key));
            let Some(victim) = victim else {
                break;
            };
            self.slots.remove(&victim);
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Card dimensions in physical pixels at monitor DPI"
    )]
    fn resize(&mut self, scale: f64) {
        let size = ((210.0 * scale).ceil() as i32, (158.0 * scale).ceil() as i32);
        if self.size != size {
            self.slots.clear();
            self.size = size;
        }
    }

    fn sync(
        &mut self,
        (visible, cards): (Vec<(EntryId, bool)>, &[ClipboardSearchCard]),
        scale: f64,
        jobs: &crossbeam_channel::Sender<ThumbnailRequest>,
    ) {
        let size = self.size;
        self.retain_thumbnail_slots(&visible, cards);
        self.loading = false;
        for (id, personal) in visible {
            if let Some(slot) = self.slots.get(&(id, personal)) {
                self.loading |= slot.is_pending();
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
                    self.slots.insert((id, personal), ThumbSlot::Pending(slot));
                    self.loading = true;
                }
                Err(crossbeam_channel::TrySendError::Full(_)) => self.loading = true,
                Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                    crate::media::report(format_args!("Clipboard thumbnail worker stopped"));
                    break;
                }
            }
        }
    }

    fn poll(&mut self, now: f64, motion_mode: MotionMode) -> bool {
        let mut transitioned = false;
        let mut pending = false;
        let animate = now > 0.0 && motion_mode != MotionMode::Reduced;
        for slot in self.slots.values_mut() {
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
        self.loading = pending;
        transitioned
    }

    pub(super) fn fading(&self) -> bool {
        self.slots
            .values()
            .any(|slot| matches!(slot, ThumbSlot::Settled(_, fade) if fade.running))
    }

    pub(super) fn step(&mut self, now: f64) -> bool {
        let mut changed = false;
        for slot in self.slots.values_mut() {
            if let ThumbSlot::Settled(_, fade) = slot {
                changed |= fade.step(now);
            }
        }
        changed
    }
}

impl TrayIcons {
    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(super) fn refresh_loading(&mut self) {
        self.loading = self
            .source
            .values()
            .chain(self.file.values())
            .any(|slot| matches!(slot, IconSlot::Pending(_)));
    }

    fn visible_needs<'a>(
        cards: impl Iterator<Item = (&'a ClipboardSearchCard, f64)>,
        unlocked: bool,
        masks: &HashMap<EntryId, Mask>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let mut apps = Vec::new();
        let mut files = Vec::new();
        for (card, _) in cards {
            let entry = &card.entry;
            if entry.is_personal && !unlocked {
                continue;
            }
            let exe = entry.source_executable.trim();
            if !exe.is_empty() && resolve_entry_source_icon(entry).is_none() {
                apps.push(exe.to_owned());
            }
            if entry.kind == ClipboardKind::File && can_preview(entry, unlocked, masks) {
                let (path, ext) = file_icon_parts(card);
                if match_tray_icon_extension(ext).is_none() && (!path.is_empty() || !ext.is_empty())
                {
                    files.push((path.to_owned(), ext.to_owned()));
                }
            }
        }
        (apps, files)
    }

    #[cfg(test)]
    pub(crate) fn set_source_icon(&mut self, executable: &str, icon: Arc<RgbaImage>) {
        let mut fade = Tween::default();
        fade.retarget(1.0, 0.0, 0.0);
        let rev = NEXT_ICON_REV.fetch_add(1, Ordering::Relaxed);
        self.source.insert(
            executable.trim().to_ascii_lowercase(),
            IconSlot::Ready(icon, fade, rev),
        );
    }

    fn source_slot(&self, entry: &ClipboardEntry, unlocked: bool) -> Option<&IconSlot> {
        if (entry.is_personal && !unlocked) || resolve_entry_source_icon(entry).is_some() {
            return None;
        }
        self.source
            .get(&entry.source_executable.trim().to_ascii_lowercase())
    }

    fn file_slot(
        &self,
        card: &ClipboardSearchCard,
        unlocked: bool,
        masks: &HashMap<EntryId, Mask>,
    ) -> Option<&IconSlot> {
        if !can_preview(&card.entry, unlocked, masks) {
            return None;
        }
        let (path, ext) = file_icon_parts(card);
        self.file.get(&file_icon_key(path, ext))
    }

    fn sync(
        &mut self,
        apps: Vec<String>,
        files: Vec<(String, String)>,
        jobs: &crossbeam_channel::Sender<IconRequest>,
    ) {
        let mut loading = false;
        for exe in apps {
            let key = exe.to_ascii_lowercase();
            loading |= enqueue_icon(&mut self.source, key, jobs, |slot| IconRequest::App {
                path: exe,
                slot,
            });
        }
        for (file_path, extension) in files {
            let key = file_icon_key(&file_path, &extension);
            loading |= enqueue_icon(&mut self.file, key, jobs, |slot| IconRequest::File {
                file_path,
                extension,
                slot,
            });
        }
        self.loading = loading;
    }

    fn poll(&mut self, now: f64, reduced: bool) -> bool {
        let (app_changed, app_pending) = advance_icon_map(&mut self.source, now, reduced);
        let (file_changed, file_pending) = advance_icon_map(&mut self.file, now, reduced);
        self.loading = app_pending || file_pending;
        app_changed || file_changed
    }

    pub(super) fn fading(&self) -> bool {
        self.source
            .values()
            .chain(self.file.values())
            .any(|slot| matches!(slot, IconSlot::Ready(_, fade, _) if fade.running))
    }
}

impl Tray {
    pub fn sync_thumbnails(
        &mut self,
        scale: f64,
        jobs: &crossbeam_channel::Sender<ThumbnailRequest>,
    ) {
        self.thumbs.resize(scale);
        let visible =
            TrayThumbs::visible_images(self.visible_cards(), self.data.unlocked, &self.masks);
        self.thumbs
            .sync((visible, &self.data.page.cards), scale, jobs);
    }

    pub fn poll_thumbnails_at(&mut self, now: f64) -> bool {
        self.thumbs.poll(now, self.motion_mode)
    }

    pub fn sync_icons(&mut self, jobs: &crossbeam_channel::Sender<IconRequest>) {
        let (apps, files) =
            TrayIcons::visible_needs(self.visible_cards(), self.data.unlocked, &self.masks);
        self.icons.sync(apps, files, jobs);
    }

    pub fn poll_icons(&mut self, now: f64) -> bool {
        self.icons
            .poll(now, self.motion_mode == MotionMode::Reduced)
    }

    pub fn source_icon(&self, entry: &ClipboardEntry) -> Option<(&RgbaImage, f64)> {
        self.icons.source_slot(entry, self.data.unlocked)?.image()
    }

    pub fn source_icon_rev(&self, entry: &ClipboardEntry) -> u64 {
        self.icons
            .source_slot(entry, self.data.unlocked)
            .map_or(0, IconSlot::revision)
    }

    pub fn file_icon(&self, card: &ClipboardSearchCard) -> Option<(&RgbaImage, f64)> {
        self.icons
            .file_slot(card, self.data.unlocked, &self.masks)?
            .image()
    }

    pub fn file_icon_rev(&self, card: &ClipboardSearchCard) -> u64 {
        self.icons
            .file_slot(card, self.data.unlocked, &self.masks)
            .map_or(0, IconSlot::revision)
    }

    pub fn thumbnail(&self, entry: &vnotch_core::clipboard::ClipboardEntry) -> Option<&Thumbnail> {
        if !can_preview(entry, self.data.unlocked, &self.masks) {
            return None;
        }
        self.thumbs.get(entry)
    }
}

fn can_preview(entry: &ClipboardEntry, unlocked: bool, masks: &HashMap<EntryId, Mask>) -> bool {
    (!entry.is_sensitive || masks.get(&entry.id).is_some_and(Mask::revealed))
        && (!entry.is_personal || unlocked)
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
