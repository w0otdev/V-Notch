//! Unified D3D9Ex presenter + D3D11 pipeline host (`D3D9Presenter`, M12 & M13 reuse).

use core::ffi::c_void;
use parking_lot::Mutex;
use std::sync::Arc;
use vnotch_core::glass::score_d3d9_adapter_u16;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HWND, LUID};
use windows::Win32::Graphics::Direct3D9::{
    D3DADAPTER_IDENTIFIER9, D3DCREATE_FPU_PRESERVE, D3DCREATE_HARDWARE_VERTEXPROCESSING,
    D3DCREATE_MULTITHREADED, D3DDEVTYPE_HAL, D3DFMT_A8R8G8B8, D3DFMT_UNKNOWN, D3DFMT_X8R8G8B8,
    D3DMULTISAMPLE_NONE, D3DPRESENT_INTERVAL_IMMEDIATE, D3DPRESENT_PARAMETERS,
    D3DSWAPEFFECT_DISCARD, Direct3DCreate9Ex, IDirect3D9Ex, IDirect3DDevice9Ex, IDirect3DSurface9,
};
use windows::core::Interface;

use super::gpu_glass::{
    GpuDiagnosticsData, GpuFrame, GpuGlass, find_d3d9_adapter, find_preferred_d3d9_adapter,
};
use crate::handles::ImmortalRegistry;

/// Presenter creation flag enabling discrete/high-performance GPU preference.
pub const FLAG_ULTIMATE_GPU: u32 = 1 << 0;
/// Presenter creation flag selecting lockable `X8R8G8B8` webcam surfaces instead of `GpuGlass`.
pub const FLAG_IS_WEBCAM: u32 = 1 << 1;

#[derive(Clone, Copy)]
enum PresenterKind {
    Desktop { ultimate_gpu: bool },
    Webcam { ultimate_gpu: bool },
}

impl PresenterKind {
    const fn from_flags(flags: u32) -> Self {
        let ultimate_gpu = (flags & FLAG_ULTIMATE_GPU) != 0;
        if (flags & FLAG_IS_WEBCAM) != 0 {
            Self::Webcam { ultimate_gpu }
        } else {
            Self::Desktop { ultimate_gpu }
        }
    }
}

/// Unified D3D9Ex presenter + optional D3D11 glass pipeline.
///
/// Owns `_direct9`, `device9`, `render_target9`, and `webcam_upload9`.
/// External raw interface pointers returned to C# WPF (`surface9_ptr`, `device9_ptr`)
/// are borrowed from these `COM` smart pointers without extra `AddRef`.
pub struct D3D9Presenter {
    _direct9: IDirect3D9Ex,
    device9: IDirect3DDevice9Ex,
    render_target9: IDirect3DSurface9,
    webcam_upload9: Option<IDirect3DSurface9>,
    gpu_glass: Option<GpuGlass>,
    adapter_name: String,
    surface_width: i32,
    surface_height: i32,
    flags: u32,
}

// SAFETY: accessed under `Mutex<D3D9Presenter>` in `PRESENTERS`; D3D9Ex created with `D3DCREATE_MULTITHREADED`.
unsafe impl Send for D3D9Presenter {}

impl D3D9Presenter {
    /// Creates a `D3D9Presenter` bound to `hwnd` with surface dimensions `(w, h)`.
    ///
    /// # Errors
    /// Returns a Win32/D3D9 `HRESULT` error if device, surface, or `GpuGlass` creation fails.
    pub fn create(hwnd: isize, w: i32, h: i32, flags: u32) -> windows::core::Result<Self> {
        // SAFETY: `Direct3DCreate9Ex(D3D_SDK_VERSION = 32)` allocates `IDirect3D9Ex`.
        let direct9 = unsafe { Direct3DCreate9Ex(32) }?;
        let hwnd_w = HWND(hwnd as *mut c_void);
        let kind = PresenterKind::from_flags(flags);
        let (device9, render_luid) = create_device9(&direct9, hwnd_w, kind)?;
        let (render_target9, webcam_upload9, gpu_glass, adapter_name) =
            create_surfaces_and_pipeline(&device9, (w, h), render_luid, kind)?;
        Ok(Self {
            _direct9: direct9,
            device9,
            render_target9,
            webcam_upload9,
            gpu_glass,
            adapter_name,
            surface_width: w,
            surface_height: h,
            flags,
        })
    }

