//! Direct3D 11 hardware-accelerated instanced SDF UI batch renderer.
//!
//! Dynamically loads `d3dcompiler_47.dll` via `LoadLibraryExW(LOAD_LIBRARY_SEARCH_SYSTEM32)`
//! and `GetProcAddress("D3DCompile")` (cached in [`OnceLock`], zero `cc` / build-script
//! dependencies) to compile an embedded HLSL instanced SDF uber-shader. Submits an entire
//! [`UiBatchBuilder`] frame onto a D3D11 render target in 1–2 `DrawInstanced` calls.

use core::ffi::{CStr, c_void};
use core::fmt;
use core::mem::size_of;
use std::sync::OnceLock;

use vnotch_core::glass::{UiBatchBuilder, UiDrawBatch, UiPrimitiveInstance};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
    ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_READ,
    D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CULL_NONE, D3D11_FILL_SOLID,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FLOAT32_MAX, D3D11_INPUT_ELEMENT_DESC,
    D3D11_INPUT_PER_INSTANCE_DATA, D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE_ADDRESS_CLAMP,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC, D3D11_USAGE_IMMUTABLE,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11BlendState, ID3D11Buffer,
    ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout, ID3D11Multithread, ID3D11PixelShader,
    ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
    ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R32G32B32A32_UINT, DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, PCSTR, w};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

const D3DCOMPILE_OPTIMIZATION_LEVEL3: u32 = 1 << 15;
const INITIAL_INSTANCE_CAPACITY: usize = 256;

/// Embedded HLSL instanced SDF uber-shader (SM 4.0 compatible: FL 10.0/10.1/11.0 Hardware & WARP).
const UI_BATCH_HLSL: &str = r"
cbuffer FrameConstants : register(b0) {
    float2 g_viewport;
    float2 g_inv_viewport;
};

Texture2D g_atlas : register(t0);
SamplerState g_sampler : register(s0);

struct VsIn {
    float4 rect         : TEXCOORD0;
    float4 clip         : TEXCOORD1;
    float4 radii_stroke : TEXCOORD2;
    float4 color0       : TEXCOORD3;
    float4 color1       : TEXCOORD4;
    float4 color2       : TEXCOORD5;
    float4 uv_rect      : TEXCOORD6;
    uint4  meta         : TEXCOORD7;
    uint   vertex_id    : SV_VertexID;
    uint   instance_id  : SV_InstanceID;
};

struct PsIn {
    float4 pos                          : SV_Position;
    float2 uv                           : TEXCOORD0;
    nointerpolation float4 rect         : TEXCOORD1;
    nointerpolation float4 clip         : TEXCOORD2;
    nointerpolation float4 radii_stroke : TEXCOORD3;
    nointerpolation float4 color0       : TEXCOORD4;
    nointerpolation float4 color1       : TEXCOORD5;
    nointerpolation float4 color2       : TEXCOORD6;
    nointerpolation uint   kind         : TEXCOORD7;
};

static const float2 QUAD_CORNERS[6] = {
    float2(0.0, 0.0),
    float2(1.0, 0.0),
    float2(0.0, 1.0),
    float2(1.0, 0.0),
    float2(1.0, 1.0),
    float2(0.0, 1.0)
};

PsIn vs_main(VsIn input) {
    PsIn o;
    float2 corner = QUAD_CORNERS[input.vertex_id % 6u];
    uint kind = input.meta.x;
    float pad = (kind == 6u) ? 0.0 : 1.0;

    float2 q_min = input.rect.xy - pad;
    float2 q_max = input.rect.zw + pad;
    float2 px = lerp(q_min, q_max, corner);

    float ndc_x = px.x * g_inv_viewport.x * 2.0 - 1.0;
    float ndc_y = 1.0 - px.y * g_inv_viewport.y * 2.0;

    o.pos = float4(ndc_x, ndc_y, 0.0, 1.0);
    o.uv = lerp(input.uv_rect.xy, input.uv_rect.zw, corner);
    o.rect = input.rect;
    o.clip = input.clip;
    o.radii_stroke = input.radii_stroke;
    o.color0 = input.color0;
    o.color1 = input.color1;
    o.color2 = input.color2;
    o.kind = kind;
    return o;
}

float rounded_sdf(float2 p, float4 rect, float radius) {
    float2 size = max(rect.zw - rect.xy, float2(0.0, 0.0));
    float r = min(radius, min(size.x, size.y) * 0.5);
    float2 d = max(rect.xy + r - p, p - rect.zw + r);
    float outside = length(max(d, 0.0));
    float inside = min(max(d.x, d.y), 0.0);
    return outside + inside - r;
}

float3 surface_light(float3 base, float t) {
    if (t <= 0.45) {
        float u = t / 0.45;
        float alpha = (12.0 + (4.0 - 12.0) * u) / 255.0;
        return lerp(base, float3(1.0, 1.0, 1.0), alpha);
    } else {
        float u = (t - 0.45) / 0.55;
        float alpha = (4.0 + (8.0 - 4.0) * u) / 255.0;
        float shade = 1.0 - u;
        return lerp(base, float3(shade, shade, shade), alpha);
    }
}

float rim_light_alpha(float t) {
    float alpha;
    if (t <= 0.35) {
        alpha = 40.0 + (18.0 - 40.0) * (t / 0.35);
    } else if (t <= 0.70) {
        alpha = 18.0 + (6.0 - 18.0) * ((t - 0.35) / 0.35);
    } else {
        alpha = 6.0 + (2.0 - 6.0) * ((t - 0.70) / 0.30);
    }
    return alpha / 255.0;
}

