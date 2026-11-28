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
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE, HWND, RECT,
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

/// Requests `Borderless` `GraphicsCapture` capability once per process; returns cached `HRESULT`.
pub fn request_borderless_once() -> HRESULT {
    static RESULT: OnceLock<i32> = OnceLock::new();
    let code = *RESULT.get_or_init(|| {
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

/// Configures a WGC capture session for cursorless 1ms updates and optional borderless mode.
pub fn configure_capture_session(session: &GraphicsCaptureSession) {
    let _ = session.SetIsCursorCaptureEnabled(false);
    let cls = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
    let min_prop = HSTRING::from("MinUpdateInterval");
    if ApiInformation::IsPropertyPresent(&cls, &min_prop).unwrap_or(false) {
        let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 10_000 });
    }
    let border_prop = HSTRING::from("IsBorderRequired");
    if ApiInformation::IsPropertyPresent(&cls, &border_prop).unwrap_or(false) {
        let _ = request_borderless_once();
        let _ = session.SetIsBorderRequired(false);
    }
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

struct WindowEntry {
    hwnd: isize,
    pid: u32,
    thread: u32,
    used_ms: u64,
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    gpu_frame: Option<Direct3D11CaptureFrame>,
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
}

impl WindowEntry {
    fn resize_pool(&mut self, device: &IDirect3DDevice, next: SizeInt32) {
        self.size = next;
        self.awaiting_repaint = true;
        self.first_resized_at = 0;
        self.recreate_cooldown_until = now_ms() + 100;
        if next.Width > 0 && next.Height > 0 {
            let _ = self.pool.Recreate(
                device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                FRAME_POOL_BUFFERS,
                next,
            );
        }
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
        if let Some(ref f) = self.gpu_frame {
            let _ = f.Close();
        }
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
            if !update_entry_gpu_texture(entry, &device, &cap_dev, newest)? {
                return Ok(None);
            }
            fresh = true;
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
                read_cpu_frame_into_entry(entry, (&device, &context, &cap_dev), &frame, visible)?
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

    fn ensure_entry(&mut self, hwnd: isize, pid: u32, thread: u32) -> windows::core::Result<usize> {
        let now = now_ms();
        self.entries.retain(|e| {
            now.saturating_sub(e.used_ms) <= 2000
                && window_thread_pid(e.hwnd) == Some((e.pid, e.thread))
        });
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
    let crop = RECT {
        left: hit.left - bounds.left,
        top: hit.top - bounds.top,
        right: hit.right - bounds.left,
        bottom: hit.bottom - bounds.top,
    };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    if let Some(ref tex) = entry.gpu_texture {
        // SAFETY: `tex` is a valid `ID3D11Texture2D`.
        unsafe { tex.GetDesc(&raw mut desc) };
    }
    if !crop_fits_texture(crop, desc.Width, desc.Height) {
        return None;
    }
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

fn extract_copied_subrect(
    entry: &mut WindowEntry,
    rects: (RECT, RECT, RECT),
    fresh: bool,
) -> Option<(usize, i32, bool)> {
    let (hit, visible, window) = rects;
    if !entry.copied_frame {
        return None;
    }
    let bounds = match_capture_bounds(entry.size, visible, window)?;
    let sub = RECT {
        left: hit.left - bounds.left,
        top: hit.top - bounds.top,
        right: hit.right - bounds.left,
        bottom: hit.bottom - bounds.top,
    };
    let cw = entry.copied_rect.right - entry.copied_rect.left;
    if !rect_contains(entry.copied_rect, sub) || !entry.repaint_ready(entry.copied_at) {
        return None;
    }
    let sub_x = usize::try_from(sub.left - entry.copied_rect.left).unwrap_or(0);
    let sub_y = usize::try_from(sub.top - entry.copied_rect.top).unwrap_or(0);
    let cw_u = usize::try_from(cw).unwrap_or(0);
    Some((sub_y * cw_u + sub_x, cw, fresh))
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
    let session = pool.CreateCaptureSession(&item)?;
    configure_capture_session(&session);
    session.StartCapture()?;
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
    }
}

fn drain_newest_frame(pool: &Direct3D11CaptureFramePool) -> Option<Direct3D11CaptureFrame> {
    let mut newest = pool.TryGetNextFrame().ok()?;
    for _ in 0..FRAME_POOL_BUFFERS {
        let Ok(next) = pool.TryGetNextFrame() else {
            break;
        };
        let _ = newest.Close();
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
    if let Some(prev) = entry.gpu_frame.take() {
        let _ = prev.Close();
    }
    entry.gpu_texture = None;
    entry.gpu_view = None;
    let size = newest.ContentSize()?;
    if size.Width != entry.size.Width || size.Height != entry.size.Height {
        let _ = newest.Close();
        entry.resize_pool(cap_dev, size);
        return Ok(false);
    }
    let access: IDirect3DDxgiInterfaceAccess = newest.Surface()?.cast()?;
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
    frame: &Direct3D11CaptureFrame,
    visible: RECT,
) -> windows::core::Result<bool> {
    let (device, context, cap_dev) = d3d;
    let size = frame.ContentSize()?;
    if size.Width != entry.size.Width || size.Height != entry.size.Height {
        let _ = frame.Close();
        entry.resize_pool(cap_dev, size);
        return Ok(false);
    }
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
    // SAFETY: queries underlying `ID3D11Texture2D` from WGC surface.
    let tex: ID3D11Texture2D = unsafe { access.GetInterface() }?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: fills `desc` from `tex`.
    unsafe { tex.GetDesc(&raw mut desc) };
    let copy_w =
        (visible.right - visible.left).clamp(1, i32::try_from(desc.Width).unwrap_or(i32::MAX));
    let copy_h =
        (visible.bottom - visible.top).clamp(1, i32::try_from(desc.Height).unwrap_or(i32::MAX));
    let copied = copy_frame_to_entry(
        entry,
        (device, context),
        (&tex, desc.Format),
        (copy_w, copy_h),
    )?;
    if copied {
        entry.copied_at = frame.SystemRelativeTime().map_or(0, |t| t.Duration);
    }
    let _ = frame.Close();
    Ok(copied)
}

fn copy_frame_to_entry(
    entry: &mut WindowEntry,
    (device, context): (&ID3D11Device, &ID3D11DeviceContext),
    (tex, format): (
        &ID3D11Texture2D,
        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ),
    (copy_w, copy_h): (i32, i32),
) -> windows::core::Result<bool> {
    let (tex_w, tex_h) = (
        u32::try_from(copy_w).unwrap_or(1),
        u32::try_from(copy_h).unwrap_or(1),
    );
    ensure_staging_texture(entry, device, (tex_w, tex_h), format)?;
    let Some(staging) = entry.staging.clone() else {
        return Ok(false);
    };
    let box_rect = D3D11_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: tex_w,
        bottom: tex_h,
        back: 1,
    };
    // SAFETY: copies bounded subrectangle `[0..tex_w, 0..tex_h]` into staging texture.
    unsafe {
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, tex, 0, Some(&raw const box_rect));
    }
    map_staging_into_entry(entry, context, &staging, (copy_w, copy_h))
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
    dims: (i32, i32),
) -> windows::core::Result<bool> {
    let (w, h) = dims;
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: maps staging texture for synchronous CPU read.
    unsafe { context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped)) }?;
    let w_u = usize::try_from(w).unwrap_or(0);
    let h_u = usize::try_from(h).unwrap_or(0);
    entry.pixels.resize(w_u * h_u, 0);
    let pitch = usize::try_from(mapped.RowPitch).unwrap_or(0);
    let mut visible = false;
    // SAFETY: `mapped.pData` stays valid with pitch `pitch` across `h_u` rows until `Unmap`.
    unsafe {
        let base = mapped.pData.cast::<u8>();
        for row in 0..h_u {
            let row_bytes = core::slice::from_raw_parts(base.add(row * pitch), w_u * 4);
            let dst = &mut entry.pixels[row * w_u..(row + 1) * w_u];
            for (d, c) in dst.iter_mut().zip(row_bytes.as_chunks::<4>().0) {
                let px = u32::from_le_bytes(*c);
                visible |= (px & 0xFF00_0000) != 0;
                *d = px;
            }
        }
        context.Unmap(staging, 0);
    }
    entry.copied_rect = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    entry.copied_frame = true;
    Ok(visible)
}

fn match_capture_bounds(size: SizeInt32, visible: RECT, window: RECT) -> Option<RECT> {
    if size.Width == visible.right - visible.left && size.Height == visible.bottom - visible.top {
        Some(visible)
    } else if size.Width == window.right - window.left && size.Height == window.bottom - window.top
    {
        Some(window)
    } else {
        None
    }
}

fn crop_fits_texture(crop: RECT, tex_w: u32, tex_h: u32) -> bool {
    crop.left >= 0
        && crop.top >= 0
        && u32::try_from(crop.right).is_ok_and(|r| r <= tex_w)
        && u32::try_from(crop.bottom).is_ok_and(|b| b <= tex_h)
}

fn rect_contains(outer: RECT, inner: RECT) -> bool {
    inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

fn check_repaint_and_timestamp(entry: &mut WindowEntry, after_pixel_upload: i64) -> bool {
    let captured_at = entry
        .gpu_frame
        .as_ref()
        .and_then(|f| f.SystemRelativeTime().ok())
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
