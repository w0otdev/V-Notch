//! Native WASAPI per-application volume router replacing C# `MediaSessionVolumeService`.

use std::ptr;

use parking_lot::Mutex;
use vnotch_core::media::session::{
    MediaVolumeMatchState, VOLUME_LEASE_TTL_MS, VolumeCandidateSession,
};
use windows::Win32::Media::Audio::{IAudioSessionControl2, ISimpleAudioVolume};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::sys::m07::ComMtaGuard;
use crate::sys::m07::mixer_sessions::{CapturedSession, build_session_list};

use super::resolve_source_process_ids;

struct CachedVolumeLease {
    volume: ISimpleAudioVolume,
    control: IAudioSessionControl2,
    source_app_id: String,
    opened_at_ms: u64,
}

// SAFETY: CoreAudio MTA COM proxies are accessed under `ComMtaGuard` + `Mutex`.
unsafe impl Send for CachedVolumeLease {}

#[derive(Default)]
struct VolumeRouterInner {
    matcher: MediaVolumeMatchState,
    cached_lease: Option<CachedVolumeLease>,
}

/// Thread-safe host behind `MediaVolumeHandle` (`vn_media_volume_*`).
#[derive(Default)]
pub struct MediaSessionVolumeHost {
    inner: Mutex<VolumeRouterInner>,
}

impl MediaSessionVolumeHost {
    /// Creates a new native media session volume router.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Invalidates any cached `ISimpleAudioVolume` write lease.
    pub fn invalidate_cache(&self) {
        self.inner.lock().cached_lease = None;
    }

    /// Reads `(clamped_volume, is_muted)` for the best matching session of `source_app_id`.
    #[must_use]
    pub fn try_get_volume(
        &self,
        source_app_id: &str,
        override_pids: &[u32],
    ) -> Option<(f32, bool)> {
        if source_app_id.trim().is_empty() {
            return None;
        }
        let _com = ComMtaGuard::enter();
        let snap = build_session_list(true).ok()?;
        if snap.sessions.is_empty() {
            return None;
        }
        let pids = self.resolve_pids(source_app_id, override_pids);
        let idx = self.select_session(&snap.sessions, source_app_id, &pids)?;
        snap.sessions[idx].read_volume_and_mute()
    }

    /// Writes `volume` (`[0.0, 1.0]`, unmuting when `> 0.001`) using the 3s active lease cache.
    #[must_use]
    pub fn try_set_volume(
        &self,
        source_app_id: &str,
        volume: f32,
        override_pids: &[u32],
    ) -> Option<(f32, bool)> {
        if source_app_id.trim().is_empty() {
            return None;
        }
        let target = MediaVolumeMatchState::clamp_volume(volume);
        let _com = ComMtaGuard::enter();
        let now_ms = tick_ms();
        if let Some(res) = self.try_write_cached_lease(source_app_id, target, now_ms) {
            return Some(res);
        }
        let snap = build_session_list(true).ok()?;
        if snap.sessions.is_empty() {
            return None;
        }
        let pids = self.resolve_pids(source_app_id, override_pids);
        let idx = self.select_session(&snap.sessions, source_app_id, &pids)?;
        self.write_and_cache_session(&snap.sessions[idx], source_app_id, (target, now_ms))
    }

    /// Invalidates the write cache and toggles mute on the best matching session.
    #[must_use]
    pub fn try_toggle_mute(
        &self,
        source_app_id: &str,
        override_pids: &[u32],
    ) -> Option<(f32, bool)> {
        self.invalidate_cache();
        if source_app_id.trim().is_empty() {
            return None;
        }
        let _com = ComMtaGuard::enter();
        let snap = build_session_list(true).ok()?;
        if snap.sessions.is_empty() {
            return None;
        }
        let pids = self.resolve_pids(source_app_id, override_pids);
        let idx = self.select_session(&snap.sessions, source_app_id, &pids)?;
        let (vol_com, _) = snap.sessions[idx].clone_volume_and_control()?;
        toggle_com_mute(&vol_com)
    }