float4 ps_main(PsIn i) : SV_Target {
    float2 p = i.pos.xy;
    if (p.x < i.clip.x || p.x >= i.clip.z || p.y < i.clip.y || p.y >= i.clip.w) {
        discard;
    }

    float opacity = saturate(i.radii_stroke.w);
    if (opacity <= 0.0) {
        discard;
    }

    uint kind = i.kind;
    float4 out_premul = float4(0.0, 0.0, 0.0, 0.0);

    if (kind == 0u) {
        float sdf = rounded_sdf(p, i.rect, i.radii_stroke.x);
        float cov = saturate(0.5 - sdf);
        float a = cov * i.color0.a * opacity;
        out_premul = float4(i.color0.rgb * a, a);
    } else if (kind == 1u) {
        float sdf = rounded_sdf(p, i.rect, i.radii_stroke.x);
        float cov = saturate(0.5 - sdf);
        float h = max(i.rect.w - i.rect.y, 1e-5);
        float t = saturate((p.y - i.rect.y) / h);
        float4 c = (t < 0.5)
            ? lerp(i.color0, i.color1, t * 2.0)
            : lerp(i.color1, i.color2, t * 2.0 - 1.0);
        float a = cov * c.a * opacity;
        out_premul = float4(c.rgb * a, a);
    } else if (kind == 2u) {
        float sdf = rounded_sdf(p, i.rect, i.radii_stroke.x);
        float outer_cov = saturate(0.5 - sdf);
        if (outer_cov <= 0.0) {
            discard;
        }
        float rim_w = max(i.radii_stroke.y, 1.0);
        float inner_cov = saturate(0.5 - (sdf + rim_w));
        float h = max(i.rect.w - i.rect.y, 1e-5);
        float t = saturate((p.y - i.rect.y) / h);
        float3 surface = surface_light(i.color0.rgb, t);
        float ring = max(outer_cov - inner_cov, 0.0);
        float rim_frac = saturate(ring / max(outer_cov, 1e-5));
        float rim_mix = rim_light_alpha(t) * saturate(i.radii_stroke.z) * rim_frac;
        float3 rgb = lerp(surface, i.color1.rgb, rim_mix);
        float a = outer_cov * i.color0.a * opacity;
        out_premul = float4(rgb * a, a);
    } else if (kind == 3u) {
        float sdf = rounded_sdf(p, i.rect, i.radii_stroke.x);
        float outer_cov = saturate(0.5 - sdf);
        if (outer_cov <= 0.0) {
            discard;
        }
        float rim_w = max(i.radii_stroke.y, 1.0);
        float inner_cov = saturate(0.5 - (sdf + rim_w));
        float dark = saturate(outer_cov * i.color0.a * opacity);
        float ring = saturate(max(outer_cov - inner_cov, 0.0) * i.radii_stroke.z * opacity);
        float keep = (1.0 - dark) * (1.0 - ring);
        float3 rgb = i.color0.rgb * (dark * (1.0 - ring)) + i.color1.rgb * ring;
        out_premul = float4(rgb, 1.0 - keep);
    } else if (kind == 4u) {
        float sdf = rounded_sdf(p, i.rect, i.radii_stroke.x);
        float stroke = max(i.radii_stroke.y, 0.0);
        float ring = max(saturate(0.5 - sdf) - saturate(0.5 - (sdf + stroke)), 0.0);
        float a = ring * i.color0.a * opacity;
        out_premul = float4(i.color0.rgb * a, a);
    } else if (kind == 5u) {
        float2 center = 0.5 * (i.rect.xy + i.rect.zw);
        float2 half_ext = max(0.5 * (i.rect.zw - i.rect.xy), float2(1e-5, 1e-5));
        float2 norm = (p - center) / half_ext;
        float d = length(norm);
        if (d >= 1.0) {
            discard;
        }
        float edge = 1.0 - d * d;
        float falloff = (i.radii_stroke.z > 0.0) ? i.radii_stroke.z : 2.6;
        float cov = exp(-falloff * d * d) * edge * edge;
        float a = cov * i.color0.a * opacity;
        out_premul = float4(i.color0.rgb * a, a);
    } else if (kind == 6u) {
        float4 tex = g_atlas.SampleLevel(g_sampler, i.uv, 0.0);
        if (i.radii_stroke.z > 0.5) {
            float a = tex.r * i.color0.a * opacity;
            out_premul = float4(i.color0.rgb * a, a);
        } else {
            float tint_a = i.color0.a * opacity;
            out_premul = float4(tex.rgb * i.color0.rgb * tint_a, tex.a * tint_a);
        }
    }

    if (out_premul.a <= 0.0 && dot(out_premul.rgb, out_premul.rgb) <= 0.0) {
        discard;
    }
    return out_premul;
}
";

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameConstants {
    viewport: [f32; 2],
    inv_viewport: [f32; 2],
}
const _: () = assert!(size_of::<FrameConstants>() == 16);

type D3DCompileFn = unsafe extern "system" fn(
    p_src_data: *const c_void,
    src_data_size: usize,
    p_source_name: *const u8,
    p_defines: *const c_void,
    p_include: *const c_void,
    p_entrypoint: *const u8,
    p_target: *const u8,
    flags1: u32,
    flags2: u32,
    pp_code: *mut *mut c_void,
    pp_error_msgs: *mut *mut c_void,
) -> i32;

/// Active D3D11 driver backend backing a [`GpuUiBatchRenderer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuDriverKind {
    /// Hardware GPU adapter (`D3D_DRIVER_TYPE_HARDWARE`).
    Hardware,
    /// Software WARP rasterizer fallback (`D3D_DRIVER_TYPE_WARP`).
    Warp,
    /// Caller-supplied external `ID3D11Device` / `ID3D11DeviceContext`.
    External,
}

/// Summary returned after submitting a [`UiBatchBuilder`] frame to D3D11.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuUiDrawReport {
    /// Number of `ID3D11DeviceContext::DrawInstanced` calls issued.
    pub draw_calls: u32,
    /// Total UI primitive instances uploaded and drawn.
    pub instance_count: u32,
    /// Active D3D11 driver kind used for this submission.
    pub driver: GpuDriverKind,
}

/// Error returned by [`GpuUiBatchRenderer`] initialization, shader compilation, or rendering.
#[derive(Clone, Debug)]
pub enum GpuUiBatchError {
    /// `d3dcompiler_47.dll` or its `D3DCompile` export could not be loaded from System32.
    CompilerUnavailable(String),
    /// HLSL shader compilation via `D3DCompile` failed.
    ShaderCompile(String),
    /// Direct3D 11 device or resource creation/mapping failed.
    D3D11(String),
    /// Caller passed invalid viewport dimensions, buffer size, or readback state.
    InvalidInput(String),
}

impl fmt::Display for GpuUiBatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CompilerUnavailable(msg) => write!(f, "d3dcompiler_47.dll unavailable: {msg}"),
            Self::ShaderCompile(msg) => write!(f, "HLSL shader compilation failed: {msg}"),
            Self::D3D11(msg) => write!(f, "D3D11 UI batch renderer error: {msg}"),
            Self::InvalidInput(msg) => write!(f, "invalid GPU UI batch input: {msg}"),
        }
    }
}

impl std::error::Error for GpuUiBatchError {}

impl From<windows::core::Error> for GpuUiBatchError {
    fn from(err: windows::core::Error) -> Self {
        Self::D3D11(err.to_string())
    }
}

fn e_fail() -> GpuUiBatchError {
    GpuUiBatchError::from(windows::core::Error::from(E_FAIL))
}

