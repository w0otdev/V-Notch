//! Per-window WGC capture cache (`WindowBackdropCapture.h`) shared by CPU and GPU backdrop paths.

use core::sync::atomic::{AtomicI32, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess,
    GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, E_ACCESSDENIED, HANDLE, HMODULE, HWND,
    RECT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, SetEvent};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
use windows::core::{HRESULT, HSTRING, Interface};

const FRAME_POOL_BUFFERS: i32 = 2;
const E_PENDING_HR: HRESULT = HRESULT(-2_147_483_638i32);

/// Target window handle monitored by `vn_backdrop_freshness_debug`.
pub static DEBUG_TARGET: AtomicIsize = AtomicIsize::new(0);
/// Diagnostic telemetry counters updated during backdrop compositing.
pub static DEBUG_INFO: [AtomicI32; 28] = [const { AtomicI32::new(0) }; 28];

/// Ensures the calling thread has joined the WinRT/COM multithreaded apartment once.
pub fn ensure_mta() {
    if cfg!(miri) {
        return;
    }
    thread_local! {
        static INIT_RESULT: i32 = {
            // SAFETY: initializes WinRT MTA once per thread; RPC_E_CHANGED_MODE or S_FALSE are benign.
            unsafe { RoInitialize(RO_INIT_MULTITHREADED).err().map_or(0, |e| e.code().0) }
        };
    }
    INIT_RESULT.with(|_| {});
}

static BORDERLESS_RESULT: OnceLock<i32> = OnceLock::new();

pub(super) fn borderless_capture_unavailable() -> bool {
    BORDERLESS_RESULT
        .get()
        .is_some_and(|&hr| !borderless_hresult_allows_capture(hr))
}

/// Requests `Borderless` `GraphicsCapture` capability once per process; returns cached `HRESULT`.
pub fn request_borderless_once() -> HRESULT {
    let code = *BORDERLESS_RESULT.get_or_init(|| {
        if cfg!(miri) {
            return 1;
        }
        ensure_mta();
        let cls = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
        let prop = HSTRING::from("IsBorderRequired");
        if !ApiInformation::IsPropertyPresent(&cls, &prop).unwrap_or(false) {
            return 1; // S_FALSE
        }
        let Ok(op) =
            GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
        else {
            return -2_147_467_259; // E_FAIL
        };
        match op.join() {
            Ok(AppCapabilityAccessStatus::Allowed) => 0,
            Ok(_) => -2_147_024_891, // E_ACCESSDENIED
            Err(e) => e.code().0,
        }
    });
    HRESULT(code)
}

const fn borderless_hresult_allows_capture(hr: i32) -> bool {
    hr == 0
}

/// Returns `true` only when Windows supports and allows borderless WGC sessions (`IsBorderRequired = false`).
#[must_use]
pub fn is_borderless_capture_supported() -> bool {
    borderless_hresult_allows_capture(request_borderless_once().0)
}

/// Configures a WGC capture session for cursorless 1ms updates and mandatory borderless mode.
/// Returns `false` when borderless capture cannot be verified so DWM never draws a yellow border.
#[must_use]
pub fn configure_capture_session(session: &GraphicsCaptureSession) -> bool {
    let _ = session.SetIsCursorCaptureEnabled(false);
    let cls = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
    let min_prop = HSTRING::from("MinUpdateInterval");
    if ApiInformation::IsPropertyPresent(&cls, &min_prop).unwrap_or(false) {
        let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 10_000 });
    }
    is_borderless_capture_supported()
        && session.SetIsBorderRequired(false).is_ok()
        && !session.IsBorderRequired().unwrap_or(true)
}

/// GPU texture region borrowed from `WindowCaptureCache` for the current frame.
#[derive(Default)]
pub struct TextureRegion {
    /// Shader resource view on the shared D3D11 device.
    pub view: Option<ID3D11ShaderResourceView>,
    /// Crop sub-rectangle inside the captured window texture.
    pub crop: RECT,
    /// Full texture width in pixels.
    pub width: u32,
    /// Full texture height in pixels.
    pub height: u32,
    /// True when a brand-new WGC frame was acquired during this lookup.
    pub fresh: bool,
}

/// CPU BGRA pixel region borrowed from `WindowCaptureCache` for `BackdropComposite`.
pub struct CpuPixelRegion<'a> {
    /// Underlying `u32` BGRA pixel storage.
    pub pixels: &'a [u32],
    /// Offset in pixels (`u32` elements) to top-left of the requested hit rect.
    pub offset: usize,
    /// Source stride in `u32` pixels.
    pub stride: i32,
    /// True when a fresh WGC frame arrived during this read.
    pub fresh: bool,
}

struct WakeState {
    wake: AtomicIsize,
    version: AtomicU64,
}

impl Drop for WakeState {
    fn drop(&mut self) {
        let raw = self.wake.swap(0, Ordering::AcqRel);
        if raw != 0 && !cfg!(miri) {
            // SAFETY: `wake` holds a duplicated process-owned Win32 event handle.
            unsafe {
                let _ = CloseHandle(HANDLE(raw as *mut core::ffi::c_void));
            }
        }
    }
}

trait CloseFrame {
    fn close_frame(&self);
}

impl CloseFrame for Direct3D11CaptureFrame {
    fn close_frame(&self) {
        if let Err(error) = self.Close() {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "WGC frame Close failed: {error}");
        }
    }
}

struct FrameGuard<T: CloseFrame>(T);