    /// Recreates the D3D9Ex device, persistent surfaces, and optional D3D11 glass pipeline.
    ///
    /// # Errors
    /// Returns a Win32/D3D9 `HRESULT` error if recreation fails on the current adapter/window.
    pub fn recreate(&mut self, hwnd: isize) -> windows::core::Result<()> {
        let rebuilt = Self::create(hwnd, self.surface_width, self.surface_height, self.flags)?;
        *self = rebuilt;
        Ok(())
    }

    /// Returns borrowed raw `IDirect3DSurface9*` (zero extra `AddRef`).
    #[must_use]
    pub fn surface9_ptr(&self) -> isize {
        self.render_target9.as_raw() as isize
    }

    /// Returns borrowed raw `IDirect3DDevice9Ex*` (zero extra `AddRef`).
    #[must_use]
    pub fn device9_ptr(&self) -> isize {
        self.device9.as_raw() as isize
    }

    /// Returns borrowed raw `IDirect3DSurface9*` for webcam upload if present.
    #[must_use]
    pub fn webcam_upload9_ptr(&self) -> isize {
        self.webcam_upload9
            .as_ref()
            .map_or(0, |s| s.as_raw() as isize)
    }

    /// Returns the resolved DXGI/D3D9 adapter description string.
    #[must_use]
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Checks D3D9Ex device health (`true` when operational/occluded, `false` when lost or mode-changed).
    #[must_use]
    pub fn check_device(&self, hwnd: isize) -> bool {
        const S_PRESENT_MODE_CHANGED: windows::core::HRESULT =
            windows::core::HRESULT(0x0876_0877);
        let hwnd_w = HWND(hwnd as *mut c_void);
        // SAFETY: `CheckDeviceState` returns `S_OK` when healthy, `S_PRESENT_OCCLUDED` when the
        // target window is hidden/occluded (device still valid), `S_PRESENT_MODE_CHANGED` when the
        // display mode changed (requires recreate), or an error HRESULT when lost/hung/removed.
        let hr = unsafe {
            (Interface::vtable(&self.device9).CheckDeviceState)(self.device9.as_raw(), hwnd_w)
        };
        hr.is_ok() && hr != S_PRESENT_MODE_CHANGED
    }

    /// Resets cached capture and blur targets without releasing the D3D9 device.
    pub fn reset(&mut self) {
        if let Some(ref mut g) = self.gpu_glass {
            g.reset();
        }
    }

    /// Updates the desktop capture pacing interval in milliseconds.
    pub fn set_interval(&mut self, interval_ms: f64) {
        if let Some(ref mut g) = self.gpu_glass {
            g.set_interval(interval_ms);
        }
    }

    /// Returns `(surface_width, surface_height)` limits configured at presenter creation.
    #[must_use]
    pub const fn max_dimensions(&self) -> (i32, i32) {
        (self.surface_width, self.surface_height)
    }

    /// Renders desktop capture into the intermediate D3D11 glass texture.
    pub fn render(&mut self, frame: &GpuFrame) -> Option<i32> {
        self.gpu_glass.as_mut().map(|g| g.render_desktop(frame))
    }

    /// Renders occluded desktop/window layers into the D3D11 glass texture.
    pub fn render_windows(&mut self, frame: &GpuFrame) -> Option<i32> {
        self.gpu_glass.as_mut().map(|g| g.render_windows(frame))
    }

    /// Uploads BGRA CPU pixels and renders Dual-Kawase + refraction.
    pub fn render_pixels(&mut self, frame: &GpuFrame, pixels: &[u8], stride: usize) -> Option<i32> {
        self.gpu_glass
            .as_mut()
            .map(|g| g.render_pixels(frame, pixels, stride))
    }