fn load_d3d_compile() -> Result<D3DCompileFn, GpuUiBatchError> {
    static D3D_COMPILE: OnceLock<Result<D3DCompileFn, String>> = OnceLock::new();
    let cached = D3D_COMPILE.get_or_init(|| {
        // SAFETY: `w!("d3dcompiler_47.dll")` is a static null-terminated UTF-16 DLL name resolved
        // strictly from System32 (`LOAD_LIBRARY_SEARCH_SYSTEM32`); module remains loaded process-wide.
        let module = unsafe {
            LoadLibraryExW(
                w!("d3dcompiler_47.dll").as_ptr(),
                core::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err("LoadLibraryExW(\"d3dcompiler_47.dll\") returned null".to_owned());
        }
        // SAFETY: `module` is a valid HMODULE and `"D3DCompile"` is a static C string.
        let Some(sym) = (unsafe { GetProcAddress(module, c"D3DCompile".as_ptr().cast()) }) else {
            return Err("GetProcAddress(\"D3DCompile\") returned null".to_owned());
        };
        // SAFETY: `D3DCompile` uses the exact 11-argument `extern "system"` ABI of `D3DCompileFn`.
        let func = unsafe {
            core::mem::transmute_copy::<unsafe extern "system" fn() -> isize, D3DCompileFn>(&sym)
        };
        Ok(func)
    });
    cached
        .as_ref()
        .copied()
        .map_err(|err| GpuUiBatchError::CompilerUnavailable(err.clone()))
}

fn blob_bytes(raw: *mut c_void) -> Option<Vec<u8>> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a newly created COM `ID3DBlob` returned by `D3DCompile` (refcount 1).
    let blob = unsafe { ID3DBlob::from_raw(raw) };
    // SAFETY: `blob` is a valid `ID3DBlob` whose buffer stays live until `blob` drops.
    let ptr = unsafe { blob.GetBufferPointer() };
    // SAFETY: returns initialized byte length of `blob`.
    let len = unsafe { blob.GetBufferSize() };
    if ptr.is_null() || len == 0 {
        return Some(Vec::new());
    }
    // SAFETY: `ptr` points to `len` readable bytes owned by `blob`.
    Some(unsafe { core::slice::from_raw_parts(ptr.cast::<u8>(), len) }.to_vec())
}

fn format_compile_error(
    entry: &CStr,
    target: &CStr,
    hr: i32,
    err: Option<&[u8]>,
) -> GpuUiBatchError {
    let diag = err
        .map(|b| String::from_utf8_lossy(b).trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("HRESULT {hr:#010x}"));
    GpuUiBatchError::ShaderCompile(format!(
        "{} ({}): {diag}",
        entry.to_string_lossy(),
        target.to_string_lossy()
    ))
}

fn compile_hlsl(source: &str, entry: &CStr, target: &CStr) -> Result<Vec<u8>, GpuUiBatchError> {
    let compile = load_d3d_compile()?;
    let mut code_raw: *mut c_void = core::ptr::null_mut();
    let mut err_raw: *mut c_void = core::ptr::null_mut();
    // SAFETY: `source`, C strings, and output slots are valid for the synchronous `D3DCompile` call.
    let hr = unsafe {
        compile(
            source.as_ptr().cast(),
            source.len(),
            c"ui_batch.hlsl".as_ptr().cast(),
            core::ptr::null(),
            core::ptr::null(),
            entry.as_ptr().cast(),
            target.as_ptr().cast(),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &raw mut code_raw,
            &raw mut err_raw,
        )
    };
    let err_bytes = blob_bytes(err_raw);
    let code_bytes = blob_bytes(code_raw);
    if hr < 0 {
        return Err(format_compile_error(
            entry,
            target,
            hr,
            err_bytes.as_deref(),
        ));
    }
    code_bytes
        .filter(|b| !b.is_empty())
        .ok_or_else(|| GpuUiBatchError::ShaderCompile("D3DCompile returned empty bytecode".into()))
}

type CompiledUberShaders = (Vec<u8>, Vec<u8>);

fn compiled_uber_shaders() -> Result<&'static CompiledUberShaders, GpuUiBatchError> {
    static SHADERS: OnceLock<Result<CompiledUberShaders, GpuUiBatchError>> = OnceLock::new();
    let res = SHADERS.get_or_init(|| {
        let vs = compile_hlsl(UI_BATCH_HLSL, c"vs_main", c"vs_4_0")?;
        let ps = compile_hlsl(UI_BATCH_HLSL, c"ps_main", c"ps_4_0")?;
        Ok((vs, ps))
    });
    res.as_ref().map_err(Clone::clone)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Viewport dimensions (<=16384) fit losslessly in f32 mantissa"
)]
const fn u32_to_f32(v: u32) -> f32 {
    v as f32
}

struct RenderTargetSurface {
    texture: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
    staging: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
}

/// Hardware-accelerated D3D11 instanced UI batch renderer.
pub struct GpuUiBatchRenderer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    driver: GpuDriverKind,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    frame_cb: ID3D11Buffer,
    uploaded_viewport: Option<(u32, u32)>,
    instance_buf: ID3D11Buffer,
    instance_capacity: usize,
    blend_state: ID3D11BlendState,
    rasterizer_state: ID3D11RasterizerState,
    sampler_state: ID3D11SamplerState,
    fallback_atlas_srv: ID3D11ShaderResourceView,
    atlases: Vec<(u32, ID3D11ShaderResourceView)>,
    target: Option<RenderTargetSurface>,
}

// SAFETY: D3D11 device & multithread-protected immediate context are safe to move across threads
// when access is externally synchronized via `&mut self`.
unsafe impl Send for GpuUiBatchRenderer {}

impl GpuUiBatchRenderer {
    /// Creates a standalone D3D11 renderer, preferring `D3D_DRIVER_TYPE_HARDWARE` and
    /// automatically falling back to `D3D_DRIVER_TYPE_WARP` for headless environments.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if neither Hardware nor WARP D3D11 device creation succeeds,
    /// `d3dcompiler_47.dll` is unavailable, or shader/pipeline setup fails.
    pub fn new() -> Result<Self, GpuUiBatchError> {
        let (device, context, driver) = create_device_with_warp_fallback()?;
        Self::init_with_device(device, context, driver)
    }

    /// Creates a standalone D3D11 renderer explicitly targeting `D3D_DRIVER_TYPE_WARP`.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if WARP device creation or shader compilation fails.
    pub fn new_warp() -> Result<Self, GpuUiBatchError> {
        let (device, context) = create_d3d11_device(D3D_DRIVER_TYPE_WARP)?;
        Self::init_with_device(device, context, GpuDriverKind::Warp)
    }

    /// Attaches a [`GpuUiBatchRenderer`] to an existing `ID3D11Device` and immediate context
    /// (for example, the shared `GlassDevice` in `gpu_glass.rs`).
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if shader compilation or pipeline state creation fails.
    pub fn from_device(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
    ) -> Result<Self, GpuUiBatchError> {
        Self::init_with_device(device, context, GpuDriverKind::External)
    }

    fn init_with_device(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        driver: GpuDriverKind,
    ) -> Result<Self, GpuUiBatchError> {
        if let Ok(mt) = context.cast::<ID3D11Multithread>() {
            // SAFETY: enables thread-safe individual D3D11 immediate-context operations.
            unsafe {
                let _ = mt.SetMultithreadProtected(true);
            }
        }
        let (vs_bytes, ps_bytes) = compiled_uber_shaders()?;
        let fallback_atlas_srv =
            create_texture_srv(&device, (1, 1), (DXGI_FORMAT_R8G8B8A8_UNORM, 4), &[0; 4])?;
        Ok(Self {
            vs: create_vertex_shader(&device, vs_bytes)?,
            ps: create_pixel_shader(&device, ps_bytes)?,
            input_layout: create_instance_input_layout(&device, vs_bytes)?,
            frame_cb: create_frame_constant_buffer(&device)?,
            uploaded_viewport: None,
            instance_buf: create_instance_buffer(&device, INITIAL_INSTANCE_CAPACITY)?,
            instance_capacity: INITIAL_INSTANCE_CAPACITY,
            blend_state: create_premultiplied_blend_state(&device)?,
            rasterizer_state: create_rasterizer_state(&device)?,
            sampler_state: create_sampler_state(&device)?,
            fallback_atlas_srv,
            atlases: Vec::new(),
            target: None,
            device,
            context,
            driver,
        })
    }

