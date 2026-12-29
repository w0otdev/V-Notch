//! D3D11 Dual-Kawase + Lens Refraction + DXGI/WGC + Shared D3D9Ex GPU pipeline (`GpuGlass.cpp`).

use core::mem::size_of;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, ReentrantMutex};
use vnotch_core::glass::prepare_lens_constants;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, E_FAIL, E_NOINTERFACE, HANDLE, HMODULE, HWND, LUID, RECT, S_FALSE,
    S_OK, WAIT_FAILED, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D9::{
    D3DDEVICE_CREATION_PARAMETERS, D3DFMT_A8R8G8B8, D3DGETDATA_FLUSH, D3DISSUE_END, D3DLOCKED_RECT,
    D3DPOOL_DEFAULT, D3DPOOL_SYSTEMMEM, D3DQUERYTYPE_EVENT, D3DTEXF_NONE, D3DUSAGE_RENDERTARGET,
    IDirect3D9Ex, IDirect3DDevice9Ex, IDirect3DQuery9, IDirect3DSurface9, IDirect3DTexture9,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_BUFFER_DESC, D3D11_CONTEXT_TYPE_ALL,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE,
    D3D11_FENCE_FLAG_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FLOAT32_MAX,
    D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_QUERY_DESC,
    D3D11_QUERY_EVENT, D3D11_QUERY_OCCLUSION, D3D11_RASTERIZER_DESC, D3D11_SAMPLER_DESC,
    D3D11_SDK_VERSION, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11Buffer, ID3D11Device,
    ID3D11Device5, ID3D11DeviceContext, ID3D11DeviceContext1, ID3D11DeviceContext3,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11PixelShader, ID3D11Query,
    ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_ERROR_WAS_STILL_DRAWING, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_MOVE_RECT,
    DXGI_OUTPUT_DESC, IDXGIAdapter1, IDXGIDevice, IDXGIFactory4, IDXGIOutput1, IDXGIOutput5,
    IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, IntersectRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{ResetEvent, WaitForSingleObject};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::core::{HRESULT, Interface};

use super::backdrop_layers::{LayerEnumState, collect_layers};
use super::window_backdrop::{
    TextureRegion, WindowCaptureCache, configure_capture_session, ensure_mta,
    request_borderless_once,
};

type ShaderLensConstants = [[f32; 4]; 32];
type AdapterCache = Mutex<Vec<(LUID, Weak<GlassDevice>)>>;
type LayerSnapshot = (isize, u32, u32, RECT, RECT);

const E_PENDING_HR: HRESULT = HRESULT(-2_147_483_638i32);
const ERROR_TIMEOUT_HR: i32 = -2_147_023_436;

const FULLSCREEN_VS: &[u8] = include_bytes!("../../../shaders/fullscreenVs.cso");
const CROP_PS: &[u8] = include_bytes!("../../../shaders/cropPs.cso");
const DOWN_PS: &[u8] = include_bytes!("../../../shaders/downPs.cso");
const UP_PS: &[u8] = include_bytes!("../../../shaders/upPs.cso");
const UP_RESOLVE_PS: &[u8] = include_bytes!("../../../shaders/upResolvePs.cso");
const RESOLVE_PS: &[u8] = include_bytes!("../../../shaders/resolvePs.cso");
const COPY_PS: &[u8] = include_bytes!("../../../shaders/copyPs.cso");
const REFRACT_PS: &[u8] = include_bytes!("../../../shaders/refractPs.cso");
const OPAQUE_WINDOW_PS: &[u8] = include_bytes!("../../../shaders/opaqueWindowPs.cso");

#[allow(
    clippy::cast_precision_loss,
    reason = "Pixel coordinates and viewport dimensions fit within exact f32 integer range"
)]
const fn i32_f32(v: i32) -> f32 {
    v as f32
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Texture dimensions (<=16384) fit losslessly in f32 mantissa"
)]
const fn u32_f32(v: u32) -> f32 {
    v as f32
}

const fn rounded_up_bucket(val: u32, align: u32) -> u32 {
    val.div_ceil(align) * align
}

fn dual_kawase_levels(blur: f32) -> (f32, usize) {
    let eff = if blur < 1.0 {
        blur * blur * ((1.0f32 / 28.0).powf(0.55) * 28.0)
    } else {
        ((blur / 28.0).powf(0.55) * 28.0).clamp(0.0, 60.0)
    };
    let levels = if eff == 0.0 {
        0
    } else {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "ceil(log2(<=60)) is in 1..=6"
        )]
        let raw = eff.max(1.0).log2().ceil() as i32;
        usize::try_from(raw.clamp(1, 5)).unwrap_or(1)
    };
    (eff, levels)
}

/// Native frame geometry + 32x4 lens register payload matching `VnGpuFrame` (536 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GpuFrame {
    /// Virtual desktop left X coordinate.
    pub x: i32,
    /// Virtual desktop top Y coordinate.
    pub y: i32,
    /// Requested frame width in pixels.
    pub width: i32,
    /// Requested frame height in pixels.
    pub height: i32,
    /// Blur radius parameter (`0.0..=60.0`).
    pub blur: f32,
    /// Bitflags (`bit 0 = refract`, `bit 1 = force`, `bit 2 = unchanged pixel hint`).
    pub refract: i32,
    /// 32x4 lens constant registers consumed by `refractPs`.
    pub lens: ShaderLensConstants,
}
const _: () = assert!(size_of::<GpuFrame>() == 536);

impl GpuFrame {
    const fn normalized(&self) -> Self {
        Self {
            refract: self.refract & 1,
            ..*self
        }
    }

    fn matches_norm(&self, other: &Self) -> bool {
        self.x == other.x
            && self.y == other.y
            && self.width == other.width
            && self.height == other.height
            && self.blur.to_bits() == other.blur.to_bits()
            && self.refract == other.refract
            && self.lens == other.lens
    }

    /// Returns `true` if dimensions fall within `1..=max_w`/`1..=max_h` and `blur` is finite in `0..=60`.
    #[must_use]
    pub fn is_valid_for(&self, max_w: i32, max_h: i32) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= max_w
            && self.height <= max_h
            && self.blur.is_finite()
            && (0.0..=60.0).contains(&self.blur)
    }
}

/// Diagnostic counters exported by `vn_glass_gpu_diagnostics` (32 bytes).
#[derive(Clone, Copy, Default)]
pub struct GpuDiagnosticsData {
    /// Active desktop capture backend (`0 = none`, `1 = DXGI`, `2 = WGC`).
    pub capture_backend: i32,
    /// Last capture `HRESULT`.
    pub capture_hresult: i32,
    /// Borderless WGC access capability `HRESULT`.
    pub borderless_hresult: i32,
    /// `ID3D11Fence` initialization `HRESULT`.
    pub fence_hresult: i32,
    /// Total consumer wait stalls observed.
    pub consumer_stalls: u64,
    /// Captured frame delta since prior diagnostics read.
    pub capture_frames_delta: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ShaderConstants {
    lens: ShaderLensConstants,
    crop: [f32; 4],
    desktop: [f32; 4],
    pass: [f32; 4],
    source_region: [f32; 4],
    detail_region: [f32; 4],
}
const _: () = assert!(size_of::<ShaderConstants>() == 592);

impl Default for ShaderConstants {
    fn default() -> Self {
        Self {
            lens: [[0.0; 4]; 32],
            crop: [0.0; 4],
            desktop: [0.0; 4],
            pass: [0.0; 4],
            source_region: [0.0; 4],
            detail_region: [0.0; 4],
        }
    }
}

#[derive(Clone, Default)]
struct Target {
    texture: Option<ID3D11Texture2D>,
    srv: Option<ID3D11ShaderResourceView>,
    rtv: Option<ID3D11RenderTargetView>,
    width: u32,
    height: u32,
}

struct TextureInput<'a> {
    view: Option<&'a ID3D11ShaderResourceView>,
    width: u32,
    height: u32,
    active_w: u32,
    active_h: u32,
}

impl Target {
    fn input(&self, aw: u32, ah: u32) -> TextureInput<'_> {
        TextureInput {
            view: self.srv.as_ref(),
            width: self.width.max(1),
            height: self.height.max(1),
            active_w: aw,
            active_h: ah,
        }
    }
}

impl TextureInput<'_> {
    const fn empty() -> Self {
        Self {
            view: None,
            width: 1,
            height: 1,
            active_w: 1,
            active_h: 1,
        }
    }
}

const FAST_POLL_BUDGET: Duration = Duration::from_micros(250);
const FAST_POLL_MAX_ITERS: u32 = 32;
const FAST_SPIN_ITERS: u32 = 8;
const QUERY_WAIT_STEP: Duration = Duration::from_micros(300);
const WB_WARMUP_RETRY_MS: u64 = 12;
const WB_FAILURE_RETRY_MS: u64 = 1000;
const WB_MAX_WARMUP_RETRIES: u8 = 12;

#[inline]
const fn f32_4_bit_eq(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0].to_bits() == b[0].to_bits()
        && a[1].to_bits() == b[1].to_bits()
        && a[2].to_bits() == b[2].to_bits()
        && a[3].to_bits() == b[3].to_bits()
}

fn shader_constants_eq(a: &ShaderConstants, b: &ShaderConstants) -> bool {
    f32_4_bit_eq(a.crop, b.crop)
        && f32_4_bit_eq(a.desktop, b.desktop)
        && f32_4_bit_eq(a.pass, b.pass)
        && f32_4_bit_eq(a.source_region, b.source_region)
        && f32_4_bit_eq(a.detail_region, b.detail_region)
        && a.lens
            .iter()
            .zip(b.lens.iter())
            .all(|(&x, &y)| f32_4_bit_eq(x, y))
}

#[derive(Default)]
struct DeviceBindCache {
    common_bound: bool,
    scissor_enabled: bool,
    scissor_size: (i32, i32),
    bound_cb: usize,
    bound_ps: usize,
    bound_rtv: usize,
    bound_vp: Option<(u32, u32, u32, u32)>,
    last_cb_upload: Option<(usize, ShaderConstants)>,
}

impl DeviceBindCache {
    fn invalidate_all(&mut self) {
        *self = Self::default();
    }

    fn clear_io(&mut self) {
        self.bound_rtv = 0;
    }

    fn release_cb(&mut self, cb_raw: usize) {
        if self.bound_cb == cb_raw {
            self.bound_cb = 0;
        }
        if self
            .last_cb_upload
            .as_ref()
            .is_some_and(|(id, _)| *id == cb_raw)
        {
            self.last_cb_upload = None;
        }
    }
}

/// Shared D3D11 device + precompiled shaders + sampler/rasterizer cached weakly per adapter LUID.
pub struct GlassDevice {
    /// D3D11 device bound to the selected adapter.
    pub device: ID3D11Device,
    /// Thread-safe D3D11 immediate context.
    pub context: ID3D11DeviceContext,
    /// Fullscreen triangle vertex shader.
    pub vertex: ID3D11VertexShader,
    /// Desktop crop pixel shader.
    pub crop: ID3D11PixelShader,
    /// Dual-Kawase downsample pixel shader.
    pub down: ID3D11PixelShader,
    /// Dual-Kawase upsample pixel shader.
    pub up: ID3D11PixelShader,
    /// Combined final upsample + resolve pixel shader.
    pub up_resolve: ID3D11PixelShader,
    /// Zero-blur resolve pixel shader.
    pub resolve: ID3D11PixelShader,
    /// Passthrough copy pixel shader.
    pub copy: ID3D11PixelShader,
    /// Liquid-glass lens refraction + bevel shader.
    pub refraction: ID3D11PixelShader,
    /// Opaque top-level window crop shader.
    pub opaque_window: ID3D11PixelShader,
    /// Bilinear clamp sampler state.
    pub sampler: ID3D11SamplerState,
    /// Solid no-cull rasterizer state.
    pub rasterizer: ID3D11RasterizerState,
    /// Solid no-cull rasterizer state with hardware scissor rect enabled.
    pub scissor_rasterizer: ID3D11RasterizerState,
    /// Reentrant lock serializing immediate-context command chains across pipelines.
    pub commands: ReentrantMutex<()>,
    bind_cache: Mutex<DeviceBindCache>,
}

// SAFETY: D3D11 immediate context has `SetMultithreadProtected(TRUE)` and `commands` serializes draw chains.
unsafe impl Send for GlassDevice {}
// SAFETY: Shared across pipelines on the same adapter with internal locking.
unsafe impl Sync for GlassDevice {}

impl GlassDevice {
    fn create(adapter: &IDXGIAdapter1) -> windows::core::Result<Self> {
        let levels = [
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        let (mut device, mut context) = (None, None);
        // SAFETY: creates D3D11 device with BGRA support on `adapter`.
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )?;
        }
        let device = device.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let context = context.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let mt: ID3D11Multithread = context.cast()?;
        // SAFETY: enables thread-safe individual D3D11 calls.
        unsafe {
            let _ = mt.SetMultithreadProtected(true);
        }
        Self::build_shaders_and_states(device, context)
    }

    fn build_shaders_and_states(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
    ) -> windows::core::Result<Self> {
        let vertex = make_vs(&device, FULLSCREEN_VS)?;
        let (sampler, rasterizer, scissor_rasterizer) = make_pipeline_states(&device)?;
        Ok(Self {
            crop: make_ps(&device, CROP_PS)?,
            down: make_ps(&device, DOWN_PS)?,
            up: make_ps(&device, UP_PS)?,
            up_resolve: make_ps(&device, UP_RESOLVE_PS)?,
            resolve: make_ps(&device, RESOLVE_PS)?,
            copy: make_ps(&device, COPY_PS)?,
            refraction: make_ps(&device, REFRACT_PS)?,
            opaque_window: make_ps(&device, OPAQUE_WINDOW_PS)?,
            vertex,
            sampler,
            rasterizer,
            scissor_rasterizer,
            device,
            context,
            commands: ReentrantMutex::new(()),
            bind_cache: Mutex::new(DeviceBindCache::default()),
        })
    }

    /// Acquires or creates the cached `GlassDevice` for `adapter`.
    ///
    /// # Errors
    /// Returns an `HRESULT` error if DXGI adapter description or D3D11 device/shader setup fails.
    pub fn acquire(adapter: &IDXGIAdapter1) -> windows::core::Result<Arc<Self>> {
        static CACHE: OnceLock<AdapterCache> = OnceLock::new();
        // SAFETY: `GetDesc1` writes `DXGI_ADAPTER_DESC1`.
        let desc = unsafe { adapter.GetDesc1() }?;
        let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
        let mut list = cache.lock();
        list.retain(|(_, w)| w.strong_count() > 0);
        for (luid, weak) in list.iter() {
            if same_luid(*luid, desc.AdapterLuid)
                && let Some(arc) = weak.upgrade()
            {
                // SAFETY: checks D3D11 device health before reusing a weak cached reference.
                let healthy = unsafe { arc.device.GetDeviceRemovedReason().is_ok() };
                if healthy {
                    return Ok(arc);
                }
            }
        }
        let created = Arc::new(Self::create(adapter)?);
        list.push((desc.AdapterLuid, Arc::downgrade(&created)));
        Ok(created)
    }
}

fn make_vs(device: &ID3D11Device, bytes: &[u8]) -> windows::core::Result<ID3D11VertexShader> {
    let mut vs = None;
    // SAFETY: `bytes` is precompiled DXBC vertex shader bytecode.
    unsafe { device.CreateVertexShader(bytes, None, Some(&raw mut vs)) }?;
    vs.ok_or_else(|| windows::core::Error::from(E_FAIL))
}

fn make_ps(device: &ID3D11Device, bytes: &[u8]) -> windows::core::Result<ID3D11PixelShader> {
    let mut ps = None;
    // SAFETY: `bytes` is precompiled DXBC pixel shader bytecode.
    unsafe { device.CreatePixelShader(bytes, None, Some(&raw mut ps)) }?;
    ps.ok_or_else(|| windows::core::Error::from(E_FAIL))
}

fn make_pipeline_states(
    device: &ID3D11Device,
) -> windows::core::Result<(
    ID3D11SamplerState,
    ID3D11RasterizerState,
    ID3D11RasterizerState,
)> {
    let samp_desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: D3D11_FLOAT32_MAX,
        ..Default::default()
    };
    let rast_desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        DepthClipEnable: true.into(),
        ..Default::default()
    };
    let scissor_desc = D3D11_RASTERIZER_DESC {
        ScissorEnable: true.into(),
        ..rast_desc
    };
    let (mut sampler, mut rasterizer, mut scissor_rasterizer) = (None, None, None);
    // SAFETY: creates bilinear clamp sampler and solid no-cull rasterizer states.
    unsafe {
        device.CreateSamplerState(&raw const samp_desc, Some(&raw mut sampler))?;
        device.CreateRasterizerState(&raw const rast_desc, Some(&raw mut rasterizer))?;
        device.CreateRasterizerState(&raw const scissor_desc, Some(&raw mut scissor_rasterizer))?;
    }
    Ok((
        sampler.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
        rasterizer.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
        scissor_rasterizer.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
    ))
}

#[derive(Default)]
struct SharedTarget {
    #[allow(
        dead_code,
        reason = "Retains D3D9 COM texture owning the cross-API shared HANDLE"
    )]
    shared_texture9: Option<IDirect3DTexture9>,
    surface9: Option<IDirect3DSurface9>,
    texture: Option<ID3D11Texture2D>,
    rtv: Option<ID3D11RenderTargetView>,
    consumed: Option<IDirect3DQuery9>,
    awaiting_consumer: bool,
    initialized: bool,
    active_w: i32,
    active_h: i32,
    cap_w: u32,
    cap_h: u32,
}

#[derive(Default)]
struct CrossAdapterOutput {
    readback: Option<ID3D11Texture2D>,
    upload: Option<IDirect3DSurface9>,
}

