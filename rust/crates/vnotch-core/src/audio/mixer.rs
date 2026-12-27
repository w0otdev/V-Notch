//! Audio mixer snapshot structure keys, session deduplication/sorting, and bounded metadata cache.

use std::borrow::Borrow;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::audio::dsp::clamp_volume_scalar;

/// Maximum number of entries retained in [`SessionMetadataCache`].
pub const MAX_METADATA_CACHE_SIZE: usize = 128;

/// Serializable audio endpoint metadata for Postcard / JSON snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    /// `CoreAudio` endpoint device ID string.
    pub id: String,
    /// Human-readable device friendly name.
    pub friendly_name: String,
    /// Whether this endpoint is the current default multimedia endpoint for its flow.
    pub is_default: bool,
}

/// Serializable audio session metadata for Postcard / JSON snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioSessionInfo {
    /// Process ID (`0` when `is_system_sounds` is true).
    pub process_id: u32,
    /// Display name resolved from version description, exe stem, or non-indirect fallback.
    pub display_name: String,
    /// Optional executable full path when available.
    pub exe_path: Option<String>,
    /// Raw `CoreAudio` display name / identifier string.
    pub raw_identifier: String,
    /// Scalar volume in `[0.0, 1.0]`.
    pub volume: f32,
    /// Whether the session is muted.
    pub is_muted: bool,
    /// Whether this entry represents Windows System Sounds.
    pub is_system_sounds: bool,
}

/// Full audio mixer snapshot matching C# `AudioMixerSnapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioMixerSnapshot {
    /// Active output (render) endpoints.
    pub output: Vec<AudioDeviceInfo>,
    /// Active input (capture) endpoints.
    pub input: Vec<AudioDeviceInfo>,
    /// Active/inactive audio sessions.
    pub sessions: Vec<AudioSessionInfo>,
    /// Master render volume scalar in `[0.0, 1.0]`.
    pub master: f32,
    /// Default capture endpoint volume scalar in `[0.0, 1.0]`.
    pub capture: f32,
}

impl Default for AudioMixerSnapshot {
    fn default() -> Self {
        Self {
            output: Vec::new(),
            input: Vec::new(),
            sessions: Vec::new(),
            master: 0.5,
            capture: 0.5,
        }
    }
}

impl AudioMixerSnapshot {
    fn collect_app_pids(
        &self,
        stack_pids: &mut [u32; 32],
        heap_pids: &mut Vec<u32>,
    ) -> Option<usize> {
        let mut stack_len = 0usize;
        let mut overflowed = false;
        for s in &self.sessions {
            if s.is_system_sounds {
                continue;
            }
            if overflowed {
                heap_pids.push(s.process_id);
            } else if stack_len < stack_pids.len() {
                stack_pids[stack_len] = s.process_id;
                stack_len += 1;
            } else {
                heap_pids.reserve(self.sessions.len());
                heap_pids.extend_from_slice(stack_pids);
                heap_pids.push(s.process_id);
                overflowed = true;
            }
        }
        (!overflowed).then_some(stack_len)
    }

    /// Computes the canonical structural key (`"{sorted_pids}|{out_id}|{in_id}|{out_cnt}|{in_cnt}"`).
    #[must_use]
    pub fn structure_key(&self) -> String {
        let mut stack_pids = [0u32; 32];
        let mut heap_pids: Vec<u32> = Vec::new();
        let pids: &mut [u32] = match self.collect_app_pids(&mut stack_pids, &mut heap_pids) {
            Some(len) => &mut stack_pids[..len],
            None => &mut heap_pids,
        };
        pids.sort_unstable();

        let output_id = Self::find_default_device(&self.output).map_or("", |d| d.id.as_str());
        let input_id = Self::find_default_device(&self.input).map_or("", |d| d.id.as_str());
        let mut out = String::with_capacity(pids.len() * 6 + output_id.len() + input_id.len() + 16);
        for (idx, &pid) in pids.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let _ = write!(out, "{pid}");
        }
        let _ = write!(
            out,
            "|{output_id}|{input_id}|{}|{}",
            self.output.len(),
            self.input.len()
        );
        out
    }

    fn find_default_device(devices: &[AudioDeviceInfo]) -> Option<&AudioDeviceInfo> {
        devices.iter().find(|d| d.is_default)
    }
}

/// Cached process display name and optional executable path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedSessionMetadata {
    /// Process start timestamp (`FILETIME` 64-bit) when cached from OS handle (`0` if synthetic).
    pub started_at: u64,
    /// Resolved application display name.
    pub display_name: String,
    /// Full executable path if resolved.
    pub exe_path: Option<String>,
}

trait MetadataKey {
    fn pid(&self) -> u32;
    fn raw(&self) -> &str;
}

impl PartialEq for dyn MetadataKey + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.pid() == other.pid() && self.raw() == other.raw()
    }
}