    /// Returns the active D3D11 driver kind (`Hardware`, `Warp`, or `External`).
    #[must_use]
    pub const fn driver_kind(&self) -> GpuDriverKind {
        self.driver
    }

    /// Returns the underlying `ID3D11Device`.
    #[must_use]
    pub const fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Returns the underlying `ID3D11DeviceContext`.
    #[must_use]
    pub const fn context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    /// Returns the internal render target texture if one has been allocated.
    #[must_use]
    pub fn render_target_texture(&self) -> Option<&ID3D11Texture2D> {
        self.target.as_ref().map(|t| &t.texture)
    }

    /// Returns the shader resource view for the internal render target texture.
    #[must_use]
    pub fn render_target_srv(&self) -> Option<&ID3D11ShaderResourceView> {
        self.target.as_ref().map(|t| &t.srv)
    }

    /// Registers an externally owned D3D11 texture atlas SRV under `atlas_id`.
    pub fn register_atlas_srv(&mut self, atlas_id: u32, srv: ID3D11ShaderResourceView) {
        if let Some(slot) = self.atlases.iter_mut().find(|(id, _)| *id == atlas_id) {
            slot.1 = srv;
        } else {
            self.atlases.push((atlas_id, srv));
        }
    }

    /// Removes a previously registered atlas texture.
    pub fn remove_atlas(&mut self, atlas_id: u32) {
        self.atlases.retain(|(id, _)| *id != atlas_id);
    }

    /// Uploads a premultiplied RGBA8 texture atlas and binds it to `atlas_id`.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if dimensions/buffer length are invalid or texture creation fails.
    pub fn upload_atlas_rgba8(
        &mut self,
        atlas_id: u32,
        size: (u32, u32),
        premultiplied_rgba: &[u8],
    ) -> Result<(), GpuUiBatchError> {
        let srv = create_texture_srv(
            &self.device,
            size,
            (DXGI_FORMAT_R8G8B8A8_UNORM, 4),
            premultiplied_rgba,
        )?;
        self.register_atlas_srv(atlas_id, srv);
        Ok(())
    }

    /// Uploads a premultiplied BGRA8 texture atlas and binds it to `atlas_id`.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if dimensions/buffer length are invalid or texture creation fails.
    pub fn upload_atlas_bgra8(
        &mut self,
        atlas_id: u32,
        size: (u32, u32),
        premultiplied_bgra: &[u8],
    ) -> Result<(), GpuUiBatchError> {
        let srv = create_texture_srv(
            &self.device,
            size,
            (DXGI_FORMAT_B8G8R8A8_UNORM, 4),
            premultiplied_bgra,
        )?;
        self.register_atlas_srv(atlas_id, srv);
        Ok(())
    }

    /// Uploads a single-channel R8 alpha-mask atlas (icons/glyphs) and binds it to `atlas_id`.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if dimensions/buffer length are invalid or texture creation fails.
    pub fn upload_atlas_r8(
        &mut self,
        atlas_id: u32,
        size: (u32, u32),
        alpha: &[u8],
    ) -> Result<(), GpuUiBatchError> {
        let srv = create_texture_srv(&self.device, size, (DXGI_FORMAT_R8_UNORM, 1), alpha)?;
        self.register_atlas_srv(atlas_id, srv);
        Ok(())
    }

    /// Ensures the internal `DXGI_FORMAT_B8G8R8A8_UNORM` render target matches `(width, height)`.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if dimensions are zero or D3D11 allocation fails.
    pub fn ensure_render_target(&mut self, width: u32, height: u32) -> Result<(), GpuUiBatchError> {
        if width == 0 || height == 0 {
            return Err(GpuUiBatchError::InvalidInput(
                "render target width and height must be non-zero".into(),
            ));
        }
        if self
            .target
            .as_ref()
            .is_some_and(|t| t.width == width && t.height == height)
        {
            return Ok(());
        }
        self.target = Some(create_render_target_surface(&self.device, width, height)?);
        Ok(())
    }

    /// Submits `builder` onto the renderer's internal BGRA8 render target in 1–2 `DrawInstanced` calls.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if target allocation, buffer upload, or draw execution fails.
    pub fn render_to_internal_target(
        &mut self,
        viewport: (u32, u32),
        clear_rgba: Option<[f32; 4]>,
        builder: &UiBatchBuilder,
    ) -> Result<GpuUiDrawReport, GpuUiBatchError> {
        self.ensure_render_target(viewport.0, viewport.1)?;
        let rtv = self
            .target
            .as_ref()
            .map(|t| t.rtv.clone())
            .ok_or_else(|| GpuUiBatchError::InvalidInput("render target missing".into()))?;
        self.render_to_rtv(&rtv, (viewport, clear_rgba), builder)
    }

    /// Submits `builder` onto an arbitrary `ID3D11RenderTargetView` in `builder.draw_call_count()`
    /// `DrawInstanced(6, batch.instance_count, 0, batch.first_instance)` calls.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if viewport is zero or dynamic buffer upload fails.
    pub fn render_to_rtv(
        &mut self,
        rtv: &ID3D11RenderTargetView,
        ((width, height), clear_rgba): ((u32, u32), Option<[f32; 4]>),
        builder: &UiBatchBuilder,
    ) -> Result<GpuUiDrawReport, GpuUiBatchError> {
        if width == 0 || height == 0 {
            return Err(GpuUiBatchError::InvalidInput(
                "viewport width and height must be non-zero".into(),
            ));
        }
        if let Some(clear) = clear_rgba {
            // SAFETY: `rtv` is a valid caller-provided render target view and `clear` is 4 floats.
            unsafe {
                self.context.ClearRenderTargetView(rtv, &clear);
            }
        }
        let instances = builder.instances();
        if instances.is_empty() {
            return Ok(GpuUiDrawReport {
                draw_calls: 0,
                instance_count: 0,
                driver: self.driver,
            });
        }
        self.upload_instances(instances)?;
        self.upload_frame_constants(width, height)?;
        self.bind_pipeline_for_draw(rtv, (width, height))?;
        let draw_calls = self.dispatch_batches(builder.batches());
        self.unbind_draw_targets();
        Ok(GpuUiDrawReport {
            draw_calls,
            instance_count: u32::try_from(instances.len()).unwrap_or(u32::MAX),
            driver: self.driver,
        })
    }

