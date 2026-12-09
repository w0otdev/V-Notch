//! Bounded 256-slot case-insensitive LRU + negative-TTL icon cache and safe `.msc` XML filter.

use super::rules::compute_file_icon_evict_count;

/// Maximum number of slots managed by [`IconSlotCache`].
pub const MAX_ICON_CACHE_SLOTS: usize = 256;
/// Negative-lookup cache TTL in milliseconds (`15_000 ms`).
pub const NEGATIVE_ICON_TTL_MS: i64 = 15_000;

#[derive(Debug, Clone)]
struct SlotEntry {
    key: String,
    has_icon: bool,
    last_access: u64,
    negative_until_ms: i64,
}

/// Pure safe 256-slot LRU & negative-miss cache backing `FileIconProvider`'s flat `ImageSource?[256]` array.
#[derive(Debug)]
pub struct IconSlotCache {
    slots: Vec<Option<SlotEntry>>,
    access_seq: u64,
}

impl Default for IconSlotCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IconSlotCache {
    /// Creates an empty 256-slot icon cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            slots: vec![None; MAX_ICON_CACHE_SLOTS],
            access_seq: 0,
        }
    }

    /// Normalizes `(kind, raw)` into a lowercase canonical lookup key (`0=File, 1=AppSmall, 2=AppLarge, 3=ExtSmall, 4=ExtLarge`).
    #[must_use]
    pub fn build_key(kind: u32, raw: &str) -> Option<String> {
        let lower = raw.to_lowercase();
        match kind {
            0 if !raw.is_empty() => Some(lower),
            1 if !raw.is_empty() => Some(format!("app:s:{lower}")),
            2 if !raw.is_empty() => Some(format!("app:l:{lower}")),
            3 | 4 => {
                let trimmed = lower.trim().trim_start_matches('.');
                if trimmed.is_empty() {
                    None
                } else {
                    let prefix = if kind == 3 { "ext:s:." } else { "ext:l:." };
                    Some(format!("{prefix}{trimmed}"))
                }
            }
            _ => None,
        }
    }

    /// Looks up `(kind, raw)`: returns `0..=255` on positive hit, `-2` on active negative hit, or `-1` on miss.
    pub fn lookup(&mut self, kind: u32, raw: &str, now_tick_ms: i64) -> i32 {
        let Some(key) = Self::build_key(kind, raw) else {
            return -2;
        };
        let Some(idx) = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|e| e.key == key))
        else {
            return -1;
        };
        let is_pos = self.slots[idx].as_ref().is_some_and(|e| e.has_icon);
        if is_pos {
            self.access_seq = self.access_seq.wrapping_add(1);
            if let Some(entry) = &mut self.slots[idx] {
                entry.last_access = self.access_seq;
            }
            return i32::try_from(idx).unwrap_or(-1);
        }
        let valid_neg = self.slots[idx]
            .as_ref()
            .is_some_and(|e| now_tick_ms < e.negative_until_ms);
        if valid_neg {
            return -2;
        }
        self.slots[idx] = None;
        -1
    }

    /// Stores a positive icon entry, returning assigned slot `0..=255`.
    pub fn store_positive(&mut self, kind: u32, raw: &str, now_tick_ms: i64) -> i32 {
        self.store_entry((kind, true), raw, now_tick_ms)
    }

    /// Stores a negative-miss entry with 15s TTL, returning assigned slot `0..=255`.
    pub fn store_negative(&mut self, kind: u32, raw: &str, now_tick_ms: i64) -> i32 {
        self.store_entry((kind, false), raw, now_tick_ms)
    }

    fn store_entry(&mut self, kind_and_pos: (u32, bool), raw: &str, now_tick_ms: i64) -> i32 {
        let (kind, has_icon) = kind_and_pos;
        let Some(key) = Self::build_key(kind, raw) else {
            return -1;
        };
        let neg = (!has_icon).then(|| now_tick_ms.saturating_add(NEGATIVE_ICON_TTL_MS));
        if let Some(existing) = self
            .slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|e| e.key == key))
        {
            self.write_slot(existing, key, neg);
            return i32::try_from(existing).unwrap_or(-1);
        }
        let occupied = self.occupied_count();
        let max_i32 = i32::try_from(MAX_ICON_CACHE_SLOTS).unwrap_or(256);
        let occ_i32 = i32::try_from(occupied).unwrap_or(max_i32);
        if occupied >= MAX_ICON_CACHE_SLOTS {
            let remove = usize::try_from(compute_file_icon_evict_count(occ_i32, max_i32).max(1))
                .unwrap_or(1);
            self.evict_n(remove, now_tick_ms);
        }
        let free_idx = self.slots.iter().position(Option::is_none).unwrap_or(0);
        self.write_slot(free_idx, key, neg);
        i32::try_from(free_idx).unwrap_or(-1)
    }

    /// Invalidates `File`, `AppSmall`, and `AppLarge` keys for `raw_path`, returning up to 3 cleared slot indices (`-1` if unused).
    pub fn invalidate_file(&mut self, raw_path: &str) -> [i32; 3] {
        let mut cleared = [-1; 3];
        for (out_i, kind) in [0_u32, 1, 2].into_iter().enumerate() {
            if let Some(key) = Self::build_key(kind, raw_path)
                && let Some(idx) = self
                    .slots
                    .iter()
                    .position(|s| s.as_ref().is_some_and(|e| e.key == key))
            {
                self.slots[idx] = None;
                cleared[out_i] = i32::try_from(idx).unwrap_or(-1);
            }
        }
        cleared
    }

    /// Trims the cache down to `max_entries` (`0` clears all) and returns the 256-bit mask of live positive slots.
    pub fn trim(&mut self, max_entries: usize, now_tick_ms: i64) -> [u64; 4] {
        if max_entries == 0 {
            self.slots.fill(None);
            return [0; 4];
        }
        let current = self.occupied_count();
        if current > max_entries {
            self.evict_n(current - max_entries, now_tick_ms);
        }
        self.positive_slot_mask()
    }

    fn occupied_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    fn write_slot(&mut self, idx: usize, key: String, negative_until_ms: Option<i64>) {
        self.access_seq = self.access_seq.wrapping_add(1);
        self.slots[idx] = Some(SlotEntry {
            key,
            has_icon: negative_until_ms.is_none(),
            last_access: self.access_seq,
            negative_until_ms: negative_until_ms.unwrap_or(0),
        });
    }

    fn evict_n(&mut self, remove_count: usize, now_tick_ms: i64) {
        let mut ranked: Vec<(i128, usize)> = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                let e = slot.as_ref()?;
                let expired = !e.has_icon && now_tick_ms >= e.negative_until_ms;
                let score = if expired {
                    i128::MIN
                } else {
                    i128::from(e.last_access)
                };
                Some((score, idx))
            })
            .collect();
        ranked.sort_unstable_by_key(|&(score, _)| score);
        for &(_, idx) in ranked.iter().take(remove_count) {
            self.slots[idx] = None;
        }
    }

    fn positive_slot_mask(&self) -> [u64; 4] {
        let mut mask = [0_u64; 4];
        for (idx, slot) in self.slots.iter().enumerate() {
            if slot.as_ref().is_some_and(|e| e.has_icon) {
                mask[idx / 64] |= 1_u64 << (idx % 64);
            }
        }
        mask
    }
}