    fn try_write_cached_lease(
        &self,
        source_app_id: &str,
        target: f32,
        now_ms: u64,
    ) -> Option<(f32, bool)> {
        let mut guard = self.inner.lock();
        let lease = guard.cached_lease.as_ref()?;
        if !is_control_active(&lease.control) {
            guard.cached_lease = None;
            guard.matcher.invalidate_pid_cache();
            return None;
        }
        if !lease.source_app_id.eq_ignore_ascii_case(source_app_id)
            || now_ms.saturating_sub(lease.opened_at_ms) >= VOLUME_LEASE_TTL_MS
        {
            guard.cached_lease = None;
            return None;
        }
        if let Some(res) = write_com_volume(&lease.volume, target) {
            Some(res)
        } else {
            guard.cached_lease = None;
            None
        }
    }

    fn write_and_cache_session(
        &self,
        sess: &CapturedSession,
        source_app_id: &str,
        target_and_now: (f32, u64),
    ) -> Option<(f32, bool)> {
        let (vol_com, ctrl_com) = sess.clone_volume_and_control()?;
        let res = write_com_volume(&vol_com, target_and_now.0)?;
        let mut guard = self.inner.lock();
        guard.cached_lease = Some(CachedVolumeLease {
            volume: vol_com,
            control: ctrl_com,
            source_app_id: source_app_id.to_owned(),
            opened_at_ms: target_and_now.1,
        });
        Some(res)
    }

    fn resolve_pids(&self, source_app_id: &str, override_pids: &[u32]) -> Vec<u32> {
        if !override_pids.is_empty() {
            return override_pids.to_vec();
        }
        let now_ms = tick_ms();
        let version = {
            let guard = self.inner.lock();
            if let Some(cached) = guard.matcher.cached_pids(source_app_id, now_ms) {
                return cached.to_vec();
            }
            guard.matcher.pid_cache_version()
        };
        let resolved = resolve_source_process_ids(source_app_id);
        let store_ms = tick_ms();
        self.inner
            .lock()
            .matcher
            .store_pids((version, store_ms), source_app_id, &resolved);
        resolved
    }

    fn select_session(
        &self,
        sessions: &[CapturedSession],
        source_app_id: &str,
        pids: &[u32],
    ) -> Option<usize> {
        let cands: Vec<VolumeCandidateSession<'_>> = sessions
            .iter()
            .map(|s| VolumeCandidateSession {
                pid: s.process_id,
                state: s.state,
                is_system_sounds: s.is_system_sounds,
                peak: s.read_peak_safe(),
                display_name: &s.display_name,
                session_id: &s.identifier,
                instance_id: &s.instance_identifier,
            })
            .collect();
        self.inner
            .lock()
            .matcher
            .select_best_index(&cands, source_app_id, pids)
    }
}

fn tick_ms() -> u64 {
    // SAFETY: `GetTickCount64` has no preconditions and never fails.
    unsafe { GetTickCount64() }
}

fn is_control_active(ctrl: &IAudioSessionControl2) -> bool {
    // SAFETY: Valid COM `GetState` query (`1 == AudioSessionStateActive`).
    unsafe { ctrl.GetState() }.is_ok_and(|s| s.0 == 1)
}

fn write_com_volume(vol: &ISimpleAudioVolume, target: f32) -> Option<(f32, bool)> {
    // SAFETY: Valid COM `SetMasterVolume` call under MTA scope.
    unsafe { vol.SetMasterVolume(target, ptr::null()) }.ok()?;
    // SAFETY: Valid COM `GetMute` query under MTA scope.
    let mut muted = unsafe { vol.GetMute() }.ok()?.as_bool();
    if MediaVolumeMatchState::should_unmute_on_write(target, muted) {
        // SAFETY: Valid COM `SetMute` call under MTA scope.
        unsafe { vol.SetMute(false, ptr::null()) }.ok()?;
        muted = false;
    }
    Some((target, muted))
}

fn toggle_com_mute(vol: &ISimpleAudioVolume) -> Option<(f32, bool)> {
    // SAFETY: Valid COM `GetMute` and `GetMasterVolume` calls under MTA scope.
    let cur_muted = unsafe { vol.GetMute() }.ok()?.as_bool();
    let next_muted = !cur_muted;
    // SAFETY: Valid COM `SetMute` call under MTA scope.
    unsafe { vol.SetMute(next_muted, ptr::null()) }.ok()?;
    // SAFETY: Valid COM `GetMasterVolume` call under MTA scope.
    let cur_vol = unsafe { vol.GetMasterVolume() }.unwrap_or(0.0);
    Some((MediaVolumeMatchState::clamp_volume(cur_vol), next_muted))
}