impl CrossAdapterOutput {
    fn initialize(
        &mut self,
        renderer: &ID3D11Device,
        presenter: Option<&IDirect3DDevice9Ex>,
        output: &D3D11_TEXTURE2D_DESC,
    ) -> windows::core::Result<()> {
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
            ..*output
        };
        let (mut readback, mut upload) = (None, None);
        // SAFETY: the staging texture uses the output's dimensions and BGRA format.
        unsafe {
            renderer.CreateTexture2D(&raw const desc, None, Some(&raw mut readback))?;
            if let Some(presenter) = presenter {
                presenter.CreateOffscreenPlainSurface(
                    desc.Width,
                    desc.Height,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SYSTEMMEM,
                    &raw mut upload,
                    core::ptr::null_mut(),
                )?;
            }
        }
        self.readback = readback;
        self.upload = upload;
        Ok(())
    }

    fn queue_copy(&self, context: &ID3D11DeviceContext, output: &ID3D11Texture2D, region: RECT) {
        let Some(ref rb) = self.readback else { return };
        let b = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: u32::try_from(region.right).unwrap_or(0),
            bottom: u32::try_from(region.bottom).unwrap_or(0),
            back: 1,
        };
        // SAFETY: copies finished GPU output into staging texture.
        unsafe {
            context.CopySubresourceRegion(rb, 0, 0, 0, 0, output, 0, Some(&raw const b));
        }
    }

    fn with_readback(
        &self,
        context: &ID3D11DeviceContext,
        copy: impl FnOnce(&D3D11_MAPPED_SUBRESOURCE) -> HRESULT,
    ) -> HRESULT {
        let Some(rb) = &self.readback else {
            return E_FAIL;
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: maps readback texture with `DO_NOT_WAIT`.
        let map_res = unsafe {
            context.Map(
                rb,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0.cast_unsigned(),
                Some(&raw mut mapped),
            )
        };
        if let Err(err) = map_res {
            return if err.code() == DXGI_ERROR_WAS_STILL_DRAWING {
                S_FALSE
            } else {
                err.code()
            };
        }
        let result = copy(&mapped);
        // SAFETY: the callback has returned and the staging texture is still mapped.
        unsafe { context.Unmap(rb, 0) };
        result
    }

    fn present(
        &self,
        (context, presenter): (&ID3D11DeviceContext, &IDirect3DDevice9Ex),
        destination: &IDirect3DSurface9,
        region: RECT,
    ) -> HRESULT {
        let Some(up) = &self.upload else {
            return E_FAIL;
        };
        let copy_hr = self.with_readback(context, |mapped| copy_mapped_to_d3d9(up, mapped, region));
        if copy_hr != S_OK {
            return copy_hr;
        }
        let origin = windows::Win32::Foundation::POINT { x: 0, y: 0 };
        // SAFETY: uploads systemmem surface rectangle to D3D9 render target.
        unsafe { presenter.UpdateSurface(up, &raw const region, destination, &raw const origin) }
            .into()
    }
}

/// # Safety
/// The staging resource must remain mapped for this call and contain the requested crop.
unsafe fn copy_mapped_rows(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    pixels: &mut [u8],
    row_bytes: usize,
    rows: usize,
) -> HRESULT {
    let Some(total) = row_bytes.checked_mul(rows) else {
        return E_FAIL;
    };
    if total == 0 {
        return S_OK;
    }
    let pitch = mapped.RowPitch as usize;
    if mapped.pData.is_null()
        || pitch < row_bytes
        || pixels.len() < total
        || pitch
            .checked_mul(rows)
            .is_none_or(|bytes| isize::try_from(bytes).is_err())
    {
        return E_FAIL;
    }
    let src_base = mapped.pData.cast::<u8>();
    if pitch == row_bytes || rows == 1 {
        // SAFETY: `total <= pixels.len()` and `pitch == row_bytes` (or single row) forms one contiguous block.
        let source = unsafe { std::slice::from_raw_parts(src_base, total) };
        pixels[..total].copy_from_slice(source);
        return S_OK;
    }
    for (index, row) in pixels.chunks_exact_mut(row_bytes).take(rows).enumerate() {
        // SAFETY: each read lies within one mapped row and excludes pitch padding.
        let source = unsafe { std::slice::from_raw_parts(src_base.add(index * pitch), row_bytes) };
        row.copy_from_slice(source);
    }
    S_OK
}

fn validated_d3d9_copy_layout(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    locked: &D3DLOCKED_RECT,
    region: RECT,
) -> Option<(usize, usize, usize, usize)> {
    let width = region.right.checked_sub(region.left)?;
    let rows_i32 = region.bottom.checked_sub(region.top)?;
    if width <= 0
        || rows_i32 <= 0
        || mapped.pData.is_null()
        || locked.pBits.is_null()
        || locked.Pitch <= 0
    {
        return None;
    }
    let row_bytes = usize::try_from(width).ok()?.checked_mul(4)?;
    let rows = usize::try_from(rows_i32).ok()?;
    let src_pitch = usize::try_from(mapped.RowPitch).ok()?;
    let dst_pitch = usize::try_from(locked.Pitch).ok()?;
    if src_pitch < row_bytes
        || dst_pitch < row_bytes
        || src_pitch
            .checked_mul(rows)
            .is_none_or(|bytes| isize::try_from(bytes).is_err())
        || dst_pitch
            .checked_mul(rows)
            .is_none_or(|bytes| isize::try_from(bytes).is_err())
    {
        return None;
    }
    Some((row_bytes, rows, src_pitch, dst_pitch))
}

fn copy_mapped_to_d3d9(
    up: &IDirect3DSurface9,
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    region: RECT,
) -> HRESULT {
    let mut locked = D3DLOCKED_RECT::default();
    // SAFETY: locks destination systemmem D3D9 surface over `region`.
    let lock_res = unsafe { up.LockRect(&raw mut locked, &raw const region, 0) };
    if let Err(err) = lock_res {
        return err.code();
    }
    let Some((row_bytes, rows, src_pitch, dst_pitch)) =
        validated_d3d9_copy_layout(mapped, &locked, region)
    else {
        // SAFETY: `LockRect` succeeded above; release the lock before failing.
        let _ = unsafe { up.UnlockRect() };
        return E_FAIL;
    };
    // SAFETY: `validated_d3d9_copy_layout` verified non-null pointers, positive bounds,
    // `src_pitch`/`dst_pitch >= row_bytes`, and `isize`-bounded row offsets across `rows`.
    unsafe {
        let src_base = mapped.pData.cast::<u8>();
        let dst_base = locked.pBits.cast::<u8>();
        if src_pitch == row_bytes && dst_pitch == row_bytes {
            core::ptr::copy_nonoverlapping(src_base, dst_base, row_bytes * rows);
        } else {
            for y in 0..rows {
                let s = src_base.add(y * src_pitch);
                let d = dst_base.add(y * dst_pitch);
                core::ptr::copy_nonoverlapping(s, d, row_bytes);
            }
        }
        up.UnlockRect().into()
    }
}

#[derive(Default)]
struct WbRetryState {
    retry_at_ms: u64,
    wait_for_frame: bool,
    frame_version: u64,
    hwnd: isize,
    warmup_retries: u8,
}

impl WbRetryState {
    fn is_ready(
        &self,
        snap_has_hwnd: impl FnOnce(isize) -> bool,
        current_frame_version: u64,
        now: u64,
    ) -> bool {
        if self.retry_at_ms == 0 || now >= self.retry_at_ms {
            return true;
        }
        if self.wait_for_frame && current_frame_version != self.frame_version {
            return true;
        }
        self.hwnd != 0 && !snap_has_hwnd(self.hwnd)
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn schedule_warmup(&mut self, hwnd: isize, current_frame_version: u64, now: u64) {
        if self.hwnd == hwnd && self.wait_for_frame && self.frame_version == current_frame_version {
            self.warmup_retries = self.warmup_retries.saturating_add(1);
        } else {
            self.warmup_retries = 1;
        }
        let delay = if self.warmup_retries <= WB_MAX_WARMUP_RETRIES {
            WB_WARMUP_RETRY_MS
        } else {
            WB_FAILURE_RETRY_MS
        };
        self.retry_at_ms = now.saturating_add(delay);
        self.wait_for_frame = true;
        self.frame_version = current_frame_version;
        self.hwnd = hwnd;
    }

    fn schedule_failure(&mut self, hwnd: isize, now: u64) {
        self.retry_at_ms = now.saturating_add(WB_FAILURE_RETRY_MS);
        self.wait_for_frame = false;
        self.frame_version = 0;
        self.hwnd = hwnd;
        self.warmup_retries = 0;
    }
}

struct WindowBackdropGpu {
    #[allow(
        dead_code,
        reason = "Retains D3D11 device & compiled shader ownership across window capture calls"
    )]
    shared_device: Arc<GlassDevice>,
    cache: WindowCaptureCache,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    context3: Option<ID3D11DeviceContext3>,
    validation_done: OwnedWinHandle,
    query: ID3D11Query,
    front: Target,
    back: Target,
    front_layers: Vec<LayerSnapshot>,
    pending_layers: Vec<LayerSnapshot>,
    front_area: RECT,
    pending_area: RECT,
    pending: bool,
    pending_current: bool,
    valid: bool,
    expected_samples: u64,
    after_pixel_upload: i64,
    retry: WbRetryState,
    warming: Vec<isize>,
    ineligible_since_ms: u64,
    enum_state: Option<LayerEnumState>,
    snap_scratch: Vec<LayerSnapshot>,
    regions_scratch: Vec<TextureRegion>,
    hits_scratch: Vec<RECT>,
}

fn create_occlusion_query(device: &ID3D11Device) -> windows::core::Result<ID3D11Query> {
    let desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_OCCLUSION,
        MiscFlags: 0,
    };
    let mut query = None;
    // SAFETY: creates D3D11 occlusion query for validating opaque window rasterization.
    unsafe { device.CreateQuery(&raw const desc, Some(&raw mut query)) }?;
    query.ok_or_else(|| windows::core::Error::from(E_FAIL))
}

impl WindowBackdropGpu {
    fn new(shared_device: Arc<GlassDevice>, wake_raw: isize) -> windows::core::Result<Self> {
        let mut cache = WindowCaptureCache::new();
        cache.bind_device(&shared_device.device)?;
        cache.set_frame_wake_event(wake_raw);
        let context3 = shared_device.context.cast::<ID3D11DeviceContext3>().ok();
        let validation_done = context3
            .as_ref()
            .map_or_else(OwnedWinHandle::null, |_| create_auto_event());
        let query = create_occlusion_query(&shared_device.device)?;
        Ok(Self {
            device: shared_device.device.clone(),
            context: shared_device.context.clone(),
            shared_device,
            cache,
            context3,
            validation_done,
            query,
            front: Target::default(),
            back: Target::default(),
            front_layers: Vec::new(),
            pending_layers: Vec::new(),
            front_area: RECT::default(),
            pending_area: RECT::default(),
            pending: false,
            pending_current: false,
            valid: false,
            expected_samples: 0,
            after_pixel_upload: 0,
            retry: WbRetryState::default(),
            warming: Vec::with_capacity(4),
            ineligible_since_ms: 0,
            enum_state: None,
            snap_scratch: Vec::with_capacity(4),
            regions_scratch: Vec::with_capacity(4),
            hits_scratch: Vec::with_capacity(4),
        })
    }

    fn supersede(&mut self) {
        self.valid = false;
        self.pending_current = false;
        let qpc = current_qpc_100ns();
        if qpc > 0 {
            self.after_pixel_upload = qpc;
        }
    }

    fn poll_occlusion(&self) -> (HRESULT, u64) {
        let mut samples = 0u64;
        // SAFETY: `D3D11_QUERY_OCCLUSION` writes a `u64` pixel sample count.
        let hr: HRESULT = unsafe {
            self.context
                .GetData(
                    &self.query,
                    Some((&raw mut samples).cast()),
                    u32::try_from(size_of::<u64>()).unwrap_or(8),
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0.cast_unsigned(),
                )
                .into()
        };
        // SAFETY: checks device health.
        if unsafe { self.device.GetDeviceRemovedReason().is_err() } {
            return (DXGI_ERROR_DEVICE_REMOVED, 0);
        }
        (hr, samples)
    }

    fn complete_validation(&mut self, changed: &mut bool) -> HRESULT {
        let (hr, samples) = self.poll_occlusion();
        if hr == S_FALSE {
            return S_FALSE;
        }
        self.pending = false;
        if hr.is_err() {
            self.valid = false;
            return E_PENDING_HR;
        }
        if !self.pending_current {
            return S_OK;
        }
        if samples != self.expected_samples {
            self.valid = false;
            let failed_hwnd = if self.pending_layers.len() == 1 {
                self.pending_layers[0].0
            } else {
                0
            };
            self.retry.schedule_failure(failed_hwnd, now_ms());
            return E_PENDING_HR;
        }
        core::mem::swap(&mut self.front, &mut self.back);
        self.front_layers.clone_from(&self.pending_layers);
        self.front_area = self.pending_area;
        self.valid = true;
        *changed = true;
        S_OK
    }
}

struct OwnedWinHandle(HANDLE);
// SAFETY: kernel event handles are synchronized by Win32.
unsafe impl Send for OwnedWinHandle {}
// SAFETY: kernel event handles may be waited/signaled across threads.
unsafe impl Sync for OwnedWinHandle {}

impl OwnedWinHandle {
    const fn null() -> Self {
        Self(HANDLE(core::ptr::null_mut()))
    }
    fn is_null(&self) -> bool {
        self.0.is_invalid() || self.0.0.is_null()
    }
}

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.is_null() && !cfg!(miri) {
            // SAFETY: owns a Win32 event or waitable timer handle closed via `CloseHandle`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn create_high_res_wait_timer() -> OwnedWinHandle {
    if cfg!(miri) {
        return OwnedWinHandle::null();
    }
    match crate::sys::m04::win32_misc::create_high_res_timer() {
        Ok(raw) => OwnedWinHandle(HANDLE(raw as *mut core::ffi::c_void)),
        Err(_) => OwnedWinHandle::null(),
    }
}

fn wait_high_res_slice(timer: &OwnedWinHandle, step: Duration) {
    if step.is_zero() {
        return;
    }
    if !cfg!(miri) && !timer.is_null() {
        let ticks = i64::try_from(step.as_nanos().div_ceil(100))
            .unwrap_or(1)
            .max(1);
        if crate::sys::m04::win32_misc::set_waitable_timer(timer.0.0 as isize, -ticks) {
            let guard_ms = u32::try_from(step.as_millis().saturating_add(5)).unwrap_or(5);
            // SAFETY: `timer.0` is an owned Win32 waitable timer handle just armed for `step`.
            let _ = unsafe { WaitForSingleObject(timer.0, guard_ms) };
            return;
        }
    }
    if step <= Duration::from_millis(2) {
        std::thread::yield_now();
    } else {
        std::thread::sleep(step.min(Duration::from_millis(1)));
    }
}

fn current_qpc_100ns() -> i64 {
    if cfg!(miri) {
        return 0;
    }
    let (mut freq, mut now) = (0i64, 0i64);
    // SAFETY: `QueryPerformanceFrequency` and `QueryPerformanceCounter` always succeed.
    unsafe {
        let _ = QueryPerformanceFrequency(&raw mut freq);
        let _ = QueryPerformanceCounter(&raw mut now);
    }
    if freq > 0 {
        const UNITS: i64 = 10_000_000;
        (now / freq) * UNITS + (now % freq) * UNITS / freq
    } else {
        0
    }
}

fn create_auto_event() -> OwnedWinHandle {
    if cfg!(miri) {
        return OwnedWinHandle::null();
    }
    // SAFETY: creates unnamed auto-reset event via `windows_sys`.
    let raw = unsafe {
        windows_sys::Win32::System::Threading::CreateEventW(
            core::ptr::null(),
            0,
            0,
            core::ptr::null(),
        )
    };
    OwnedWinHandle(HANDLE(raw))
}

#[derive(Default)]
struct UploadTracking {
    target: Target,
    hash: u64,
    width: u32,
    height: u32,
    flags: u8,
}

impl UploadTracking {
    const HAS_HASH: u8 = 1 << 0;
    const MATCHES_SUBMITTED: u8 = 1 << 1;
    const DIRTY: u8 = 1 << 2;
    const ACTIVE: u8 = 1 << 3;

    fn dirty_default() -> Self {
        Self {
            flags: Self::DIRTY,
            ..Default::default()
        }
    }

    const fn has(&self, bit: u8) -> bool {
        (self.flags & bit) != 0
    }

    fn set(&mut self, bit: u8, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    fn reset(&mut self) {
        self.target = Target::default();
        self.hash = 0;
        self.width = 0;
        self.height = 0;
        self.flags = Self::DIRTY;
    }
}

#[derive(Default)]
struct FrameRenderState {
    flags: u8,
}

impl FrameRenderState {
    const PENDING: u8 = 1 << 0;
    const DESKTOP_CHANGED: u8 = 1 << 1;
    const SOURCE_DIRTY: u8 = 1 << 2;
    const HAS_RENDERED: u8 = 1 << 3;

    const fn dirty_default() -> Self {
        Self {
            flags: Self::SOURCE_DIRTY,
        }
    }

    const fn has(&self, bit: u8) -> bool {
        (self.flags & bit) != 0
    }

    fn set(&mut self, bit: u8, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    fn can_skip(&self, frame: &GpuFrame, normalized: &GpuFrame, last: &GpuFrame) -> bool {
        self.has(Self::HAS_RENDERED)
            && !self.has(Self::SOURCE_DIRTY)
            && (frame.refract & 2) == 0
            && normalized.matches_norm(last)
    }

    fn can_skip_upload(
        &self,
        upload_dirty: bool,
        (frame, normalized, last): (&GpuFrame, &GpuFrame, &GpuFrame),
    ) -> bool {
        self.has(Self::HAS_RENDERED)
            && !upload_dirty
            && (frame.refract & 2) == 0
            && normalized.matches_norm(last)
    }
}

#[derive(Default)]
struct GpuCapture {
    duplication: Option<IDXGIOutputDuplication>,
    capture_device: Option<IDirect3DDevice>,
    capture_item: Option<GraphicsCaptureItem>,
    frame_pool: Option<Direct3D11CaptureFramePool>,
    capture_session: Option<GraphicsCaptureSession>,
    captured_frame: Option<Direct3D11CaptureFrame>,
    copied_box: RECT,
    capture_size: SizeInt32,
    capture_wait_started_ms: u64,
    desktop_texture: Option<ID3D11Texture2D>,
    desktop_view: Option<ID3D11ShaderResourceView>,
    desktop_dims: (u32, u32),
    desktop_format: DXGI_FORMAT,
    dirty_rects: Vec<RECT>,
    move_rects: Vec<DXGI_OUTDUPL_MOVE_RECT>,
}

const fn desktop_desc_matches(
    cached_dims: (u32, u32),
    cached_format: DXGI_FORMAT,
    desc: &D3D11_TEXTURE2D_DESC,
) -> bool {
    cached_dims.0 == desc.Width && cached_dims.1 == desc.Height && cached_format.0 == desc.Format.0
}

impl GpuCapture {
    fn set_desktop_texture(
        &mut self,
        (texture, view): (Option<ID3D11Texture2D>, Option<ID3D11ShaderResourceView>),
        (dims, format): ((u32, u32), DXGI_FORMAT),
    ) {
        if texture.is_some() {
            self.desktop_texture = texture;
            self.desktop_view = view;
            self.desktop_dims = dims;
            self.desktop_format = format;
        } else {
            self.clear_desktop_texture();
        }
    }

    fn clear_desktop_texture(&mut self) {
        self.desktop_view = None;
        self.desktop_texture = None;
        self.desktop_dims = (0, 0);
        self.desktop_format = DXGI_FORMAT::default();
    }