impl Eq for dyn MetadataKey + '_ {}

impl Hash for dyn MetadataKey + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pid().hash(state);
        self.raw().hash(state);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OwnedMetadataKey(u32, Arc<str>);

impl Hash for OwnedMetadataKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
        self.1.as_ref().hash(state);
    }
}

impl MetadataKey for OwnedMetadataKey {
    fn pid(&self) -> u32 {
        self.0
    }

    fn raw(&self) -> &str {
        &self.1
    }
}

impl<'a> Borrow<dyn MetadataKey + 'a> for OwnedMetadataKey {
    fn borrow(&self) -> &(dyn MetadataKey + 'a) {
        self
    }
}

struct LookupMetadataKey<'a>(u32, &'a str);

impl MetadataKey for LookupMetadataKey<'_> {
    fn pid(&self) -> u32 {
        self.0
    }

    fn raw(&self) -> &str {
        self.1
    }
}

/// Bounded 128-entry FIFO session metadata cache keyed by `(pid, raw_identifier)`.
#[derive(Debug, Default)]
pub struct SessionMetadataCache {
    order: VecDeque<OwnedMetadataKey>,
    entries: HashMap<OwnedMetadataKey, CachedSessionMetadata>,
}

impl SessionMetadataCache {
    /// Creates an empty 128-entry bounded metadata cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of currently cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up cached metadata matching `pid`, `raw_identifier`, and `started_at`.
    #[must_use]
    pub fn get(
        &self,
        pid: u32,
        raw_identifier: &str,
        started_at: u64,
    ) -> Option<&CachedSessionMetadata> {
        let lookup = LookupMetadataKey(pid, raw_identifier);
        let entry = self.entries.get(&lookup as &dyn MetadataKey)?;
        if started_at != 0 && entry.started_at != started_at {
            return None;
        }
        Some(entry)
    }