impl<T: CloseFrame> Drop for FrameGuard<T> {
    fn drop(&mut self) {
        self.0.close_frame();
    }
}

fn recreate_pool(
    size: &mut SizeInt32,
    next: SizeInt32,
    recreate: impl FnOnce() -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    recreate()?;
    *size = next;
    Ok(())
}

struct WindowEntry {
    hwnd: isize,
    pid: u32,
    thread: u32,
    used_ms: u64,
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    gpu_frame: Option<FrameGuard<Direct3D11CaptureFrame>>,
    gpu_texture: Option<ID3D11Texture2D>,
    gpu_view: Option<ID3D11ShaderResourceView>,
    staging: Option<ID3D11Texture2D>,
    copied_rect: RECT,
    pixels: Vec<u32>,
    copied_frame: bool,
    copied_at: i64,
    awaiting_repaint: bool,
    first_resized_at: u64,
    first_resized_sample: i64,
    recreate_cooldown_until: u64,
    confirm_initial_color_at: u64,
    initial_color: u32,
    initial_color_confirmed: bool,
}

impl WindowEntry {
    fn clear_cpu_cache(&mut self) {
        self.copied_frame = false;
        self.copied_rect = RECT::default();
        self.pixels.clear();
        self.confirm_initial_color_at = 0;
        self.initial_color_confirmed = false;
    }

    fn resize_pool(
        &mut self,
        device: &IDirect3DDevice,
        next: SizeInt32,
    ) -> windows::core::Result<()> {
        let now = now_ms();
        if now < self.recreate_cooldown_until || next.Width <= 0 || next.Height <= 0 {
            return Ok(());
        }
        self.recreate_cooldown_until = now + 100;
        recreate_pool(&mut self.size, next, || {
            self.pool.Recreate(
                device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                FRAME_POOL_BUFFERS,
                next,
            )
        })?;
        self.awaiting_repaint = true;
        self.first_resized_at = 0;
        self.clear_cpu_cache();
        Ok(())
    }

    fn repaint_ready(&mut self, sample: i64) -> bool {
        if !self.awaiting_repaint {
            return true;
        }
        let now = now_ms();
        if self.first_resized_at == 0 {
            self.first_resized_at = now;
            self.first_resized_sample = sample;
        }
        if sample == self.first_resized_sample && now.saturating_sub(self.first_resized_at) < 100 {
            return false;
        }
        self.awaiting_repaint = false;
        true
    }
}