    const fn matches_desktop(&self, desc: &D3D11_TEXTURE2D_DESC) -> bool {
        self.desktop_texture.is_some()
            && desktop_desc_matches(self.desktop_dims, self.desktop_format, desc)
    }
}

#[derive(Default)]
struct GpuTrack {
    pyramid: Vec<Target>,
    reconstruction: Vec<Target>,
    resolved: Target,
    work_width: u32,
    work_height: u32,
    next_output: usize,
    output_crop: Option<(i32, i32)>,
    pending_w: i32,
    pending_h: i32,
    presented_w: i32,
    presented_h: i32,
    retry_at_ms: u64,
    capture_result: i32,
    borderless_result: i32,
    capture_interval_ticks: i64,
    capture_frames: u64,
    consumer_stalls: u64,
    small_since_ms: u64,
    staging_small_since_ms: u64,
}

impl GpuTrack {
    fn initial() -> Self {
        Self {
            capture_result: S_FALSE.0,
            borderless_result: E_NOINTERFACE.0,
            capture_interval_ticks: 166_667,
            ..Default::default()
        }
    }
}

/// D3D11 + D3D9Ex desktop backdrop & liquid-glass shader pipeline (`GpuGlass`).
pub struct GpuGlass {
    shared_device: Arc<GlassDevice>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    context1: Option<ID3D11DeviceContext1>,
    presentation_device: Option<IDirect3DDevice9Ex>,
    adapter: IDXGIAdapter1,
    adapter_name: String,
    constants: ID3D11Buffer,
    completed: ID3D11Query,
    fence_context: Option<ID3D11DeviceContext4>,
    completion_fence: Option<ID3D11Fence>,
    completion_event: OwnedWinHandle,
    query_wait_timer: OnceLock<OwnedWinHandle>,
    fence_value: u64,
    fence_result: i32,
    output: [SharedTarget; 3],
    cross_adapter: CrossAdapterOutput,
    upload: UploadTracking,
    window_backdrop: Option<WindowBackdropGpu>,
    window_frame_wake: OwnedWinHandle,
    output_desc: DXGI_OUTPUT_DESC,
    monitor: HMONITOR,
    width: i32,
    height: i32,
    state: FrameRenderState,
    last_frame: GpuFrame,
    cap: GpuCapture,
    track: GpuTrack,
}

// SAFETY: guarded by `Mutex<GpuGlass>` inside `PIPELINES` registry and D3D11 `SetMultithreadProtected(TRUE)`.
unsafe impl Send for GpuGlass {}

impl Drop for GpuGlass {
    fn drop(&mut self) {
        let cb_raw = self.constants.as_raw() as usize;
        {
            let _guard = self.shared_device.commands.lock();
            self.shared_device.bind_cache.lock().release_cb(cb_raw);
        }
        self.reset_capture();
    }
}

impl GpuGlass {
    /// Initializes D3D11 pipeline sharing D3D9Ex textures on same adapter or staging across adapters.
    ///
    /// # Errors
    /// Returns a Win32/DXGI/D3D11 `HRESULT` error if shared output, constant buffer, or query creation fails.
    pub fn initialize(
        device9: &IDirect3DDevice9Ex,
        width: i32,
        height: i32,
        render_luid: LUID,
    ) -> windows::core::Result<Self> {
        let (adapter, separate) = resolve_dxgi_adapter(device9, render_luid)?;
        Self::on_adapter(adapter, Some(device9), (width, height), separate)
    }

    /// Create a D3D11 lens for a layered window on the adapter driving its monitor.
    /// The worker reads the result through a pooled staging texture.
    ///
    /// # Errors
    /// Returns a DXGI or D3D11 error if the display or renderer is unavailable.
    pub fn for_layered_window(hwnd: isize) -> windows::core::Result<Self> {
        // SAFETY: monitor lookup accepts a null window for the primary display.
        let monitor = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
        // SAFETY: DXGI creates an owned factory and returns owned adapter and output references.
        let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }?;
        for index in 0.. {
            // SAFETY: enumeration returns an error at the end of the adapter list.
            let adapter = unsafe { factory.EnumAdapters1(index) }?;
            for output_index in 0.. {
                // SAFETY: output is owned by the selected adapter.
                let Ok(output) = (unsafe { adapter.EnumOutputs(output_index) }) else {
                    break;
                };
                // SAFETY: DXGI fills its own output description.
                if let Ok(desc) = unsafe { output.GetDesc() }
                    && desc.AttachedToDesktop.as_bool()
                    && desc.Monitor == monitor
                {
                    // Match the controller's maximum 4096px region plus two 160px margins.
                    return Self::on_adapter(adapter, None, (4416, 4416), true);
                }
            }
        }
        Err(E_FAIL.into())
    }

    fn on_adapter(
        adapter: IDXGIAdapter1,
        device9: Option<&IDirect3DDevice9Ex>,
        (width, height): (i32, i32),
        separate: bool,
    ) -> windows::core::Result<Self> {
        // SAFETY: reads `DXGI_ADAPTER_DESC1` for adapter display name.
        let adapter_desc = unsafe { adapter.GetDesc1() }?;
        let adapter_name = utf16_z_to_string(&adapter_desc.Description);
        let shared = GlassDevice::acquire(&adapter)?;
        let (output, cross_adapter) =
            create_output_targets(&shared.device, device9, (width, height), separate)?;
        let (constants, completed) = create_cb_and_query(&shared.device)?;
        let (fence_context, completion_fence, completion_event, fence_result) =
            try_create_fence(&shared.device, &shared.context);
        let context1 = shared.context.cast::<ID3D11DeviceContext1>().ok();
        Ok(Self::from_parts(
            (device9.cloned(), adapter, adapter_name, shared, context1),
            (output, cross_adapter, constants, completed),
            (
                fence_context,
                completion_fence,
                completion_event,
                fence_result,
            ),
            (width, height),
        ))
    }

    fn from_parts(
        dev: (
            Option<IDirect3DDevice9Ex>,
            IDXGIAdapter1,
            String,
            Arc<GlassDevice>,
            Option<ID3D11DeviceContext1>,
        ),
        res: (
            [SharedTarget; 3],
            CrossAdapterOutput,
            ID3D11Buffer,
            ID3D11Query,
        ),
        fence: (
            Option<ID3D11DeviceContext4>,
            Option<ID3D11Fence>,
            OwnedWinHandle,
            i32,
        ),
        dims: (i32, i32),
    ) -> Self {
        let (presentation_device, adapter, adapter_name, shared_device, context1) = dev;
        let (output, cross_adapter, constants, completed) = res;
        let (fence_context, completion_fence, completion_event, fence_result) = fence;
        let mut g = Self::empty_with_devices(
            shared_device,
            context1,
            (presentation_device, adapter, adapter_name),
            (output, cross_adapter, constants, completed),
        );
        g.fence_context = fence_context;
        g.completion_fence = completion_fence;
        g.completion_event = completion_event;
        g.fence_result = fence_result;
        (g.width, g.height) = dims;
        g
    }

    fn empty_with_devices(
        shared_device: Arc<GlassDevice>,
        context1: Option<ID3D11DeviceContext1>,
        (presentation_device, adapter, adapter_name): (
            Option<IDirect3DDevice9Ex>,
            IDXGIAdapter1,
            String,
        ),
        (output, cross_adapter, constants, completed): (
            [SharedTarget; 3],
            CrossAdapterOutput,
            ID3D11Buffer,
            ID3D11Query,
        ),
    ) -> Self {
        Self {
            device: shared_device.device.clone(),
            context: shared_device.context.clone(),
            shared_device,
            context1,
            presentation_device,
            adapter,
            adapter_name,
            constants,
            completed,
            fence_context: None,
            completion_fence: None,
            completion_event: OwnedWinHandle::null(),
            query_wait_timer: OnceLock::new(),
            fence_value: 0,
            fence_result: E_NOINTERFACE.0,
            output,
            cross_adapter,
            upload: UploadTracking::dirty_default(),
            window_backdrop: None,
            window_frame_wake: create_auto_event(),
            output_desc: DXGI_OUTPUT_DESC::default(),
            monitor: HMONITOR::default(),
            width: 0,
            height: 0,
            state: FrameRenderState::dirty_default(),
            last_frame: zero_gpu_frame(),
            cap: GpuCapture::default(),
            track: GpuTrack::initial(),
        }
    }

    /// Returns the resolved DXGI adapter name string.
    #[must_use]
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Returns maximum `(width, height)` frame bounds supported by this pipeline.
    #[must_use]
    pub const fn max_dimensions(&self) -> (i32, i32) {
        (self.width, self.height)
    }

    /// Returns the Win32 auto-reset event handle signaled on WGC window backdrop updates.
    #[must_use]
    pub fn window_wake_handle(&self) -> isize {
        self.window_frame_wake.0.0 as isize
    }

    /// Reads current pipeline diagnostics and resets the `capture_frames` delta counter.
    #[must_use]
    pub fn diagnostics(&mut self) -> GpuDiagnosticsData {
        let capture_backend = self.capture_backend();
        let delta = core::mem::take(&mut self.track.capture_frames);
        GpuDiagnosticsData {
            capture_backend,
            capture_hresult: self.track.capture_result,
            borderless_hresult: self.track.borderless_result,
            fence_hresult: self.fence_result,
            consumer_stalls: self.track.consumer_stalls,
            capture_frames_delta: delta,
        }
    }

    /// Configures an active top-left output crop `(width, height)` for layered-window readback.
    pub const fn set_output_crop(&mut self, crop: Option<(i32, i32)>) {
        self.track.output_crop = crop;
    }

    fn effective_output_size(&self, f: &GpuFrame) -> (i32, i32) {
        if self.presentation_device.is_none()
            && let Some((cw, ch)) = self.track.output_crop
        {
            return (cw.clamp(1, f.width), ch.clamp(1, f.height));
        }
        (f.width, f.height)
    }