    fn bind_pipeline_for_draw(
        &self,
        rtv: &ID3D11RenderTargetView,
        (width, height): (u32, u32),
    ) -> Result<(), GpuUiBatchError> {
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: u32_to_f32(width),
            Height: u32_to_f32(height),
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let rtvs = [Some(rtv.clone())];
        let blend_factor = [0.0_f32; 4];
        // SAFETY: `rtv` and state objects belong to `self.device`.
        unsafe {
            self.context.OMSetRenderTargets(Some(&rtvs), None);
            self.context.RSSetViewports(Some(&[viewport]));
            self.context.RSSetState(&self.rasterizer_state);
            self.context
                .OMSetBlendState(&self.blend_state, Some(&blend_factor), 0xFFFF_FFFF);
        }
        self.bind_shader_stages()
    }

    fn bind_shader_stages(&self) -> Result<(), GpuUiBatchError> {
        let stride = u32::try_from(size_of::<UiPrimitiveInstance>())
            .map_err(|_| GpuUiBatchError::InvalidInput("instance stride overflow".into()))?;
        let offset = 0_u32;
        let vbs = [Some(self.instance_buf.clone())];
        let cbs = [Some(self.frame_cb.clone())];
        let samplers = [Some(self.sampler_state.clone())];
        // SAFETY: input layout, dynamic instance VB, constant buffer, and shaders match `UI_BATCH_HLSL`.
        unsafe {
            self.context
                .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.IASetInputLayout(&self.input_layout);
            self.context.IASetVertexBuffers(
                0,
                1,
                Some(vbs.as_ptr()),
                Some(&raw const stride),
                Some(&raw const offset),
            );
            self.context.VSSetShader(&self.vs, None);
            self.context.VSSetConstantBuffers(0, Some(&cbs));
            self.context.PSSetShader(&self.ps, None);
            self.context.PSSetSamplers(0, Some(&samplers));
        }
        Ok(())
    }

    fn dispatch_batches(&self, batches: &[UiDrawBatch]) -> u32 {
        let mut bound_atlas: Option<u32> = None;
        let mut draw_calls = 0_u32;
        for batch in batches {
            if batch.instance_count == 0 {
                continue;
            }
            if batch.atlas_id != bound_atlas {
                let srv = batch
                    .atlas_id
                    .and_then(|id| self.lookup_atlas_srv(id))
                    .unwrap_or(&self.fallback_atlas_srv)
                    .clone();
                let srvs = [Some(srv)];
                // SAFETY: binds valid SRV to pixel shader slot `t0`.
                unsafe {
                    self.context.PSSetShaderResources(0, Some(&srvs));
                }
                bound_atlas = batch.atlas_id;
            }
            // SAFETY: `batch.first_instance + batch.instance_count` lies within the uploaded instance buffer.
            unsafe {
                self.context
                    .DrawInstanced(6, batch.instance_count, 0, batch.first_instance);
            }
            draw_calls = draw_calls.saturating_add(1);
        }
        draw_calls
    }

    fn unbind_draw_targets(&self) {
        let empty_srv: [Option<ID3D11ShaderResourceView>; 1] = [None];
        let empty_rtv: [Option<ID3D11RenderTargetView>; 1] = [None];
        // SAFETY: unbinds shader resources and render target view to prevent D3D11 hazard warnings.
        unsafe {
            self.context.PSSetShaderResources(0, Some(&empty_srv));
            self.context.OMSetRenderTargets(Some(&empty_rtv), None);
        }
    }

    /// Copies the internal render target into a cached staging texture and reads tightly packed
    /// BGRA8 pixels (`width * height * 4` bytes) into `out`.
    ///
    /// # Errors
    /// Returns [`GpuUiBatchError`] if no internal render target exists yet or staging readback fails.
    pub fn readback_bgra(&mut self, out: &mut Vec<u8>) -> Result<(u32, u32), GpuUiBatchError> {
        let Some(target) = self.target.as_mut() else {
            return Err(GpuUiBatchError::InvalidInput(
                "no internal render target has been rendered yet".into(),
            ));
        };
        let (width, height) = (target.width, target.height);
        if target.staging.is_none() {
            target.staging = Some(create_staging_texture(&self.device, width, height)?);
        }
        let staging = target
            .staging
            .as_ref()
            .ok_or_else(|| GpuUiBatchError::InvalidInput("staging texture missing".into()))?;
        // SAFETY: `staging` and `target.texture` have identical format and dimensions.
        unsafe {
            self.context.CopyResource(staging, &target.texture);
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: maps the staging texture synchronously for CPU read.
        unsafe {
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
        }
        let copy_res = copy_staging_rows(&mapped, (width, height), out);
        // SAFETY: matches the successful `Map` call above.
        unsafe {
            self.context.Unmap(staging, 0);
        }
        copy_res.map(|()| (width, height))
    }

    fn lookup_atlas_srv(&self, atlas_id: u32) -> Option<&ID3D11ShaderResourceView> {
        self.atlases
            .iter()
            .find(|(id, _)| *id == atlas_id)
            .map(|(_, srv)| srv)
    }

    fn grow_instance_buffer(&mut self, needed: usize) -> Result<(), GpuUiBatchError> {
        if needed <= self.instance_capacity {
            return Ok(());
        }
        let grown = needed
            .checked_next_power_of_two()
            .unwrap_or(needed)
            .max(INITIAL_INSTANCE_CAPACITY);
        self.instance_buf = create_instance_buffer(&self.device, grown)?;
        self.instance_capacity = grown;
        Ok(())
    }

    fn upload_instances(
        &mut self,
        instances: &[UiPrimitiveInstance],
    ) -> Result<(), GpuUiBatchError> {
        self.grow_instance_buffer(instances.len())?;
        let byte_len = instances
            .len()
            .checked_mul(size_of::<UiPrimitiveInstance>())
            .ok_or_else(|| GpuUiBatchError::InvalidInput("instance buffer byte overflow".into()))?;
        write_dynamic_buffer(
            &self.context,
            &self.instance_buf,
            instances.as_ptr().cast(),
            byte_len,
        )
    }

    fn upload_frame_constants(&mut self, width: u32, height: u32) -> Result<(), GpuUiBatchError> {
        if self.uploaded_viewport == Some((width, height)) {
            return Ok(());
        }
        self.uploaded_viewport = None;
        let (w, h) = (u32_to_f32(width), u32_to_f32(height));
        let constants = FrameConstants {
            viewport: [w, h],
            inv_viewport: [1.0 / w, 1.0 / h],
        };
        write_dynamic_buffer(
            &self.context,
            &self.frame_cb,
            (&raw const constants).cast(),
            size_of::<FrameConstants>(),
        )?;
        self.uploaded_viewport = Some((width, height));
        Ok(())
    }
}

fn write_dynamic_buffer(
    context: &ID3D11DeviceContext,
    buffer: &ID3D11Buffer,
    src: *const u8,
    byte_len: usize,
) -> Result<(), GpuUiBatchError> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: `buffer` is `D3D11_USAGE_DYNAMIC` with `D3D11_CPU_ACCESS_WRITE`.
    unsafe {
        context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&raw mut mapped))?;
    }
    let res = if mapped.pData.is_null() {
        Err(GpuUiBatchError::D3D11(
            "dynamic buffer Map returned null".into(),
        ))
    } else {
        // SAFETY: `src` points to `byte_len` initialized POD bytes and `buffer` has capacity >= `byte_len`.
        unsafe {
            core::ptr::copy_nonoverlapping(src, mapped.pData.cast::<u8>(), byte_len);
        }
        Ok(())
    };
    // SAFETY: matches the `Map` call above.
    unsafe {
        context.Unmap(buffer, 0);
    }
    res
}