impl Drop for WindowEntry {
    fn drop(&mut self) {
        self.gpu_view = None;
        self.gpu_texture = None;
        self.gpu_frame = None;
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

struct RejectedWindow {
    hwnd: isize,
    until_ms: u64,
}

/// Caches live WGC capture sessions for active top-level windows under the notch.
pub struct WindowCaptureCache {
    device: Option<ID3D11Device>,
    context: Option<ID3D11DeviceContext>,
    capture_device: Option<IDirect3DDevice>,
    entries: Vec<WindowEntry>,
    rejected: Vec<RejectedWindow>,
    retry_at_ms: u64,
    wake: Arc<WakeState>,
}

impl Default for WindowCaptureCache {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowCaptureCache {
    /// Creates an empty window capture cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            device: None,
            context: None,
            capture_device: None,
            entries: Vec::new(),
            rejected: Vec::new(),
            retry_at_ms: 0,
            wake: Arc::new(WakeState {
                wake: AtomicIsize::new(0),
                version: AtomicU64::new(0),
            }),
        }
    }

    /// Binds an existing D3D11 device so WGC SRVs live on the caller's renderer device.
    ///
    /// # Errors
    /// Returns a WinRT/DXGI `HRESULT` if context or `IDirect3DDevice` creation fails.
    pub fn bind_device(&mut self, shared: &ID3D11Device) -> windows::core::Result<()> {
        ensure_mta();
        if self
            .device
            .as_ref()
            .is_some_and(|d| d.as_raw() == shared.as_raw())
        {
            return Ok(());
        }
        self.entries.clear();
        self.capture_device = None;
        // SAFETY: `shared` is a valid `ID3D11Device`; `GetImmediateContext` returns immediate context.
        let context = unsafe { shared.GetImmediateContext() }?;
        let dxgi: IDXGIDevice = shared.cast()?;
        // SAFETY: converts DXGI device into WinRT `IDirect3DDevice`.
        let insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
        self.capture_device = Some(insp.cast()?);
        self.device = Some(shared.clone());
        self.context = Some(context);
        Ok(())
    }

    /// Duplicates `wake` event handle to signal callers whenever any pooled window delivers a frame.
    pub fn set_frame_wake_event(&self, wake_raw: isize) {
        if wake_raw == 0 || cfg!(miri) {
            return;
        }
        let mut copy = HANDLE::default();
        // SAFETY: duplicates caller event handle with `DUPLICATE_SAME_ACCESS`.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                HANDLE(wake_raw as *mut core::ffi::c_void),
                GetCurrentProcess(),
                &raw mut copy,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok.is_ok() {
            let prev = self.wake.wake.swap(copy.0 as isize, Ordering::AcqRel);
            if prev != 0 {
                // SAFETY: closes previous duplicated handle replaced by `swap`.
                unsafe {
                    let _ = CloseHandle(HANDLE(prev as *mut core::ffi::c_void));
                }
            }
        }
    }

    /// Returns the monotonic WGC frame arrival sequence counter.
    #[must_use]
    pub fn frame_version(&self) -> u64 {
        self.wake.version.load(Ordering::Acquire)
    }

    /// Returns `true` when any active WGC window capture session is cached.
    #[must_use]
    pub fn has_entries(&self) -> bool {
        !self.entries.is_empty()
    }

    /// Returns `true` when `hwnd` currently holds an active WGC session.
    #[must_use]
    pub fn has_window(&self, hwnd: isize) -> bool {
        self.entries.iter().any(|e| e.hwnd == hwnd)
    }

    /// Drops expired window sessions and releases the D3D11 device when cache becomes empty.
    pub fn expire_unused(&mut self) {
        let now = now_ms();
        self.rejected
            .retain(|r| now < r.until_ms && is_valid_window(r.hwnd));
        self.entries
            .retain(|e| now.saturating_sub(e.used_ms) <= 2000);
        if self.entries.is_empty() {
            self.capture_device = None;
            self.context = None;
            self.device = None;
        }
    }

    /// Acquires a GPU shader resource view and crop rect for `hwnd` (`WindowBackdrop.h` path).
    ///
    /// # Errors
    /// Returns an `HRESULT` error when WGC capture item or SRV creation fails.
    pub fn acquire_texture(
        &mut self,
        hwnd: isize,
        rects: (RECT, RECT, RECT),
        after_pixel_upload: i64,
    ) -> windows::core::Result<Option<TextureRegion>> {
        if !is_borderless_capture_supported() {
            return Ok(None);
        }
        let Some((pid, thread)) = window_thread_pid(hwnd) else {
            return Ok(None);
        };
        // SAFETY: `GetCurrentProcessId` is always safe.
        if pid == unsafe { GetCurrentProcessId() } {
            return Ok(None);
        }
        let idx = self.ensure_entry(hwnd, pid, thread)?;
        let (device, cap_dev) = self.require_gpu_devices()?;
        let entry = &mut self.entries[idx];
        let mut fresh = false;
        if let Some(newest) = drain_newest_frame(&entry.pool) {
            match update_entry_gpu_texture(entry, &device, &cap_dev, newest) {
                Ok(true) => fresh = true,
                Ok(false) => return Ok(None),
                Err(error) => {
                    self.entries.remove(idx);
                    return Err(error);
                }
            }
        }
        Ok(build_entry_texture_region(
            entry,
            rects,
            after_pixel_upload,
            fresh,
        ))
    }

    fn require_gpu_devices(&self) -> windows::core::Result<(ID3D11Device, IDirect3DDevice)> {
        let device = self
            .device
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(E_PENDING_HR))?
            .clone();
        let cap_dev = self
            .capture_device
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(E_PENDING_HR))?
            .clone();
        Ok((device, cap_dev))
    }

    /// Reads CPU BGRA pixels for `hwnd` (`hit` inside `visible`/`window`), backing off failing windows.
    pub fn read_window(
        &mut self,
        hwnd: isize,
        rects: (RECT, RECT, RECT),
    ) -> Option<CpuPixelRegion<'_>> {
        if !is_borderless_capture_supported() {
            return None;
        }
        let now = now_ms();
        if now < self.retry_at_ms {
            return None;
        }
        self.rejected
            .retain(|r| now < r.until_ms && is_valid_window(r.hwnd));
        if self.rejected.iter().any(|r| r.hwnd == hwnd) {
            return None;
        }
        let (pid, thread) = window_thread_pid(hwnd)?;
        match self.read_window_inner(hwnd, (pid, thread), rects) {
            Ok(Some((offset, stride, fresh))) => {
                let idx = self.entries.iter().position(|e| e.hwnd == hwnd)?;
                Some(CpuPixelRegion {
                    pixels: &self.entries[idx].pixels,
                    offset,
                    stride,
                    fresh,
                })
            }
            Ok(None) => None,
            Err(err) => {
                self.record_capture_failure(hwnd, err.code().0);
                None
            }
        }
    }

    fn read_window_inner(
        &mut self,
        hwnd: isize,
        owner: (u32, u32),
        rects: (RECT, RECT, RECT),
    ) -> windows::core::Result<Option<(usize, i32, bool)>> {
        let (hit, visible, window) = rects;
        let idx = self.ensure_entry(hwnd, owner.0, owner.1)?;
        let (device, cap_dev) = self.require_gpu_devices()?;
        let context = self
            .context
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(E_PENDING_HR))?
            .clone();
        let entry = &mut self.entries[idx];
        let fresh = match drain_newest_frame(&entry.pool) {
            Some(frame) => {
                read_cpu_frame_into_entry(entry, (&device, &context, &cap_dev), frame, rects)?
            }
            None => false,
        };
        Ok(extract_copied_subrect(entry, (hit, visible, window), fresh))
    }

    fn record_capture_failure(&mut self, hwnd: isize, hresult: i32) {
        let now = now_ms();
        // SAFETY: `GetDeviceRemovedReason` queries D3D11 device health safely.
        let lost = self
            .device
            .as_ref()
            .is_none_or(|d| unsafe { d.GetDeviceRemovedReason().is_err() });
        if lost {
            self.entries.clear();
            self.capture_device = None;
            self.context = None;
            self.device = None;
            self.retry_at_ms = now + 1000;
            return;
        }
        self.entries.retain(|e| e.hwnd != hwnd);
        if self.rejected.len() >= 32 {
            self.rejected.remove(0);
        }
        let backoff = if hresult == E_PENDING_HR.0 { 500 } else { 3000 };
        self.rejected.push(RejectedWindow {
            hwnd,
            until_ms: now + backoff,
        });
    }

    fn ensure_device(&mut self, wanted: HMONITOR) -> windows::core::Result<()> {
        if self.device.is_some() && self.capture_device.is_some() {
            return Ok(());
        }
        ensure_mta();
        let (device, context) = create_bgra_d3d11_device(wanted)?;
        let mt: ID3D11Multithread = context.cast()?;
        // SAFETY: enables per-call thread safety on the D3D11 immediate context.
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: wraps DXGI device in WinRT `IDirect3DDevice`.
        let insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
        self.capture_device = Some(insp.cast()?);
        self.device = Some(device);
        self.context = Some(context);
        Ok(())
    }

    /// Releases cached WGC window capture sessions unused for over 2 seconds or whose HWND closed.
    pub fn prune_expired(&mut self) {
        let now = now_ms();
        self.entries.retain(|e| {
            now.saturating_sub(e.used_ms) <= 2000
                && window_thread_pid(e.hwnd) == Some((e.pid, e.thread))
        });
    }

    fn ensure_entry(&mut self, hwnd: isize, pid: u32, thread: u32) -> windows::core::Result<usize> {
        self.prune_expired();
        let now = now_ms();
        if let Some(pos) = self.entries.iter().position(|e| e.hwnd == hwnd) {
            self.entries[pos].used_ms = now;
            return Ok(pos);
        }
        // SAFETY: `MonitorFromWindow` accepts any valid HWND.
        let mon = unsafe {
            MonitorFromWindow(
                HWND(hwnd as *mut core::ffi::c_void),
                MONITOR_DEFAULTTONEAREST,
            )
        };
        self.ensure_device(mon)?;
        if self.entries.len() >= 4
            && let Some((old_idx, _)) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.used_ms)
        {
            self.entries.remove(old_idx);
        }
        let cap_dev = self
            .capture_device
            .as_ref()
            .ok_or_else(|| windows::core::Error::from(E_PENDING_HR))?;
        let entry = create_window_entry(hwnd, (pid, thread, now), cap_dev, &self.wake)?;
        self.entries.push(entry);
        Ok(self.entries.len() - 1)
    }
}