    /// Returns the raw Win32 wake event handle for WGC window backdrop notifications.
    #[must_use]
    pub fn window_wake_handle(&self) -> Option<isize> {
        self.gpu_glass.as_ref().map(GpuGlass::window_wake_handle)
    }

    /// Waits up to `timeout_ms` for GPU fence/query completion.
    #[must_use]
    pub fn wait_ready(&self, timeout_ms: u32) -> Option<i32> {
        self.gpu_glass.as_ref().map(|g| g.wait_ready(timeout_ms))
    }

    /// Copies the completed D3D11 frame onto the presenter's persistent D3D9 surface.
    pub fn present_ready(&mut self) -> Option<i32> {
        let surf = self.render_target9.clone();
        self.gpu_glass.as_mut().map(|g| g.present_ready(&surf))
    }

    /// Reads current GPU capture diagnostics and takes the delta frame counter.
    pub fn diagnostics(&mut self) -> Option<GpuDiagnosticsData> {
        self.gpu_glass.as_mut().map(GpuGlass::diagnostics)
    }
}

fn default_present_params(hwnd: HWND) -> D3DPRESENT_PARAMETERS {
    let interval = u32::try_from(D3DPRESENT_INTERVAL_IMMEDIATE).unwrap_or(0x8000_0000);
    D3DPRESENT_PARAMETERS {
        BackBufferWidth: 1,
        BackBufferHeight: 1,
        BackBufferFormat: D3DFMT_UNKNOWN,
        BackBufferCount: 1,
        MultiSampleType: D3DMULTISAMPLE_NONE,
        SwapEffect: D3DSWAPEFFECT_DISCARD,
        hDeviceWindow: hwnd,
        Windowed: true.into(),
        EnableAutoDepthStencil: false.into(),
        PresentationInterval: interval,
        ..Default::default()
    }
}

fn try_create_device_ex(
    direct9: &IDirect3D9Ex,
    ordinal: u32,
    hwnd: HWND,
    pp: &mut D3DPRESENT_PARAMETERS,
) -> windows::core::Result<IDirect3DDevice9Ex> {
    #[allow(
        clippy::cast_sign_loss,
        reason = "D3DCREATE_* bitflags fit in non-negative u32"
    )]
    let flags = (D3DCREATE_MULTITHREADED
        | D3DCREATE_FPU_PRESERVE
        | D3DCREATE_HARDWARE_VERTEXPROCESSING) as u32;
    let mut dev = None;
    // SAFETY: invokes `IDirect3D9Ex::CreateDeviceEx` on validated COM interface and output `Option`.
    unsafe {
        direct9.CreateDeviceEx(
            ordinal,
            D3DDEVTYPE_HAL,
            hwnd,
            flags,
            pp,
            core::ptr::null_mut(),
            &raw mut dev,
        )?;
    }
    dev.ok_or_else(|| windows::core::Error::from(E_FAIL))
}

fn create_device9(
    direct9: &IDirect3D9Ex,
    hwnd: HWND,
    kind: PresenterKind,
) -> windows::core::Result<(IDirect3DDevice9Ex, LUID)> {
    let mut render_luid = LUID::default();
    let preferred = match kind {
        PresenterKind::Desktop { ultimate_gpu: true } => {
            let (ord, luid) = find_preferred_d3d9_adapter(Some(direct9), hwnd);
            render_luid = luid;
            ord
        }
        PresenterKind::Desktop {
            ultimate_gpu: false,
        } => find_d3d9_adapter(Some(direct9), hwnd),
        PresenterKind::Webcam { ultimate_gpu: true } => select_best_hardware_adapter(direct9),
        PresenterKind::Webcam {
            ultimate_gpu: false,
        } => 0,
    };
    let mut pp = default_present_params(hwnd);
    if preferred != 0
        && let Ok(dev) = try_create_device_ex(direct9, preferred, hwnd, &mut pp)
    {
        return Ok((dev, render_luid));
    }
    let dev = try_create_device_ex(direct9, 0, hwnd, &mut pp)?;
    Ok((dev, render_luid))
}