    /// Configures WGC minimum capture update interval from `interval_ms`.
    pub fn set_interval(&mut self, interval_ms: f64) {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "clamped to 10_000..=10_000_000"
        )]
        let ticks = (interval_ms * 10_000.0)
            .round_ties_even()
            .clamp(10_000.0, 10_000_000.0) as i64;
        if ticks == self.track.capture_interval_ticks {
            return;
        }
        self.track.capture_interval_ticks = ticks;
        if let Some(ref session) = self.cap.capture_session {
            let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: ticks });
        }
    }

    /// Resets capture sessions and intermediate blur pyramid targets without losing device handles.
    pub fn reset(&mut self) {
        let cmds = Arc::clone(&self.shared_device);
        let _guard = cmds.commands.lock();
        self.shared_device.bind_cache.lock().invalidate_all();
        self.state.set(FrameRenderState::PENDING, false);
        self.reset_capture();
        self.track.pyramid.clear();
        self.track.reconstruction.clear();
        self.track.resolved = Target::default();
        if self.cross_adapter.readback.is_none() {
            self.output = Default::default();
        } else if should_shrink_staging_target(
            (self.output[0].cap_w, self.output[0].cap_h),
            (64, 64),
        ) {
            self.recreate_compact_staging(64, 64);
        }
        self.track.work_width = 0;
        self.track.work_height = 0;
        self.track.small_since_ms = 0;
        self.track.staging_small_since_ms = 0;
        self.cap.capture_wait_started_ms = 0;
        self.track.retry_at_ms = 0;
        self.track.capture_result = S_FALSE.0;
    }

    /// Renders live desktop capture (DXGI Desktop Duplication or WGC fallback) for `frame`.
    pub fn render_desktop(&mut self, frame: &GpuFrame) -> i32 {
        let cmds = Arc::clone(&self.shared_device);
        let _guard = cmds.commands.lock();
        let _dpi = DpiAwarenessGuard::enter();
        if self.state.has(FrameRenderState::PENDING) {
            return S_FALSE.0;
        }
        if !self.ensure_output(frame) || !self.acquire_desktop(frame) {
            return self.handle_capture_wait_timeout();
        }
        self.cap.capture_wait_started_ms = 0;
        if self.state.has(FrameRenderState::DESKTOP_CHANGED) {
            self.state.set(FrameRenderState::SOURCE_DIRTY, true);
        }
        self.maybe_shrink_work_targets(frame);
        let normalized = frame.normalized();
        if self.state.can_skip(frame, &normalized, &self.last_frame) {
            return S_FALSE.0;
        }
        let rebuild = !self.state.has(FrameRenderState::HAS_RENDERED)
            || self.state.has(FrameRenderState::SOURCE_DIRTY)
            || frame_geom_changed(frame, &self.last_frame);
        match self.render_captured(frame, rebuild) {
            Ok(S_OK) => {
                self.last_frame = normalized;
                self.state.set(FrameRenderState::HAS_RENDERED, true);
                self.state.set(FrameRenderState::SOURCE_DIRTY, false);
                S_OK.0
            }
            Ok(hr) => hr.0,
            Err(e) => e.code().0,
        }
    }

    fn handle_capture_wait_timeout(&mut self) -> i32 {
        let now = now_ms();
        if self.cap.capture_wait_started_ms == 0 {
            self.cap.capture_wait_started_ms = now;
        }
        if now.saturating_sub(self.cap.capture_wait_started_ms) >= 5000 {
            if self.track.capture_result < 0
                && self.track.capture_result != DXGI_ERROR_WAIT_TIMEOUT.0
            {
                return self.track.capture_result;
            }
            return ERROR_TIMEOUT_HR;
        }
        S_FALSE.0
    }

    /// Renders opaque top-level windows directly on the GPU using `WindowBackdropGpu`.
    pub fn render_windows(&mut self, frame: &GpuFrame) -> i32 {
        let cmds = Arc::clone(&self.shared_device);
        let _guard = cmds.commands.lock();
        if self.state.has(FrameRenderState::PENDING) {
            return S_FALSE.0;
        }
        if !self.upload.has(UploadTracking::ACTIVE) {
            self.reset_capture();
            self.upload.set(UploadTracking::ACTIVE, true);
        }
        self.maybe_shrink_work_targets(frame);
        match self.capture_windows_into_target(frame) {
            WindowCaptureOutcome::Ready(target, changed) => {
                self.finish_uploaded_frame_locked(frame, (target, changed), true)
            }
            WindowCaptureOutcome::UnchangedPending => S_FALSE.0,
            WindowCaptureOutcome::Pending => E_PENDING_HR.0,
        }
    }

    /// Uploads caller BGRA pixels (`stride` bytes/row) and runs Dual-Kawase + refraction.
    pub fn render_pixels(&mut self, frame: &GpuFrame, pixels: &[u8], stride: usize) -> i32 {
        if !frame.is_valid_for(self.width, self.height)
            || !valid_bgra_layout(frame.width, frame.height, stride, pixels.len())
        {
            return E_FAIL.0;
        }
        let cmds = Arc::clone(&self.shared_device);
        let _guard = cmds.commands.lock();
        if self.state.has(FrameRenderState::PENDING) {
            return S_FALSE.0;
        }
        if !self.upload.has(UploadTracking::ACTIVE) {
            self.reset_capture();
        }
        self.upload.set(UploadTracking::ACTIVE, true);
        self.maybe_shrink_work_targets(frame);
        let Some(stride_u32) = u32::try_from(stride).ok() else {
            return E_FAIL.0;
        };
        if !self.prepare_and_upload_pixels(frame, pixels, (stride, stride_u32)) {
            return E_FAIL.0;
        }
        self.finish_pixel_upload(frame)
    }

    fn prepare_and_upload_pixels(
        &mut self,
        frame: &GpuFrame,
        pixels: &[u8],
        stride: (usize, u32),
    ) -> bool {
        let (Ok(fw), Ok(fh)) = (u32::try_from(frame.width), u32::try_from(frame.height)) else {
            return false;
        };
        let size_changed = fw != self.upload.width
            || fh != self.upload.height
            || !self.upload.has(UploadTracking::HAS_HASH)
            || self.upload.target.texture.is_none();
        let caller_same = (frame.refract & 4) != 0
            && self.upload.has(UploadTracking::MATCHES_SUBMITTED)
            && !size_changed;
        let hash = if caller_same {
            self.upload.hash
        } else {
            hash_pixel_rows(pixels, frame.width, frame.height, stride.0)
        };
        let mut differs = size_changed || hash != self.upload.hash;
        if (fw > self.upload.target.width || fh > self.upload.target.height)
            && !self.grow_upload_target(fw, fh, &mut differs)
        {
            return false;
        }
        if differs {
            self.upload_subresource((fw, fh), pixels, stride.1);
            self.upload.hash = hash;
            self.upload.width = fw;
            self.upload.height = fh;
            self.upload.set(UploadTracking::HAS_HASH, true);
            self.upload.set(UploadTracking::DIRTY, true);
            self.upload.set(UploadTracking::MATCHES_SUBMITTED, false);
            self.track.capture_frames += 1;
        }
        true
    }

    fn grow_upload_target(&mut self, fw: u32, fh: u32, differs: &mut bool) -> bool {
        let max_w = u32::try_from(self.width).unwrap_or(1);
        let max_h = u32::try_from(self.height).unwrap_or(1);
        let bw = max_w.min(self.upload.target.width.max(rounded_up_bucket(fw, 128)));
        let bh = max_h.min(self.upload.target.height.max(rounded_up_bucket(fh, 64)));
        let Ok(target) = self.make_target(bw, bh, DXGI_FORMAT_B8G8R8A8_UNORM) else {
            return false;
        };
        self.upload.target = target;
        *differs = true;
        true
    }

    fn upload_subresource(&self, (fw, fh): (u32, u32), pixels: &[u8], stride_u32: u32) {
        let Some(ref tex) = self.upload.target.texture else {
            return;
        };
        let region = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: fw,
            bottom: fh,
            back: 1,
        };
        // SAFETY: updates `[0..fw, 0..fh]` subresource from validated slice `pixels`.
        unsafe {
            self.context.UpdateSubresource(
                tex,
                0,
                Some(&raw const region),
                pixels.as_ptr().cast(),
                stride_u32,
                0,
            );
        }
    }

    fn finish_pixel_upload(&mut self, frame: &GpuFrame) -> i32 {
        let tex_changed = self.cap.desktop_texture.as_ref().map(Interface::as_raw)
            != self.upload.target.texture.as_ref().map(Interface::as_raw);
        if tex_changed {
            self.upload.set(UploadTracking::DIRTY, true);
            self.cap.set_desktop_texture(
                (
                    self.upload.target.texture.clone(),
                    self.upload.target.srv.clone(),
                ),
                (
                    (self.upload.target.width, self.upload.target.height),
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                ),
            );
        }
        self.sync_uploaded_output_desc(frame);
        self.track.capture_result = S_OK.0;
        let normalized = frame.normalized();
        let upload_dirty = self.upload.has(UploadTracking::DIRTY);
        if self
            .state
            .can_skip_upload(upload_dirty, (frame, &normalized, &self.last_frame))
        {
            return S_FALSE.0;
        }
        self.commit_pixel_upload(frame, &normalized, upload_dirty)
    }

    fn commit_pixel_upload(
        &mut self,
        frame: &GpuFrame,
        normalized: &GpuFrame,
        upload_dirty: bool,
    ) -> i32 {
        let rebuild = !self.state.has(FrameRenderState::HAS_RENDERED)
            || upload_dirty
            || frame_geom_changed(frame, &self.last_frame);
        match self.render_captured(frame, rebuild) {
            Ok(S_OK) => {
                self.last_frame = *normalized;
                self.state.set(FrameRenderState::HAS_RENDERED, true);
                self.state.set(FrameRenderState::SOURCE_DIRTY, false);
                self.upload.set(UploadTracking::DIRTY, false);
                self.upload.set(UploadTracking::MATCHES_SUBMITTED, true);
                if let Some(ref mut wb) = self.window_backdrop {
                    wb.supersede();
                }
                S_OK.0
            }
            Ok(hr) => hr.0,
            Err(e) => {
                self.track.capture_result = e.code().0;
                e.code().0
            }
        }
    }

    fn sync_uploaded_output_desc(&mut self, frame: &GpuFrame) {
        self.output_desc.DesktopCoordinates = RECT {
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
        };
        self.output_desc.Rotation = DXGI_MODE_ROTATION_IDENTITY;
    }

    fn finish_uploaded_frame_locked(
        &mut self,
        frame: &GpuFrame,
        (composed, changed): (Target, bool),
        count_cap: bool,
    ) -> i32 {
        let tex_changed = self.cap.desktop_texture.as_ref().map(Interface::as_raw)
            != composed.texture.as_ref().map(Interface::as_raw);
        if tex_changed || changed {
            self.state.set(FrameRenderState::SOURCE_DIRTY, true);
        }
        self.cap.set_desktop_texture(
            (composed.texture, composed.srv),
            (
                (composed.width, composed.height),
                DXGI_FORMAT_B8G8R8A8_UNORM,
            ),
        );
        self.upload.set(UploadTracking::ACTIVE, true);
        self.sync_uploaded_output_desc(frame);
        let normalized = frame.normalized();
        if self.state.can_skip(frame, &normalized, &self.last_frame) {
            return S_FALSE.0;
        }
        let rebuild = !self.state.has(FrameRenderState::HAS_RENDERED)
            || self.state.has(FrameRenderState::SOURCE_DIRTY)
            || frame_geom_changed(frame, &self.last_frame);
        match self.render_captured(frame, rebuild) {
            Ok(S_OK) => {
                self.last_frame = normalized;
                self.state.set(FrameRenderState::HAS_RENDERED, true);
                self.state.set(FrameRenderState::SOURCE_DIRTY, false);
                if count_cap {
                    self.track.capture_frames += 1;
                }
                S_OK.0
            }
            Ok(hr) => hr.0,
            Err(e) => e.code().0,
        }
    }

    /// Waits up to `timeout_ms` for pending GPU completion via short bounded poll then fence/query wait.
    #[must_use]
    pub fn wait_ready(&self, timeout_ms: u32) -> i32 {
        if !self.state.has(FrameRenderState::PENDING) {
            return S_FALSE.0;
        }
        let cur = self.completion_ready();
        if cur != S_FALSE.0 || timeout_ms == 0 {
            return cur;
        }
        let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
        let fast = poll_ready_briefly(deadline, || self.completion_ready());
        if fast != S_FALSE.0 || Instant::now() >= deadline {
            return fast;
        }
        if let Some(ref fence) = self.completion_fence
            && !self.completion_event.is_null()
        {
            return self.wait_fence_event_until(fence, deadline);
        }
        self.wait_query_until(deadline)
    }

    fn wait_fence_event_until(&self, fence: &ID3D11Fence, deadline: Instant) -> i32 {
        // SAFETY: resets completion event and binds it to `fence_value`.
        unsafe {
            let _ = ResetEvent(self.completion_event.0);
            if let Err(e) = fence.SetEventOnCompletion(self.fence_value, self.completion_event.0) {
                return e.code().0;
            }
        }
        self.poll_fence_until(deadline)
    }

    fn wait_query_until(&self, deadline: Instant) -> i32 {
        let timer = self
            .query_wait_timer
            .get_or_init(create_high_res_wait_timer);
        loop {
            let cur = self.completion_ready();
            if cur != S_FALSE.0 {
                return cur;
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return S_FALSE.0;
            };
            wait_high_res_slice(timer, rem.min(QUERY_WAIT_STEP));
        }
    }

    fn poll_fence_until(&self, deadline: Instant) -> i32 {
        loop {
            let cur = self.completion_ready();
            if cur != S_FALSE.0 {
                return cur;
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return S_FALSE.0;
            };
            let wait_ms = u32::try_from(rem.as_micros().div_ceil(1000))
                .unwrap_or(1)
                .max(1);
            // SAFETY: waits on owned `completion_event`.
            let res = unsafe { WaitForSingleObject(self.completion_event.0, wait_ms) };
            if res == WAIT_FAILED {
                return E_FAIL.0;
            }
            // SAFETY: verifies device was not removed while waiting.
            if let Err(e) = unsafe { self.device.GetDeviceRemovedReason() } {
                return e.code().0;
            }
            if res == WAIT_TIMEOUT {
                return self.completion_ready();
            }
        }
    }

    /// Copy a completed top-left crop to tightly packed BGRA bytes for a layered window.
    /// Returns `S_FALSE` if the worker should retry later, without blocking the UI.
    pub fn read_bgra(&mut self, width: i32, height: i32, pixels: &mut [u8]) -> i32 {
        let ready = self.completion_ready();
        if ready != S_OK.0 {
            return ready;
        }
        let row_bytes = (width.cast_unsigned() as usize).saturating_mul(4);
        if self.presentation_device.is_some()
            || width > self.track.pending_w
            || height > self.track.pending_h
            || !valid_bgra_layout(width, height, row_bytes, pixels.len())
        {
            return E_FAIL.0;
        }
        let rows = height.cast_unsigned() as usize;
        let _guard = self.shared_device.commands.lock();
        let hr = self.cross_adapter.with_readback(&self.context, |mapped| {
            // SAFETY: the completed copy covers the pending rectangle and both
            // crop dimensions and destination size were checked above.
            unsafe { copy_mapped_rows(mapped, pixels, row_bytes, rows) }
        });
        if hr == S_OK {
            self.state.set(FrameRenderState::PENDING, false);
        }
        hr.0
    }

    /// Copies a completed D3D11 rendered frame onto the caller's D3D9 surface.
    pub fn present_ready(&mut self, destination: &IDirect3DSurface9) -> i32 {
        let ready = self.completion_ready();
        if ready != S_OK.0 {
            return ready;
        }
        let Some(presenter) = self.presentation_device.as_ref() else {
            return E_FAIL.0;
        };
        let region = self.present_region();
        if self.track.presented_w == 0 || self.track.presented_h == 0 {
            // SAFETY: clears the D3D9 render target before the first sub-rect copy.
            let _ = unsafe { presenter.ColorFill(destination, core::ptr::null(), 0) };
        }
        if self.cross_adapter.readback.is_some() {
            return self.present_cross_adapter(destination, region);
        }
        self.present_shared_surface(destination, region)
    }

    fn present_cross_adapter(&mut self, destination: &IDirect3DSurface9, region: RECT) -> i32 {
        let Some(presenter) = &self.presentation_device else {
            return E_FAIL.0;
        };
        let _guard = self.shared_device.commands.lock();
        let hr = self
            .cross_adapter
            .present((&self.context, presenter), destination, region);
        if hr == S_OK {
            self.track.presented_w = self.track.pending_w;
            self.track.presented_h = self.track.pending_h;
            self.state.set(FrameRenderState::PENDING, false);
        }
        hr.0
    }

    fn present_shared_surface(&mut self, destination: &IDirect3DSurface9, region: RECT) -> i32 {
        let target = &mut self.output[self.track.next_output];
        let Some(ref src_surf) = target.surface9 else {
            return E_FAIL.0;
        };
        let Some(presenter) = &self.presentation_device else {
            return E_FAIL.0;
        };
        // SAFETY: copies completed shared D3D9 surface to WPF's render target.
        if let Err(e) = unsafe {
            presenter.StretchRect(
                src_surf,
                &raw const region,
                destination,
                &raw const region,
                D3DTEXF_NONE,
            )
        } {
            return e.code().0;
        }
        self.track.presented_w = self.track.pending_w;
        self.track.presented_h = self.track.pending_h;
        if let Some(ref q) = target.consumed {
            // SAFETY: issues consumer D3D9 event query and flushes copy command.
            unsafe {
                if let Err(e) = q.Issue(D3DISSUE_END) {
                    return e.code().0;
                }
                let hr: HRESULT = q.GetData(core::ptr::null_mut(), 0, D3DGETDATA_FLUSH).into();
                if hr.is_err() {
                    return hr.0;
                }
                target.awaiting_consumer = hr != S_OK;
            }
        }
        self.track.next_output = (self.track.next_output + 1) % self.output.len();
        self.state.set(FrameRenderState::PENDING, false);
        S_OK.0
    }

    /// Checks whether the in-flight GPU work completed (`S_OK` when done, `S_FALSE` when pending).
    #[must_use]
    pub fn completion_ready(&self) -> i32 {
        if !self.state.has(FrameRenderState::PENDING) {
            return S_FALSE.0;
        }
        if let Some(ref fence) = self.completion_fence
            && !self.completion_event.is_null()
        {
            // SAFETY: `ID3D11Fence::GetCompletedValue` is free-threaded.
            let val = unsafe { fence.GetCompletedValue() };
            if val == u64::MAX {
                // SAFETY: checks device removal reason.
                return unsafe { self.device.GetDeviceRemovedReason() }
                    .map_or_else(|e| e.code().0, |()| S_FALSE.0);
            }
            return if val >= self.fence_value {
                S_OK.0
            } else {
                S_FALSE.0
            };
        }
        self.poll_event_query_ready()
    }

    fn poll_event_query_ready(&self) -> i32 {
        let _guard = self.shared_device.commands.lock();
        let mut ready = 0i32;
        // SAFETY: `D3D11_QUERY_EVENT` writes a 4-byte `BOOL`.
        let hr: HRESULT = unsafe {
            self.context
                .GetData(
                    &self.completed,
                    Some((&raw mut ready).cast()),
                    4,
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0.cast_unsigned(),
                )
                .into()
        };
        if hr.is_err() {
            return hr.0;
        }
        if hr == S_OK && ready != 0 {
            S_OK.0
        } else {
            S_FALSE.0
        }
    }

    /// Returns active capture backend (`0 = waiting`, `1 = DXGI`, `2 = WGC`).
    #[must_use]
    pub const fn capture_backend(&self) -> i32 {
        match (
            self.cap.frame_pool.is_some(),
            self.cap.duplication.is_some(),
        ) {
            (true, _) => 2,
            (false, true) => 1,
            (false, false) => 0,
        }
    }

    /// Returns total consumer stall count.
    #[must_use]
    pub const fn consumer_stalls(&self) -> u64 {
        self.track.consumer_stalls
    }

    fn reset_capture(&mut self) {
        self.window_backdrop = None;
        if let Some(f) = self.cap.captured_frame.take() {
            let _ = f.Close();
        }
        self.cap.copied_box = RECT::default();
        if let Some(s) = self.cap.capture_session.take() {
            let _ = s.Close();
        }
        if let Some(p) = self.cap.frame_pool.take() {
            let _ = p.Close();
        }
        self.cap.capture_item = None;
        self.cap.capture_device = None;
        self.cap.duplication = None;
        self.cap.clear_desktop_texture();
        self.monitor = HMONITOR::default();
        self.upload.reset();
        self.state.set(FrameRenderState::HAS_RENDERED, false);
        self.state.set(FrameRenderState::SOURCE_DIRTY, true);
    }

    fn present_region(&self) -> RECT {
        let slot_idx = if self.cross_adapter.readback.is_some() {
            0
        } else {
            self.track.next_output
        };
        let slot = &self.output[slot_idx];
        compute_present_region(
            (self.track.pending_w, self.track.pending_h),
            (self.track.presented_w, self.track.presented_h),
            (slot.cap_w, slot.cap_h),
        )
    }

    /// Returns whether the cross-adapter staging texture is oversized relative to `(width, height)`.
    #[must_use]
    pub fn has_oversized_staging(&self, width: i32, height: i32) -> bool {
        if self.cross_adapter.readback.is_none() {
            return false;
        }
        let (req_w, req_h) = self.required_output_dims(
            u32::try_from(width.max(1)).unwrap_or(1),
            u32::try_from(height.max(1)).unwrap_or(1),
        );
        should_shrink_staging_target((self.output[0].cap_w, self.output[0].cap_h), (req_w, req_h))
    }

    /// Recreates an oversized cross-adapter staging texture to match the compact output crop.
    pub fn trim_staging_for_crop(&mut self, width: i32, height: i32) {
        let cmds = Arc::clone(&self.shared_device);
        let _guard = cmds.commands.lock();
        if self.cross_adapter.readback.is_none() || self.state.has(FrameRenderState::PENDING) {
            return;
        }
        let (req_w, req_h) = self.required_output_dims(
            u32::try_from(width.max(1)).unwrap_or(1),
            u32::try_from(height.max(1)).unwrap_or(1),
        );
        if should_shrink_staging_target(
            (self.output[0].cap_w, self.output[0].cap_h),
            (req_w, req_h),
        ) {
            self.recreate_compact_staging(req_w, req_h);
        }
    }

    fn maybe_shrink_work_targets(&mut self, frame: &GpuFrame) {
        let cur_px =
            u64::try_from(frame.width).unwrap_or(0) * u64::try_from(frame.height).unwrap_or(0) * 2;
        let work_px = u64::from(self.track.work_width) * u64::from(self.track.work_height);
        if self.track.work_width > 0 && cur_px < work_px {
            let now = now_ms();
            if self.track.small_since_ms == 0 {
                self.track.small_since_ms = now;
            }
            if now.saturating_sub(self.track.small_since_ms) >= 1000 {
                self.release_oversized_targets(cur_px);
            }
        } else {
            self.track.small_since_ms = 0;
        }
        self.maybe_shrink_staging_target(frame);
    }

    fn maybe_shrink_staging_target(&mut self, frame: &GpuFrame) {
        if self.cross_adapter.readback.is_none() || self.state.has(FrameRenderState::PENDING) {
            return;
        }
        let (out_w, out_h) = self.effective_output_size(frame);
        let (req_w, req_h) = self.required_output_dims(
            u32::try_from(out_w).unwrap_or(1),
            u32::try_from(out_h).unwrap_or(1),
        );
        if should_shrink_staging_target(
            (self.output[0].cap_w, self.output[0].cap_h),
            (req_w, req_h),
        ) {
            let now = now_ms();
            if self.track.staging_small_since_ms == 0 {
                self.track.staging_small_since_ms = now;
            }
            if now.saturating_sub(self.track.staging_small_since_ms) >= STAGING_SHRINK_DELAY_MS {
                self.recreate_compact_staging(req_w, req_h);
            }
        } else {
            self.track.staging_small_since_ms = 0;
        }
    }

    fn recreate_compact_staging(&mut self, req_w: u32, req_h: u32) {
        if let Ok((out, cross)) = create_cross_adapter_output(
            &self.device,
            self.presentation_device.as_ref(),
            req_w,
            req_h,
        ) {
            self.output = out;
            self.cross_adapter = cross;
            self.track.staging_small_since_ms = 0;
            crate::sys::memory::trim_working_set_debounced();
        }
    }

    fn release_oversized_targets(&mut self, cur_px: u64) {
        self.track.work_width = 0;
        self.track.work_height = 0;
        self.track.pyramid.clear();
        self.track.reconstruction.clear();
        self.track.resolved = Target::default();
        if u64::from(self.upload.target.width) * u64::from(self.upload.target.height) > cur_px {
            self.upload.target = Target::default();
            self.upload.set(UploadTracking::DIRTY, true);
        }
        if !self.state.has(FrameRenderState::PENDING) && self.cross_adapter.readback.is_none() {
            let min_keep = cur_px.max(256 * 128);
            for slot in &mut self.output {
                if !slot.awaiting_consumer
                    && u64::from(slot.cap_w) * u64::from(slot.cap_h) > min_keep
                {
                    *slot = SharedTarget::default();
                }
            }
        }
        if let Some(ref mut wb) = self.window_backdrop {
            wb.cache.prune_expired();
        }
        self.state.set(FrameRenderState::SOURCE_DIRTY, true);
        self.track.small_since_ms = 0;
        crate::sys::memory::trim_working_set_debounced();
    }

    fn make_target(&self, w: u32, h: u32, format: DXGI_FORMAT) -> windows::core::Result<Target> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w.max(1),
            Height: h.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)
                .0
                .cast_unsigned(),
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut tex, mut srv, mut rtv) = (None, None, None);
        // SAFETY: creates default-pool RT/SRV texture + views.
        unsafe {
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut tex))?;
            if let Some(ref t) = tex {
                self.device
                    .CreateShaderResourceView(t, None, Some(&raw mut srv))?;
                self.device
                    .CreateRenderTargetView(t, None, Some(&raw mut rtv))?;
            }
        }
        Ok(Target {
            texture: tex,
            srv,
            rtv,
            width: desc.Width,
            height: desc.Height,
        })
    }

    fn bind_common_fullscreen_state(&self) {
        let cb_raw = self.constants.as_raw() as usize;
        let mut cache = self.shared_device.bind_cache.lock();
        if !cache.common_bound {
            let smps = [Some(self.shared_device.sampler.clone())];
            // SAFETY: binds invariant D3D11 pipeline state once under `commands`.
            unsafe {
                self.context.PSSetSamplers(0, Some(&smps));
                self.context.OMSetBlendState(None, None, u32::MAX);
                self.context.OMSetDepthStencilState(None, 0);
                self.context.GSSetShader(None, None);
                self.context.HSSetShader(None, None);
                self.context.DSSetShader(None, None);
                self.context.RSSetState(&self.shared_device.rasterizer);
                self.context.IASetInputLayout(None);
                self.context
                    .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                self.context.VSSetShader(&self.shared_device.vertex, None);
            }
            cache.common_bound = true;
            cache.scissor_enabled = false;
        }
        if cache.bound_cb != cb_raw {
            let cbs = [Some(self.constants.clone())];
            // SAFETY: binds this pipeline's constant buffer at slot `b0` under `commands`.
            unsafe { self.context.PSSetConstantBuffers(0, Some(&cbs)) };
            cache.bound_cb = cb_raw;
        }
    }

    fn set_rasterizer_state(&self, scissor: Option<(i32, i32)>) {
        let mut cache = self.shared_device.bind_cache.lock();
        match scissor {
            Some((w, h)) => {
                if !cache.scissor_enabled {
                    // SAFETY: enables scissor rasterizer state under `commands`.
                    unsafe {
                        self.context
                            .RSSetState(&self.shared_device.scissor_rasterizer);
                    }
                    cache.scissor_enabled = true;
                }
                if cache.scissor_size != (w, h) {
                    let rect = RECT {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: h,
                    };
                    // SAFETY: updates scissor rect `[0..w, 0..h]` under `commands`.
                    unsafe { self.context.RSSetScissorRects(Some(&[rect])) };
                    cache.scissor_size = (w, h);
                }
            }
            None if cache.scissor_enabled => {
                // SAFETY: restores non-scissored rasterizer state under `commands`.
                unsafe { self.context.RSSetState(&self.shared_device.rasterizer) };
                cache.scissor_enabled = false;
            }
            None => {}
        }
    }

    fn draw_pass_bound(
        &self,
        inputs: (&TextureInput<'_>, &TextureInput<'_>),
        (dest, viewport): (Option<&ID3D11RenderTargetView>, (f32, f32, u32, u32)),
        (shader, data): (&ID3D11PixelShader, &mut ShaderConstants),
    ) {
        let (src, detail) = inputs;
        set_region(&mut data.source_region, src);
        set_region(&mut data.detail_region, detail);
        self.apply_pass_bindings_and_draw((src, detail), (dest, viewport), (shader, data));
    }

    fn sync_pass_cb_and_rtv(
        &self,
        cache: &mut DeviceBindCache,
        dest: Option<&ID3D11RenderTargetView>,
        data: &ShaderConstants,
    ) {
        let cb_raw = self.constants.as_raw() as usize;
        let cb_same = cache
            .last_cb_upload
            .as_ref()
            .is_some_and(|(id, prev)| *id == cb_raw && shader_constants_eq(prev, data));
        if !cb_same {
            // SAFETY: updates `self.constants` with current pass constants under `commands`.
            unsafe {
                self.context.UpdateSubresource(
                    &self.constants,
                    0,
                    None,
                    (&raw const *data).cast(),
                    0,
                    0,
                );
            }
            cache.last_cb_upload = Some((cb_raw, *data));
        }
        let rtv_raw = dest.map_or(0, |r| r.as_raw() as usize);
        if cache.bound_rtv != rtv_raw {
            let rtv_slice = [dest.cloned()];
            // SAFETY: binds pass render target under `commands`.
            unsafe { self.context.OMSetRenderTargets(Some(&rtv_slice), None) };
            cache.bound_rtv = rtv_raw;
        }
    }

    fn apply_pass_bindings_and_draw(
        &self,
        (src, detail): (&TextureInput<'_>, &TextureInput<'_>),
        (dest, viewport): (Option<&ID3D11RenderTargetView>, (f32, f32, u32, u32)),
        (shader, data): (&ID3D11PixelShader, &ShaderConstants),
    ) {
        let mut cache = self.shared_device.bind_cache.lock();
        self.sync_pass_cb_and_rtv(&mut cache, dest, data);
        let vp_key = (
            viewport.0.to_bits(),
            viewport.1.to_bits(),
            viewport.2,
            viewport.3,
        );
        if cache.bound_vp != Some(vp_key) {
            let vp = D3D11_VIEWPORT {
                TopLeftX: viewport.0,
                TopLeftY: viewport.1,
                Width: u32_f32(viewport.2),
                Height: u32_f32(viewport.3),
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            // SAFETY: binds viewport matching pass dimensions under `commands`.
            unsafe {
                self.context
                    .RSSetViewports(Some(core::slice::from_ref(&vp)));
            }
            cache.bound_vp = Some(vp_key);
        }
        let ps_raw = shader.as_raw() as usize;
        if cache.bound_ps != ps_raw {
            // SAFETY: binds pixel shader owned by `shared_device` under `commands`.
            unsafe { self.context.PSSetShader(shader, None) };
            cache.bound_ps = ps_raw;
        }
        let srvs = [src.view.cloned(), detail.view.cloned()];
        // SAFETY: invariant pipeline state is bound and SRVs/RTV are non-aliasing.
        unsafe {
            self.context.PSSetShaderResources(0, Some(&srvs));
            self.context.Draw(3, 0);
        }
    }

    fn unbind_fullscreen_io(&self) {
        let empty: [Option<ID3D11ShaderResourceView>; 2] = [None, None];
        // SAFETY: clears PS SRVs and OM RTVs after a fullscreen pass sequence completes.
        unsafe {
            self.context.PSSetShaderResources(0, Some(&empty));
            self.context.OMSetRenderTargets(None, None);
        }
        self.shared_device.bind_cache.lock().clear_io();
    }

    fn ensure_output(&mut self, frame: &GpuFrame) -> bool {
        let region = RECT {
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
        };
        // SAFETY: queries monitor containing `region`.
        let wanted = unsafe { MonitorFromRect(&raw const region, MONITOR_DEFAULTTONEAREST) };
        if wanted == self.monitor
            && (self.cap.duplication.is_some() || self.cap.frame_pool.is_some())
        {
            return true;
        }
        self.reset_capture();
        let now = now_ms();
        if now < self.track.retry_at_ms {
            return false;
        }
        self.track.retry_at_ms = now + 1000;
        self.try_open_dxgi_or_wgc(wanted)
    }

    fn try_open_dxgi_or_wgc(&mut self, wanted: HMONITOR) -> bool {
        for idx in 0.. {
            // SAFETY: enumerates outputs on adapter until `DXGI_ERROR_NOT_FOUND`.
            let Ok(out) = (unsafe { self.adapter.EnumOutputs(idx) }) else {
                break;
            };
            // SAFETY: reads `DXGI_OUTPUT_DESC` for `out`.
            let Ok(desc) = (unsafe { out.GetDesc() }) else {
                continue;
            };
            if desc.Monitor != wanted || !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            let hr = duplicate_dxgi_output(&out, &self.device, &mut self.cap.duplication);
            self.track.capture_result = hr.0;
            if hr == DXGI_ERROR_UNSUPPORTED || hr == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE {
                return self.start_graphics_capture(wanted);
            }
            if hr == E_ACCESSDENIED {
                // Transient desktop switch (Win+L / UAC): recover quickly (~75 ms) instead of 1 s stall.
                self.track.retry_at_ms = now_ms() + 75;
                return false;
            }
            if hr.is_err() {
                return false;
            }
            self.output_desc = desc;
            self.monitor = wanted;
            self.track.retry_at_ms = 0;
            return true;
        }
        self.start_graphics_capture(wanted)
    }

    fn start_graphics_capture(&mut self, wanted: HMONITOR) -> bool {
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(40),
            ..Default::default()
        };
        // SAFETY: fills monitor bounds for `wanted`.
        if unsafe { !GetMonitorInfoW(wanted, &raw mut info).as_bool() } {
            return false;
        }
        ensure_mta();
        let borderless = request_borderless_once();
        self.track.borderless_result = borderless.0;
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) || borderless.0 != 0 {
            self.track.capture_result = if borderless.0 < 0 {
                borderless.0
            } else {
                DXGI_ERROR_UNSUPPORTED.0
            };
            return false;
        }
        self.reset_capture();
        let Some((cap_dev, item, pool, session, size)) = self.open_wgc_monitor_session(wanted)
        else {
            return false;
        };
        self.cap.capture_device = Some(cap_dev);
        self.cap.capture_item = Some(item);
        self.cap.frame_pool = Some(pool);
        self.cap.capture_session = Some(session);
        self.cap.capture_size = size;
        self.output_desc.DesktopCoordinates = info.rcMonitor;
        self.output_desc.Rotation = DXGI_MODE_ROTATION_IDENTITY;
        self.monitor = wanted;
        self.track.retry_at_ms = 0;
        self.track.capture_result = S_FALSE.0;
        true
    }

    fn open_wgc_monitor_session(
        &mut self,
        wanted: HMONITOR,
    ) -> Option<(
        IDirect3DDevice,
        GraphicsCaptureItem,
        Direct3D11CaptureFramePool,
        GraphicsCaptureSession,
        SizeInt32,
    )> {
        let interop =
            windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
        // SAFETY: creates `GraphicsCaptureItem` for desktop monitor `wanted`.
        let item = unsafe { interop.CreateForMonitor::<GraphicsCaptureItem>(wanted) }.ok()?;
        let dxgi = self.device.cast::<IDXGIDevice>().ok()?;
        // SAFETY: wraps DXGI device in WinRT `IDirect3DDevice`.
        let insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.ok()?;
        let cap_dev = insp.cast::<IDirect3DDevice>().ok()?;
        let size = item.Size().ok()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &cap_dev,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .ok()?;
        let Ok(session) = pool.CreateCaptureSession(&item) else {
            let _ = pool.Close();
            return None;
        };
        if !start_borderless_wgc_session(&session, &pool, self.track.capture_interval_ticks) {
            return None;
        }
        Some((cap_dev, item, pool, session, size))
    }

    fn acquire_desktop(&mut self, frame: &GpuFrame) -> bool {
        self.state.set(FrameRenderState::DESKTOP_CHANGED, false);
        if self.cap.frame_pool.is_some() {
            self.acquire_wgc_monitor_frame(frame)
        } else {
            self.acquire_dxgi_duplication_frame(frame)
        }
    }

    fn acquire_wgc_monitor_frame(&mut self, requested: &GpuFrame) -> bool {
        let Some(ref pool) = self.cap.frame_pool else {
            return false;
        };
        let Some(frame) = drain_wgc_monitor_pool(pool) else {
            return self.recopy_held_frame(requested);
        };
        let Ok(size) = frame.ContentSize() else {
            let _ = frame.Close();
            return self.recopy_held_frame(requested);
        };
        if size.Width <= 0 || size.Height <= 0 {
            let _ = frame.Close();
            return self.recopy_held_frame(requested);
        }
        if size.Width != self.cap.capture_size.Width || size.Height != self.cap.capture_size.Height
        {
            let _ = frame.Close();
            self.reset_capture();
            return false;
        }
        self.commit_wgc_frame(requested, frame, size)
    }

    fn commit_wgc_frame(
        &mut self,
        requested: &GpuFrame,
        frame: Direct3D11CaptureFrame,
        size: SizeInt32,
    ) -> bool {
        let Some((acquired, acq_desc)) = surface_texture_and_desc(&frame) else {
            let _ = frame.Close();
            return self.recopy_held_frame(requested);
        };
        let (Ok(sw), Ok(sh)) = (u32::try_from(size.Width), u32::try_from(size.Height)) else {
            let _ = frame.Close();
            return self.recopy_held_frame(requested);
        };
        if acq_desc.Width != sw || acq_desc.Height != sh {
            let _ = frame.Close();
            return self.recopy_held_frame(requested);
        }
        if !self.ensure_desktop_texture(&acq_desc) {
            let _ = frame.Close();
            return false;
        }
        let needed = needed_box(
            requested,
            self.output_desc.DesktopCoordinates,
            acq_desc.Width,
            acq_desc.Height,
        );
        let box_rect = expand_box(needed, acq_desc.Width, acq_desc.Height);
        self.copy_box_from(&acquired, box_rect);
        if let Some(prev) = self.cap.captured_frame.take() {
            let _ = prev.Close();
        }
        self.cap.captured_frame = Some(frame);
        self.cap.copied_box = box_rect;
        self.track.capture_frames += 1;
        self.state.set(FrameRenderState::DESKTOP_CHANGED, true);
        self.track.capture_result = S_OK.0;
        true
    }

    fn recopy_held_frame(&mut self, requested: &GpuFrame) -> bool {
        if self.cap.desktop_texture.is_none() {
            return false;
        }
        let Some(ref held_frame) = self.cap.captured_frame else {
            return true;
        };
        let (dw, dh) = self.cap.desktop_dims;
        if dw == 0 || dh == 0 {
            return false;
        }
        let needed = needed_box(requested, self.output_desc.DesktopCoordinates, dw, dh);
        if box_contains(self.cap.copied_box, needed) {
            return true;
        }
        let Some((held, held_desc)) = surface_texture_and_desc(held_frame) else {
            return true;
        };
        if !self.cap.matches_desktop(&held_desc) {
            return true;
        }
        let box_rect = expand_box(needed, dw, dh);
        self.copy_box_from(&held, box_rect);
        self.cap.copied_box = box_rect;
        self.state.set(FrameRenderState::DESKTOP_CHANGED, true);
        true
    }

    fn acquire_dxgi_duplication_frame(&mut self, requested: &GpuFrame) -> bool {
        let Some(ref dup) = self.cap.duplication else {
            return false;
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: non-blocking acquire (`0 ms` timeout) paired with `ReleaseFrame`.
        let res = unsafe { dup.AcquireNextFrame(0, &raw mut info, &raw mut resource) };
        if let Err(err) = res {
            self.track.capture_result = err.code().0;
            if err.code() == DXGI_ERROR_WAIT_TIMEOUT {
                return self.cap.desktop_texture.is_some();
            }
            if err.code() == DXGI_ERROR_ACCESS_LOST {
                self.reset_capture();
            }
            return false;
        }
        self.track.capture_result = S_OK.0;
        let ok = self.process_dxgi_frame(requested, &info, resource);
        if let Some(ref dup_rel) = self.cap.duplication {
            // SAFETY: pairs successful `AcquireNextFrame` above.
            unsafe {
                let _ = dup_rel.ReleaseFrame();
            }
        }
        ok
    }

    fn process_dxgi_frame(
        &mut self,
        requested: &GpuFrame,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
    ) -> bool {
        let Some(res) = resource else { return false };
        let needs_copy =
            info.LastPresentTime != 0 || !self.state.has(FrameRenderState::HAS_RENDERED);
        if !needs_copy && self.cap.desktop_texture.is_some() {
            return true;
        }
        let Ok(acquired) = res.cast::<ID3D11Texture2D>() else {
            return false;
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: reads `IDXGIResource` texture descriptor.
        unsafe { acquired.GetDesc(&raw mut desc) };
        if !self.ensure_desktop_texture(&desc) {
            return false;
        }
        if needs_copy {
            self.track.capture_frames += 1;
            self.copy_dxgi_dirty_or_full(requested, &acquired, info);
        }
        true
    }

    fn copy_dxgi_dirty_or_full(
        &mut self,
        requested: &GpuFrame,
        acquired: &ID3D11Texture2D,
        info: &DXGI_OUTDUPL_FRAME_INFO,
    ) {
        let (full, dirty_bytes, move_bytes) = self.read_dxgi_metadata(info);
        let Some(ref desktop_tex) = self.cap.desktop_texture else {
            return;
        };
        if full {
            // SAFETY: full desktop texture copy onto our internal shader resource texture.
            unsafe {
                self.context.CopyResource(desktop_tex, acquired);
            }
            self.state.set(FrameRenderState::DESKTOP_CHANGED, true);
            return;
        }
        let dc = self.output_desc.DesktopCoordinates;
        let region = RECT {
            left: requested.x - dc.left,
            top: requested.y - dc.top,
            right: requested.x - dc.left + requested.width,
            bottom: requested.y - dc.top + requested.height,
        };
        let rotated = self.output_desc.Rotation != DXGI_MODE_ROTATION_IDENTITY;
        let d_count = (usize::try_from(dirty_bytes).unwrap_or(0) / size_of::<RECT>())
            .min(self.cap.dirty_rects.len());
        let m_count = (usize::try_from(move_bytes).unwrap_or(0)
            / size_of::<DXGI_OUTDUPL_MOVE_RECT>())
        .min(self.cap.move_rects.len());
        let ctx_tex = (&self.context, desktop_tex, acquired);
        let mut changed = false;
        for &r in &self.cap.dirty_rects[..d_count] {
            changed |= copy_dirty_subrect(ctx_tex, r, region, rotated);
        }
        for mv in &self.cap.move_rects[..m_count] {
            changed |= copy_dirty_subrect(ctx_tex, mv.DestinationRect, region, rotated);
        }
        if changed {
            self.state.set(FrameRenderState::DESKTOP_CHANGED, true);
        }
    }

    fn read_dxgi_metadata(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO) -> (bool, u32, u32) {
        if !self.state.has(FrameRenderState::HAS_RENDERED) || info.TotalMetadataBufferSize == 0 {
            return (true, 0, 0);
        }
        let Some(ref dup) = self.cap.duplication else {
            return (true, 0, 0);
        };
        let n = (info.TotalMetadataBufferSize as usize) / size_of::<RECT>() + 1;
        let m = (info.TotalMetadataBufferSize as usize) / size_of::<DXGI_OUTDUPL_MOVE_RECT>() + 1;
        self.cap.dirty_rects.resize(n, RECT::default());
        self.cap
            .move_rects
            .resize(m, DXGI_OUTDUPL_MOVE_RECT::default());
        let (mut dirty_bytes, mut move_bytes) = (0u32, 0u32);
        let d_cap = u32::try_from(self.cap.dirty_rects.len() * size_of::<RECT>()).unwrap_or(0);
        let m_cap = u32::try_from(self.cap.move_rects.len() * size_of::<DXGI_OUTDUPL_MOVE_RECT>())
            .unwrap_or(0);
        // SAFETY: retrieves DXGI dirty & move rectangles into adequately sized buffers.
        let err = unsafe {
            dup.GetFrameDirtyRects(
                d_cap,
                self.cap.dirty_rects.as_mut_ptr(),
                &raw mut dirty_bytes,
            )
            .is_err()
                || dup
                    .GetFrameMoveRects(m_cap, self.cap.move_rects.as_mut_ptr(), &raw mut move_bytes)
                    .is_err()
        };
        (err, dirty_bytes, move_bytes)
    }

    fn ensure_desktop_texture(&mut self, acquired_desc: &D3D11_TEXTURE2D_DESC) -> bool {
        if self.cap.matches_desktop(acquired_desc) {
            return true;
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_DEFAULT,
            CPUAccessFlags: 0,
            MiscFlags: 0,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0.cast_unsigned(),
            ..*acquired_desc
        };
        let (mut tex, mut srv) = (None, None);
        // SAFETY: allocates shader-readable internal desktop copy texture + SRV.
        let ok = unsafe {
            self.device
                .CreateTexture2D(&raw const desc, None, Some(&raw mut tex))
                .is_ok()
                && tex.as_ref().is_some_and(|t| {
                    self.device
                        .CreateShaderResourceView(t, None, Some(&raw mut srv))
                        .is_ok()
                })
        };
        if ok {
            self.cap
                .set_desktop_texture((tex, srv), ((desc.Width, desc.Height), desc.Format));
        }
        ok
    }

    fn copy_box_from(&self, source: &ID3D11Texture2D, r: RECT) {
        let Some(ref dst) = self.cap.desktop_texture else {
            return;
        };
        let b = D3D11_BOX {
            left: u32::try_from(r.left).unwrap_or(0),
            top: u32::try_from(r.top).unwrap_or(0),
            front: 0,
            right: u32::try_from(r.right).unwrap_or(0),
            bottom: u32::try_from(r.bottom).unwrap_or(0),
            back: 1,
        };
        // SAFETY: copies bounded `r` from `source` to `dst`.
        unsafe {
            self.context.CopySubresourceRegion(
                dst,
                0,
                b.left,
                b.top,
                0,
                source,
                0,
                Some(&raw const b),
            );
        }
    }

    fn render_captured(
        &mut self,
        f: &GpuFrame,
        mut rebuild_source: bool,
    ) -> windows::core::Result<HRESULT> {
        let cmds = Arc::clone(&self.shared_device);
        let _guard = cmds.commands.lock();
        let fw = u32::try_from(f.width).unwrap_or(1);
        let fh = u32::try_from(f.height).unwrap_or(1);
        let (out_w, out_h) = self.effective_output_size(f);
        let slot_w = u32::try_from(out_w).unwrap_or(1);
        let slot_h = u32::try_from(out_h).unwrap_or(1);
        if !self.acquire_target_slot(slot_w, slot_h)? {
            return Ok(S_FALSE);
        }
        let (effective_blur, levels) = dual_kawase_levels(f.blur);
        if self.grow_work_targets_if_needed(fw, fh) {
            rebuild_source = true;
        }
        let (active_w, active_h) = self.ensure_pyramid_targets(fw, fh, levels)?;
        let mut data = self.build_shader_constants(f);
        self.bind_common_fullscreen_state();
        if rebuild_source {
            self.run_dual_kawase(
                (fw, fh),
                (levels, effective_blur),
                ((&active_w, &active_h), &mut data),
            );
        }
        self.run_final_refract_or_copy(f, ((fw, fh), (out_w, out_h)), &mut data)?;
        Ok(S_OK)
    }

    fn grow_work_targets_if_needed(&mut self, fw: u32, fh: u32) -> bool {
        if fw <= self.track.work_width && fh <= self.track.work_height {
            return false;
        }
        let mw = u32::try_from(self.width).unwrap_or(1);
        let mh = u32::try_from(self.height).unwrap_or(1);
        self.track.work_width = mw.min(self.track.work_width.max(rounded_up_bucket(fw, 128)));
        self.track.work_height = mh.min(self.track.work_height.max(rounded_up_bucket(fh, 64)));
        self.track.pyramid.clear();
        self.track.reconstruction.clear();
        self.track.resolved = Target::default();
        true
    }

    fn acquire_target_slot(&mut self, fw: u32, fh: u32) -> windows::core::Result<bool> {
        let target = &mut self.output[self.track.next_output];
        if target.awaiting_consumer {
            if let Some(ref q) = target.consumed {
                let mut consumed = 0i32;
                // SAFETY: checks whether D3D9 finished reading this shared output.
                let hr: HRESULT = unsafe {
                    q.GetData((&raw mut consumed).cast(), 4, D3DGETDATA_FLUSH)
                        .into()
                };
                if hr.is_err() {
                    return Err(windows::core::Error::from(hr));
                }
                if hr == S_FALSE || consumed == 0 {
                    self.track.consumer_stalls += 1;
                    return Ok(false);
                }
            }
            target.awaiting_consumer = false;
        }
        self.ensure_output_slot(fw, fh)?;
        Ok(true)
    }

    fn required_output_dims(&self, fw: u32, fh: u32) -> (u32, u32) {
        let min_w = fw
            .max(u32::try_from(self.track.presented_w).unwrap_or(0))
            .max(1);
        let min_h = fh
            .max(u32::try_from(self.track.presented_h).unwrap_or(0))
            .max(1);
        let max_w = u32::try_from(self.width).unwrap_or(1);
        let max_h = u32::try_from(self.height).unwrap_or(1);
        (
            max_w.min(rounded_up_bucket(min_w, 128)),
            max_h.min(rounded_up_bucket(min_h, 64)),
        )
    }

    fn ensure_output_slot(&mut self, fw: u32, fh: u32) -> windows::core::Result<()> {
        let (req_w, req_h) = self.required_output_dims(fw, fh);
        if self.cross_adapter.readback.is_some() {
            if self.output[0].cap_w < req_w || self.output[0].cap_h < req_h {
                let (out, cross) = create_cross_adapter_output(
                    &self.device,
                    self.presentation_device.as_ref(),
                    req_w,
                    req_h,
                )?;
                self.output = out;
                self.cross_adapter = cross;
            }
            return Ok(());
        }
        let idx = self.track.next_output;
        if self.output[idx].cap_w < req_w
            || self.output[idx].cap_h < req_h
            || self.output[idx].surface9.is_none()
        {
            self.output[idx] = create_shared_slot(
                &self.device,
                self.presentation_device.as_ref().ok_or(E_FAIL)?,
                req_w,
                req_h,
            )?;
        }
        Ok(())
    }

    fn ensure_pyramid_targets(
        &mut self,
        fw: u32,
        fh: u32,
        levels: usize,
    ) -> windows::core::Result<([u32; 6], [u32; 6])> {
        if self.track.pyramid.len() <= levels {
            self.track.pyramid.resize(levels + 1, Target::default());
        }
        if self.track.reconstruction.len() < levels.max(1) {
            self.track
                .reconstruction
                .resize(levels.max(1), Target::default());
        }
        let (active_w, active_h) = compute_pyramid_active_dims(fw, fh, levels);
        self.alloc_pyramid_chain(levels)?;
        if self.track.resolved.texture.is_none() {
            self.track.resolved = self.make_target(
                self.track.work_width,
                self.track.work_height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
            )?;
        }
        Ok((active_w, active_h))
    }

    fn alloc_pyramid_chain(&mut self, levels: usize) -> windows::core::Result<()> {
        let (mut w, mut h) = (self.track.work_width, self.track.work_height);
        for i in 0..=levels {
            if self.track.pyramid[i].texture.is_none() {
                self.track.pyramid[i] = self.make_target(w, h, DXGI_FORMAT_R16G16B16A16_FLOAT)?;
            }
            if i > 0 && i < levels && self.track.reconstruction[i].texture.is_none() {
                self.track.reconstruction[i] =
                    self.make_target(w, h, DXGI_FORMAT_R16G16B16A16_FLOAT)?;
            }
            w = w.div_ceil(2).max(1);
            h = h.div_ceil(2).max(1);
        }
        Ok(())
    }

    fn build_shader_constants(&self, f: &GpuFrame) -> ShaderConstants {
        let dc = self.output_desc.DesktopCoordinates;
        ShaderConstants {
            lens: f.lens,
            crop: [
                i32_f32(f.x - dc.left),
                i32_f32(f.y - dc.top),
                i32_f32(f.width),
                i32_f32(f.height),
            ],
            desktop: [
                i32_f32(dc.right - dc.left),
                i32_f32(dc.bottom - dc.top),
                i32_f32(self.output_desc.Rotation.0),
                0.0,
            ],
            ..Default::default()
        }
    }

    fn run_dual_kawase(
        &self,
        f_wh: (u32, u32),
        (levels, effective_blur): (usize, f32),
        ctx: ((&[u32; 6], &[u32; 6]), &mut ShaderConstants),
    ) {
        let ((active_w, active_h), data) = ctx;
        self.set_rasterizer_state(None);
        self.run_crop_pass(f_wh, data);
        self.run_downsample_chain((levels, effective_blur), (active_w, active_h), data);
        self.run_upsample_chain(f_wh, (levels, effective_blur), ((active_w, active_h), data));
    }

    fn run_crop_pass(&self, (fw, fh): (u32, u32), data: &mut ShaderConstants) {
        let (dw, dh) = (
            self.cap.desktop_dims.0.max(1),
            self.cap.desktop_dims.1.max(1),
        );
        let upload_active = self.upload.has(UploadTracking::ACTIVE);
        let crop_in = TextureInput {
            view: self.cap.desktop_view.as_ref(),
            width: dw,
            height: dh,
            active_w: if upload_active { fw } else { dw },
            active_h: if upload_active { fh } else { dh },
        };
        let empty = TextureInput::empty();
        self.draw_pass_bound(
            (&crop_in, &empty),
            (self.track.pyramid[0].rtv.as_ref(), (0.0, 0.0, fw, fh)),
            (&self.shared_device.crop, data),
        );
    }

    fn run_downsample_chain(
        &self,
        (levels, effective_blur): (usize, f32),
        (active_w, active_h): (&[u32; 6], &[u32; 6]),
        data: &mut ShaderConstants,
    ) {
        data.pass[2] = (effective_blur / 16.0).max(1.0);
        let empty = TextureInput::empty();
        for i in 1..=levels {
            data.pass[0] = 1.0 / u32_f32(active_w[i - 1]);
            data.pass[1] = 1.0 / u32_f32(active_h[i - 1]);
            let input = self.track.pyramid[i - 1].input(active_w[i - 1], active_h[i - 1]);
            self.draw_pass_bound(
                (&input, &empty),
                (
                    self.track.pyramid[i].rtv.as_ref(),
                    (0.0, 0.0, active_w[i], active_h[i]),
                ),
                (&self.shared_device.down, data),
            );
        }
    }

    fn run_upsample_chain(
        &self,
        (fw, fh): (u32, u32),
        (levels, effective_blur): (usize, f32),
        ctx: ((&[u32; 6], &[u32; 6]), &mut ShaderConstants),
    ) {
        let ((active_w, active_h), data) = ctx;
        if levels == 0 {
            let input = self.track.pyramid[0].input(fw, fh);
            let empty = TextureInput::empty();
            self.draw_pass_bound(
                (&input, &empty),
                (self.track.resolved.rtv.as_ref(), (0.0, 0.0, fw, fh)),
                (&self.shared_device.resolve, data),
            );
            return;
        }
        let upper = u32_f32(1u32 << levels);
        let lower = if levels == 1 { 0.0 } else { upper * 0.5 };
        let frac = ((effective_blur - lower) / (upper - lower).max(1.0)).clamp(0.0, 1.0);
        let blend = frac * frac * (3.0 - 2.0 * frac);
        for i in (1..=levels).rev() {
            data.pass[3] = if i == levels { blend } else { 1.0 };
            self.run_upsample_level(i, levels, (active_w, active_h, data));
        }
    }

    fn run_upsample_level(
        &self,
        i: usize,
        levels: usize,
        (active_w, active_h, data): (&[u32; 6], &[u32; 6], &mut ShaderConstants),
    ) {
        data.pass[0] = 1.0 / u32_f32(active_w[i]);
        data.pass[1] = 1.0 / u32_f32(active_h[i]);
        let src = if i == levels {
            &self.track.pyramid[i]
        } else {
            &self.track.reconstruction[i]
        };
        let input = src.input(active_w[i], active_h[i]);
        let detail = self.track.pyramid[i - 1].input(active_w[i - 1], active_h[i - 1]);
        let dst = if i == 1 {
            self.track.resolved.rtv.as_ref()
        } else {
            self.track.reconstruction[i - 1].rtv.as_ref()
        };
        let sh = if i == 1 {
            &self.shared_device.up_resolve
        } else {
            &self.shared_device.up
        };
        self.draw_pass_bound(
            (&input, &detail),
            (dst, (0.0, 0.0, active_w[i - 1], active_h[i - 1])),
            (sh, data),
        );
    }

    fn draw_final_with_optional_scissor(
        &self,
        (fw, fh): (u32, u32),
        (out_w, out_h, scissored): (i32, i32, bool),
        (sh, data): (&ID3D11PixelShader, &mut ShaderConstants),
    ) {
        self.set_rasterizer_state(scissored.then_some((out_w, out_h)));
        let rtv_cloned = self.output[self.track.next_output].rtv.clone();
        let res_in = self.track.resolved.input(fw, fh);
        let empty = TextureInput::empty();
        self.draw_pass_bound(
            (&res_in, &empty),
            (rtv_cloned.as_ref(), (0.0, 0.0, fw, fh)),
            (sh, data),
        );
    }

    fn run_final_refract_or_copy(
        &mut self,
        f: &GpuFrame,
        ((fw, fh), (out_w, out_h)): ((u32, u32), (i32, i32)),
        data: &mut ShaderConstants,
    ) -> windows::core::Result<()> {
        if self.presentation_device.is_some() {
            self.clear_active_output(f);
        }
        let slot = &mut self.output[self.track.next_output];
        slot.initialized = true;
        slot.active_w = out_w;
        slot.active_h = out_h;
        self.track.pending_w = out_w;
        self.track.pending_h = out_h;
        if (f.refract & 1) != 0 {
            prepare_lens_constants(&mut data.lens);
        }
        let sh = if (f.refract & 1) != 0 {
            &self.shared_device.refraction
        } else {
            &self.shared_device.copy
        };
        let scissored = out_w < f.width || out_h < f.height;
        self.draw_final_with_optional_scissor((fw, fh), (out_w, out_h, scissored), (sh, data));
        self.unbind_fullscreen_io();
        self.signal_frame_completion()
    }

    fn clear_active_output(&self, f: &GpuFrame) {
        let clear = [0.0f32; 4];
        let slot = &self.output[self.track.next_output];
        let clear_rect = RECT {
            left: 0,
            top: 0,
            right: f.width.max(slot.active_w).max(self.track.presented_w),
            bottom: f.height.max(slot.active_h).max(self.track.presented_h),
        };
        let Some(ref rtv) = slot.rtv else {
            return;
        };
        if !slot.initialized || self.context1.is_none() {
            // SAFETY: clears target RTV before drawing.
            unsafe {
                self.context.ClearRenderTargetView(rtv, &clear);
            }
        } else if let Some(ref ctx1) = self.context1 {
            // SAFETY: clears active bounding subrectangle.
            unsafe {
                ctx1.ClearView(rtv, &clear, Some(&[clear_rect]));
            }
        }
    }

    fn signal_frame_completion(&mut self) -> windows::core::Result<()> {
        if self.cross_adapter.readback.is_some()
            && let Some(ref tex) = self.output[self.track.next_output].texture
        {
            self.cross_adapter
                .queue_copy(&self.context, tex, self.present_region());
        }
        // SAFETY: signals active `ID3D11Fence` (or fallback `D3D11_QUERY_EVENT`) and flushes.
        unsafe {
            if let (Some(fc), Some(fn_obj)) =
                (self.fence_context.as_ref(), self.completion_fence.as_ref())
                && !self.completion_event.is_null()
            {
                self.fence_value += 1;
                fc.Signal(fn_obj, self.fence_value)?;
            } else {
                self.context.End(&self.completed);
            }
            self.context.Flush();
            self.state.set(FrameRenderState::PENDING, true);
            self.device.GetDeviceRemovedReason()?;
        }
        Ok(())
    }

    fn take_or_init_window_backdrop(&mut self) -> Option<WindowBackdropGpu> {
        if let Some(wb) = self.window_backdrop.take() {
            return Some(wb);
        }
        let wake = self.window_frame_wake.0.0 as isize;
        WindowBackdropGpu::new(Arc::clone(&self.shared_device), wake).ok()
    }

    fn capture_windows_into_target(&mut self, frame: &GpuFrame) -> WindowCaptureOutcome {
        let Some(mut wb) = self.take_or_init_window_backdrop() else {
            return WindowCaptureOutcome::Pending;
        };
        let area = RECT {
            left: frame.x,
            top: frame.y,
            right: frame.x + frame.width,
            bottom: frame.y + frame.height,
        };
        let eligible =
            enumerate_window_snapshot_into(area, &mut wb.enum_state, &mut wb.snap_scratch);
        let now = now_ms();
        let snap = core::mem::take(&mut wb.snap_scratch);
        let retry_ready = wb.retry.is_ready(
            |h| snap.iter().any(|&(layer_hwnd, ..)| layer_hwnd == h),
            wb.cache.frame_version(),
            now,
        );
        let outcome = if let Some((ready, mut changed)) = retry_ready
            .then(|| update_wb_validation(&mut wb, eligible, (area, &snap), now))
            .flatten()
            && (!ready
                || self
                    .submit_window_composition(&mut wb, (frame, area), (&snap, &mut changed))
                    .is_some())
        {
            window_capture_outcome(Some(&wb), changed)
        } else {
            WindowCaptureOutcome::Pending
        };
        wb.snap_scratch = snap;
        self.window_backdrop = Some(wb);
        outcome
    }

    fn submit_window_composition(
        &mut self,
        wb: &mut WindowBackdropGpu,
        (frame, area): (&GpuFrame, RECT),
        (snap, changed): (&[LayerSnapshot], &mut bool),
    ) -> Option<()> {
        let _ = wb.cache.bind_device(&self.device);
        let fresh = acquire_snapshot_regions_into(wb, area, snap)?;
        if fresh || !wb.valid || wb.front_area != area || wb.front_layers != snap {
            let regions = core::mem::take(&mut wb.regions_scratch);
            let hits = core::mem::take(&mut wb.hits_scratch);
            let ok = self.draw_window_layers(
                wb,
                (frame, area),
                (
                    WbLayerBatch {
                        snap,
                        regions: &regions,
                        hits: &hits,
                    },
                    &mut WbStatus { fresh, changed },
                ),
            );
            wb.regions_scratch = regions;
            wb.hits_scratch = hits;
            wb.regions_scratch.clear();
            if !ok {
                return None;
            }
        } else {
            wb.regions_scratch.clear();
        }
        Some(())
    }

    fn draw_window_layers(
        &self,
        wb: &mut WindowBackdropGpu,
        (frame, area): (&GpuFrame, RECT),
        (batch, status): (WbLayerBatch<'_>, &mut WbStatus<'_>),
    ) -> bool {
        if !self.ensure_wb_back_target(wb, frame) {
            return false;
        }
        let clear = [0.0f32; 4];
        if let Some(ref rtv) = wb.back.rtv {
            // SAFETY: clears `wb.back` render target.
            unsafe {
                self.context.ClearRenderTargetView(rtv, &clear);
            }
        }
        self.rasterize_wb_layers(wb, area, (batch.regions, batch.hits));
        wb.pending_layers.clear();
        wb.pending_layers.extend_from_slice(batch.snap);
        wb.pending_area = area;
        wb.pending = true;
        wb.pending_current = true;
        finish_wb_validation(&self.context, wb, status.fresh, status.changed)
    }

    fn ensure_wb_back_target(&self, wb: &mut WindowBackdropGpu, frame: &GpuFrame) -> bool {
        let (Ok(fw), Ok(fh)) = (u32::try_from(frame.width), u32::try_from(frame.height)) else {
            return false;
        };
        if wb.back.width >= fw && wb.back.height >= fh {
            return true;
        }
        let mw = u32::try_from(self.width).unwrap_or(1);
        let mh = u32::try_from(self.height).unwrap_or(1);
        let Ok(target) = self.make_target(
            mw.min(rounded_up_bucket(fw, 128)),
            mh.min(rounded_up_bucket(fh, 64)),
            DXGI_FORMAT_B8G8R8A8_UNORM,
        ) else {
            return false;
        };
        wb.back = target;
        true
    }

    fn rasterize_wb_layers(
        &self,
        wb: &mut WindowBackdropGpu,
        area: RECT,
        (regions, hits): (&[TextureRegion], &[RECT]),
    ) {
        let _guard = self.shared_device.commands.lock();
        wb.expected_samples = 0;
        self.bind_common_fullscreen_state();
        self.set_rasterizer_state(None);
        // SAFETY: brackets opaque window draws in `D3D11_QUERY_OCCLUSION`.
        unsafe {
            self.context.Begin(&wb.query);
        }
        let dst = WbQuadTarget {
            rtv: wb.back.rtv.as_ref(),
            area,
        };
        for (reg, &hit) in regions.iter().zip(hits.iter()).rev() {
            wb.expected_samples += u64::try_from(hit.right - hit.left).unwrap_or(0)
                * u64::try_from(hit.bottom - hit.top).unwrap_or(0);
            self.draw_wb_layer_quad(dst, reg, hit);
        }
        // SAFETY: ends occlusion query.
        unsafe {
            self.context.End(&wb.query);
        }
        self.unbind_fullscreen_io();
    }

    fn draw_wb_layer_quad(&self, dst: WbQuadTarget<'_>, reg: &TextureRegion, hit: RECT) {
        let empty = TextureInput::empty();
        let mut data = ShaderConstants {
            crop: [
                i32_f32(reg.crop.left),
                i32_f32(reg.crop.top),
                i32_f32(reg.crop.right - reg.crop.left),
                i32_f32(reg.crop.bottom - reg.crop.top),
            ],
            desktop: [u32_f32(reg.width), u32_f32(reg.height), 0.0, 0.0],
            ..Default::default()
        };
        let tex_in = TextureInput {
            view: reg.view.as_ref(),
            width: reg.width.max(1),
            height: reg.height.max(1),
            active_w: reg.width.max(1),
            active_h: reg.height.max(1),
        };
        let vw = u32::try_from(hit.right - hit.left).unwrap_or(0);
        let vh = u32::try_from(hit.bottom - hit.top).unwrap_or(0);
        let vp = (
            i32_f32(hit.left - dst.area.left),
            i32_f32(hit.top - dst.area.top),
            vw,
            vh,
        );
        self.draw_pass_bound(
            (&tex_in, &empty),
            (dst.rtv, vp),
            (&self.shared_device.opaque_window, &mut data),
        );
    }
}

enum WindowCaptureOutcome {
    Ready(Target, bool),
    UnchangedPending,
    Pending,
}

fn window_capture_outcome(wb: Option<&WindowBackdropGpu>, changed: bool) -> WindowCaptureOutcome {
    let Some(wb_ref) = wb else {
        return WindowCaptureOutcome::Pending;
    };
    if wb_ref.valid {
        WindowCaptureOutcome::Ready(wb_ref.front.clone(), changed)
    } else if wb_ref.pending && wb_ref.pending_current {
        WindowCaptureOutcome::UnchangedPending
    } else {
        WindowCaptureOutcome::Pending
    }
}

#[derive(Clone, Copy)]
struct WbLayerBatch<'a> {
    snap: &'a [LayerSnapshot],
    regions: &'a [TextureRegion],
    hits: &'a [RECT],
}