fn build_entry_texture_region(
    entry: &mut WindowEntry,
    rects: (RECT, RECT, RECT),
    after_pixel_upload: i64,
    fresh: bool,
) -> Option<TextureRegion> {
    let (hit, visible, window) = rects;
    entry.gpu_view.as_ref()?;
    let bounds = match_capture_bounds(entry.size, visible, window)?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    if let Some(ref tex) = entry.gpu_texture {
        // SAFETY: `tex` is a valid `ID3D11Texture2D`.
        unsafe { tex.GetDesc(&raw mut desc) };
    }
    let crop = clamp_crop_to_dims(
        RECT {
            left: hit.left - bounds.left,
            top: hit.top - bounds.top,
            right: hit.right - bounds.left,
            bottom: hit.bottom - bounds.top,
        },
        desc.Width,
        desc.Height,
    )?;
    if (after_pixel_upload != 0 || entry.awaiting_repaint)
        && !check_repaint_and_timestamp(entry, after_pixel_upload)
    {
        return None;
    }
    Some(TextureRegion {
        view: entry.gpu_view.clone(),
        crop,
        width: desc.Width,
        height: desc.Height,
        fresh,
    })
}

fn confirm_copied_subrect(
    pixels: &[u32],
    (size, copied_rect): (SizeInt32, RECT),
    (hit, visible, window): (RECT, RECT, RECT),
    (confirm_state, now): (&mut (u64, u32, bool), u64),
) -> Option<(usize, i32)> {
    let bounds = match_capture_bounds(size, visible, window)?;
    let sub = clamp_subrect_to_copied(
        RECT {
            left: hit.left - bounds.left,
            top: hit.top - bounds.top,
            right: hit.right - bounds.left,
            bottom: hit.bottom - bounds.top,
        },
        copied_rect,
    )?;
    if !confirm_state.2 && !observe_crop_pixels(pixels, (copied_rect, sub), confirm_state, now) {
        return None;
    }
    let cw = copied_rect.right - copied_rect.left;
    let sub_x = usize::try_from(sub.left - copied_rect.left).unwrap_or(0);
    let sub_y = usize::try_from(sub.top - copied_rect.top).unwrap_or(0);
    let cw_u = usize::try_from(cw).unwrap_or(0);
    Some((sub_y * cw_u + sub_x, cw))
}

fn extract_copied_subrect(
    entry: &mut WindowEntry,
    rects: (RECT, RECT, RECT),
    fresh: bool,
) -> Option<(usize, i32, bool)> {
    if !entry.copied_frame {
        return None;
    }
    let mut confirm = (
        entry.confirm_initial_color_at,
        entry.initial_color,
        entry.initial_color_confirmed,
    );
    let found = confirm_copied_subrect(
        &entry.pixels,
        (entry.size, entry.copied_rect),
        rects,
        (&mut confirm, now_ms()),
    );
    (
        entry.confirm_initial_color_at,
        entry.initial_color,
        entry.initial_color_confirmed,
    ) = confirm;
    let (offset, cw) = found?;
    if !entry.repaint_ready(entry.copied_at) {
        return None;
    }
    Some((offset, cw, fresh))
}