fn staging_copy_layout(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    (width, height): (u32, u32),
) -> Result<(usize, usize, usize, usize), GpuUiBatchError> {
    let row_bytes = usize::try_from(width)
        .ok()
        .and_then(|w| w.checked_mul(4))
        .ok_or_else(|| GpuUiBatchError::InvalidInput("row byte size overflow".into()))?;
    let rows = usize::try_from(height)
        .map_err(|_| GpuUiBatchError::InvalidInput("height overflow".into()))?;
    let total_bytes = row_bytes
        .checked_mul(rows)
        .ok_or_else(|| GpuUiBatchError::InvalidInput("output byte size overflow".into()))?;
    let pitch = usize::try_from(mapped.RowPitch)
        .map_err(|_| GpuUiBatchError::InvalidInput("row pitch overflow".into()))?;
    let span_ok = pitch
        .checked_mul(rows)
        .is_some_and(|bytes| isize::try_from(bytes).is_ok());
    if mapped.pData.is_null() || pitch < row_bytes || !span_ok {
        return Err(GpuUiBatchError::D3D11(
            "staging Map returned invalid data pointer or row pitch".into(),
        ));
    }
    Ok((row_bytes, rows, total_bytes, pitch))
}

fn copy_staging_rows(
    mapped: &D3D11_MAPPED_SUBRESOURCE,
    dims: (u32, u32),
    out: &mut Vec<u8>,
) -> Result<(), GpuUiBatchError> {
    let (row_bytes, rows, total_bytes, pitch) = staging_copy_layout(mapped, dims)?;
    out.clear();
    if total_bytes == 0 {
        return Ok(());
    }
    out.reserve(total_bytes);
    let base = mapped.pData.cast::<u8>();
    if pitch == row_bytes {
        // SAFETY: `mapped.pData` stays valid until caller unmaps and `pitch == row_bytes`
        // forms one contiguous `total_bytes` slice bounded by `isize::MAX`.
        let src = unsafe { core::slice::from_raw_parts(base, total_bytes) };
        out.extend_from_slice(src);
        return Ok(());
    }
    for row_idx in 0..rows {
        // SAFETY: `mapped.pData` stays valid until caller unmaps; `row_idx * pitch + row_bytes` stays in-bounds.
        let src_row = unsafe { core::slice::from_raw_parts(base.add(row_idx * pitch), row_bytes) };
        out.extend_from_slice(src_row);
    }
    Ok(())
}

fn create_render_target_surface(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<RenderTargetSurface, GpuUiBatchError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0).cast_unsigned(),
        ..Default::default()
    };
    let (mut texture, mut rtv, mut srv) = (None, None, None);
    // SAFETY: `desc` describes a valid 2D BGRA8 render-target + SRV texture.
    unsafe {
        device.CreateTexture2D(&raw const desc, None, Some(&raw mut texture))?;
    }
    let texture = texture.ok_or_else(e_fail)?;
    // SAFETY: creates default RTV and SRV for `texture`.
    unsafe {
        device.CreateRenderTargetView(&texture, None, Some(&raw mut rtv))?;
        device.CreateShaderResourceView(&texture, None, Some(&raw mut srv))?;
    }
    Ok(RenderTargetSurface {
        texture,
        rtv: rtv.ok_or_else(e_fail)?,
        srv: srv.ok_or_else(e_fail)?,
        staging: None,
        width,
        height,
    })
}

fn create_staging_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<ID3D11Texture2D, GpuUiBatchError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0.cast_unsigned(),
        ..Default::default()
    };
    let mut staging = None;
    // SAFETY: creates a BGRA8 staging texture for CPU readback.
    unsafe {
        device.CreateTexture2D(&raw const desc, None, Some(&raw mut staging))?;
    }
    staging.ok_or_else(e_fail)
}

fn create_d3d11_device(
    driver_type: D3D_DRIVER_TYPE,
) -> Result<(ID3D11Device, ID3D11DeviceContext), GpuUiBatchError> {
    let levels = [
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let (mut device, mut context) = (None, None);
    // SAFETY: creates a D3D11 device + immediate context on the requested driver type with BGRA support.
    unsafe {
        D3D11CreateDevice(
            None,
            driver_type,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )?;
    }
    Ok((device.ok_or_else(e_fail)?, context.ok_or_else(e_fail)?))
}

fn create_device_with_warp_fallback()
-> Result<(ID3D11Device, ID3D11DeviceContext, GpuDriverKind), GpuUiBatchError> {
    if let Ok((device, context)) = create_d3d11_device(D3D_DRIVER_TYPE_HARDWARE) {
        return Ok((device, context, GpuDriverKind::Hardware));
    }
    let (device, context) = create_d3d11_device(D3D_DRIVER_TYPE_WARP)?;
    Ok((device, context, GpuDriverKind::Warp))
}

fn create_vertex_shader(
    device: &ID3D11Device,
    bytes: &[u8],
) -> Result<ID3D11VertexShader, GpuUiBatchError> {
    let mut shader = None;
    // SAFETY: `bytes` is valid DXBC vertex shader bytecode compiled by `D3DCompile`.
    unsafe {
        device.CreateVertexShader(bytes, None, Some(&raw mut shader))?;
    }
    shader.ok_or_else(e_fail)
}

fn create_pixel_shader(
    device: &ID3D11Device,
    bytes: &[u8],
) -> Result<ID3D11PixelShader, GpuUiBatchError> {
    let mut shader = None;
    // SAFETY: `bytes` is valid DXBC pixel shader bytecode compiled by `D3DCompile`.
    unsafe {
        device.CreatePixelShader(bytes, None, Some(&raw mut shader))?;
    }
    shader.ok_or_else(e_fail)
}

fn create_instance_input_layout(
    device: &ID3D11Device,
    vs_bytes: &[u8],
) -> Result<ID3D11InputLayout, GpuUiBatchError> {
    let semantic = PCSTR(c"TEXCOORD".as_ptr().cast());
    let elem = |index: u32, format: DXGI_FORMAT, offset: u32| D3D11_INPUT_ELEMENT_DESC {
        SemanticName: semantic,
        SemanticIndex: index,
        Format: format,
        InputSlot: 0,
        AlignedByteOffset: offset,
        InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
        InstanceDataStepRate: 1,
    };
    let elements = [
        elem(0, DXGI_FORMAT_R32G32B32A32_FLOAT, 0),
        elem(1, DXGI_FORMAT_R32G32B32A32_FLOAT, 16),
        elem(2, DXGI_FORMAT_R32G32B32A32_FLOAT, 32),
        elem(3, DXGI_FORMAT_R32G32B32A32_FLOAT, 48),
        elem(4, DXGI_FORMAT_R32G32B32A32_FLOAT, 64),
        elem(5, DXGI_FORMAT_R32G32B32A32_FLOAT, 80),
        elem(6, DXGI_FORMAT_R32G32B32A32_FLOAT, 96),
        elem(7, DXGI_FORMAT_R32G32B32A32_UINT, 112),
    ];
    let mut layout = None;
    // SAFETY: `elements` matches `VsIn` in `UI_BATCH_HLSL` and `UiPrimitiveInstance` offsets.
    unsafe {
        device.CreateInputLayout(&elements, vs_bytes, Some(&raw mut layout))?;
    }
    layout.ok_or_else(e_fail)
}

fn create_frame_constant_buffer(device: &ID3D11Device) -> Result<ID3D11Buffer, GpuUiBatchError> {
    let byte_width = u32::try_from(size_of::<FrameConstants>())
        .map_err(|_| GpuUiBatchError::InvalidInput("constant buffer size overflow".into()))?;
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: byte_width,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0.cast_unsigned(),
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0.cast_unsigned(),
        ..Default::default()
    };
    let mut buffer = None;
    // SAFETY: `desc` specifies a valid 16-byte dynamic constant buffer.
    unsafe {
        device.CreateBuffer(&raw const desc, None, Some(&raw mut buffer))?;
    }
    buffer.ok_or_else(e_fail)
}