    /// Inserts or refreshes metadata, evicting the oldest entry if `128` entries are reached.
    pub fn insert(&mut self, pid: u32, raw_identifier: String, meta: CachedSessionMetadata) {
        let lookup = LookupMetadataKey(pid, &raw_identifier);
        if let Some(existing) = self.entries.get_mut(&lookup as &dyn MetadataKey) {
            *existing = meta;
            return;
        }
        while self.entries.len() >= MAX_METADATA_CACHE_SIZE {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        let key = OwnedMetadataKey(pid, Arc::from(raw_identifier));
        self.order.push_back(key.clone());
        self.entries.insert(key, meta);
    }

    /// Prunes entries whose `pid` is absent from `active_pids`.
    pub fn prune(&mut self, active_pids: &[u32]) {
        if self.entries.is_empty() {
            return;
        }
        if active_pids.is_empty() {
            self.entries.clear();
            self.order.clear();
            return;
        }
        self.entries
            .retain(|OwnedMetadataKey(pid, _), _| active_pids.contains(pid));
        self.order.retain(|key| self.entries.contains_key(key));
    }
}

/// Raw enumerated session record before deduplication and sorting.
#[derive(Debug, Clone, PartialEq)]
pub struct RawSessionRecord {
    /// `CoreAudio` process ID.
    pub process_id: u32,
    /// `AudioSessionState` (`0=Inactive`, `1=Active`, `2=Expired`).
    pub state: i32,
    /// True if this is the system sounds session.
    pub is_system_sounds: bool,
    /// Session volume scalar.
    pub volume: f32,
    /// Session mute flag.
    pub is_muted: bool,
    /// Resolved display name.
    pub display_name: String,
    /// Optional executable path.
    pub exe_path: Option<String>,
    /// Raw `CoreAudio` display name / identifier.
    pub raw_identifier: String,
}

/// Deduplicates sessions by PID (`O(S)` via hash map, preferring active) and sorts canonically.
///
/// System sounds (`is_system_sounds == true`) always sort first, followed by ascending `process_id`.
#[must_use]
pub fn build_snapshot_sessions(records: Vec<RawSessionRecord>) -> Vec<AudioSessionInfo> {
    let mut index_by_pid: HashMap<u32, usize> = HashMap::with_capacity(records.len());
    let mut active_flags: Vec<bool> = Vec::with_capacity(records.len());
    let mut out: Vec<AudioSessionInfo> = Vec::with_capacity(records.len());

    for rec in records {
        upsert_session_record(rec, &mut index_by_pid, &mut active_flags, &mut out);
    }

    out.sort_by(|a, b| {
        b.is_system_sounds
            .cmp(&a.is_system_sounds)
            .then_with(|| a.process_id.cmp(&b.process_id))
    });
    out
}

fn upsert_session_record(
    rec: RawSessionRecord,
    index_by_pid: &mut HashMap<u32, usize>,
    active_flags: &mut Vec<bool>,
    out: &mut Vec<AudioSessionInfo>,
) {
    if rec.state == 2 {
        return;
    }
    let pid = if rec.is_system_sounds {
        0
    } else {
        rec.process_id
    };
    let is_active = rec.state == 1;
    if let Some(&existing_idx) = index_by_pid.get(&pid) {
        if !active_flags[existing_idx] && is_active {
            out[existing_idx].volume = clamp_volume_scalar(rec.volume);
            out[existing_idx].is_muted = rec.is_muted;
            active_flags[existing_idx] = true;
        }
        return;
    }
    if rec.display_name.is_empty() {
        return;
    }
    index_by_pid.insert(pid, out.len());
    active_flags.push(is_active);
    out.push(AudioSessionInfo {
        process_id: pid,
        display_name: rec.display_name,
        exe_path: rec.exe_path,
        raw_identifier: rec.raw_identifier,
        volume: clamp_volume_scalar(rec.volume),
        is_muted: rec.is_muted,
        is_system_sounds: rec.is_system_sounds,
    });
}

/// Extracts the filename stem (without extension) from a Windows path.
#[must_use]
pub fn extract_exe_stem(exe_path: &str) -> &str {
    let file_part = exe_path.rsplit(['\\', '/']).next().unwrap_or(exe_path);
    match file_part.rsplit_once('.') {
        Some((stem, _)) => stem,
        None => file_part,
    }
}

/// Resolves fallback display name, suppressing `@...` indirect Windows resource strings.
#[must_use]
pub fn resolve_fallback_name<'a>(resolved: &'a str, raw_fallback: &'a str) -> &'a str {
    if !resolved.is_empty() {
        return resolved;
    }
    if !raw_fallback.is_empty() && !raw_fallback.starts_with('@') {
        return raw_fallback;
    }
    ""
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn metadata_cache_bounds_at_128_and_prunes() {
        let mut cache = SessionMetadataCache::new();
        for i in 1..=130_u32 {
            cache.insert(
                i,
                format!("raw-{i}"),
                CachedSessionMetadata {
                    started_at: u64::from(i),
                    display_name: format!("App-{i}"),
                    exe_path: None,
                },
            );
        }
        assert_eq!(cache.len(), 128);
        assert!(cache.get(1, "raw-1", 1).is_none());
        assert!(cache.get(2, "raw-2", 2).is_none());
        assert!(cache.get(3, "raw-3", 3).is_some());

        cache.prune(&[129, 130]);
        assert_eq!(cache.len(), 2);
        cache.prune(&[]);
        assert!(cache.is_empty());
    }

    fn make_raw_record(pid: u32, state: i32, is_system_sounds: bool, vol: f32) -> RawSessionRecord {
        RawSessionRecord {
            process_id: pid,
            state,
            is_system_sounds,
            volume: vol,
            is_muted: state == 0,
            display_name: if is_system_sounds {
                "System Sounds".to_owned()
            } else {
                format!("App-{pid}")
            },
            exe_path: None,
            raw_identifier: String::new(),
        }
    }

    #[test]
    fn dedup_prefers_active_and_sorts_system_sounds_first() {
        let sessions = build_snapshot_sessions(vec![
            make_raw_record(400, 0, false, 0.2),
            make_raw_record(400, 1, false, 0.75),
            make_raw_record(123, 1, true, 0.5),
        ]);
        assert_eq!(sessions.len(), 2);
        assert!(sessions[0].is_system_sounds);
        assert_eq!(sessions[0].process_id, 0);
        assert_eq!(sessions[1].process_id, 400);
        assert!((sessions[1].volume - 0.75).abs() < f32::EPSILON);
    }

    #[test]
    fn fallback_suppresses_indirect_resource_strings() {
        assert_eq!(
            resolve_fallback_name("", "@%SystemRoot%\\System32\\AudioSes.dll,-100"),
            ""
        );
        assert_eq!(resolve_fallback_name("", "CustomApp"), "CustomApp");
        assert_eq!(
            extract_exe_stem(r"C:\Program Files\App\player.exe"),
            "player"
        );
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn snapshot_structure_key_orders_non_system_pids(
            pids in prop::collection::vec(1u32..50_000, 0..32)
        ) {
            let sessions = pids.iter().map(|&pid| AudioSessionInfo {
                process_id: pid,
                display_name: "app".to_owned(),
                exe_path: None,
                raw_identifier: String::new(),
                volume: 0.5,
                is_muted: false,
                is_system_sounds: false,
            }).collect();
            let snap = AudioMixerSnapshot { sessions, ..AudioMixerSnapshot::default() };
            let key = snap.structure_key();
            let prefix = key.split('|').next().unwrap_or("");
            if !prefix.is_empty() {
                let parsed: Vec<u32> = prefix.split(',').map(|s| s.parse::<u32>().unwrap()).collect();
                let mut expected = pids;
                expected.sort_unstable();
                prop_assert_eq!(parsed, expected);
            }
        }
    }
}