fn create_bgra_d3d11_device(
    wanted: HMONITOR,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let selected = pick_adapter_for_monitor(wanted).and_then(|s| s.cast::<IDXGIAdapter>().ok());
    let levels = [
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let driver = if selected.is_some() {
        D3D_DRIVER_TYPE_UNKNOWN
    } else {
        D3D_DRIVER_TYPE_HARDWARE
    };
    let (mut device, mut context) = (None, None);
    // SAFETY: creates a BGRA-capable D3D11 device on `selected` adapter or default hardware adapter.
    unsafe {
        D3D11CreateDevice(
            selected.as_ref(),
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )?;
    }
    Ok((
        device.ok_or_else(|| windows::core::Error::from(E_PENDING_HR))?,
        context.ok_or_else(|| windows::core::Error::from(E_PENDING_HR))?,
    ))
}

fn create_window_entry(
    hwnd: isize,
    meta: (u32, u32, u64),
    cap_dev: &IDirect3DDevice,
    wake: &Arc<WakeState>,
) -> windows::core::Result<WindowEntry> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: `CreateForWindow` returns a `GraphicsCaptureItem` for `hwnd`.
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForWindow(HWND(hwnd as *mut core::ffi::c_void)) }?;
    let size = item.Size()?;
    if size.Width <= 0 || size.Height <= 0 {
        return Err(windows::core::Error::from(E_PENDING_HR));
    }
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        cap_dev,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        FRAME_POOL_BUFFERS,
        size,
    )?;
    attach_wake_handler(&pool, wake);
    let Ok(session) = pool.CreateCaptureSession(&item) else {
        let _ = pool.Close();
        return Err(windows::core::Error::from(E_PENDING_HR));
    };
    if !configure_capture_session(&session) {
        let _ = session.Close();
        let _ = pool.Close();
        return Err(windows::core::Error::from(E_ACCESSDENIED));
    }
    if let Err(err) = session.StartCapture() {
        let _ = session.Close();
        let _ = pool.Close();
        return Err(err);
    }
    Ok(new_window_entry(hwnd, meta, (item, pool, session, size)))
}

fn attach_wake_handler(pool: &Direct3D11CaptureFramePool, wake: &Arc<WakeState>) {
    let wake_ref = Arc::clone(wake);
    let _ = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
        wake_ref.version.fetch_add(1, Ordering::AcqRel);
        let raw = wake_ref.wake.load(Ordering::Acquire);
        if raw != 0 {
            // SAFETY: `raw` is a duplicated live Win32 event handle kept alive by `WakeState`.
            unsafe {
                let _ = SetEvent(HANDLE(raw as *mut core::ffi::c_void));
            }
        }
        Ok(())
    }));
}

fn new_window_entry(
    hwnd: isize,
    meta: (u32, u32, u64),
    wgc: (
        GraphicsCaptureItem,
        Direct3D11CaptureFramePool,
        GraphicsCaptureSession,
        SizeInt32,
    ),
) -> WindowEntry {
    WindowEntry {
        hwnd,
        pid: meta.0,
        thread: meta.1,
        used_ms: meta.2,
        _item: wgc.0,
        pool: wgc.1,
        session: wgc.2,
        size: wgc.3,
        gpu_frame: None,
        gpu_texture: None,
        gpu_view: None,
        staging: None,
        copied_rect: RECT::default(),
        pixels: Vec::new(),
        copied_frame: false,
        copied_at: 0,
        awaiting_repaint: false,
        first_resized_at: 0,
        first_resized_sample: 0,
        recreate_cooldown_until: 0,
        confirm_initial_color_at: 0,
        initial_color: 0,
        initial_color_confirmed: false,
    }
}

fn drain_newest_frame(pool: &Direct3D11CaptureFramePool) -> Option<Direct3D11CaptureFrame> {
    let mut newest = pool.TryGetNextFrame().ok()?;
    for _ in 0..FRAME_POOL_BUFFERS {
        let Ok(next) = pool.TryGetNextFrame() else {
            break;
        };
        newest.close_frame();
        newest = next;
    }
    Some(newest)
}

fn update_entry_gpu_texture(
    entry: &mut WindowEntry,
    device: &ID3D11Device,
    cap_dev: &IDirect3DDevice,
    newest: Direct3D11CaptureFrame,
) -> windows::core::Result<bool> {
    let newest = FrameGuard(newest);
    entry.gpu_view = None;
    entry.gpu_texture = None;
    entry.gpu_frame = None;
    let size = newest.0.ContentSize()?;
    if size.Width != entry.size.Width || size.Height != entry.size.Height {
        drop(newest);
        entry.resize_pool(cap_dev, size)?;
        return Ok(false);
    }
    let access: IDirect3DDxgiInterfaceAccess = newest.0.Surface()?.cast()?;
    // SAFETY: queries `ID3D11Texture2D` from the WGC frame surface.
    let tex: ID3D11Texture2D = unsafe { access.GetInterface() }?;
    let mut srv = None;
    // SAFETY: creates default SRV for the WGC capture texture on `device`.
    unsafe { device.CreateShaderResourceView(&tex, None, Some(&raw mut srv)) }?;
    entry.gpu_texture = Some(tex);
    entry.gpu_view = srv;
    entry.gpu_frame = Some(newest);
    Ok(true)
}