fn create_instance_buffer(
    device: &ID3D11Device,
    capacity: usize,
) -> Result<ID3D11Buffer, GpuUiBatchError> {
    let byte_width = capacity
        .checked_mul(size_of::<UiPrimitiveInstance>())
        .and_then(|b| u32::try_from(b).ok())
        .ok_or_else(|| GpuUiBatchError::InvalidInput("instance buffer capacity overflow".into()))?;
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: byte_width,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_VERTEX_BUFFER.0.cast_unsigned(),
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0.cast_unsigned(),
        ..Default::default()
    };
    let mut buffer = None;
    // SAFETY: `desc` specifies a valid dynamic per-instance vertex buffer.
    unsafe {
        device.CreateBuffer(&raw const desc, None, Some(&raw mut buffer))?;
    }
    buffer.ok_or_else(e_fail)
}

fn create_premultiplied_blend_state(
    device: &ID3D11Device,
) -> Result<ID3D11BlendState, GpuUiBatchError> {
    let rt = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: u8::try_from(D3D11_COLOR_WRITE_ENABLE_ALL.0).unwrap_or(0x0F),
    };
    let desc = D3D11_BLEND_DESC {
        RenderTarget: [
            rt,
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
            D3D11_RENDER_TARGET_BLEND_DESC::default(),
        ],
        ..Default::default()
    };
    let mut state = None;
    // SAFETY: `desc` configures standard premultiplied source-over alpha blending.
    unsafe {
        device.CreateBlendState(&raw const desc, Some(&raw mut state))?;
    }
    state.ok_or_else(e_fail)
}

fn create_rasterizer_state(
    device: &ID3D11Device,
) -> Result<ID3D11RasterizerState, GpuUiBatchError> {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        DepthClipEnable: true.into(),
        ..Default::default()
    };
    let mut state = None;
    // SAFETY: `desc` configures a standard solid no-cull 2D rasterizer state.
    unsafe {
        device.CreateRasterizerState(&raw const desc, Some(&raw mut state))?;
    }
    state.ok_or_else(e_fail)
}

fn create_sampler_state(device: &ID3D11Device) -> Result<ID3D11SamplerState, GpuUiBatchError> {
    let desc = D3D11_SAMPLER_DESC {
        Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        MaxLOD: D3D11_FLOAT32_MAX,
        ..Default::default()
    };
    let mut state = None;
    // SAFETY: `desc` configures a standard bilinear clamp sampler state.
    unsafe {
        device.CreateSamplerState(&raw const desc, Some(&raw mut state))?;
    }
    state.ok_or_else(e_fail)
}

fn validate_atlas_pitch(
    (width, height): (u32, u32),
    bpp: u32,
    byte_len: usize,
) -> Result<u32, GpuUiBatchError> {
    if width == 0 || height == 0 {
        return Err(GpuUiBatchError::InvalidInput(
            "atlas texture dimensions must be non-zero".into(),
        ));
    }
    let pitch = width
        .checked_mul(bpp)
        .ok_or_else(|| GpuUiBatchError::InvalidInput("atlas row pitch overflow".into()))?;
    let expected = usize::try_from(pitch)
        .ok()
        .and_then(|p| usize::try_from(height).ok().and_then(|h| p.checked_mul(h)))
        .ok_or_else(|| GpuUiBatchError::InvalidInput("atlas byte size overflow".into()))?;
    if byte_len != expected {
        return Err(GpuUiBatchError::InvalidInput(format!(
            "atlas buffer length {byte_len} does not match {width}x{height}x{bpp}"
        )));
    }
    Ok(pitch)
}