struct WbStatus<'a> {
    fresh: bool,
    changed: &'a mut bool,
}

#[derive(Clone, Copy)]
struct WbQuadTarget<'a> {
    rtv: Option<&'a ID3D11RenderTargetView>,
    area: RECT,
}

fn zero_gpu_frame() -> GpuFrame {
    GpuFrame {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
        blur: 0.0,
        refract: 0,
        lens: [[0.0; 4]; 32],
    }
}

fn compute_pyramid_active_dims(fw: u32, fh: u32, levels: usize) -> ([u32; 6], [u32; 6]) {
    let (mut active_w, mut active_h) = ([0u32; 6], [0u32; 6]);
    for i in 0..=levels {
        active_w[i] = if i == 0 {
            fw
        } else {
            active_w[i - 1].div_ceil(2).max(1)
        };
        active_h[i] = if i == 0 {
            fh
        } else {
            active_h[i - 1].div_ceil(2).max(1)
        };
    }
    (active_w, active_h)
}

fn enumerate_window_snapshot_into(
    area: RECT,
    slot: &mut Option<LayerEnumState>,
    snap: &mut Vec<LayerSnapshot>,
) -> bool {
    let sys_area = windows_sys::Win32::Foundation::RECT {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    };
    let states = match slot {
        Some(existing) => {
            existing.reset(sys_area);
            existing
        }
        None => slot.insert(LayerEnumState::new(sys_area, true)),
    };
    collect_layers(states);
    let eligible = states.is_fully_covered() && states.layers.len() <= 4;
    let to_rect = |r: windows_sys::Win32::Foundation::RECT| RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    };
    snap.clear();
    snap.extend(states.layers.iter().map(|l| {
        (
            l.hwnd,
            l.pid,
            l.thread,
            to_rect(l.window),
            to_rect(l.visible),
        )
    }));
    eligible
}