fn read_cpu_frame_into_entry(
    entry: &mut WindowEntry,
    d3d: (&ID3D11Device, &ID3D11DeviceContext, &IDirect3DDevice),
    frame: Direct3D11CaptureFrame,
    (hit, visible, window): (RECT, RECT, RECT),
) -> windows::core::Result<bool> {
    let (device, context, cap_dev) = d3d;
    let frame = FrameGuard(frame);
    let size = frame.0.ContentSize()?;
    if size.Width != entry.size.Width || size.Height != entry.size.Height {
        drop(frame);
        entry.resize_pool(cap_dev, size)?;
        return Ok(false);
    }
    let Some(bounds) = match_capture_bounds(size, visible, window) else {
        return Ok(false);
    };
    let access: IDirect3DDxgiInterfaceAccess = frame.0.Surface()?.cast()?;
    // SAFETY: queries underlying `ID3D11Texture2D` from WGC surface.
    let tex: ID3D11Texture2D = unsafe { access.GetInterface() }?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: fills `desc` from `tex`.
    unsafe { tex.GetDesc(&raw mut desc) };
    let Some((copy_rect, sub)) = compute_padded_copy_rect(hit, bounds, desc.Width, desc.Height)
    else {
        return Ok(false);
    };
    let copied = copy_frame_to_entry(
        entry,
        (device, context),
        (&tex, desc.Format),
        (copy_rect, sub),
    )?;
    if copied {
        entry.copied_at = frame.0.SystemRelativeTime().map_or(0, |t| t.Duration);
    }
    Ok(copied)
}

fn compute_padded_copy_rect(
    hit: RECT,
    bounds: RECT,
    tex_w: u32,
    tex_h: u32,
) -> Option<(RECT, RECT)> {
    const CACHE_PAD: i32 = 192;
    let tw = i32::try_from(tex_w).ok()?;
    let th = i32::try_from(tex_h).ok()?;
    let raw_sub = RECT {
        left: hit.left - bounds.left,
        top: hit.top - bounds.top,
        right: hit.right - bounds.left,
        bottom: hit.bottom - bounds.top,
    };
    let sub = clamp_crop_to_dims(raw_sub, tex_w, tex_h)?;
    let copy_rect = RECT {
        left: (sub.left - CACHE_PAD).clamp(0, tw),
        top: (sub.top - CACHE_PAD).clamp(0, th),
        right: (sub.right + CACHE_PAD).clamp(0, tw),
        bottom: (sub.bottom + CACHE_PAD).clamp(0, th),
    };
    (copy_rect.right > copy_rect.left && copy_rect.bottom > copy_rect.top)
        .then_some((copy_rect, sub))
}

fn copy_frame_to_entry(
    entry: &mut WindowEntry,
    (device, context): (&ID3D11Device, &ID3D11DeviceContext),
    (tex, format): (
        &ID3D11Texture2D,
        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ),
    (copy_rect, sub): (RECT, RECT),
) -> windows::core::Result<bool> {
    let cw = copy_rect.right - copy_rect.left;
    let ch = copy_rect.bottom - copy_rect.top;
    let (tex_w, tex_h) = (
        u32::try_from(cw).unwrap_or(1),
        u32::try_from(ch).unwrap_or(1),
    );
    ensure_staging_texture(entry, device, (tex_w, tex_h), format)?;
    let Some(staging) = entry.staging.clone() else {
        return Ok(false);
    };
    let box_rect = D3D11_BOX {
        left: u32::try_from(copy_rect.left).unwrap_or(0),
        top: u32::try_from(copy_rect.top).unwrap_or(0),
        front: 0,
        right: u32::try_from(copy_rect.right).unwrap_or(0),
        bottom: u32::try_from(copy_rect.bottom).unwrap_or(0),
        back: 1,
    };
    // SAFETY: copies bounded `[copy_rect]` subrectangle into staging texture `(0, 0)`.
    unsafe {
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, tex, 0, Some(&raw const box_rect));
    }
    map_staging_into_entry(entry, context, &staging, (copy_rect, sub))
}

