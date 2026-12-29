//! WinRT `MediaFrameSourceGroup` enumeration and MTA apartment RAII guard.

use serde::Serialize;
use vnotch_core::VnCoreError;
use windows::Media::Capture::Frames::{MediaFrameSourceGroup, MediaFrameSourceKind};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

/// Serializable webcam device descriptor matching `SettingsWindow.Camera.cs` (`id`, `name`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WebcamDeviceInfo {
    /// WinRT `MediaFrameSourceGroup::Id` device interface string.
    pub id: String,
    /// Human-readable `MediaFrameSourceGroup::DisplayName`.
    pub name: String,
}

/// RAII guard initializing WinRT MTA on the current thread and uninitializing on drop if owned.
pub(crate) struct WinRtMtaGuard {
    should_uninit: bool,
}

impl WinRtMtaGuard {
    // Async tasks migrate. Each polling thread owns exactly one matching uninitialize.
    pub(crate) fn ensure_thread() -> Result<(), VnCoreError> {
        thread_local! {
            static MTA: std::cell::OnceCell<WinRtMtaGuard> = const { std::cell::OnceCell::new() };
        }
        MTA.with(|guard| {
            if guard.get().is_none() {
                let _ = guard.set(Self::enter()?);
            }
            Ok(())
        })
    }

    pub(crate) fn enter() -> Result<Self, VnCoreError> {
        // SAFETY: `RoInitialize(RO_INIT_MULTITHREADED)` initializes WinRT for the calling thread.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self {
                should_uninit: true,
            }),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self {
                should_uninit: false,
            }),
            Err(err) => Err(VnCoreError::Failure(format!(
                "RoInitialize failed: 0x{:08X}",
                err.code().0
            ))),
        }
    }
}

impl Drop for WinRtMtaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired with `RoInitialize` success on this thread.
            unsafe { RoUninitialize() };
        }
    }
}

/// Enumerates all WinRT `Color` video capture `MediaFrameSourceGroup` entries.
///
/// # Errors
/// Returns `VnCoreError::Failure` if WinRT initialization or device enumeration fails.
pub fn enumerate_color_devices() -> Result<Vec<WebcamDeviceInfo>, VnCoreError> {
    let _guard = WinRtMtaGuard::enter()?;
    let op = MediaFrameSourceGroup::FindAllAsync()
        .map_err(|e| VnCoreError::Failure(format!("MediaFrameSourceGroup::FindAllAsync: {e}")))?;
    let groups = op
        .join()
        .map_err(|e| VnCoreError::Failure(format!("FindAllAsync::join: {e}")))?;
    let mut out = Vec::new();
    for group in groups {
        let Ok(infos) = group.SourceInfos() else {
            continue;
        };
        let has_color = infos.into_iter().any(|info| {
            info.SourceKind()
                .is_ok_and(|k| k == MediaFrameSourceKind::Color)
        });
        if !has_color {
            continue;
        }
        let id = group
            .Id()
            .map_err(|e| VnCoreError::Failure(format!("MediaFrameSourceGroup::Id: {e}")))?
            .to_string_lossy();
        let name = group
            .DisplayName()
            .map_err(|e| VnCoreError::Failure(format!("MediaFrameSourceGroup::DisplayName: {e}")))?
            .to_string_lossy();
        out.push(WebcamDeviceInfo { id, name });
    }
    Ok(out)
}

/// Enumerates color webcam devices and encodes them as a JSON array `[{"id":"...","name":"..."}]`.
///
/// # Errors
/// Returns `VnCoreError::Failure` on WinRT enumeration or JSON serialization failure.
pub fn enumerate_devices_json() -> Result<String, VnCoreError> {
    let devices = enumerate_color_devices()?;
    serde_json::to_string(&devices)
        .map_err(|e| VnCoreError::Failure(format!("device json serialize: {e}")))
}