fn update_wb_validation(
    wb: &mut WindowBackdropGpu,
    eligible: bool,
    (area, snap): (RECT, &[LayerSnapshot]),
    now: u64,
) -> Option<(bool, bool)> {
    if !eligible || wb.front_area != area || wb.front_layers != snap {
        wb.valid = false;
    }
    if !eligible || (wb.pending && (wb.pending_area != area || wb.pending_layers != snap)) {
        wb.pending_current = false;
    }
    let (mut changed, mut ready) = (false, true);
    if wb.pending {
        let hr = wb.complete_validation(&mut changed);
        if hr.is_err() {
            return None;
        }
        ready = hr == S_OK;
    }
    if !eligible {
        wb.valid = false;
        if ready {
            wb.cache.expire_unused();
            wb.warming.retain(|&h| wb.cache.has_window(h));
            if wb.ineligible_since_ms == 0 {
                wb.ineligible_since_ms = now;
            }
            if now.saturating_sub(wb.ineligible_since_ms) >= 2000 {
                wb.front = Target::default();
                wb.back = Target::default();
            }
        }
        return None;
    }
    wb.ineligible_since_ms = 0;
    Some((ready, changed))
}

#[derive(Clone, Copy)]
enum WbAcquireMiss {
    NewlyRegistered,
    AwaitingFrame,
    Permanent,
}