fn ensure_staging_texture(
    entry: &mut WindowEntry,
    device: &ID3D11Device,
    dims: (u32, u32),
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> windows::core::Result<()> {
    let (w, h) = dims;
    let needs_new = match entry.staging {
        None => true,
        Some(ref st) => {
            let mut cur = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: reads `D3D11_TEXTURE2D_DESC` from existing staging texture.
            unsafe { st.GetDesc(&raw mut cur) };
            cur.Width < w || cur.Height < h || cur.Format != format
        }
    };
    if !needs_new {
        return Ok(());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
        MiscFlags: 0,
    };
    let mut staging = None;
    // SAFETY: creates a CPU-readable staging texture matching `desc`.
    unsafe { device.CreateTexture2D(&raw const desc, None, Some(&raw mut staging)) }?;
    entry.staging = staging;
    Ok(())
}

fn map_staging_into_entry(
    entry: &mut WindowEntry,
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    (copy_rect, sub): (RECT, RECT),
) -> windows::core::Result<bool> {
    let w = copy_rect.right - copy_rect.left;
    let h = copy_rect.bottom - copy_rect.top;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: maps staging texture for synchronous CPU read.
    unsafe { context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }?;
    let w_u = usize::try_from(w).unwrap_or(0);
    let h_u = usize::try_from(h).unwrap_or(0);
    entry.pixels.resize(w_u * h_u, 0);
    let pitch = usize::try_from(mapped.RowPitch).unwrap_or(0);
    // SAFETY: `mapped.pData` stays valid with pitch `pitch` across `h_u` rows until `Unmap`.
    unsafe {
        let base = mapped.pData.cast::<u8>();
        for row in 0..h_u {
            let row_bytes = core::slice::from_raw_parts(base.add(row * pitch), w_u * 4);
            let dst = &mut entry.pixels[row * w_u..(row + 1) * w_u];
            for (d, c) in dst.iter_mut().zip(row_bytes.as_chunks::<4>().0) {
                *d = u32::from_le_bytes(*c);
            }
        }
        context.Unmap(staging, 0);
    }
    entry.copied_rect = copy_rect;
    entry.copied_frame = true;
    let crop_ok = observe_crop_and_visibility(entry, copy_rect, sub, now_ms());
    Ok(crop_ok)
}

fn observe_crop_and_visibility(
    entry: &mut WindowEntry,
    copy_rect: RECT,
    sub: RECT,
    now: u64,
) -> bool {
    let mut state = (
        entry.confirm_initial_color_at,
        entry.initial_color,
        entry.initial_color_confirmed,
    );
    let ok = observe_crop_pixels(&entry.pixels, (copy_rect, sub), &mut state, now);
    (
        entry.confirm_initial_color_at,
        entry.initial_color,
        entry.initial_color_confirmed,
    ) = state;
    ok
}

fn scan_crop_pixels(pixels: &[u32], copy_rect: RECT, sub: RECT) -> Option<(bool, bool, u32)> {
    let cw = usize::try_from(copy_rect.right - copy_rect.left).unwrap_or(0);
    let ox = usize::try_from(sub.left - copy_rect.left).unwrap_or(0);
    let oy = usize::try_from(sub.top - copy_rect.top).unwrap_or(0);
    let sw = usize::try_from(sub.right - sub.left).unwrap_or(0);
    let sh = usize::try_from(sub.bottom - sub.top).unwrap_or(0);
    let (mut has_visible, mut uniform, mut first) = (false, true, None::<u32>);
    for r in 0..sh {
        let start = (oy + r) * cw + ox;
        for &px in &pixels[start..start + sw] {
            has_visible |= (px & 0xFF00_0000) != 0;
            match first {
                None => first = Some(px),
                Some(f) => uniform &= px == f,
            }
        }
    }
    first.map(|px| (has_visible, uniform, px))
}

fn observe_crop_pixels(
    pixels: &[u32],
    (copy_rect, sub): (RECT, RECT),
    state: &mut (u64, u32, bool),
    now: u64,
) -> bool {
    let Some((has_visible, uniform, first_px)) = scan_crop_pixels(pixels, copy_rect, sub) else {
        return false;
    };
    if !has_visible {
        return false;
    }
    if !state.2 {
        if !uniform {
            state.2 = true;
            return true;
        }
        if state.0 == 0 || first_px != state.1 {
            *state = (now.max(1), first_px, false);
            return false;
        }
        if now.saturating_sub(state.0) < 150 {
            return false;
        }
        state.2 = true;
    }
    true
}

const fn near_dim(a: i32, b: i32) -> bool {
    a.abs_diff(b) <= 2
}

fn match_capture_bounds(size: SizeInt32, visible: RECT, window: RECT) -> Option<RECT> {
    if near_dim(size.Width, visible.right - visible.left)
        && near_dim(size.Height, visible.bottom - visible.top)
    {
        Some(visible)
    } else if near_dim(size.Width, window.right - window.left)
        && near_dim(size.Height, window.bottom - window.top)
    {
        Some(window)
    } else {
        None
    }
}

fn clamp_crop_to_dims(crop: RECT, tex_w: u32, tex_h: u32) -> Option<RECT> {
    let tw = i32::try_from(tex_w).ok()?;
    let th = i32::try_from(tex_h).ok()?;
    if crop.left < 0 || crop.top < 0 || crop.right - tw > 2 || crop.bottom - th > 2 {
        return None;
    }
    let clamped = RECT {
        left: crop.left,
        top: crop.top,
        right: crop.right.min(tw),
        bottom: crop.bottom.min(th),
    };
    (clamped.right > clamped.left && clamped.bottom > clamped.top).then_some(clamped)
}

fn clamp_subrect_to_copied(sub: RECT, outer: RECT) -> Option<RECT> {
    if sub.left < outer.left
        || sub.top < outer.top
        || sub.right - outer.right > 2
        || sub.bottom - outer.bottom > 2
    {
        return None;
    }
    let clamped = RECT {
        left: sub.left,
        top: sub.top,
        right: sub.right.min(outer.right),
        bottom: sub.bottom.min(outer.bottom),
    };
    (clamped.right > clamped.left && clamped.bottom > clamped.top).then_some(clamped)
}

fn check_repaint_and_timestamp(entry: &mut WindowEntry, after_pixel_upload: i64) -> bool {
    let captured_at = entry
        .gpu_frame
        .as_ref()
        .and_then(|f| f.0.SystemRelativeTime().ok())
        .map_or(0, |t| t.Duration);
    captured_at > after_pixel_upload && entry.repaint_ready(captured_at)
}

fn pick_adapter_for_monitor(wanted: HMONITOR) -> Option<IDXGIAdapter1> {
    if wanted.is_invalid() {
        return None;
    }
    // SAFETY: `CreateDXGIFactory1` creates a DXGI factory to enumerate adapters/outputs.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    for a in 0.. {
        // SAFETY: `EnumAdapters1` returns `DXGI_ERROR_NOT_FOUND` at end of list.
        let Ok(candidate) = (unsafe { factory.EnumAdapters1(a) }) else {
            break;
        };
        for o in 0.. {
            // SAFETY: `EnumOutputs` returns `DXGI_ERROR_NOT_FOUND` at end of outputs.
            let Ok(output) = (unsafe { candidate.EnumOutputs(o) }) else {
                break;
            };
            // SAFETY: `GetDesc` fills `DXGI_OUTPUT_DESC`.
            if let Ok(desc) = unsafe { output.GetDesc() }
                && desc.Monitor == wanted
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn window_thread_pid(hwnd: isize) -> Option<(u32, u32)> {
    if hwnd == 0 || cfg!(miri) {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `GetWindowThreadProcessId` writes process ID into `pid`.
    let thread = unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut core::ffi::c_void), Some(&raw mut pid))
    };
    (thread != 0 && pid != 0).then_some((pid, thread))
}

fn is_valid_window(hwnd: isize) -> bool {
    if hwnd == 0 || cfg!(miri) {
        return false;
    }
    // SAFETY: `IsWindow` safely probes window handle validity.
    unsafe { IsWindow(Some(HWND(hwnd as *mut core::ffi::c_void))).as_bool() }
}

fn now_ms() -> u64 {
    if cfg!(miri) {
        0
    } else {
        // SAFETY: `GetTickCount64` has no preconditions.
        unsafe { GetTickCount64() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_recreate_keeps_old_size_for_retry() {
        let old = SizeInt32 {
            Width: 80,
            Height: 60,
        };
        let next = SizeInt32 {
            Width: 160,
            Height: 90,
        };
        let mut size = old;
        let result = recreate_pool(&mut size, next, || E_ACCESSDENIED.ok());
        assert_eq!(result.map_err(|error| error.code()), Err(E_ACCESSDENIED));
        assert_eq!(size, old);
        assert!(recreate_pool(&mut size, next, || Ok(())).is_ok());
        assert_eq!(size, next);
    }

    #[test]
    fn frame_closes_on_error_or_when_cached_owner_is_dropped() {
        struct FakeFrame<'a>(&'a std::cell::Cell<i32>);
        impl CloseFrame for FakeFrame<'_> {
            fn close_frame(&self) {
                self.0.set(self.0.get() + 1);
            }
        }
        let closes = std::cell::Cell::new(0);
        let acquire = || FrameGuard(FakeFrame(&closes));
        let failed = || -> windows::core::Result<()> {
            let _frame = acquire();
            E_ACCESSDENIED.ok()?;
            Ok(())
        };
        assert!(failed().is_err());
        assert_eq!(closes.get(), 1);
        let mut cached = Some(acquire());
        assert_eq!(closes.get(), 1);
        drop(cached.take());
        assert_eq!(closes.get(), 2);
    }

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn match_capture_bounds_allows_2px_dwm_tolerance_and_clamps() {
        let vis = rect(100, 50, 300, 200);
        let win = rect(90, 40, 310, 210);
        let sz = |width, height| SizeInt32 {
            Width: width,
            Height: height,
        };
        assert_eq!(match_capture_bounds(sz(198, 149), vis, win), Some(vis));
        assert!(match_capture_bounds(sz(197, 150), vis, win).is_none());
        let crop = rect(110, 60, 299, 199);
        let (copy_rect, sub) = compute_padded_copy_rect(crop, vis, 198, 149).unwrap();
        assert_eq!(
            (copy_rect.left, copy_rect.right, sub.right, sub.bottom),
            (0, 198, 198, 149)
        );
    }

    #[test]
    fn observe_crop_holds_initial_uniform_frame_until_confirmed() {
        let copy_rect = rect(0, 0, 4, 4);
        let sub = rect(0, 0, 4, 4);
        let uniform = vec![0xFF10_2030u32; 16];
        let mut st = (0u64, 0u32, false);
        assert!(!observe_crop_pixels(
            &uniform,
            (copy_rect, sub),
            &mut st,
            1_000
        ));
        assert!(!observe_crop_pixels(
            &uniform,
            (copy_rect, sub),
            &mut st,
            1_100
        ));
        assert!(observe_crop_pixels(
            &uniform,
            (copy_rect, sub),
            &mut st,
            1_200
        ));
        assert!(st.2);
    }

    #[test]
    fn static_uniform_cached_crop_confirms_without_new_wgc_frames() {
        let size = SizeInt32 {
            Width: 20,
            Height: 20,
        };
        let win = rect(100, 0, 120, 20);
        let copied = rect(0, 0, 20, 20);
        let hit = rect(102, 2, 110, 10);
        let pixels = vec![0xFF1E_1E1Eu32; 400];
        let mut st = (0u64, 0u32, false);
        assert!(
            confirm_copied_subrect(&pixels, (size, copied), (hit, win, win), (&mut st, 1_000))
                .is_none()
        );
        assert!(
            confirm_copied_subrect(&pixels, (size, copied), (hit, win, win), (&mut st, 1_100))
                .is_none()
        );
        assert_eq!(
            confirm_copied_subrect(&pixels, (size, copied), (hit, win, win), (&mut st, 1_200)),
            Some((42, 20))
        );
        assert!(st.2);
    }

    #[test]
    fn borderless_gate_rejects_non_zero_hresults_and_prevents_bordered_wgc() {
        assert!(borderless_hresult_allows_capture(0));
        assert!(!borderless_hresult_allows_capture(1));
        assert!(!borderless_hresult_allows_capture(E_ACCESSDENIED.0));
        if !is_borderless_capture_supported() {
            assert!(borderless_capture_unavailable());
            let mut cache = WindowCaptureCache::new();
            let area = rect(0, 0, 100, 40);
            assert!(cache.read_window(1, (area, area, area)).is_none());
            assert!(
                cache
                    .acquire_texture(1, (area, area, area), 0)
                    .unwrap()
                    .is_none()
            );
            assert!(!cache.has_window(1));
        }
    }
}