fn create_webcam_surfaces(
    device9: &IDirect3DDevice9Ex,
    w: u32,
    h: u32,
) -> windows::core::Result<(IDirect3DSurface9, Option<IDirect3DSurface9>)> {
    let mut render = None;
    let mut upload = None;
    // SAFETY: creates lockable X8R8G8B8 surfaces matching `D3DImageFramePresenter.Webcam.cs`.
    unsafe {
        device9.CreateRenderTarget(
            w,
            h,
            D3DFMT_X8R8G8B8,
            D3DMULTISAMPLE_NONE,
            0,
            true,
            &raw mut render,
            core::ptr::null_mut(),
        )?;
        device9.CreateRenderTarget(
            w,
            h,
            D3DFMT_X8R8G8B8,
            D3DMULTISAMPLE_NONE,
            0,
            true,
            &raw mut upload,
            core::ptr::null_mut(),
        )?;
    }
    Ok((
        render.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
        upload,
    ))
}

fn create_surfaces_and_pipeline(
    device9: &IDirect3DDevice9Ex,
    dims: (i32, i32),
    render_luid: LUID,
    kind: PresenterKind,
) -> windows::core::Result<(
    IDirect3DSurface9,
    Option<IDirect3DSurface9>,
    Option<GpuGlass>,
    String,
)> {
    let (Ok(w), Ok(h)) = (u32::try_from(dims.0), u32::try_from(dims.1)) else {
        return Err(windows::core::Error::from(E_FAIL));
    };
    if matches!(kind, PresenterKind::Webcam { .. }) {
        let (render, upload) = create_webcam_surfaces(device9, w, h)?;
        return Ok((render, upload, None, String::from("webcam")));
    }
    let pipeline = GpuGlass::initialize(device9, dims.0, dims.1, render_luid)?;
    let adapter_name = pipeline.adapter_name().to_owned();
    let mut render = None;
    // SAFETY: creates non-lockable A8R8G8B8 render target matching `D3DImageFramePresenter.DesktopGpu.cs`.
    unsafe {
        device9.CreateRenderTarget(
            w,
            h,
            D3DFMT_A8R8G8B8,
            D3DMULTISAMPLE_NONE,
            0,
            false,
            &raw mut render,
            core::ptr::null_mut(),
        )?;
    }
    Ok((
        render.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
        None,
        Some(pipeline),
        adapter_name,
    ))
}

fn select_best_hardware_adapter(direct9: &IDirect3D9Ex) -> u32 {
    // SAFETY: iterates D3D9Ex adapters and scores them with `vnotch_core::glass::score_d3d9_adapter_u16`.
    let count = unsafe { direct9.GetAdapterCount() };
    if count <= 1 {
        return 0;
    }
    let mut best_ord = 0;
    let mut best_score = i64::MIN;
    for i in 0..count {
        let mut ident = D3DADAPTER_IDENTIFIER9::default();
        // SAFETY: fills `D3DADAPTER_IDENTIFIER9`.
        if unsafe { direct9.GetAdapterIdentifier(i, 0, &raw mut ident) }.is_ok() {
            let bytes = ident.Description.as_slice();
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            #[allow(
                clippy::cast_sign_loss,
                reason = "D3D9 description bytes represent ASCII/CP_ACP bytes"
            )]
            let u16_units: Vec<u16> = bytes[..end].iter().map(|&b| u16::from(b as u8)).collect();
            let score = score_d3d9_adapter_u16(&u16_units, ident.VendorId);
            if score > best_score {
                best_score = score;
                best_ord = i;
            }
        }
    }
    best_ord
}

/// Global registry holding active `D3D9Presenter` handles across the FFI boundary.
pub static PRESENTERS: ImmortalRegistry<Mutex<D3D9Presenter>> = ImmortalRegistry::new();

impl crate::sys::webcam::WebcamPresenterSeam for Mutex<D3D9Presenter> {
    fn surface9_ptr(&self) -> isize {
        self.lock().surface9_ptr()
    }