fn record_wb_acquire_miss(wb: &mut WindowBackdropGpu, hwnd: isize, miss: WbAcquireMiss) {
    wb.regions_scratch.clear();
    wb.valid = false;
    match miss {
        WbAcquireMiss::NewlyRegistered => {
            if !wb.warming.contains(&hwnd) && wb.warming.len() < 4 {
                wb.warming.push(hwnd);
            }
            wb.retry
                .schedule_warmup(hwnd, wb.cache.frame_version(), now_ms());
        }
        WbAcquireMiss::AwaitingFrame => {
            wb.retry
                .schedule_warmup(hwnd, wb.cache.frame_version(), now_ms());
        }
        WbAcquireMiss::Permanent => {
            wb.warming.retain(|&h| h != hwnd);
            wb.retry.schedule_failure(hwnd, now_ms());
        }
    }
}

fn acquire_layer_region(
    wb: &mut WindowBackdropGpu,
    hwnd: isize,
    rects: (RECT, RECT, RECT),
) -> Option<TextureRegion> {
    let had_window = wb.cache.has_window(hwnd);
    let min_ts = if wb.warming.contains(&hwnd) {
        0
    } else {
        wb.after_pixel_upload
    };
    match wb.cache.acquire_texture(hwnd, rects, min_ts) {
        Ok(Some(reg)) => {
            wb.warming.retain(|&h| h != hwnd);
            Some(reg)
        }
        Ok(None) => {
            let miss = if !wb.cache.has_window(hwnd) {
                WbAcquireMiss::Permanent
            } else if had_window {
                WbAcquireMiss::AwaitingFrame
            } else {
                WbAcquireMiss::NewlyRegistered
            };
            record_wb_acquire_miss(wb, hwnd, miss);
            None
        }
        Err(err) => {
            let miss = if err.code() == E_PENDING_HR && wb.cache.has_window(hwnd) {
                WbAcquireMiss::AwaitingFrame
            } else {
                WbAcquireMiss::Permanent
            };
            record_wb_acquire_miss(wb, hwnd, miss);
            None
        }
    }
}

fn acquire_snapshot_regions_into(
    wb: &mut WindowBackdropGpu,
    area: RECT,
    snap: &[LayerSnapshot],
) -> Option<bool> {
    wb.regions_scratch.clear();
    wb.hits_scratch.clear();
    let mut fresh = false;
    for &(hwnd, _, _, win_rc, vis_rc) in snap {
        let mut hit = RECT::default();
        // SAFETY: intersects `vis_rc` and `area`.
        unsafe {
            let _ = IntersectRect(&raw mut hit, &raw const vis_rc, &raw const area);
        }
        let reg = acquire_layer_region(wb, hwnd, (hit, vis_rc, win_rc))?;
        fresh |= reg.fresh;
        wb.regions_scratch.push(reg);
        wb.hits_scratch.push(hit);
    }
    wb.retry.clear();
    Some(fresh)
}

fn finish_wb_validation(
    context: &ID3D11DeviceContext,
    wb: &mut WindowBackdropGpu,
    fresh: bool,
    changed: &mut bool,
) -> bool {
    if (!wb.valid || fresh)
        && let Some(ref ctx3) = wb.context3
        && !wb.validation_done.is_null()
    {
        // SAFETY: flushes and waits up to 1 ms for occlusion completion so
        // resize frames validate immediately instead of stalling at 0 FPS.
        unsafe {
            ctx3.Flush1(D3D11_CONTEXT_TYPE_ALL, Some(wb.validation_done.0));
            let _ = WaitForSingleObject(wb.validation_done.0, 1);
        }
        wb.complete_validation(changed).is_ok()
    } else {
        // SAFETY: flushes D3D11 commands.
        unsafe {
            context.Flush();
        }
        wb.valid || wb.complete_validation(changed).is_ok()
    }
}

struct DpiAwarenessGuard(DPI_AWARENESS_CONTEXT);
impl DpiAwarenessGuard {
    fn enter() -> Self {
        // SAFETY: switches calling thread to per-monitor DPI aware v2 during monitor coordinate queries.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}
impl Drop for DpiAwarenessGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: restores previous thread DPI awareness context.
            unsafe {
                let _ = SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

/// Finds the D3D9 adapter ordinal matching `hwnd`'s monitor (`0` on null/error).
#[must_use]
pub fn find_d3d9_adapter(direct9: Option<&IDirect3D9Ex>, hwnd: HWND) -> u32 {
    let Some(d9) = direct9 else { return 0 };
    // SAFETY: queries monitor closest to `hwnd` and compares against D3D9 adapter monitors.
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        for i in 0..d9.GetAdapterCount() {
            if d9.GetAdapterMonitor(i) == mon {
                return i;
            }
        }
    }
    0
}

fn resolve_dxgi_adapter(
    device9: &IDirect3DDevice9Ex,
    render_luid: LUID,
) -> windows::core::Result<(IDXGIAdapter1, bool)> {
    let mut creation = D3DDEVICE_CREATION_PARAMETERS::default();
    // SAFETY: reads creation parameters and adapter LUID from `device9`.
    unsafe { device9.GetCreationParameters(&raw mut creation) }?;
    // SAFETY: retrieves parent `IDirect3D9` interface.
    let direct9: IDirect3D9Ex = unsafe { device9.GetDirect3D() }?.cast()?;
    let mut d3d9_luid = LUID::default();
    // SAFETY: reads D3D9 adapter LUID.
    unsafe { direct9.GetAdapterLUID(creation.AdapterOrdinal, &raw mut d3d9_luid) }?;
    let has_pref = render_luid.HighPart != 0 || render_luid.LowPart != 0;
    let separate = has_pref && !same_luid(render_luid, d3d9_luid);
    // SAFETY: enumerates preferred or matching DXGI adapter by LUID.
    let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory1() }?;
    // SAFETY: resolves DXGI adapter handle matching the target LUID.
    let adapter: IDXGIAdapter1 =
        unsafe { factory.EnumAdapterByLuid(if has_pref { render_luid } else { d3d9_luid }) }?;
    Ok((adapter, separate))
}

fn create_output_targets(
    device: &ID3D11Device,
    device9: Option<&IDirect3DDevice9Ex>,
    dims: (i32, i32),
    separate: bool,
) -> windows::core::Result<([SharedTarget; 3], CrossAdapterOutput)> {
    let (Ok(w), Ok(h)) = (u32::try_from(dims.0), u32::try_from(dims.1)) else {
        return Err(windows::core::Error::from(E_FAIL));
    };
    if w == 0 || h == 0 {
        return Err(windows::core::Error::from(E_FAIL));
    }
    // Probe one minimal shared/staging target at init to validate cross-API sharing
    // synchronously without pre-allocating 3 full-envelope (~30 MB) textures while collapsed.
    let (init_w, init_h) = (w.min(64), h.min(64));
    if separate {
        return create_cross_adapter_output(device, device9, init_w, init_h);
    }
    let mut output: [SharedTarget; 3] = Default::default();
    output[0] = create_shared_slot(device, device9.ok_or(E_FAIL)?, init_w, init_h)?;
    Ok((output, CrossAdapterOutput::default()))
}

fn create_cross_adapter_output(
    device: &ID3D11Device,
    device9: Option<&IDirect3DDevice9Ex>,
    w: u32,
    h: u32,
) -> windows::core::Result<([SharedTarget; 3], CrossAdapterOutput)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0.cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let (mut tex, mut rtv) = (None, None);
    // SAFETY: creates single D3D11 render target and initializes cross-adapter staging.
    unsafe {
        device.CreateTexture2D(&raw const desc, None, Some(&raw mut tex))?;
        if let Some(ref t) = tex {
            device.CreateRenderTargetView(t, None, Some(&raw mut rtv))?;
        }
    }
    let mut output: [SharedTarget; 3] = Default::default();
    output[0].texture = tex;
    output[0].rtv = rtv;
    output[0].cap_w = w;
    output[0].cap_h = h;
    let mut cross = CrossAdapterOutput::default();
    cross.initialize(device, device9, &desc)?;
    Ok((output, cross))
}

fn create_shared_slot(
    device: &ID3D11Device,
    device9: &IDirect3DDevice9Ex,
    w: u32,
    h: u32,
) -> windows::core::Result<SharedTarget> {
    let mut shared = HANDLE::default();
    let mut tex9: Option<IDirect3DTexture9> = None;
    let usage = u32::try_from(D3DUSAGE_RENDERTARGET).unwrap_or(1);
    // SAFETY: creates shared D3D9/D3D11 render-target texture (`shared` owned by resource, never closed).
    unsafe {
        device9.CreateTexture(
            w,
            h,
            1,
            usage,
            D3DFMT_A8R8G8B8,
            D3DPOOL_DEFAULT,
            &raw mut tex9,
            &raw mut shared,
        )?;
    }
    let t9 = tex9.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
    // SAFETY: retrieves level-0 D3D9 surface for `t9`.
    let surf = unsafe { t9.GetSurfaceLevel(0) }?;
    let mut tex11: Option<ID3D11Texture2D> = None;
    // SAFETY: opens shared D3D9 HANDLE as a D3D11 texture on the same adapter.
    unsafe { device.OpenSharedResource(shared, &raw mut tex11) }?;
    let tex11 = tex11.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
    let mut rtv = None;
    // SAFETY: creates D3D11 RTV over the shared texture.
    unsafe { device.CreateRenderTargetView(&tex11, None, Some(&raw mut rtv)) }?;
    // SAFETY: creates optional D3D9 completion query.
    let q = unsafe { device9.CreateQuery(D3DQUERYTYPE_EVENT) }.ok();
    Ok(SharedTarget {
        shared_texture9: Some(t9),
        surface9: Some(surf),
        texture: Some(tex11),
        rtv,
        consumed: q,
        cap_w: w,
        cap_h: h,
        ..Default::default()
    })
}

fn create_cb_and_query(
    device: &ID3D11Device,
) -> windows::core::Result<(ID3D11Buffer, ID3D11Query)> {
    let buf_desc = D3D11_BUFFER_DESC {
        ByteWidth: u32::try_from(size_of::<ShaderConstants>()).unwrap_or(592),
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0.cast_unsigned(),
        ..Default::default()
    };
    let q_desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    let (mut cb, mut query) = (None, None);
    // SAFETY: creates constant buffer (592B) and completion event query.
    unsafe {
        device.CreateBuffer(&raw const buf_desc, None, Some(&raw mut cb))?;
        device.CreateQuery(&raw const q_desc, Some(&raw mut query))?;
    }
    Ok((
        cb.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
        query.ok_or_else(|| windows::core::Error::from(E_FAIL))?,
    ))
}

fn try_create_fence(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
) -> (
    Option<ID3D11DeviceContext4>,
    Option<ID3D11Fence>,
    OwnedWinHandle,
    i32,
) {
    let Ok(fdev) = device.cast::<ID3D11Device5>() else {
        return (None, None, OwnedWinHandle::null(), E_NOINTERFACE.0);
    };
    let Ok(fctx) = context.cast::<ID3D11DeviceContext4>() else {
        return (None, None, OwnedWinHandle::null(), E_NOINTERFACE.0);
    };
    let mut fence: Option<ID3D11Fence> = None;
    // SAFETY: creates optional `ID3D11Fence` for low-latency completion polling.
    if let Err(e) = unsafe { fdev.CreateFence(0, D3D11_FENCE_FLAG_NONE, &raw mut fence) } {
        return (None, None, OwnedWinHandle::null(), e.code().0);
    }
    let Some(fence) = fence else {
        return (None, None, OwnedWinHandle::null(), E_FAIL.0);
    };
    let ev = create_auto_event();
    if ev.is_null() {
        return (None, None, ev, E_FAIL.0);
    }
    (Some(fctx), Some(fence), ev, S_OK.0)
}

fn duplicate_dxgi_output(
    out: &windows::Win32::Graphics::Dxgi::IDXGIOutput,
    device: &ID3D11Device,
    duplication: &mut Option<IDXGIOutputDuplication>,
) -> HRESULT {
    let formats = [DXGI_FORMAT_B8G8R8A8_UNORM];
    if let Ok(out5) = out.cast::<IDXGIOutput5>() {
        // SAFETY: requests B8G8R8A8 desktop duplication on `out5`.
        return match unsafe { out5.DuplicateOutput1(device, 0, &formats) } {
            Ok(d) => {
                *duplication = Some(d);
                S_OK
            }
            Err(e) => e.code(),
        };
    }
    let Ok(out1) = out.cast::<IDXGIOutput1>() else {
        return E_NOINTERFACE;
    };
    // SAFETY: falls back to `IDXGIOutput1::DuplicateOutput`.
    match unsafe { out1.DuplicateOutput(device) } {
        Ok(d) => {
            *duplication = Some(d);
            S_OK
        }
        Err(e) => e.code(),
    }
}

fn start_borderless_wgc_session(
    session: &GraphicsCaptureSession,
    pool: &Direct3D11CaptureFramePool,
    interval_ticks: i64,
) -> bool {
    if !configure_capture_session(session) {
        let _ = session.Close();
        let _ = pool.Close();
        return false;
    }
    let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan {
        Duration: interval_ticks,
    });
    if session.StartCapture().is_err() {
        let _ = session.Close();
        let _ = pool.Close();
        return false;
    }
    true
}