/// Returns `true` when `.msc` XML text contains no prohibited DTD/entity declarations and has basic tag structure.
#[must_use]
pub fn is_safe_msc_xml_text(xml: &str) -> bool {
    let trimmed = xml.trim();
    if trimmed.is_empty() || !trimmed.contains('<') || !trimmed.contains('>') {
        return false;
    }
    let upper = trimmed.to_ascii_uppercase();
    !upper.contains("<!DOCTYPE") && !upper.contains("<!ENTITY")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_cache_handles_positive_negative_invalidate_and_trim() {
        let mut c = IconSlotCache::new();
        assert_eq!(c.lookup(1, "C:\\App.exe", 100), -1);
        let s = c.store_positive(1, "C:\\App.exe", 100);
        assert!(s >= 0);
        assert_eq!(c.lookup(1, "c:\\app.exe", 120), s);
        let cleared = c.invalidate_file("C:\\APP.EXE");
        assert!(cleared.contains(&s));
        assert_eq!(c.lookup(1, "C:\\App.exe", 130), -1);
        let _ = c.store_negative(1, "C:\\Missing.exe", 200);
        assert_eq!(c.lookup(1, "C:\\Missing.exe", 1_000), -2);
        assert_eq!(c.lookup(1, "C:\\Missing.exe", 20_000), -1);
    }

    #[test]
    fn safe_msc_xml_rejects_dtd_and_entities() {
        assert!(is_safe_msc_xml_text(
            "<Console><Icon Index=\"0\" File=\"mmc.exe\" /></Console>"
        ));
        assert!(!is_safe_msc_xml_text(
            "<!DOCTYPE foo [<!ENTITY xxe \"bad\">]><Console />"
        ));
    }
}