fn create_texture_srv(
    device: &ID3D11Device,
    (width, height): (u32, u32),
    (format, bpp): (DXGI_FORMAT, u32),
    bytes: &[u8],
) -> Result<ID3D11ShaderResourceView, GpuUiBatchError> {
    let pitch = validate_atlas_pitch((width, height), bpp, bytes.len())?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0.cast_unsigned(),
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: bytes.as_ptr().cast(),
        SysMemPitch: pitch,
        SysMemSlicePitch: 0,
    };
    let (mut texture, mut srv) = (None, None);
    // SAFETY: `bytes.len() == pitch * height`, covering the full 2D texture subresource.
    unsafe {
        device.CreateTexture2D(
            &raw const desc,
            Some(&raw const init),
            Some(&raw mut texture),
        )?;
    }
    let texture = texture.ok_or_else(e_fail)?;
    // SAFETY: creates default SRV for the newly allocated immutable atlas texture.
    unsafe {
        device.CreateShaderResourceView(&texture, None, Some(&raw mut srv))?;
    }
    srv.ok_or_else(e_fail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::glass::{DEFAULT_GLOW_FALLOFF, srgb_u8_to_f32};

    fn pixel_bgra(buf: &[u8], width: u32, (x, y): (u32, u32)) -> [u8; 4] {
        let idx = ((y * width + x) * 4) as usize;
        [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
    }

    fn build_verification_scene() -> UiBatchBuilder {
        let clip = [0.0, 0.0, 256.0, 128.0];
        let mut b = UiBatchBuilder::with_capacity(16, 4);
        assert!(b.push_radial_glow(
            ([64.0, 64.0], 48.0, clip),
            [0.9, 0.4, 0.1, 0.85],
            (DEFAULT_GLOW_FALLOFF, 1.0),
        ));
        assert!(b.push_solid_rounded_rect(
            ([140.0, 24.0, 220.0, 104.0], clip),
            (18.0, 1.0),
            srgb_u8_to_f32([40, 160, 240], 1.0),
        ));
        assert!(b.push_glass_pill(
            ([12.0, 10.0, 108.0, 34.0], clip),
            (12.0, 1.0, 1.0),
            (srgb_u8_to_f32([32, 36, 44], 1.0), 0.9),
        ));
        assert!(b.push_textured_quad(
            ([164.0, 48.0, 196.0, 80.0], clip, [0.0, 0.0, 1.0, 1.0]),
            [1.0; 4],
            (1, true, 1.0),
        ));
        b
    }

    fn verify_rendered_pixels(pixels: &[u8]) {
        assert_eq!(pixels.len(), 256 * 128 * 4);
        assert_eq!(pixel_bgra(pixels, 256, (250, 120)), [0, 0, 0, 0]);
        let glow_center = pixel_bgra(pixels, 256, (64, 64));
        assert!(
            glow_center[3] > 180,
            "glow center alpha too low: {glow_center:?}"
        );
        assert!(
            glow_center[2] > glow_center[0],
            "glow center not warm: {glow_center:?}"
        );
        let rect_inside = pixel_bgra(pixels, 256, (150, 64));
        assert!(
            rect_inside[0] >= 236
                && rect_inside[1] >= 156
                && rect_inside[2] <= 44
                && rect_inside[3] == 255,
            "unexpected rounded rect pixel: {rect_inside:?}"
        );
        assert_eq!(pixel_bgra(pixels, 256, (141, 25)), [0, 0, 0, 0]);
        assert_eq!(pixel_bgra(pixels, 256, (180, 64)), [255, 255, 255, 255]);
    }

    fn build_two_thousand_scene() -> UiBatchBuilder {
        let clip = [0.0, 0.0, 512.0, 256.0];
        let mut b = UiBatchBuilder::with_capacity(2048, 4);
        for i in 0_u16..500 {
            let x = f32::from(i % 25) * 20.0 + 4.0;
            let y = f32::from(i / 25) * 12.0 + 4.0;
            let rect = [x, y, x + 16.0, y + 10.0];
            b.push_radial_glow(
                ([x + 8.0, y + 5.0], 10.0, clip),
                [0.0, 0.0, 0.0, 0.3],
                (DEFAULT_GLOW_FALLOFF, 1.0),
            );
            b.push_glass_pill((rect, clip), (5.0, 1.0, 1.0), ([0.2, 0.25, 0.35, 1.0], 0.8));
            b.push_rounded_ring((rect, clip), (5.0, 1.0, 1.0), [1.0, 1.0, 1.0, 0.3]);
            b.push_textured_quad(
                (
                    [x + 4.0, y + 2.0, x + 12.0, y + 8.0],
                    clip,
                    [0.0, 0.0, 1.0, 1.0],
                ),
                [1.0; 4],
                (1, true, 1.0),
            );
        }
        b
    }

    #[test]
    fn gpu_renderer_draws_sdf_rounded_rect_shadow_and_atlas_in_two_draw_calls() {
        let renderer = GpuUiBatchRenderer::new();
        assert!(
            renderer.is_ok(),
            "D3D11 GPU UI batch renderer init failed: {:?}",
            renderer.err()
        );
        let Ok(mut renderer) = renderer else {
            return;
        };
        assert!(renderer.upload_atlas_r8(1, (8, 8), &[255_u8; 64]).is_ok());
        let builder = build_verification_scene();
        let report = renderer.render_to_internal_target((256, 128), Some([0.0; 4]), &builder);
        assert!(
            report.is_ok(),
            "render_to_internal_target failed: {report:?}"
        );
        if let Ok(rep) = report {
            assert_eq!(rep.instance_count, 4);
            assert_eq!(rep.draw_calls, 2);
        }
        let mut pixels = Vec::new();
        let readback = renderer.readback_bgra(&mut pixels);
        assert!(readback.is_ok(), "staging readback failed: {readback:?}");
        verify_rendered_pixels(&pixels);
    }

    #[test]
    fn gpu_renderer_executes_two_thousand_mixed_instances_in_two_draw_calls() {
        let Ok(mut renderer) = GpuUiBatchRenderer::new() else {
            return;
        };
        assert!(renderer.upload_atlas_r8(1, (4, 4), &[255_u8; 16]).is_ok());
        let builder = build_two_thousand_scene();
        let report = renderer.render_to_internal_target((512, 256), Some([0.0; 4]), &builder);
        assert!(
            report.is_ok(),
            "2,000-instance GPU render failed: {report:?}"
        );
        if let Ok(rep) = report {
            assert_eq!(rep.instance_count, 2000);
            assert!(
                rep.draw_calls <= 2,
                "expected <= 2 draw calls, got {}",
                rep.draw_calls
            );
        }
    }

    #[test]
    fn copy_staging_rows_handles_contiguous_strided_and_invalid_layouts() {
        let mut tight = [1_u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let mapped_tight = D3D11_MAPPED_SUBRESOURCE {
            pData: tight.as_mut_ptr().cast(),
            RowPitch: 8,
            DepthPitch: 16,
        };
        let mut out = vec![0xAA_u8; 32];
        assert!(copy_staging_rows(&mapped_tight, (2, 2), &mut out).is_ok());
        assert_eq!(out, tight);

        let mut pitched = [
            1_u8, 2, 3, 4, 0xFF, 0xFF, 0xFF, 0xFF, 5, 6, 7, 8, 0xEE, 0xEE, 0xEE, 0xEE,
        ];
        let mut mapped_pitched = D3D11_MAPPED_SUBRESOURCE {
            pData: pitched.as_mut_ptr().cast(),
            RowPitch: 8,
            DepthPitch: 16,
        };
        assert!(copy_staging_rows(&mapped_pitched, (1, 2), &mut out).is_ok());
        assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8]);

        mapped_pitched.RowPitch = 3;
        assert!(copy_staging_rows(&mapped_pitched, (1, 2), &mut out).is_err());
    }

    #[test]
    fn frame_constants_dedup_tracks_viewport_and_updates_on_resize() {
        let Ok(mut renderer) = GpuUiBatchRenderer::new() else {
            return;
        };
        assert_eq!(renderer.uploaded_viewport, None);
        assert!(renderer.upload_atlas_r8(1, (8, 8), &[255_u8; 64]).is_ok());
        let builder = build_verification_scene();
        assert!(
            renderer
                .render_to_internal_target((256, 128), Some([0.0; 4]), &builder)
                .is_ok()
        );
        assert_eq!(renderer.uploaded_viewport, Some((256, 128)));
        assert!(
            renderer
                .render_to_internal_target((256, 128), Some([0.0; 4]), &builder)
                .is_ok()
        );
        let mut pixels = Vec::new();
        assert!(renderer.readback_bgra(&mut pixels).is_ok());
        verify_rendered_pixels(&pixels);
        assert!(
            renderer
                .render_to_internal_target((128, 64), Some([0.0; 4]), &builder)
                .is_ok()
        );
        assert_eq!(renderer.uploaded_viewport, Some((128, 64)));
    }
}