fn drain_wgc_monitor_pool(pool: &Direct3D11CaptureFramePool) -> Option<Direct3D11CaptureFrame> {
    let mut frame = pool.TryGetNextFrame().ok()?;
    for _ in 0..3 {
        let Ok(newer) = pool.TryGetNextFrame() else {
            break;
        };
        let _ = frame.Close();
        frame = newer;
    }
    Some(frame)
}

fn surface_texture_and_desc(
    frame: &Direct3D11CaptureFrame,
) -> Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)> {
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface().ok()?.cast().ok()?;
    // SAFETY: unwraps `ID3D11Texture2D` from WGC surface.
    let tex: ID3D11Texture2D = unsafe { access.GetInterface() }.ok()?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: reads `D3D11_TEXTURE2D_DESC`.
    unsafe { tex.GetDesc(&raw mut desc) };
    Some((tex, desc))
}

fn copy_dirty_subrect(
    (context, desktop, acquired): (&ID3D11DeviceContext, &ID3D11Texture2D, &ID3D11Texture2D),
    rect: RECT,
    region: RECT,
    rotated: bool,
) -> bool {
    let (Ok(l), Ok(t), Ok(r), Ok(bt)) = (
        u32::try_from(rect.left),
        u32::try_from(rect.top),
        u32::try_from(rect.right),
        u32::try_from(rect.bottom),
    ) else {
        return false;
    };
    if r <= l || bt <= t {
        return false;
    }
    let b = D3D11_BOX {
        left: l,
        top: t,
        front: 0,
        right: r,
        bottom: bt,
        back: 1,
    };
    // SAFETY: copies non-empty dirty rect from `acquired` to `desktop`.
    unsafe {
        context.CopySubresourceRegion(desktop, 0, l, t, 0, acquired, 0, Some(&raw const b));
    }
    let mut hit = RECT::default();
    // SAFETY: intersects dirty rect against current lens region.
    rotated || unsafe { IntersectRect(&raw mut hit, &raw const region, &raw const rect).as_bool() }
}

fn set_region(out: &mut [f32; 4], input: &TextureInput<'_>) {
    let w = u32_f32(input.width.max(1));
    let h = u32_f32(input.height.max(1));
    out[0] = u32_f32(input.active_w) / w;
    out[1] = u32_f32(input.active_h) / h;
    out[2] = 0.5 / w;
    out[3] = 0.5 / h;
}

fn needed_box(frame: &GpuFrame, desktop_coords: RECT, tex_w: u32, tex_h: u32) -> RECT {
    let (tex_width, tex_height) = (
        i32::try_from(tex_w).unwrap_or(i32::MAX),
        i32::try_from(tex_h).unwrap_or(i32::MAX),
    );
    let dx = frame.x - desktop_coords.left;
    let dy = frame.y - desktop_coords.top;
    let left = (dx - 2).clamp(0, tex_width - 1);
    let top = (dy - 2).clamp(0, tex_height - 1);
    RECT {
        left,
        top,
        right: (dx + frame.width + 2).clamp(left + 1, tex_width),
        bottom: (dy + frame.height + 2).clamp(top + 1, tex_height),
    }
}

fn expand_box(r: RECT, tex_w: u32, tex_h: u32) -> RECT {
    const SLACK: i32 = 64;
    let max_x = i32::try_from(tex_w).unwrap_or(i32::MAX);
    let max_y = i32::try_from(tex_h).unwrap_or(i32::MAX);
    RECT {
        left: (r.left - SLACK).max(0),
        top: (r.top - SLACK).max(0),
        right: (r.right + SLACK).min(max_x),
        bottom: (r.bottom + SLACK).min(max_y),
    }
}

const fn box_contains(outer: RECT, inner: RECT) -> bool {
    outer.right > outer.left
        && outer.bottom > outer.top
        && outer.left <= inner.left
        && outer.top <= inner.top
        && outer.right >= inner.right
        && outer.bottom >= inner.bottom
}

const fn frame_geom_changed(a: &GpuFrame, b: &GpuFrame) -> bool {
    a.x != b.x
        || a.y != b.y
        || a.width != b.width
        || a.height != b.height
        || a.blur.to_bits() != b.blur.to_bits()
}

fn valid_bgra_layout(width: i32, height: i32, stride: usize, len: usize) -> bool {
    let (Ok(w), Ok(h)) = (usize::try_from(width), usize::try_from(height)) else {
        return false;
    };
    let Some(row) = w.checked_mul(4) else {
        return false;
    };
    row > 0
        && h > 0
        && stride >= row
        && stride
            .checked_mul(h - 1)
            .and_then(|start| start.checked_add(row))
            .is_some_and(|required| required <= len)
}

fn hash_pixel_rows(pixels: &[u8], width: i32, height: i32, stride: usize) -> u64 {
    let (Ok(wu), Ok(hu)) = (usize::try_from(width), usize::try_from(height)) else {
        return 0;
    };
    let row_bytes = wu.saturating_mul(4);
    if stride == row_bytes
        && let Some(total) = hu.checked_mul(stride)
        && total <= pixels.len()
    {
        let (lo, hi) = crate::simd::glass::frame_hash_128_fast(&pixels[..total]);
        return lo ^ hi.rotate_left(13) ^ ((wu as u64) << 32) ^ (hu as u64);
    }
    let mut h = 0x9E37_79B9_7F4A_7C15u64 ^ ((wu as u64) << 32) ^ (hu as u64);
    let row_words = wu / 2;
    let has_tail = (wu & 1) != 0;
    for row in 0..hu {
        let line = &pixels[row * stride..];
        for chunk in line[..row_words * 8].as_chunks::<8>().0 {
            h ^= u64::from_le_bytes(*chunk);
            h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        }
        if has_tail {
            let off = row_words * 8;
            let tail = u32::from_le_bytes([line[off], line[off + 1], line[off + 2], line[off + 3]]);
            h ^= u64::from(tail);
            h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
        }
    }
    h ^ (h >> 31)
}

const fn same_luid(a: LUID, b: LUID) -> bool {
    a.HighPart == b.HighPart && a.LowPart == b.LowPart
}

fn utf16_z_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn compute_present_region(
    (pending_w, pending_h): (i32, i32),
    (presented_w, presented_h): (i32, i32),
    (cap_w, cap_h): (u32, u32),
) -> RECT {
    let max_w = i32::try_from(cap_w).unwrap_or(i32::MAX);
    let max_h = i32::try_from(cap_h).unwrap_or(i32::MAX);
    RECT {
        left: 0,
        top: 0,
        right: pending_w.max(presented_w).clamp(0, max_w),
        bottom: pending_h.max(presented_h).clamp(0, max_h),
    }
}

fn poll_ready_briefly(deadline: Instant, mut check: impl FnMut() -> i32) -> i32 {
    let fast_deadline = deadline.min(Instant::now() + FAST_POLL_BUDGET);
    for iter in 0..FAST_POLL_MAX_ITERS {
        let cur = check();
        if cur != S_FALSE.0 {
            return cur;
        }
        if Instant::now() >= fast_deadline {
            break;
        }
        if iter < FAST_SPIN_ITERS {
            for _ in 0..16 {
                core::hint::spin_loop();
            }
        } else {
            std::thread::yield_now();
        }
    }
    check()
}

fn now_ms() -> u64 {
    if cfg!(miri) {
        0
    } else {
        // SAFETY: `GetTickCount64` has no preconditions.
        unsafe { GetTickCount64() }
    }
}

/// Floor of 128 KiB in BGRA32 pixels (`131_072 / 4`).
const STAGING_SHRINK_FLOOR_PIXELS: u64 = 32_768;
const STAGING_SHRINK_DELAY_MS: u64 = 2_000;

const fn should_shrink_staging_target(cap: (u32, u32), req: (u32, u32)) -> bool {
    let cap_px = (cap.0 as u64).saturating_mul(cap.1 as u64);
    let req_px = (req.0 as u64).saturating_mul(req.1 as u64);
    let floor_px = if req_px > STAGING_SHRINK_FLOOR_PIXELS {
        req_px
    } else {
        STAGING_SHRINK_FLOOR_PIXELS
    };
    cap_px > floor_px.saturating_mul(4)
}

#[cfg(test)]
mod tests {
    use super::{
        D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R16G16B16A16_FLOAT, DeviceBindCache, E_FAIL, QUERY_WAIT_STEP, S_FALSE, S_OK,
        ShaderConstants, WB_FAILURE_RETRY_MS, WB_MAX_WARMUP_RETRIES, WB_WARMUP_RETRY_MS,
        WbRetryState, compute_present_region, copy_mapped_rows, create_high_res_wait_timer,
        desktop_desc_matches, poll_ready_briefly, shader_constants_eq,
        should_shrink_staging_target, valid_bgra_layout, wait_high_res_slice,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn desktop_desc_matches_checks_width_height_and_format() {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 2560,
            Height: 1440,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ..Default::default()
        };
        assert!(desktop_desc_matches(
            (2560, 1440),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            &desc
        ));
        assert!(!desktop_desc_matches(
            (1920, 1440),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            &desc
        ));
        assert!(!desktop_desc_matches(
            (2560, 1080),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            &desc
        ));
        assert!(!desktop_desc_matches(
            (2560, 1440),
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            &desc
        ));
    }

    #[test]
    fn readback_skips_row_padding_and_leaves_the_remaining_buffer_untouched() {
        let mut source = [
            1_u8, 2, 3, 4, 255, 255, 255, 255, 5, 6, 7, 8, 255, 255, 255, 255,
        ];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE {
            pData: source.as_mut_ptr().cast(),
            RowPitch: 8,
            DepthPitch: 16,
        };
        let mut output = [0_u8; 12];
        assert_eq!(
            // SAFETY: source owns two complete pitched rows throughout the copy.
            unsafe { copy_mapped_rows(&mapped, &mut output, 4, 2) },
            S_OK
        );
        assert_eq!(output, [1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0]);

        mapped.RowPitch = 3;
        assert_eq!(
            // SAFETY: the shorter pitch still lies within source and must fail before copying.
            unsafe { copy_mapped_rows(&mapped, &mut output, 4, 2) },
            E_FAIL
        );
    }

    #[test]
    fn bgra_layout_accepts_padded_rows_and_rejects_short_buffers() {
        assert!(valid_bgra_layout(3, 2, 16, 28));
        assert!(valid_bgra_layout(3, 2, 12, 24));
        assert!(!valid_bgra_layout(3, 2, 16, 27));
        assert!(!valid_bgra_layout(3, 2, 11, 30));
        assert!(!valid_bgra_layout(0, 2, 12, 24));
        assert!(!valid_bgra_layout(3, -1, 12, 24));
        assert!(!valid_bgra_layout(3, 2, usize::MAX, usize::MAX));
    }

    #[test]
    fn present_region_bounds_first_frame_shrink_and_oversized_requests() {
        let first = compute_present_region((340, 80), (0, 0), (384, 128));
        assert_eq!(
            (first.left, first.top, first.right, first.bottom),
            (0, 0, 340, 80)
        );

        let shrink = compute_present_region((340, 80), (680, 320), (768, 320));
        assert_eq!(
            (shrink.left, shrink.top, shrink.right, shrink.bottom),
            (0, 0, 680, 320)
        );

        let clamped = compute_present_region((900, 500), (0, 0), (384, 128));
        assert_eq!(
            (clamped.left, clamped.top, clamped.right, clamped.bottom),
            (0, 0, 384, 128)
        );
    }

    #[test]
    fn staging_target_shrink_respects_floor_and_4x_hysteresis() {
        // Compact 384x64 (24_576 px < 32_768 floor): 4x floor = 131_072 px (512 KiB).
        assert!(!should_shrink_staging_target((384, 64), (384, 64)));
        assert!(!should_shrink_staging_target((512, 256), (384, 64)));
        // Expanded 1024x512 (524_288 px) > 131_072 px shrinks when cropped back to compact.
        assert!(should_shrink_staging_target((1024, 512), (384, 64)));
        assert!(should_shrink_staging_target((640, 320), (256, 64)));
        // Staying expanded never shrinks against itself.
        assert!(!should_shrink_staging_target((1024, 512), (1024, 512)));
        // High-DPI compact 512x128 (65_536 px > floor): 4x = 262_144 px.
        assert!(!should_shrink_staging_target((512, 512), (512, 128)));
        assert!(should_shrink_staging_target((1280, 640), (512, 128)));
    }

    #[test]
    fn readback_contiguous_fast_path_copies_all_rows_and_rejects_short_dest() {
        let mut source = [1_u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let mapped = D3D11_MAPPED_SUBRESOURCE {
            pData: source.as_mut_ptr().cast(),
            RowPitch: 4,
            DepthPitch: 12,
        };
        let mut output = [0_u8; 16];
        assert_eq!(
            // SAFETY: `source` owns 3 tight 4-byte rows for this call.
            unsafe { copy_mapped_rows(&mapped, &mut output, 4, 3) },
            S_OK
        );
        assert_eq!(&output[..12], &source);
        assert_eq!(&output[12..], &[0, 0, 0, 0]);

        let mut short_out = [0_u8; 8];
        assert_eq!(
            // SAFETY: `short_out` is too small for 3 rows and must fail before writing.
            unsafe { copy_mapped_rows(&mapped, &mut short_out, 4, 3) },
            E_FAIL
        );

        let single_row_padded = D3D11_MAPPED_SUBRESOURCE {
            pData: source.as_mut_ptr().cast(),
            RowPitch: 12,
            DepthPitch: 12,
        };
        let mut one_row = [0_u8; 4];
        assert_eq!(
            // SAFETY: single row with padded pitch copies `row_bytes` contiguously.
            unsafe { copy_mapped_rows(&single_row_padded, &mut one_row, 4, 1) },
            S_OK
        );
        assert_eq!(one_row, [1, 2, 3, 4]);
    }

    #[test]
    fn poll_ready_briefly_handles_fast_completion_errors_and_bounds_pending() {
        let mut calls = 0u32;
        let ok = poll_ready_briefly(Instant::now() + Duration::from_millis(5), || {
            calls += 1;
            if calls >= 4 { S_OK.0 } else { S_FALSE.0 }
        });
        assert_eq!(ok, S_OK.0);
        assert_eq!(calls, 4);

        let mut err_calls = 0u32;
        let err = poll_ready_briefly(Instant::now() + Duration::from_millis(5), || {
            err_calls += 1;
            E_FAIL.0
        });
        assert_eq!(err, E_FAIL.0);
        assert_eq!(err_calls, 1);

        let mut pend_calls = 0u32;
        let pend = poll_ready_briefly(Instant::now() + Duration::from_millis(5), || {
            pend_calls += 1;
            S_FALSE.0
        });
        assert_eq!(pend, S_FALSE.0);
        assert!(pend_calls <= 33);
    }

    #[test]
    fn shader_constants_eq_and_bind_cache_track_changes_cleanly() {
        let a = ShaderConstants::default();
        let mut b = a;
        assert!(shader_constants_eq(&a, &b));
        b.pass[2] = 1.0;
        assert!(!shader_constants_eq(&a, &b));
        b.pass[2] = 0.0;
        b.lens[17][0] = -0.0;
        assert!(!shader_constants_eq(&a, &b));

        let mut cache = DeviceBindCache {
            common_bound: true,
            scissor_enabled: true,
            scissor_size: (320, 96),
            bound_cb: 0x1000,
            bound_ps: 0x2000,
            bound_rtv: 0x3000,
            bound_vp: Some((0, 0, 320, 96)),
            last_cb_upload: Some((0x1000, a)),
        };
        cache.clear_io();
        assert_eq!(cache.bound_rtv, 0);
        assert_eq!(cache.bound_cb, 0x1000);
        cache.release_cb(0x1000);
        assert_eq!(cache.bound_cb, 0);
        assert!(cache.last_cb_upload.is_none());
        cache.invalidate_all();
        assert!(!cache.common_bound);
        assert!(cache.bound_vp.is_none());
    }

    #[test]
    fn wait_high_res_slice_avoids_timer_quantum_stall() {
        let timer = create_high_res_wait_timer();
        assert!(!timer.is_null());
        // Warm up once, then verify 3 consecutive sub-ms waits finish well below a 15.6 ms quantum.
        wait_high_res_slice(&timer, QUERY_WAIT_STEP);
        let started = Instant::now();
        for _ in 0..3 {
            wait_high_res_slice(&timer, QUERY_WAIT_STEP);
        }
        assert!(
            started.elapsed() < Duration::from_millis(12),
            "3x 300us high-res timer waits took {:?} (expected sub-12ms)",
            started.elapsed()
        );
    }

    #[test]
    fn wb_retry_state_distinguishes_warmup_frame_arrival_and_permanent_failure() {
        let mut retry = WbRetryState::default();
        assert!(retry.is_ready(|_| true, 0, 100));

        // Newly registered valid WGC window awaiting its first async frame uses short 12 ms retry.
        retry.schedule_warmup(101, 5, 1_000);
        assert_eq!(retry.retry_at_ms, 1_000 + WB_WARMUP_RETRY_MS);
        assert!(!retry.is_ready(|h| h == 101, 5, 1_004));
        // Once WGC frame arrives (frame_version advances), retry engages immediately (0 ms wait).
        assert!(retry.is_ready(|h| h == 101, 6, 1_004));
        // Cooldown expires after WB_WARMUP_RETRY_MS even before a frame arrives.
        assert!(retry.is_ready(|h| h == 101, 5, 1_000 + WB_WARMUP_RETRY_MS));

        // Repeated warmups without any frame eventually escalate to 1000 ms backoff.
        for i in 1..WB_MAX_WARMUP_RETRIES {
            retry.schedule_warmup(101, 5, 1_000 + u64::from(i) * WB_WARMUP_RETRY_MS);
            assert_eq!(
                retry.retry_at_ms,
                1_000 + (u64::from(i) + 1) * WB_WARMUP_RETRY_MS
            );
        }
        retry.schedule_warmup(101, 5, 2_000);
        assert_eq!(retry.retry_at_ms, 2_000 + WB_FAILURE_RETRY_MS);
        // Still wakes immediately if a frame finally arrives.
        assert!(retry.is_ready(|h| h == 101, 6, 2_050));

        // Permanent WGC capture failure on an HWND holds 1000 ms cooldown regardless of frame version.
        retry.schedule_failure(202, 3_000);
        assert_eq!(retry.retry_at_ms, 3_000 + WB_FAILURE_RETRY_MS);
        assert!(!retry.is_ready(|h| h == 202, 99, 3_500));
        assert!(retry.is_ready(|h| h == 202, 99, 3_000 + WB_FAILURE_RETRY_MS));
        // Switching away from the failing HWND engages GPU direct immediately.
        assert!(retry.is_ready(|h| h == 303, 99, 3_010));

        retry.clear();
        assert!(retry.is_ready(|_| true, 0, 3_010));
    }
}