    fn upload_surface9_ptr(&self) -> isize {
        self.lock().webcam_upload9_ptr()
    }

    fn device9_ptr(&self) -> isize {
        self.lock().device9_ptr()
    }

    fn max_dimensions(&self) -> (i32, i32) {
        self.lock().max_dimensions()
    }

    fn upload_cpu_bgra8(&self, width: i32, height: i32, pixels: &[u8]) -> Result<(), i32> {
        let guard = self.lock();
        let (max_w, max_h) = guard.max_dimensions();
        if width <= 0 || height <= 0 || width > max_w || height > max_h {
            return Err(E_INVALIDARG.0);
        }
        let target = crate::sys::webcam::D3D9UploadTarget {
            device9_ptr: guard.device9_ptr(),
            upload_ptr: guard.webcam_upload9_ptr(),
            render_target_ptr: guard.surface9_ptr(),
        };
        if target.device9_ptr == 0 || target.upload_ptr == 0 || target.render_target_ptr == 0 {
            return Err(E_INVALIDARG.0);
        }
        // SAFETY: `guard` holds `Mutex<D3D9Presenter>`, keeping `device9`, `webcam_upload9`, and
        // `render_target9` alive across `LockRect`/`StretchRect`, and bounds fit `max_dimensions()`.
        unsafe { crate::sys::webcam::upload_cpu_bgra8_to_d3d9(target, width, height, pixels) }
    }

    fn present_upload_to_render_target(&self) -> Result<(), i32> {
        let guard = self.lock();
        let target = crate::sys::webcam::D3D9UploadTarget {
            device9_ptr: guard.device9_ptr(),
            upload_ptr: guard.webcam_upload9_ptr(),
            render_target_ptr: guard.surface9_ptr(),
        };
        if target.device9_ptr == 0 || target.upload_ptr == 0 || target.render_target_ptr == 0 {
            return Err(E_INVALIDARG.0);
        }
        // SAFETY: `guard` holds `Mutex<D3D9Presenter>`, keeping all three D3D9 COM interfaces alive.
        unsafe { crate::sys::webcam::stretch_upload_to_render_target(target) }
    }

    fn with_locked_device9(&self, f: &mut dyn FnMut(isize, (i32, i32))) {
        let guard = self.lock();
        f(guard.device9_ptr(), guard.max_dimensions());
    }

    fn present_gpu_upload(
        &self,
        copy_fn: &mut dyn FnMut(isize) -> (i32, i32, i32),
    ) -> (i32, i32, i32, isize) {
        let guard = self.lock();
        let target = crate::sys::webcam::D3D9UploadTarget {
            device9_ptr: guard.device9_ptr(),
            upload_ptr: guard.webcam_upload9_ptr(),
            render_target_ptr: guard.surface9_ptr(),
        };
        let (hr, w, h) = copy_fn(target.upload_ptr);
        if hr != 0 {
            return (hr, w, h, 0);
        }
        if target.device9_ptr == 0 || target.upload_ptr == 0 || target.render_target_ptr == 0 {
            return (E_INVALIDARG.0, w, h, 0);
        }
        // SAFETY: `guard` holds `Mutex<D3D9Presenter>`, keeping `device9`, `webcam_upload9`, and
        // `render_target9` alive across `SurfaceCopy::present` and `StretchRect`.
        match unsafe { crate::sys::webcam::stretch_upload_to_render_target(target) } {
            Ok(()) => (0, w, h, target.render_target_ptr),
            Err(blit_hr) => (blit_hr, w, h, 0),
        }
    }
}

/// Resolves an active [`D3D9Presenter`] handle as a [`WebcamPresenterSeam`] trait object.
#[must_use]
pub fn resolve_webcam_presenter(
    handle: i64,
) -> Option<Arc<dyn crate::sys::webcam::WebcamPresenterSeam>> {
    PRESENTERS
        .acquire(handle)
        .map(|arc| arc as Arc<dyn crate::sys::webcam::WebcamPresenterSeam>)
}
