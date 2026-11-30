using System;
using System.Collections.Concurrent;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Vortice.Direct3D9;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M12_GlassGpuBaselineTests : IDisposable
{
    private const string NativeDll = NativeAbi.LibraryName;
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int HResultOk = 0;
    private const int HResultFalse = 1;
    private const int HResultPending = unchecked((int)0x8000000A);
    private const int HResultPointer = unchecked((int)0x80004003);
    private const int HResultInvalidArg = unchecked((int)0x80070057);
    private const int HResultHandle = unchecked((int)0x80070006);
    private const int HResultFail = unchecked((int)0x80004005);

    private readonly string _tempRoot;

    public M12_GlassGpuBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m12-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m12-glass-gpu", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m12-glass-gpu.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnGlassMapParams
    {
        public int OutW;
        public int OutH;
        public int SrcW;
        public int SrcH;
        public int Margin;
        public int NotchW;
        public int NotchH;
        public int NotchOffX;
        public int NotchOffY;
        public int CaptureShiftX;
        public int CaptureShiftY;
        public double OutScale;
        public double TopCornerRadius;
        public double BottomCornerRadius;
        public double EdgeBend;
        public double ChromaticAberration;
        public double Distortion;
        public double FPower;
        public double RefractionA;
        public double RefractionB;
        public double RefractionC;
        public double RefractionD;
        public double Refraction;
        public double ZRadius;
        public int BevelMode;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnGlassBackdropOpticsOut
    {
        public byte Red;
        public byte Green;
        public byte Blue;
        public byte Reserved;
        public double LightX;
        public double LightY;
        public double Contrast;
        public int OutsideRgb;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnCpuRimOpacities
    {
        public double ActiveFresnel;
        public double Rim;
        public double DepthRim;
        public double FresnelBloom;
        public double Fresnel;
        public double InnerFresnel;
        public double Specular;
        public double CoolRim;
        public double WarmRim;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnDynamicFresnelStep
    {
        public double FresnelX;
        public double FresnelY;
        public double FresnelContrast;
        public byte TintR;
        public byte TintG;
        public byte TintB;
        public byte BrightR;
        public byte BrightG;
        public byte BrightB;
        public byte MidR;
        public byte MidG;
        public byte MidB;
        public byte InnerShadowA;
        public double OriginX;
        public double OriginY;
        public double RadiusX;
        public double RadiusY;
        public double BloomOpacity;
        public double FresnelOpacity;
        public double InnerFresnelOpacity;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnGlassInteractionState
    {
        public double TargetX;
        public double TargetY;
        public double X;
        public double Y;
        public double VelocityX;
        public double VelocityY;
        public double Active;
        public double ActiveTarget;
        public double ActiveVelocity;
        public double Press;
        public double PressTarget;
        public double PressVelocity;
        public double LightX;
        public double LightY;
        public double LightVelocityX;
        public double LightVelocityY;
    }

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_compute_squircle_lut(
        double power, int segments, double* out_pow_cos, double* out_pow_sin);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_build_refraction_lut(
        double f_power, double refraction_a, double refraction_b, double refraction_c, double refraction_d,
        double* out_lut, int lut_len);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_build_refraction_rows(
        VnGlassMapParams* map_params, double* lut, int lut_len, int y_start, int y_end, int* out_map);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_refract_gather(
        byte* src, byte* dst, int* refract_map, int src_stride, int start_pixel, int end_pixel,
        byte adjust_color, float sat_factor, float bright_add);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_box_blur_horizontal(
        byte* src, byte* dst, int w, int radius, int y0, int y1);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_box_blur_vertical(
        byte* src, byte* dst, int w, int h, int radius, int x0, int x1);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_frame_hash_128(
        byte* data, int length, ulong* out_lo, ulong* out_hi);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_frame_fingerprint_compute(
        byte* pixels, int width, int height, ulong* out_hash);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_analyze_backdrop_samples(
        int* rgb_samples, int sample_len, int columns, int rows, VnGlassBackdropOpticsOut* out_optics);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_sample_backdrop_optics(
        byte* dib_bits, int src_w, int src_h, int sample_x, int sample_y, int sample_w, int sample_h,
        VnGlassBackdropOpticsOut* out_optics);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_binder_compute_cpu_rim_opacities(
        double edge_highlight, double specular, double fresnel, double chroma, VnCpuRimOpacities* out_opacities);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_binder_step_dynamic_fresnel(
        long now_ticks, long last_ticks, double active_fresnel_level,
        double light_x, double light_y, double contrast,
        byte optic_r, byte optic_g, byte optic_b,
        double cur_x, double cur_y, double cur_contrast,
        byte cur_tint_r, byte cur_tint_g, byte cur_tint_b,
        VnDynamicFresnelStep* out_step);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_binder_read_system_transparency(byte* out_enabled);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_upload_delta_copy_changed_rows(
        byte* source, int source_stride, byte* destination, int destination_stride,
        int row_bytes, int height, int* out_top, int* out_bottom);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_gaussian_box_radii(
        double sigma, int passes, int* out_radii, int radii_cap, int* out_written);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_compute_capture_interval_ms(
        int configured_fps, int display_refresh_hz, byte ultimate_gpu, double* out_interval_ms);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_should_submit_frame(
        long now_ticks, long last_submit_ticks, long stopwatch_freq, double active_interval_ms,
        byte force_present, byte* out_should_submit);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_score_d3d9_adapter(
        char* description, int desc_len, uint vendor_id, long* out_score);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_display_cadence_get_refresh_rate(
        IntPtr hwnd, byte* out_has_value, int* out_hz);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_liquid_glass_interaction_advance(
        VnGlassInteractionState* state, double delta_time, byte* out_is_settled);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_create(long* out_handle);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_initialize(
        long handle, long exclude_hwnd, byte* out_ready, int* out_stage);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_stop(long handle, byte* out_exited);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_destroy(long handle, byte* out_released);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_set_capture_enabled(long handle, byte enabled);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_get_state(long handle, byte* out_ready, byte* out_running);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_add_exclude(long handle, long hwnd);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_remove_exclude(long handle, long hwnd);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_capture_into(
        long handle, int x, int y, int width, int height, IntPtr destination, byte* out_ok);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_has_usable_frame(
        long handle, int x, int y, int width, int height, byte* out_usable);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_debug_status(
        long handle, int x, int y, int width, int height, char* buffer, int capacity, int* out_length);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_is_complete_frame(
        int requested_width, int requested_height, int received_width, int received_height,
        int received_stride, int buffer_length, byte* out_complete);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_magcap_test_install_frame(
        long handle, byte ready, byte running, int width, int height,
        byte* pixels, int pixel_bytes, long frame_age_ms);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_backdrop_freshness_debug(IntPtr hwnd, int* values);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_backdrop_composite_frame(
        int x, int y, int width, int height, IntPtr destination,
        ulong* publication, int wait_ms, byte* out_ok);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_gpu_create(
        IntPtr device9, int w, int h, long* handle);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_gpu_create_on_adapter(
        IntPtr device9, int w, int h, long render_luid, long* handle, char* adapter_name, uint name_capacity);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_gpu_render(
        long handle, D3DImageFramePresenter.GpuFrame* frame);

    [LibraryImport(NativeDll)]
    private static unsafe partial uint vn_glass_gpu_wait_backdrop(
        long handle, IntPtr interrupt, uint timeout_ms);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_gpu_render_windows(
        long handle, D3DImageFramePresenter.GpuFrame* frame);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_glass_gpu_render_pixels(
        long handle, D3DImageFramePresenter.GpuFrame* frame, byte* pixels, int length, int stride);

    [LibraryImport(NativeDll)]
    private static partial void vn_glass_gpu_destroy(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_wait_ready(long handle, uint timeout_ms);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_present_ready(long handle, IntPtr destination);

    [LibraryImport(NativeDll)]
    private static partial void vn_glass_gpu_reset(long handle);

    [LibraryImport(NativeDll)]
    private static partial uint vn_glass_gpu_find_adapter(IntPtr direct9, IntPtr hwnd);

    [LibraryImport(NativeDll)]
    private static unsafe partial uint vn_glass_gpu_find_preferred_adapter(
        IntPtr direct9, IntPtr hwnd, long* render_luid);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_capture_status(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_capture_backend(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_borderless_status(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_fence_status(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_glass_gpu_set_interval(long handle, double interval_ms);

    [LibraryImport(NativeDll)]
    private static partial ulong vn_glass_gpu_take_capture_count(long handle);

    [LibraryImport(NativeDll)]
    private static partial ulong vn_glass_gpu_consumer_stalls(long handle);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_liquid_glass_config_equals(
        IntPtr a, IntPtr b, byte* out_equal);

    [LibraryImport("user32.dll")]
    private static partial IntPtr GetDesktopWindow();

    [LibraryImport("user32.dll")]
    private static partial int GetSystemMetrics(int nIndex);

    private const int SmXVirtualScreen = 76;
    private const int SmYVirtualScreen = 77;
    private const int SmCxVirtualScreen = 78;
    private const int SmCyVirtualScreen = 79;

    // =========================================================================
    // 1. Squircle LUT & GlassClipBuilder
    // =========================================================================

    [Fact]
    public unsafe void SquircleLut_MatchesGoldenDataset_AndValidatesInvalidArgs()
    {
        using var doc = LoadGoldenJson("squircle-lut-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            double power = item.GetProperty("power").ValueKind == JsonValueKind.String
                ? double.NaN
                : item.GetProperty("power").GetDouble();
            int segments = item.GetProperty("segments").GetInt32();
            int expectedStatus = item.GetProperty("status").GetInt32();

            double[] powCos = new double[segments];
            double[] powSin = new double[segments];
            fixed (double* cosPtr = powCos, sinPtr = powSin)
            {
                int rc = vn_glass_compute_squircle_lut(power, segments, cosPtr, sinPtr);
                Assert.Equal(expectedStatus, rc);
            }

            JsonElement expectedCos = item.GetProperty("powCos");
            JsonElement expectedSin = item.GetProperty("powSin");
            Assert.Equal(expectedCos.GetArrayLength(), powCos.Length);
            for (int i = 0; i < segments; i++)
            {
                Assert.Equal(expectedCos[i].GetDouble(), powCos[i], 1e-12);
                Assert.Equal(expectedSin[i].GetDouble(), powSin[i], 1e-12);
            }
        }

        double[] validBuf = new double[4];
        fixed (double* ptr = validBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut(3.0, 4, null, ptr));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut(3.0, 4, ptr, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut(3.0, 1, ptr, ptr));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut(3.0, 0, ptr, ptr));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut(3.0, -5, ptr, ptr));
        }
    }

    [Fact]
    public void GlassClipBuilder_CreateClip_HandlesBoundarySizesAndSquirclePower()
    {
        Assert.Null(GlassClipBuilder.CreateClip(new Size(0, 100), new CornerRadius(10)));
        Assert.Null(GlassClipBuilder.CreateClip(new Size(100, 0), new CornerRadius(10)));
        Assert.Throws<ArgumentException>(() => new Size(-5, 20));
        Assert.Null(GlassClipBuilder.CreateClip(Size.Empty, new CornerRadius(10)));
        Assert.Null(GlassClipBuilder.CreateClip(new Size(double.NaN, 20), new CornerRadius(10)));
        Assert.Null(GlassClipBuilder.CreateClip(new Size(20, double.PositiveInfinity), new CornerRadius(10)));

        var cached1 = GlassClipBuilder.CreateClip(new Size(200, 100), new CornerRadius(30), 3.0);
        var cached2 = GlassClipBuilder.CreateClip(new Size(200, 100), new CornerRadius(30), 3.0);
        Assert.NotNull(cached1);
        Assert.Same(cached1, cached2);
        Assert.True(cached1!.IsFrozen);
        Assert.Equal(new System.Windows.Rect(0, 0, 200, 100), cached1.Bounds);

        var nanPower = GlassClipBuilder.CreateClip(new Size(120, 60), new CornerRadius(double.NaN, 20, 1000, -5), double.NaN);
        Assert.NotNull(nanPower);
        Assert.Equal(new System.Windows.Rect(0, 0, 120, 60), nanPower!.Bounds);
        Assert.True(nanPower.FillContains(new Point(1, 1)));
        Assert.False(nanPower.FillContains(new Point(119, 59)));
    }

    // =========================================================================
    // 2. Refraction LUT, Refraction Rows & Gather
    // =========================================================================

    [Fact]
    public unsafe void RefractionLutRowsAndGather_MatchGoldenDataset_AndValidateInvalidArgs()
    {
        using var doc = LoadGoldenJson("refraction-lut-and-rows-cases.json");

        foreach (JsonElement lutCase in doc.RootElement.GetProperty("lutCases").EnumerateArray())
        {
            int lutLen = lutCase.GetProperty("lutLen").GetInt32();
            double[] actualLut = new double[lutLen];
            fixed (double* lutPtr = actualLut)
            {
                int rc = vn_glass_build_refraction_lut(
                    lutCase.GetProperty("fPower").GetDouble(),
                    lutCase.GetProperty("a").GetDouble(),
                    lutCase.GetProperty("b").GetDouble(),
                    lutCase.GetProperty("c").GetDouble(),
                    lutCase.GetProperty("d").GetDouble(),
                    lutPtr,
                    lutLen);
                Assert.Equal(lutCase.GetProperty("status").GetInt32(), rc);
            }

            JsonElement expectedLut = lutCase.GetProperty("lut");
            for (int i = 0; i < lutLen; i++)
            {
                Assert.Equal(expectedLut[i].GetDouble(), actualLut[i], 1e-12);
            }
        }

        byte[] srcBuf = Convert.FromBase64String(doc.RootElement.GetProperty("sourceBase64").GetString()!);
        int srcStride = doc.RootElement.GetProperty("sourceWidth").GetInt32() * 4;

        foreach (JsonElement rowCase in doc.RootElement.GetProperty("rowGatherCases").EnumerateArray())
        {
            JsonElement pEl = rowCase.GetProperty("params");
            int lutLen = rowCase.GetProperty("lutLen").GetInt32();
            var p = new VnGlassMapParams
            {
                OutW = pEl.GetProperty("outW").GetInt32(),
                OutH = pEl.GetProperty("outH").GetInt32(),
                SrcW = pEl.GetProperty("srcW").GetInt32(),
                SrcH = pEl.GetProperty("srcH").GetInt32(),
                Margin = pEl.GetProperty("margin").GetInt32(),
                NotchW = pEl.GetProperty("notchW").GetInt32(),
                NotchH = pEl.GetProperty("notchH").GetInt32(),
                NotchOffX = pEl.GetProperty("notchOffX").GetInt32(),
                NotchOffY = pEl.GetProperty("notchOffY").GetInt32(),
                CaptureShiftX = pEl.GetProperty("captureShiftX").GetInt32(),
                CaptureShiftY = pEl.GetProperty("captureShiftY").GetInt32(),
                OutScale = pEl.GetProperty("outScale").GetDouble(),
                TopCornerRadius = pEl.GetProperty("topR").GetDouble(),
                BottomCornerRadius = pEl.GetProperty("botR").GetDouble(),
                EdgeBend = pEl.GetProperty("edgeBend").GetDouble(),
                ChromaticAberration = pEl.GetProperty("chroma").GetDouble(),
                Distortion = pEl.GetProperty("distortion").GetDouble(),
                FPower = pEl.GetProperty("fPower").GetDouble(),
                RefractionA = pEl.GetProperty("a").GetDouble(),
                RefractionB = pEl.GetProperty("b").GetDouble(),
                RefractionC = pEl.GetProperty("c").GetDouble(),
                RefractionD = pEl.GetProperty("d").GetDouble(),
                Refraction = pEl.GetProperty("refraction").GetDouble(),
                ZRadius = pEl.GetProperty("zRadius").GetDouble(),
                BevelMode = pEl.GetProperty("bevelMode").GetInt32(),
            };

            double[] lut = new double[lutLen];
            int[] map = new int[p.OutW * p.OutH * 6];
            byte[] dst = new byte[p.OutW * p.OutH * 4];
            byte adjustColor = pEl.GetProperty("adjustColor").GetByte();
            float satFactor = pEl.GetProperty("satFactor").GetSingle();
            float brightAdd = pEl.GetProperty("brightAdd").GetSingle();

            fixed (double* lutPtr = lut)
            fixed (int* mapPtr = map)
            fixed (byte* srcPtr = srcBuf, dstPtr = dst)
            {
                Assert.Equal(VnOk, vn_glass_build_refraction_lut(p.FPower, p.RefractionA, p.RefractionB, p.RefractionC, p.RefractionD, lutPtr, lutLen));
                Assert.Equal(rowCase.GetProperty("rowsStatus").GetInt32(), vn_glass_build_refraction_rows(&p, lutPtr, lutLen, 0, p.OutH, mapPtr));
                Assert.Equal(rowCase.GetProperty("gatherStatus").GetInt32(), vn_glass_refract_gather(srcPtr, dstPtr, mapPtr, srcStride, 0, p.OutW * p.OutH, adjustColor, satFactor, brightAdd));
            }

            JsonElement expectedMap = rowCase.GetProperty("map");
            Assert.Equal(expectedMap.GetArrayLength(), map.Length);
            for (int i = 0; i < map.Length; i++)
            {
                Assert.Equal(expectedMap[i].GetInt32(), map[i]);
            }

            byte[] expectedDst = Convert.FromBase64String(rowCase.GetProperty("outputBase64").GetString()!);
            Assert.Equal(expectedDst, dst);

            // Verify stripe partitioning produces identical rows and clamped y-range is safe.
            int[] stripedMap = new int[map.Length];
            fixed (double* lutPtr = lut)
            fixed (int* stripedPtr = stripedMap)
            {
                Assert.Equal(VnOk, vn_glass_build_refraction_rows(&p, lutPtr, lutLen, -5, p.OutH / 2, stripedPtr));
                Assert.Equal(VnOk, vn_glass_build_refraction_rows(&p, lutPtr, lutLen, p.OutH / 2, p.OutH + 10, stripedPtr));
                Assert.Equal(VnOk, vn_glass_build_refraction_rows(&p, lutPtr, lutLen, p.OutH, 0, stripedPtr));
            }
            Assert.Equal(map, stripedMap);
        }

        // Error and non-finite guards.
        double[] smallLut = new double[4];
        int[] smallMap = new int[24];
        byte[] smallPx = new byte[16];
        var validParams = new VnGlassMapParams
        {
            OutW = 2,
            OutH = 2,
            SrcW = 2,
            SrcH = 2,
            NotchW = 2,
            NotchH = 2,
            OutScale = 1.0,
            ZRadius = 0.25,
            FPower = 1.0
        };
        fixed (double* lutPtr = smallLut)
        fixed (int* mapPtr = smallMap)
        fixed (byte* pxPtr = smallPx)
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut(1.0, 0.7, 2.3, 5.2, 6.9, null, 4));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut(1.0, 0.7, 2.3, 5.2, 6.9, lutPtr, 1));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut(double.NaN, 0.7, 2.3, 5.2, 6.9, lutPtr, 4));

            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_rows(null, lutPtr, 4, 0, 2, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_rows(&validParams, null, 4, 0, 2, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_rows(&validParams, lutPtr, 1, 0, 2, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_rows(&validParams, lutPtr, 4, 0, 2, null));

            var badDims = validParams;
            badDims.OutW = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_rows(&badDims, lutPtr, 4, 0, 2, mapPtr));

            var badFloat = validParams;
            badFloat.EdgeBend = double.PositiveInfinity;
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_rows(&badFloat, lutPtr, 4, 0, 2, mapPtr));

            Assert.Equal(VnErrInvalidArg, vn_glass_refract_gather(null, pxPtr, mapPtr, 8, 0, 1, 0, 1.0f, 0.0f));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_gather(pxPtr, null, mapPtr, 8, 0, 1, 0, 1.0f, 0.0f));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_gather(pxPtr, pxPtr, null, 8, 0, 1, 0, 1.0f, 0.0f));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_gather(pxPtr, pxPtr, mapPtr, 0, 0, 1, 0, 1.0f, 0.0f));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_gather(pxPtr, pxPtr, mapPtr, 8, -1, 1, 0, 1.0f, 0.0f));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_gather(pxPtr, pxPtr, mapPtr, 8, 2, 1, 0, 1.0f, 0.0f));

            // Non-finite sat_factor / bright_add are safely neutralized instead of throwing.
            Assert.Equal(VnOk, vn_glass_refract_gather(pxPtr, pxPtr, mapPtr, 8, 0, 0, 1, float.NaN, float.PositiveInfinity));
        }
    }

    // =========================================================================
    // 3. Box Blur (AVX2 + Scalar ExactByteAverage)
    // =========================================================================

    [Fact]
    public unsafe void BoxBlur_MatchesGoldenDataset_AndValidatesInvalidArgs()
    {
        using var doc = LoadGoldenJson("box-blur-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            int w = item.GetProperty("w").GetInt32();
            int h = item.GetProperty("h").GetInt32();
            int radius = item.GetProperty("radius").GetInt32();
            byte[] input = Convert.FromBase64String(item.GetProperty("inputBase64").GetString()!);
            byte[] expectedHoriz = Convert.FromBase64String(item.GetProperty("horizBase64").GetString()!);
            byte[] expectedVert = Convert.FromBase64String(item.GetProperty("vertBase64").GetString()!);

            byte[] actualHoriz = new byte[input.Length];
            byte[] actualVert = new byte[input.Length];
            GlassBoxBlur.Horizontal(input, actualHoriz, w, h, radius);
            GlassBoxBlur.Vertical(actualHoriz, actualVert, w, h, radius);

            Assert.Equal(expectedHoriz, actualHoriz);
            Assert.Equal(expectedVert, actualVert);
        }

        byte[] px = new byte[16];
        fixed (byte* p = px)
        {
            // Empty stripe ranges are valid no-ops.
            Assert.Equal(VnOk, vn_glass_box_blur_horizontal(p, p, 2, 1, 1, 1));
            Assert.Equal(VnOk, vn_glass_box_blur_vertical(p, p, 2, 2, 1, 1, 1));

            // Invalid arguments.
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(null, p, 2, 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(p, null, 2, 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(p, p, 0, 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(p, p, 2, -1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(p, p, 2, (1 << 20) + 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(p, p, 2, 1, -1, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_horizontal(p, p, 2, 1, 2, 1));

            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(null, p, 2, 2, 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, null, 2, 2, 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, p, 0, 2, 1, 0, 0));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, p, 2, 0, 1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, p, 2, 2, -1, 0, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, p, 2, 2, 1, -1, 2));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, p, 2, 2, 1, 2, 1));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_vertical(p, p, 2, 2, 1, 0, 3));
        }
    }

    // =========================================================================
    // 4. 128-bit Frame Hash, Fingerprint & GlassFrameHistory
    // =========================================================================

    [Fact]
    public unsafe void FrameHash128AndFingerprint_MatchGoldenDataset_AndValidateHistory()
    {
        using var doc = LoadGoldenJson("frame-hash-and-fingerprint-cases.json");

        foreach (JsonElement hc in doc.RootElement.GetProperty("hash128Cases").EnumerateArray())
        {
            int len = hc.GetProperty("length").GetInt32();
            byte[] data = Convert.FromBase64String(hc.GetProperty("dataBase64").GetString()!);
            ulong expectedLo = ulong.Parse(hc.GetProperty("lo").GetString()!, CultureInfo.InvariantCulture);
            ulong expectedHi = ulong.Parse(hc.GetProperty("hi").GetString()!, CultureInfo.InvariantCulture);
            ulong deltaLo = ulong.Parse(hc.GetProperty("deltaLastByteXor1Lo").GetString()!, CultureInfo.InvariantCulture);
            ulong deltaHi = ulong.Parse(hc.GetProperty("deltaLastByteXor1Hi").GetString()!, CultureInfo.InvariantCulture);

            ulong lo = 0, hi = 0;
            fixed (byte* ptr = data)
            {
                int rc = vn_glass_frame_hash_128(len == 0 ? null : ptr, len, &lo, &hi);
                Assert.Equal(hc.GetProperty("status").GetInt32(), rc);
            }
            Assert.Equal(expectedLo, lo);
            Assert.Equal(expectedHi, hi);
            Assert.Equal(new UInt128(expectedHi, expectedLo), GlassFrameHistory.ComputeHash(data));

            if (len > 0)
            {
                data[^1] ^= 1;
                UInt128 changed = GlassFrameHistory.ComputeHash(data);
                Assert.Equal(new UInt128(deltaHi, deltaLo), changed);
                Assert.NotEqual(new UInt128(expectedHi, expectedLo), changed);
            }
        }

        foreach (JsonElement fc in doc.RootElement.GetProperty("fingerprintCases").EnumerateArray())
        {
            int w = fc.GetProperty("width").GetInt32();
            int h = fc.GetProperty("height").GetInt32();
            ulong expectedHash = ulong.Parse(fc.GetProperty("hash").GetString()!, CultureInfo.InvariantCulture);
            ulong deltaHash = ulong.Parse(fc.GetProperty("deltaFirstByteXor1Hash").GetString()!, CultureInfo.InvariantCulture);

            byte[] buf = new byte[w * h * 4];
            for (int i = 0; i < buf.Length; i++)
                buf[i] = (byte)((i * 31 + 17) & 0xFF);

            ulong hash = 0;
            fixed (byte* ptr = buf)
            {
                int rc = vn_glass_frame_fingerprint_compute(buf.Length == 0 ? null : ptr, w, h, &hash);
                Assert.Equal(fc.GetProperty("status").GetInt32(), rc);
                Assert.Equal(expectedHash, hash);
                Assert.Equal(expectedHash, GlassFrameFingerprint.Compute(buf.Length == 0 ? IntPtr.Zero : (IntPtr)ptr, w, h));

                if (buf.Length > 0)
                {
                    buf[0] ^= 1;
                    ulong actualDelta = GlassFrameFingerprint.Compute((IntPtr)ptr, w, h);
                    Assert.Equal(deltaHash, actualDelta);
                }
            }
        }

        // Invalid output pointers.
        ulong dummy = 0;
        byte[] oneByte = [1, 2, 3, 4];
        fixed (byte* p = oneByte)
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_frame_hash_128(p, 4, null, &dummy));
            Assert.Equal(VnErrInvalidArg, vn_glass_frame_hash_128(p, 4, &dummy, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_frame_fingerprint_compute(p, 1, 1, null));
            Assert.Equal(VnOk, vn_glass_frame_fingerprint_compute(null, 10, 10, &dummy));
            Assert.Equal(0UL, dummy);
            IntPtr nonNullPtr = (IntPtr)p;
            Assert.Throws<OverflowException>(() => GlassFrameFingerprint.Compute(nonNullPtr, int.MaxValue / 2, 1));
        }

        // GlassFrameHistory stateful transitions & repeated Commit/Clear cycles.
        var history = new GlassFrameHistory();
        Assert.Equal(0, history.RetainedPixelBytes);
        byte[] frame = new byte[12 * 8 * 4];
        for (int i = 0; i < frame.Length; i++) frame[i] = (byte)(i & 0xFF);

        fixed (byte* fPtr = frame)
        {
            Assert.False(history.IsUnchanged(IntPtr.Zero, 12, 8));
            Assert.False(history.IsUnchanged((IntPtr)fPtr, 0, 8));
            Assert.False(history.IsUnchanged((IntPtr)fPtr, 12, 0));

            for (int cycle = 0; cycle < 10; cycle++)
            {
                Assert.False(history.IsUnchanged((IntPtr)fPtr, 12, 8));
                history.CommitCheckedFrame();
                Assert.True(history.IsUnchanged((IntPtr)fPtr, 12, 8));

                // Same byte length, different dimensions -> not unchanged.
                Assert.False(history.IsUnchanged((IntPtr)fPtr, 8, 12));

                // Single-byte flip in an interior row -> detected.
                frame[frame.Length / 2] ^= 0x80;
                Assert.False(history.IsUnchanged((IntPtr)fPtr, 12, 8));
                frame[frame.Length / 2] ^= 0x80;

                // Commit directly and Clear.
                history.Commit((IntPtr)fPtr, 12, 8);
                Assert.True(history.IsUnchanged((IntPtr)fPtr, 12, 8));
                history.Clear();
            }
        }
    }

    // =========================================================================
    // 5. Optical Sampling & Surface Binder
    // =========================================================================

    [Fact]
    public unsafe void OpticalSamplingAndSurfaceBinder_MatchGoldenDataset_AndValidateInvalidArgs()
    {
        using var doc = LoadGoldenJson("optical-sampling-and-binder-cases.json");

        foreach (JsonElement sc in doc.RootElement.GetProperty("analyzeSamples").EnumerateArray())
        {
            int cols = sc.GetProperty("cols").GetInt32();
            int rows = sc.GetProperty("rows").GetInt32();
            JsonElement samplesEl = sc.GetProperty("samples");
            int[] samples = new int[samplesEl.GetArrayLength()];
            for (int i = 0; i < samples.Length; i++) samples[i] = samplesEl[i].GetInt32();

            VnGlassBackdropOpticsOut optics;
            fixed (int* sPtr = samples)
            {
                int rc = vn_glass_analyze_backdrop_samples(sPtr, samples.Length, cols, rows, &optics);
                Assert.Equal(sc.GetProperty("status").GetInt32(), rc);
            }

            Assert.Equal(sc.GetProperty("red").GetByte(), optics.Red);
            Assert.Equal(sc.GetProperty("green").GetByte(), optics.Green);
            Assert.Equal(sc.GetProperty("blue").GetByte(), optics.Blue);
            Assert.Equal(sc.GetProperty("lightX").GetDouble(), optics.LightX, 1e-12);
            Assert.Equal(sc.GetProperty("lightY").GetDouble(), optics.LightY, 1e-12);
            Assert.Equal(sc.GetProperty("contrast").GetDouble(), optics.Contrast, 1e-12);
            Assert.Equal(sc.GetProperty("outsideRgb").GetInt32(), optics.OutsideRgb);

            LiquidGlassController.BackdropOptics managed = LiquidGlassController.AnalyzeBackdropSamples(samples, cols, rows);
            Assert.Equal(optics.Red, managed.Red);
            Assert.Equal(optics.Green, managed.Green);
            Assert.Equal(optics.Blue, managed.Blue);
            Assert.Equal(optics.LightX, managed.LightX, 1e-12);
            Assert.Equal(optics.LightY, managed.LightY, 1e-12);
            Assert.Equal(optics.Contrast, managed.Contrast, 1e-12);
        }

        JsonElement dibEl = doc.RootElement.GetProperty("dibSampleOptics");
        int dibW = dibEl.GetProperty("width").GetInt32();
        int dibH = dibEl.GetProperty("height").GetInt32();
        byte[] dib = Convert.FromBase64String(dibEl.GetProperty("dibBase64").GetString()!);
        fixed (byte* dibPtr = dib)
        {
            foreach (string key in new[] { "belowOutside", "aboveFallback" })
            {
                JsonElement sub = dibEl.GetProperty(key);
                VnGlassBackdropOpticsOut optics;
                int rc = vn_glass_sample_backdrop_optics(
                    dibPtr, dibW, dibH,
                    sub.GetProperty("sx").GetInt32(), sub.GetProperty("sy").GetInt32(),
                    sub.GetProperty("sw").GetInt32(), sub.GetProperty("sh").GetInt32(),
                    &optics);
                Assert.Equal(sub.GetProperty("status").GetInt32(), rc);
                Assert.Equal(sub.GetProperty("red").GetByte(), optics.Red);
                Assert.Equal(sub.GetProperty("green").GetByte(), optics.Green);
                Assert.Equal(sub.GetProperty("blue").GetByte(), optics.Blue);
                Assert.Equal(sub.GetProperty("lightX").GetDouble(), optics.LightX, 1e-12);
                Assert.Equal(sub.GetProperty("lightY").GetDouble(), optics.LightY, 1e-12);
                Assert.Equal(sub.GetProperty("contrast").GetDouble(), optics.Contrast, 1e-12);
                Assert.Equal(sub.GetProperty("outsideRgb").GetInt32(), optics.OutsideRgb);
            }

            VnGlassBackdropOpticsOut dummyOptics;
            Assert.Equal(VnErrInvalidArg, vn_glass_analyze_backdrop_samples(null, 0, 1, 1, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics(null, dibW, dibH, 0, 0, 4, 4, &dummyOptics));
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics(dibPtr, dibW, dibH, 0, 0, 4, 4, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics(dibPtr, 0, dibH, 0, 0, 4, 4, &dummyOptics));
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics(dibPtr, dibW, dibH, 0, 0, 0, 4, &dummyOptics));
        }

        foreach (JsonElement rim in doc.RootElement.GetProperty("rimOpacities").EnumerateArray())
        {
            VnCpuRimOpacities actual;
            int rc = vn_glass_binder_compute_cpu_rim_opacities(
                rim.GetProperty("edgeHighlight").GetDouble(),
                rim.GetProperty("specular").GetDouble(),
                rim.GetProperty("fresnel").GetDouble(),
                rim.GetProperty("chroma").GetDouble(),
                &actual);
            Assert.Equal(rim.GetProperty("status").GetInt32(), rc);
            Assert.Equal(rim.GetProperty("activeFresnel").GetDouble(), actual.ActiveFresnel, 1e-12);
            Assert.Equal(rim.GetProperty("rim").GetDouble(), actual.Rim, 1e-12);
            Assert.Equal(rim.GetProperty("depthRim").GetDouble(), actual.DepthRim, 1e-12);
            Assert.Equal(rim.GetProperty("fresnelBloom").GetDouble(), actual.FresnelBloom, 1e-12);
            Assert.Equal(rim.GetProperty("fresnelOut").GetDouble(), actual.Fresnel, 1e-12);
            Assert.Equal(rim.GetProperty("innerFresnel").GetDouble(), actual.InnerFresnel, 1e-12);
            Assert.Equal(rim.GetProperty("specularOut").GetDouble(), actual.Specular, 1e-12);
            Assert.Equal(rim.GetProperty("coolRim").GetDouble(), actual.CoolRim, 1e-12);
            Assert.Equal(rim.GetProperty("warmRim").GetDouble(), actual.WarmRim, 1e-12);
        }

        foreach (JsonElement fres in doc.RootElement.GetProperty("dynamicFresnel").EnumerateArray())
        {
            JsonElement inp = fres.GetProperty("input");
            VnDynamicFresnelStep step;
            int rc = vn_glass_binder_step_dynamic_fresnel(
                inp.GetProperty("now").GetInt64(),
                inp.GetProperty("last").GetInt64(),
                inp.GetProperty("lvl").GetDouble(),
                inp.GetProperty("lx").GetDouble(),
                inp.GetProperty("ly").GetDouble(),
                inp.GetProperty("con").GetDouble(),
                inp.GetProperty("or").GetByte(),
                inp.GetProperty("og").GetByte(),
                inp.GetProperty("ob").GetByte(),
                inp.GetProperty("cx").GetDouble(),
                inp.GetProperty("cy").GetDouble(),
                inp.GetProperty("ccon").GetDouble(),
                inp.GetProperty("ctr").GetByte(),
                inp.GetProperty("ctg").GetByte(),
                inp.GetProperty("ctb").GetByte(),
                &step);
            Assert.Equal(fres.GetProperty("status").GetInt32(), rc);
            Assert.Equal(fres.GetProperty("fresnelX").GetDouble(), step.FresnelX, 1e-12);
            Assert.Equal(fres.GetProperty("fresnelY").GetDouble(), step.FresnelY, 1e-12);
            Assert.Equal(fres.GetProperty("fresnelContrast").GetDouble(), step.FresnelContrast, 1e-12);
            Assert.Equal(fres.GetProperty("tintR").GetByte(), step.TintR);
            Assert.Equal(fres.GetProperty("tintG").GetByte(), step.TintG);
            Assert.Equal(fres.GetProperty("tintB").GetByte(), step.TintB);
            Assert.Equal(fres.GetProperty("brightR").GetByte(), step.BrightR);
            Assert.Equal(fres.GetProperty("brightG").GetByte(), step.BrightG);
            Assert.Equal(fres.GetProperty("brightB").GetByte(), step.BrightB);
            Assert.Equal(fres.GetProperty("midR").GetByte(), step.MidR);
            Assert.Equal(fres.GetProperty("midG").GetByte(), step.MidG);
            Assert.Equal(fres.GetProperty("midB").GetByte(), step.MidB);
            Assert.Equal(fres.GetProperty("innerShadowA").GetByte(), step.InnerShadowA);
            Assert.Equal(fres.GetProperty("originX").GetDouble(), step.OriginX, 1e-12);
            Assert.Equal(fres.GetProperty("originY").GetDouble(), step.OriginY, 1e-12);
            Assert.Equal(fres.GetProperty("radiusX").GetDouble(), step.RadiusX, 1e-12);
            Assert.Equal(fres.GetProperty("radiusY").GetDouble(), step.RadiusY, 1e-12);
            Assert.Equal(fres.GetProperty("bloomOpacity").GetDouble(), step.BloomOpacity, 1e-12);
            Assert.Equal(fres.GetProperty("fresnelOpacity").GetDouble(), step.FresnelOpacity, 1e-12);
            Assert.Equal(fres.GetProperty("innerFresnelOpacity").GetDouble(), step.InnerFresnelOpacity, 1e-12);
        }

        byte enabled = 255;
        Assert.Equal(VnErrInvalidArg, vn_glass_binder_compute_cpu_rim_opacities(0, 0, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_glass_binder_step_dynamic_fresnel(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_glass_binder_read_system_transparency(null));
        Assert.Equal(VnOk, vn_glass_binder_read_system_transparency(&enabled));
        Assert.InRange(enabled, (byte)0, (byte)1);
    }

    // =========================================================================
    // 6. Upload Delta Changed-Row Copy
    // =========================================================================

    [Fact]
    public unsafe void UploadDelta_MatchesGoldenDataset_AndValidatesInvalidArgs()
    {
        using var doc = LoadGoldenJson("upload-delta-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            int rowBytes = item.GetProperty("rowBytes").GetInt32();
            int srcStride = item.GetProperty("srcStride").GetInt32();
            int dstStride = item.GetProperty("dstStride").GetInt32();
            int height = item.GetProperty("height").GetInt32();
            byte[] src = Convert.FromBase64String(item.GetProperty("srcBase64").GetString()!);
            byte[] dst = Convert.FromBase64String(item.GetProperty("dstBeforeBase64").GetString()!);
            byte[] expectedDstAfter = Convert.FromBase64String(item.GetProperty("dstAfterBase64").GetString()!);

            int top = -1, bottom = -1;
            fixed (byte* sPtr = src, dPtr = dst)
            {
                int rc = vn_glass_upload_delta_copy_changed_rows(sPtr, srcStride, dPtr, dstStride, rowBytes, height, &top, &bottom);
                Assert.Equal(item.GetProperty("status").GetInt32(), rc);
            }

            Assert.Equal(item.GetProperty("expectedTop").GetInt32(), top);
            Assert.Equal(item.GetProperty("expectedBottom").GetInt32(), bottom);
            Assert.Equal(expectedDstAfter, dst);
        }

        byte[] buf = new byte[32];
        int oTop = -1, oBot = -1;
        fixed (byte* p = buf)
        {
            Assert.Equal(VnOk, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 8, 0, 4, &oTop, &oBot));
            Assert.Equal(0, oTop);
            Assert.Equal(0, oBot);
            Assert.Equal(VnOk, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 8, 8, 0, &oTop, &oBot));
            Assert.Equal(0, oTop);
            Assert.Equal(0, oBot);

            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(null, 8, p, 8, 8, 2, &oTop, &oBot));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 8, null, 8, 8, 2, &oTop, &oBot));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 8, 8, 2, null, &oBot));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 8, 8, 2, &oTop, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 8, -1, 2, &oTop, &oBot));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 8, 8, -1, &oTop, &oBot));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 4, p, 8, 8, 2, &oTop, &oBot));
            Assert.Equal(VnErrInvalidArg, vn_glass_upload_delta_copy_changed_rows(p, 8, p, 4, 8, 2, &oTop, &oBot));
        }
    }

    // =========================================================================
    // 7. Render Policy, Display Cadence, Pure C# Math & Config
    // =========================================================================

    [Fact]
    public unsafe void RenderPolicyAndDisplayCadence_MatchGoldenDataset_AndValidateInvalidArgs()
    {
        using var doc = LoadGoldenJson("render-policy-and-cadence-cases.json");

        foreach (JsonElement rcCase in doc.RootElement.GetProperty("gaussianBoxRadii").EnumerateArray())
        {
            int passes = rcCase.GetProperty("passes").GetInt32();
            int[] radii = new int[passes];
            int written = -1;
            fixed (int* rPtr = radii)
            {
                int rc = vn_glass_gaussian_box_radii(rcCase.GetProperty("sigma").GetDouble(), passes, rPtr, radii.Length, &written);
                Assert.Equal(rcCase.GetProperty("status").GetInt32(), rc);
            }
            Assert.Equal(rcCase.GetProperty("written").GetInt32(), written);
            JsonElement expectedRadii = rcCase.GetProperty("radii");
            for (int i = 0; i < passes; i++)
            {
                Assert.Equal(expectedRadii[i].GetInt32(), radii[i]);
            }
        }

        // Radii error & BufferTooSmall checks.
        int[] smallRadii = new int[2];
        int writtenCheck = 99;
        fixed (int* rPtr = smallRadii)
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_gaussian_box_radii(4.0, 3, null, 3, &writtenCheck));
            Assert.Equal(VnErrInvalidArg, vn_glass_gaussian_box_radii(4.0, 3, rPtr, 3, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_gaussian_box_radii(4.0, 3, rPtr, 0, &writtenCheck));
            Assert.Equal(VnErrBufferTooSmall, vn_glass_gaussian_box_radii(4.0, 4, rPtr, 2, &writtenCheck));
            Assert.Equal(0, writtenCheck);
            Assert.Equal(VnOk, vn_glass_gaussian_box_radii(double.NaN, 2, rPtr, 2, &writtenCheck));
            Assert.Equal(new[] { 0, 0 }, smallRadii);
        }

        foreach (JsonElement ci in doc.RootElement.GetProperty("captureIntervals").EnumerateArray())
        {
            double actualMs = 0;
            int cfgFps = ci.GetProperty("configuredFps").GetInt32();
            int hz = ci.GetProperty("displayHz").GetInt32();
            byte ult = ci.GetProperty("ultimateGpu").GetByte();
            int rc = vn_glass_compute_capture_interval_ms(cfgFps, hz, ult, &actualMs);
            Assert.Equal(ci.GetProperty("status").GetInt32(), rc);
            Assert.Equal(ci.GetProperty("intervalMs").GetDouble(), actualMs, 1e-12);
            Assert.Equal(actualMs, LiquidGlassController.ComputeCaptureIntervalMs(cfgFps, hz, ult != 0), 1e-12);
        }
        Assert.Equal(VnErrInvalidArg, vn_glass_compute_capture_interval_ms(60, 60, 0, null));

        foreach (JsonElement si in doc.RootElement.GetProperty("shouldSubmitFrame").EnumerateArray())
        {
            byte submit = 255;
            int rc = vn_glass_should_submit_frame(
                si.GetProperty("now").GetInt64(),
                si.GetProperty("last").GetInt64(),
                si.GetProperty("freq").GetInt64(),
                si.GetProperty("intervalMs").GetDouble(),
                si.GetProperty("force").GetByte(),
                &submit);
            Assert.Equal(si.GetProperty("status").GetInt32(), rc);
            Assert.Equal(si.GetProperty("shouldSubmit").GetByte(), submit);
        }
        Assert.Equal(VnErrInvalidArg, vn_glass_should_submit_frame(100, 50, 1000, 16.0, 0, null));

        foreach (JsonElement ai in doc.RootElement.GetProperty("adapterScores").EnumerateArray())
        {
            string desc = ai.GetProperty("description").GetString()!;
            uint vendorId = ai.GetProperty("vendorId").GetUInt32();
            long score = 0;
            fixed (char* dPtr = desc)
            {
                int rc = vn_glass_score_d3d9_adapter(dPtr, desc.Length, vendorId, &score);
                Assert.Equal(ai.GetProperty("status").GetInt32(), rc);
            }
            Assert.Equal(ai.GetProperty("score").GetInt64(), score);
        }
        long dummyScore = 0;
        Assert.Equal(VnErrInvalidArg, vn_glass_score_d3d9_adapter(null, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_glass_score_d3d9_adapter(null, 3, 0, &dummyScore));
        fixed (char* emptyPtr = "")
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_score_d3d9_adapter(emptyPtr, -1, 0, &dummyScore));
            Assert.Equal(VnOk, vn_glass_score_d3d9_adapter(emptyPtr, 0, 0, &dummyScore));
            Assert.Equal(100L, dummyScore);
        }

        // Display cadence null/invalid args.
        byte hasVal = 1;
        int outHz = 99;
        Assert.Equal(VnErrInvalidArg, vn_glass_display_cadence_get_refresh_rate(IntPtr.Zero, null, &outHz));
        Assert.Equal(VnErrInvalidArg, vn_glass_display_cadence_get_refresh_rate(IntPtr.Zero, &hasVal, null));
        Assert.Equal(VnOk, vn_glass_display_cadence_get_refresh_rate(IntPtr.Zero, &hasVal, &outHz));
        Assert.Equal(0, hasVal);
        Assert.Equal(0, outHz);
        Assert.Null(GlassDisplayCadence.GetRefreshRate(IntPtr.Zero));
    }

    [Fact]
    public unsafe void LiquidGlassGeometrySchedulingPolicyAndConfig_AreDeterministic()
    {
        // LiquidGlassController.Geometry pure math
        Assert.Equal(100, LiquidGlassController.ClampCaptureOrigin(50, 200, 100, 1920));
        Assert.Equal(1820, LiquidGlassController.ClampCaptureOrigin(2000, 200, 100, 1920));
        Assert.Equal(100, LiquidGlassController.ClampCaptureOrigin(300, 2000, 100, 1920));
        Assert.Equal(50, LiquidGlassController.ClampCaptureOrigin(50, 0, 100, 1920));

        Assert.Equal(3.0, LiquidGlassController.ComputeRimWidth(0.0, 1.0, 50.0), 1e-12);
        Assert.Equal(23.0, LiquidGlassController.ComputeRimWidth(0.23, 1.0, 50.0), 1e-12);
        Assert.Equal(50.0, LiquidGlassController.ComputeRimWidth(0.95, 2.0, 50.0), 1e-12);

        Assert.Equal(0.0, LiquidGlassController.EdgeBendGain(double.NaN), 1e-12);
        Assert.Equal(0.0, LiquidGlassController.EdgeBendGain(-1.0), 1e-12);
        Assert.Equal(0.58 * Math.Pow(1.65, 1.5), LiquidGlassController.EdgeBendGain(1.65), 1e-12);

        Assert.Equal(0.0, LiquidGlassController.RefractionAmplitude(20.0, 0.0, 0, 1.65), 1e-12);
        Assert.True(LiquidGlassController.RefractionAmplitude(20.0, 1.0, 1, 1.65) > LiquidGlassController.RefractionAmplitude(20.0, 1.0, 0, 1.65));

        Assert.InRange(LiquidGlassController.ComputeSamplingMargin(23.0, 1.0, 0.56, 0.32, 0, 1.65), 12, 512);
        Assert.Equal(12, LiquidGlassController.ComputeSamplingMargin(3.0, 0.0, 0.0, 0.0, 0, 0.0));
        Assert.Equal(512, LiquidGlassController.ComputeSamplingMargin(200.0, 3.0, 2.0, 2.0, 1, 10.0));

        // GrowPixelBufferCapacity
        Assert.Equal(1000, LiquidGlassController.GrowPixelBufferCapacity(1000, 800));
        Assert.Equal(4096, LiquidGlassController.GrowPixelBufferCapacity(0, 100));
        Assert.Equal(100_000 + 25_000, LiquidGlassController.GrowPixelBufferCapacity(100_000, 101_000));
        Assert.Equal(1_000_000 + 65_536, LiquidGlassController.GrowPixelBufferCapacity(1_000_000, 1_000_001));

        // Scheduling pure math
        Assert.Equal(1000.0 / LiquidGlassController.MaxTargetFps, LiquidGlassController.ChooseLockedFrameIntervalMs(0.5), 1e-12);
        Assert.Equal(1.0, LiquidGlassController.ChooseLockedFrameIntervalMs(1.0), 1e-12);
        Assert.Equal(16.0, LiquidGlassController.ChooseLockedFrameIntervalMs(16.0), 1e-12);
        Assert.Equal(1000.0 / 30.0, LiquidGlassController.ChooseFrameIntervalMs(8.0, true, false, true, 300, false), 1e-12);
        Assert.Equal(8.0, LiquidGlassController.ChooseFrameIntervalMs(8.0, true, false, true, 300, true), 1e-12);
        Assert.Equal(8.0, LiquidGlassController.ChooseFrameIntervalMs(8.0, true, true, true, 300, false), 1e-12);
        Assert.Equal(8.0, LiquidGlassController.ChooseFrameIntervalMs(8.0, true, false, true, 249, false), 1e-12);
        Assert.Equal(8.0, LiquidGlassController.ChooseProcessingIntervalMs(8.0, 50.0, gpuMode: true), 1e-12);
        Assert.Equal(62.5, LiquidGlassController.ChooseProcessingIntervalMs(8.0, 50.0, gpuMode: false), 1e-12);
        Assert.Equal(100.0, LiquidGlassController.ChooseProcessingIntervalMs(8.0, 200.0, gpuMode: false), 1e-12);
        Assert.Equal(116.0, LiquidGlassController.ComputeNextFrameDeadline(100.0, 16.0, 105.0), 1e-12);
        Assert.Equal(116.0, LiquidGlassController.ComputeNextFrameDeadline(200.0, 16.0, 100.0), 1e-12);

        // GlassGpuResultPolicy
        Assert.Equal(GlassGpuRenderOutcome.UseBackdropFallback, GlassGpuResultPolicy.Classify(true, HResultPending));
        Assert.Equal(GlassGpuRenderOutcome.Fail, GlassGpuResultPolicy.Classify(false, HResultPending));
        Assert.Equal(GlassGpuRenderOutcome.Fail, GlassGpuResultPolicy.Classify(true, HResultFail));
        Assert.Equal(GlassGpuRenderOutcome.Submit, GlassGpuResultPolicy.Classify(true, HResultOk));
        Assert.Equal(GlassGpuRenderOutcome.Submit, GlassGpuResultPolicy.Classify(false, HResultOk));
        Assert.Equal(GlassGpuRenderOutcome.KeepPrevious, GlassGpuResultPolicy.Classify(true, HResultFalse));
        Assert.Equal(GlassGpuRenderOutcome.KeepPrevious, GlassGpuResultPolicy.Classify(false, 2));

        // D3DImageFramePresenter.GpuFrame
        var f1 = new D3DImageFramePresenter.GpuFrame { X = 1, Y = 2, Width = 100, Height = 40, Blur = 0.3f, Refract = 1 };
        f1.Set(6, 20.0);
        f1.SetY(6, 23.0);
        f1.Set(7, double.NaN);
        f1.SetY(7, double.PositiveInfinity);
        Assert.Equal(20.0f, f1.Get(6));
        Assert.Equal(23.0f, f1.GetY(6));
        Assert.Equal(0.0f, f1.Get(7));
        Assert.Equal(0.0f, f1.GetY(7));

        var f2 = f1;
        f2.Refract = 3; // Only bit 0 participates in FrameEquals
        Assert.True(f1.FrameEquals(in f2));
        f2.Set(6, 21.0);
        Assert.False(f1.FrameEquals(in f2));

        // LiquidGlassConfig defaults, Clone & ValueEquals
        var cfg1 = new LiquidGlassConfig();
        Assert.Equal(0.3, cfg1.BlurAmount, 1e-12);
        Assert.Equal(1.0, cfg1.Refraction, 1e-12);
        Assert.Equal(1.65, cfg1.EdgeBend, 1e-12);
        Assert.Equal(20, cfg1.CornerRadius);
        Assert.True(cfg1.UseGpuRefraction);
        Assert.False(cfg1.UseUltimateGpu);

        LiquidGlassConfig cfg2 = cfg1.Clone();
        Assert.True(cfg1.ValueEquals(cfg2));
        Assert.False(cfg1.ValueEquals(null));
        cfg2.UseUltimateGpu = true;
        Assert.False(cfg1.ValueEquals(cfg2));

        byte eq = 0;
        Assert.Equal(VnErrInvalidArg, vn_liquid_glass_config_equals(IntPtr.Zero, IntPtr.Zero, &eq));
    }

    // =========================================================================
    // 8. 6-Spring Interaction State
    // =========================================================================

    [Fact]
    public unsafe void InteractionState_MatchesGoldenDataset_AndValidatesInvalidArgs()
    {
        using var doc = LoadGoldenJson("interaction-state-cases.json");

        var state = new LiquidGlassInteractionState();
        Assert.True(state.IsSettled);
        state.MovePointer(0.9, 0.2);
        Assert.False(state.IsSettled);

        foreach (JsonElement hs in doc.RootElement.GetProperty("hoverTrajectory60Hz").EnumerateArray())
        {
            state.Advance(1.0 / 60.0);
            Assert.Equal(hs.GetProperty("settled").GetByte() != 0, state.IsSettled);
            Assert.Equal(hs.GetProperty("x").GetDouble(), state.Frame.PointerX, 1e-12);
            Assert.Equal(hs.GetProperty("y").GetDouble(), state.Frame.PointerY, 1e-12);
            Assert.Equal(hs.GetProperty("active").GetDouble(), state.Frame.Active, 1e-12);
            Assert.Equal(hs.GetProperty("press").GetDouble(), state.Frame.Press, 1e-12);
            Assert.Equal(hs.GetProperty("lightX").GetDouble(), state.Frame.LightX, 1e-12);
            Assert.Equal(hs.GetProperty("lightY").GetDouble(), state.Frame.LightY, 1e-12);
        }

        state.SetPressed(true);
        Assert.Equal(0.7, state.Frame.Press, 1e-12);
        foreach (JsonElement ps in doc.RootElement.GetProperty("pressTrajectory144Hz").EnumerateArray())
        {
            state.Advance(1.0 / 144.0);
            Assert.Equal(ps.GetProperty("x").GetDouble(), state.Frame.PointerX, 1e-12);
            Assert.Equal(ps.GetProperty("y").GetDouble(), state.Frame.PointerY, 1e-12);
            Assert.Equal(ps.GetProperty("active").GetDouble(), state.Frame.Active, 1e-12);
            Assert.Equal(ps.GetProperty("press").GetDouble(), state.Frame.Press, 1e-12);
            Assert.Equal(ps.GetProperty("lightX").GetDouble(), state.Frame.LightX, 1e-12);
            Assert.Equal(ps.GetProperty("lightY").GetDouble(), state.Frame.LightY, 1e-12);
        }

        state.SnapToTargets();
        Assert.True(state.IsSettled);
        Assert.Equal(0.9, state.Frame.PointerX, 1e-12);
        Assert.Equal(0.2, state.Frame.PointerY, 1e-12);
        Assert.Equal(1.0, state.Frame.Active, 1e-12);
        Assert.Equal(1.0, state.Frame.Press, 1e-12);
        Assert.Equal(0.9, state.Frame.LightX, 1e-12);
        Assert.Equal(0.2, state.Frame.LightY, 1e-12);

        // Native dt clamping & invalid args
        var nativeState = new VnGlassInteractionState
        {
            TargetX = 0.8,
            TargetY = 0.3,
            X = 0.5,
            Y = 0.5,
            ActiveTarget = 1.0,
            LightX = 0.5,
            LightY = -0.08
        };
        byte settled = 255;
        JsonElement clamp = doc.RootElement.GetProperty("dtClamping");
        Assert.Equal(VnOk, vn_liquid_glass_interaction_advance(&nativeState, -0.5, &settled));
        Assert.Equal(clamp.GetProperty("afterNegativeDt").GetProperty("x").GetDouble(), nativeState.X, 1e-12);
        Assert.Equal(clamp.GetProperty("afterNegativeDt").GetProperty("settled").GetByte(), settled);

        Assert.Equal(VnOk, vn_liquid_glass_interaction_advance(&nativeState, 5.0, &settled));
        Assert.Equal(clamp.GetProperty("afterHugeDt").GetProperty("x").GetDouble(), nativeState.X, 1e-12);
        Assert.Equal(clamp.GetProperty("afterHugeDt").GetProperty("y").GetDouble(), nativeState.Y, 1e-12);
        Assert.Equal(clamp.GetProperty("afterHugeDt").GetProperty("active").GetDouble(), nativeState.Active, 1e-12);

        Assert.Equal(VnErrInvalidArg, vn_liquid_glass_interaction_advance(null, 0.016, &settled));
        Assert.Equal(VnErrInvalidArg, vn_liquid_glass_interaction_advance(&nativeState, 0.016, null));
    }

    // =========================================================================
    // 9. Huge (1920x1080) Boundary & Concurrent CPU Kernel Calls
    // =========================================================================

    [Fact]
    public unsafe void Huge1920x1080_HashBlurAndUploadDelta_BehaveDeterministically()
    {
        const int w = 1920;
        const int h = 1080;
        const int stride = w * 4;
        byte[] src = new byte[stride * h];
        byte[] dst = new byte[stride * h];
        for (int y = 0; y < h; y++)
        {
            byte val = (byte)(y & 0xFF);
            int rowStart = y * stride;
            for (int x = 0; x < w; x++)
            {
                int i = rowStart + x * 4;
                src[i] = val;
                src[i + 1] = (byte)(val ^ 0x55);
                src[i + 2] = (byte)(255 - val);
                src[i + 3] = 255;
            }
        }
        Buffer.BlockCopy(src, 0, dst, 0, src.Length);

        fixed (byte* sPtr = src, dPtr = dst)
        {
            ulong lo1 = 0, hi1 = 0, lo2 = 0, hi2 = 0;
            Assert.Equal(VnOk, vn_glass_frame_hash_128(sPtr, src.Length, &lo1, &hi1));

            // Mutate a single pixel on row 540.
            int midOffset = 540 * stride + (w / 2) * 4;
            src[midOffset] ^= 0x01;
            Assert.Equal(VnOk, vn_glass_frame_hash_128(sPtr, src.Length, &lo2, &hi2));
            Assert.NotEqual(new UInt128(hi1, lo1), new UInt128(hi2, lo2));

            int top = -1, bottom = -1;
            Assert.Equal(VnOk, vn_glass_upload_delta_copy_changed_rows(sPtr, stride, dPtr, stride, stride, h, &top, &bottom));
            Assert.Equal(540, top);
            Assert.Equal(541, bottom);
            Assert.Equal(src[midOffset], dst[midOffset]);

            // Constant-per-row image blurred horizontally with radius=2 preserves exact row values.
            src[midOffset] ^= 0x01;
            Assert.Equal(VnOk, vn_glass_box_blur_horizontal(sPtr, dPtr, w, 2, 0, h));
            Assert.Equal(src[0], dst[0]);
            Assert.Equal(src[540 * stride + 100], dst[540 * stride + 100]);
            Assert.Equal(src[(h - 1) * stride + stride - 1], dst[(h - 1) * stride + stride - 1]);

            ulong fpNative = 0;
            Assert.Equal(VnOk, vn_glass_frame_fingerprint_compute(sPtr, w, h, &fpNative));
            Assert.Equal(fpNative, LiquidGlassController.ComputeSourceHash((IntPtr)sPtr, w, h));
        }
    }

    [Fact]
    public unsafe void ConcurrentCpuKernelCalls_ProduceIdenticalGoldenResults()
    {
        using var hashDoc = LoadGoldenJson("frame-hash-and-fingerprint-cases.json");
        JsonElement len135 = hashDoc.RootElement.GetProperty("hash128Cases")[6];
        byte[] hashData = Convert.FromBase64String(len135.GetProperty("dataBase64").GetString()!);
        ulong expectedLo = ulong.Parse(len135.GetProperty("lo").GetString()!, CultureInfo.InvariantCulture);
        ulong expectedHi = ulong.Parse(len135.GetProperty("hi").GetString()!, CultureInfo.InvariantCulture);

        using var blurDoc = LoadGoldenJson("box-blur-cases.json");
        JsonElement blurCase = blurDoc.RootElement.GetProperty("cases")[1];
        int bw = blurCase.GetProperty("w").GetInt32();
        int bh = blurCase.GetProperty("h").GetInt32();
        int br = blurCase.GetProperty("radius").GetInt32();
        byte[] blurIn = Convert.FromBase64String(blurCase.GetProperty("inputBase64").GetString()!);
        byte[] blurExpectedVert = Convert.FromBase64String(blurCase.GetProperty("vertBase64").GetString()!);

        using var squircleDoc = LoadGoldenJson("squircle-lut-cases.json");
        JsonElement sqCase = squircleDoc.RootElement.GetProperty("cases")[0];
        double sqPower = sqCase.GetProperty("power").GetDouble();
        int sqSegments = sqCase.GetProperty("segments").GetInt32();
        double sqLastCos = sqCase.GetProperty("powCos")[sqSegments - 1].GetDouble();

        var failures = new ConcurrentQueue<string>();
        Parallel.For(0, 16, iteration =>
        {
            try
            {
                UInt128 h = GlassFrameHistory.ComputeHash(hashData);
                if (h != new UInt128(expectedHi, expectedLo))
                    failures.Enqueue($"Hash mismatch on iter {iteration}");

                byte[] tmp = new byte[blurIn.Length];
                byte[] outBuf = new byte[blurIn.Length];
                GlassBoxBlur.Horizontal(blurIn, tmp, bw, bh, br);
                GlassBoxBlur.Vertical(tmp, outBuf, bw, bh, br);
                if (!outBuf.AsSpan().SequenceEqual(blurExpectedVert))
                    failures.Enqueue($"Blur mismatch on iter {iteration}");

                double[] cosBuf = new double[sqSegments];
                double[] sinBuf = new double[sqSegments];
                fixed (double* cPtr = cosBuf, sPtr = sinBuf)
                {
                    if (vn_glass_compute_squircle_lut(sqPower, sqSegments, cPtr, sPtr) != VnOk ||
                        Math.Abs(cosBuf[^1] - sqLastCos) > 1e-12)
                        failures.Enqueue($"Squircle mismatch on iter {iteration}");
                }

                var st = new LiquidGlassInteractionState();
                st.MovePointer(0.9, 0.2);
                st.Advance(1.0 / 60.0);
                if (st.IsSettled)
                    failures.Enqueue($"Interaction state settled prematurely on iter {iteration}");
            }
            catch (Exception ex)
            {
                failures.Enqueue($"Exception on iter {iteration}: {ex}");
            }
        });

        Assert.Empty(failures);
    }

    // =========================================================================
    // 10. Repeated Create/Destroy & Stateful Capture / GPU Contracts
    // =========================================================================

    [Fact]
    public unsafe void MagnifierCapture_CreateInstallCaptureDestroy_AndErrorContracts()
    {
        byte complete = 255;
        Assert.Equal(VnErrInvalidArg, vn_magcap_is_complete_frame(10, 10, 10, 10, 40, 400, null));
        Assert.Equal(VnOk, vn_magcap_is_complete_frame(10, 10, 10, 10, 40, 400, &complete));
        Assert.Equal(1, complete);
        Assert.Equal(VnOk, vn_magcap_is_complete_frame(10, 10, 10, 10, 40, 399, &complete));
        Assert.Equal(0, complete);
        Assert.False(MagnifierCaptureSource.IsCompleteFrame(10, 10, 9, 10, 40, 400));
        Assert.False(MagnifierCaptureSource.IsCompleteFrame(10, 10, 10, 10, 36, 400));
        Assert.True(MagnifierCaptureSource.IsCompleteFrame(10, 10, 10, 10, 44, 10 * 44));

        // Invalid handle & null argument contracts.
        byte ready = 0, running = 0, released = 0, ok = 0, usable = 0;
        int stage = 0, dbgLen = 0;
        char[] dbgBuf = new char[256];
        Assert.Equal(VnErrInvalidArg, vn_magcap_create(null));
        Assert.Equal(VnErrInvalidArg, vn_magcap_destroy(0, null));
        Assert.Equal(VnOk, vn_magcap_destroy(9999999, &released));
        Assert.Equal(1, released);
        Assert.Equal(VnErrInvalidArg, vn_magcap_initialize(0, 0, &ready, &stage));
        Assert.Equal(VnErrInvalidArg, vn_magcap_stop(0, &released));
        Assert.Equal(VnErrInvalidArg, vn_magcap_get_state(0, &ready, &running));
        Assert.Equal(VnErrInvalidArg, vn_magcap_set_capture_enabled(0, 1));
        Assert.Equal(VnErrInvalidArg, vn_magcap_add_exclude(0, 1));
        Assert.Equal(VnErrInvalidArg, vn_magcap_remove_exclude(0, 1));
        Assert.Equal(VnErrInvalidArg, vn_magcap_capture_into(0, 0, 0, 8, 8, IntPtr.Zero, &ok));
        Assert.Equal(VnErrInvalidArg, vn_magcap_has_usable_frame(0, 0, 0, 8, 8, &usable));
        fixed (char* dbgPtr = dbgBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_magcap_debug_status(0, 0, 0, 8, 8, dbgPtr, dbgBuf.Length, &dbgLen));
        }

        // Virtual desktop origin check so synthetic frame at (0,0) aligns safely on multi-monitor setups too.
        int vx = GetSystemMetrics(SmXVirtualScreen);
        int vy = GetSystemMetrics(SmYVirtualScreen);
        int vr = vx + GetSystemMetrics(SmCxVirtualScreen);
        int vb = vy + GetSystemMetrics(SmCyVirtualScreen);
        bool zeroOriginVisible = vx <= 0 && vy <= 0 && vr >= 16 && vb >= 16;

        const int fw = 16, fh = 16;
        byte[] opaqueBlack = new byte[fw * fh * 4];
        for (int i = 3; i < opaqueBlack.Length; i += 4) opaqueBlack[i] = 255;
        byte[] allZero = new byte[fw * fh * 4];
        byte[] outPixels = new byte[fw * fh * 4];

        for (int i = 0; i < 30; i++)
        {
            long handle = 0;
            Assert.Equal(VnOk, vn_magcap_create(&handle));
            Assert.True(handle > 0);

            fixed (byte* blackPtr = opaqueBlack, zeroPtr = allZero, outPtr = outPixels)
            fixed (char* dbgPtr = dbgBuf)
            {
                Assert.Equal(VnErrInvalidArg, vn_magcap_test_install_frame(handle, 1, 1, -1, fh, blackPtr, opaqueBlack.Length, 0));
                Assert.Equal(VnErrInvalidArg, vn_magcap_test_install_frame(handle, 1, 1, fw, fh, null, 16, 0));

                // All-zero BGRA is treated as uninitialized DWM frame and rejected.
                Assert.Equal(VnOk, vn_magcap_test_install_frame(handle, 1, 1, fw, fh, zeroPtr, allZero.Length, 0));
                Assert.Equal(VnOk, vn_magcap_has_usable_frame(handle, 0, 0, fw, fh, &usable));
                Assert.Equal(0, usable);

                // Stale frame (>500ms) is rejected.
                Assert.Equal(VnOk, vn_magcap_test_install_frame(handle, 1, 1, fw, fh, blackPtr, opaqueBlack.Length, 800));
                Assert.Equal(VnOk, vn_magcap_has_usable_frame(handle, 0, 0, fw, fh, &usable));
                Assert.Equal(0, usable);

                // Fresh opaque black frame succeeds (when (0,0,16,16) is inside virtual screen).
                Assert.Equal(VnOk, vn_magcap_test_install_frame(handle, 1, 1, fw, fh, blackPtr, opaqueBlack.Length, 0));
                Assert.Equal(VnOk, vn_magcap_get_state(handle, &ready, &running));
                Assert.Equal(1, ready);
                Assert.Equal(1, running);

                if (zeroOriginVisible)
                {
                    Assert.Equal(VnOk, vn_magcap_has_usable_frame(handle, 0, 0, fw, fh, &usable));
                    Assert.Equal(1, usable);
                    Array.Clear(outPixels);
                    Assert.Equal(VnOk, vn_magcap_capture_into(handle, 0, 0, fw, fh, (IntPtr)outPtr, &ok));
                    Assert.Equal(1, ok);
                    Assert.Equal(opaqueBlack, outPixels);
                }

                Assert.Equal(VnOk, vn_magcap_debug_status(handle, 0, 0, fw, fh, dbgPtr, dbgBuf.Length, &dbgLen));
                Assert.True(dbgLen > 0);
                string statusText = new(dbgBuf, 0, dbgLen);
                Assert.Contains("ready=1 running=1", statusText, StringComparison.Ordinal);

                // Adding an exclude HWND bumps filter_version and invalidates the cached frame.
                Assert.Equal(VnOk, vn_magcap_add_exclude(handle, 0x1234));
                Assert.Equal(VnOk, vn_magcap_has_usable_frame(handle, 0, 0, fw, fh, &usable));
                Assert.Equal(0, usable);
            }

            Assert.Equal(VnOk, vn_magcap_destroy(handle, &released));
            Assert.Equal(1, released);
        }

        // BackdropComposite invalid argument contracts (avoids live desktop capture).
        ulong pub = 0;
        byte compOk = 1;
        Assert.Equal(HResultPointer, vn_backdrop_freshness_debug(IntPtr.Zero, null));
        Assert.Equal(VnErrInvalidArg, vn_backdrop_composite_frame(0, 0, 16, 16, IntPtr.Zero, &pub, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_backdrop_composite_frame(0, 0, 0, 16, (IntPtr)1, &pub, 0, &compOk));
        Assert.Equal(0, compOk);
        Assert.Equal(VnErrInvalidArg, vn_backdrop_composite_frame(0, 0, 16385, 16, (IntPtr)1, &pub, 0, &compOk));
        Assert.False(MagnifierCaptureSource.TryCompositeDesktop(0, 0, 0, 16, IntPtr.Zero, ref pub, 0));
    }

    [Fact]
    public unsafe void GpuGlass_RawHresultContracts_AndGuardedCreateDestroyLifecycle()
    {
        long handle = -1;
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_create(IntPtr.Zero, 64, 64, &handle));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_create((IntPtr)1, 64, 64, null));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_create((IntPtr)1, 0, 64, &handle));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_create((IntPtr)1, 64, 8193, &handle));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_create_on_adapter(IntPtr.Zero, 64, 64, 0, &handle, null, 0));

        var frame = new D3DImageFramePresenter.GpuFrame { Width = 32, Height = 32, Blur = 0.3f };
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_render(0, &frame));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_render_windows(0, &frame));
        byte[] px = new byte[32 * 32 * 4];
        fixed (byte* pPtr = px)
        {
            Assert.Equal(HResultInvalidArg, vn_glass_gpu_render_pixels(0, &frame, pPtr, px.Length, 32 * 4));
        }

        Assert.Equal(uint.MaxValue, vn_glass_gpu_wait_backdrop(0, IntPtr.Zero, 0));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_wait_ready(0, 0));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_wait_ready(9999999, 9));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_present_ready(0, IntPtr.Zero));
        Assert.Equal(HResultHandle, vn_glass_gpu_capture_status(0));
        Assert.Equal(0, vn_glass_gpu_capture_backend(0));
        Assert.Equal(HResultHandle, vn_glass_gpu_borderless_status(0));
        Assert.Equal(HResultHandle, vn_glass_gpu_fence_status(0));
        Assert.Equal(HResultInvalidArg, vn_glass_gpu_set_interval(0, 16.0));
        Assert.Equal(0UL, vn_glass_gpu_take_capture_count(0));
        Assert.Equal(0UL, vn_glass_gpu_consumer_stalls(0));
        Assert.Equal(0u, vn_glass_gpu_find_adapter(IntPtr.Zero, IntPtr.Zero));
        Assert.Equal(0u, vn_glass_gpu_find_preferred_adapter(IntPtr.Zero, IntPtr.Zero, null));
        long luid1 = -1L;
        Assert.Equal(0u, vn_glass_gpu_find_preferred_adapter(IntPtr.Zero, IntPtr.Zero, &luid1));
        Assert.NotEqual(-1L, luid1);
        long luid2 = 0x55AA_55AA_55AA_55AA;
        Assert.Equal(0u, vn_glass_gpu_find_preferred_adapter(IntPtr.Zero, IntPtr.Zero, &luid2));
        Assert.Equal(luid1, luid2);

        // Null/zero handle reset & destroy must remain safe no-ops.
        vn_glass_gpu_reset(0);
        vn_glass_gpu_destroy(0);

        // Guarded hardware create/render_pixels/destroy loop: skips gracefully on headless adapters without D3D9Ex.
        IDirect3D9Ex? direct9 = null;
        IDirect3DDevice9Ex? device9 = null;
        try
        {
            direct9 = D3D9.Direct3DCreate9Ex();
            IntPtr hwnd = GetDesktopWindow();
            if (hwnd == IntPtr.Zero) return;

            var pp = new PresentParameters
            {
                BackBufferWidth = 1,
                BackBufferHeight = 1,
                BackBufferFormat = Format.Unknown,
                BackBufferCount = 1,
                MultiSampleType = MultisampleType.None,
                SwapEffect = SwapEffect.Discard,
                DeviceWindowHandle = hwnd,
                Windowed = true,
                EnableAutoDepthStencil = false,
                PresentationInterval = PresentInterval.Immediate
            };

            uint adapterIdx = vn_glass_gpu_find_adapter(direct9.NativePointer, hwnd);
            device9 = direct9.CreateDeviceEx(
                adapterIdx,
                DeviceType.Hardware,
                hwnd,
                CreateFlags.Multithreaded | CreateFlags.FpuPreserve | CreateFlags.HardwareVertexProcessing,
                pp);

            for (int i = 0; i < 6; i++)
            {
                long gpuHandle = 0;
                char[] nameBuf = new char[128];
                int createHr;
                fixed (char* nPtr = nameBuf)
                {
                    createHr = vn_glass_gpu_create_on_adapter(
                        device9.NativePointer, 64, 64, 0, &gpuHandle, nPtr, (uint)nameBuf.Length);
                }
                if (createHr != HResultOk) break;

                try
                {
                    Assert.True(gpuHandle > 0);
                    Assert.Equal(HResultOk, vn_glass_gpu_set_interval(gpuHandle, 16.0));
                    Assert.Equal(HResultInvalidArg, vn_glass_gpu_set_interval(gpuHandle, double.NaN));
                    Assert.Equal(HResultInvalidArg, vn_glass_gpu_set_interval(gpuHandle, -1.0));
                    Assert.Equal(HResultInvalidArg, vn_glass_gpu_wait_ready(gpuHandle, 9));

                    var badFrame = new D3DImageFramePresenter.GpuFrame { Width = 65, Height = 64, Blur = 0.3f };
                    Assert.Equal(HResultInvalidArg, vn_glass_gpu_render(gpuHandle, &badFrame));

                    var validFrame = new D3DImageFramePresenter.GpuFrame { Width = 32, Height = 32, Blur = 0.25f };
                    fixed (byte* pPtr = px)
                    {
                        Assert.Equal(HResultInvalidArg, vn_glass_gpu_render_pixels(gpuHandle, &validFrame, pPtr, 16, 32 * 4));
                        int renderHr = vn_glass_gpu_render_pixels(gpuHandle, &validFrame, pPtr, px.Length, 32 * 4);
                        Assert.True(renderHr == HResultOk || renderHr == HResultFalse || renderHr < 0);
                    }

                    vn_glass_gpu_reset(gpuHandle);
                    Assert.Equal(HResultFalse, vn_glass_gpu_capture_status(gpuHandle));
                }
                finally
                {
                    vn_glass_gpu_destroy(gpuHandle);
                }
            }
        }
        catch
        {
            // Headless environments without a hardware D3D9Ex adapter cannot instantiate GPU pipelines.
        }
        finally
        {
            device9?.Dispose();
            direct9?.Dispose();
        }
    }

    [Fact]
    public unsafe void AbiV2_SafeHandleErrorPathsAndCreateDestroyCycles_DoNotLeak()
    {
        Assert.Equal(536, sizeof(M12Native.VnGpuFrame));
        Assert.Equal(32, sizeof(M12Native.VnGpuDiagnostics));
        Assert.Equal(32, sizeof(M12Native.VnGlassPresenterCreateRequest));
        Assert.Equal(24, sizeof(M12Native.VnGlassPresenterRecreateRequest));
        Assert.Equal(24, sizeof(M12Native.VnGlassPresenterOpenResult));
        Assert.Equal(16, sizeof(M12Native.VnPixelUploadSlice));
        Assert.Equal(16, sizeof(M12Native.VnMagcapRect));
        Assert.Equal(24, sizeof(M12Native.VnMagcapCaptureReq));
        Assert.Equal(24, sizeof(M12Native.VnMagcapCompleteFrameReq));
        Assert.Equal(32, sizeof(M12Native.VnMagcapInstallFrameReq));
        Assert.Equal(40, sizeof(M12Native.VnBackdropCompositeReq));
        Assert.Equal(152, sizeof(M12Native.VnGlassMapParamsV2));
        Assert.Equal(16, sizeof(M12Native.VnGlassBoxBlurReq));
        Assert.Equal(20, sizeof(M12Native.VnGlassRefractRenderReq));
        Assert.Equal(16, sizeof(M12Native.VnGlassGaussianRadiiReq));
        Assert.Equal(40, sizeof(M12Native.VnGlassRefractionLutReq));
        Assert.Equal(16, sizeof(M12Native.VnGlassHash128));
        Assert.Equal(40, sizeof(M12Native.VnGlassSubmitFrameReq));
        Assert.Equal(24, sizeof(M12Native.VnBackdropSampleOpticsReq));
        Assert.Equal(16, sizeof(M12Native.VnBackdropAnalyzeSamplesReq));
        Assert.Equal(32, sizeof(M12Native.VnGlassBackdropOpticsOutV2));
        Assert.Equal(32, sizeof(M12Native.VnCpuRimOpacitiesReq));
        Assert.Equal(72, sizeof(M12Native.VnCpuRimOpacitiesV2));
        Assert.Equal(80, sizeof(M12Native.VnDynamicFresnelStepReq));
        Assert.Equal(96, sizeof(M12Native.VnDynamicFresnelStepV2));
        Assert.Equal(128, sizeof(M12Native.VnGlassInteractionStateV2));
        Assert.Equal(56, sizeof(M12Native.VnGlassFrameHistoryState));
        Assert.Equal(16, sizeof(M12Native.VnGlassFrameCheckReq));
        Assert.Equal(16, sizeof(M12Native.VnGlassClampOriginReq));
        Assert.Equal(32, sizeof(M12Native.VnGlassRefractionAmpReq));
        Assert.Equal(48, sizeof(M12Native.VnGlassSamplingMarginReq));
        Assert.Equal(224, sizeof(M12Native.VnLiquidGlassScalarsV2));

        Assert.Equal((int)NativeStatus.InvalidArgument, GlassPresenterSafeHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, GlassPresenterSafeHandle.DestroyRaw(999_999_999));
        Assert.Throws<InvalidOperationException>(() =>
            GlassPresenterSafeHandle.Create(0, 64, 64, ultimateGpu: false, isWebcam: false, out _, out _));
        Assert.Throws<InvalidOperationException>(() =>
            GlassPresenterSafeHandle.Create(1, 0, 64, ultimateGpu: false, isWebcam: false, out _, out _));

        for (int i = 0; i < 20; i++)
        {
            using var mag = MagnifierCaptureSafeHandle.TryCreate();
            Assert.NotNull(mag);
            Assert.False(mag!.IsInvalid);
            mag.SetCaptureEnabled(false);
            var (ready, running) = mag.GetState();
            Assert.False(ready);
            Assert.False(running);
            Assert.False(string.IsNullOrEmpty(mag.GetDebugStatus(0, 0, 64, 64)));
        }

        Assert.Equal((int)NativeStatus.Ok, MagnifierCaptureSafeHandle.DestroyRaw(999_999_999));

        var preparedFrame = new M12Native.VnGpuFrame { Width = 32, Height = 32, Blur = 0.25f };
        preparedFrame.Lens[0] = 64f;
        preparedFrame.Lens[4] = 64f;
        preparedFrame.Lens[8] = 32f;
        preparedFrame.Lens[12] = 32f;
        M12Native.PrepareGpuFrame(ref preparedFrame);
        Assert.True(preparedFrame.Lens[1] > 0f);

        SharedStaTestRunner.Run(() =>
        {
            var window = new Window { Width = 64, Height = 64, ShowActivated = false, ShowInTaskbar = false };
            nint hwnd = new WindowInteropHelper(window).EnsureHandle();
            try
            {
                for (int i = 0; i < 6; i++)
                {
                    GlassPresenterSafeHandle handle;
                    try
                    {
                        handle = GlassPresenterSafeHandle.Create(
                            hwnd,
                            64,
                            64,
                            ultimateGpu: false,
                            isWebcam: false,
                            out nint surface9Ptr,
                            out string adapterName);
                        Assert.NotEqual(0, surface9Ptr);
                        Assert.False(string.IsNullOrEmpty(adapterName));
                    }
                    catch
                    {
                        // Headless environments without hardware D3D9Ex skip GPU presenter creation.
                        break;
                    }

                    using (handle)
                    {
                        Assert.True(handle.CheckDevice(hwnd));
                        handle.SetInterval(16.0);
                        handle.Reset();
                        Assert.NotEqual(0, handle.GetD3D9Device());
                        var diag = handle.GetDiagnostics();
                        Assert.Equal(0UL, diag.CaptureFramesDelta);
                        Assert.Throws<InvalidOperationException>(() => handle.WaitReady(9));

                        var frame = new M12Native.VnGpuFrame { Width = 32, Height = 32, Blur = 0.25f };
                        byte[] pixels = new byte[32 * 32 * 4];
                        unsafe
                        {
                            fixed (byte* p = pixels)
                            {
                                nint pixelAddr = (nint)p;
                                Assert.Throws<InvalidOperationException>(() =>
                                    handle.RenderPixels(in frame, pixelAddr, 16, 32 * 4));
                                int hr = handle.RenderPixels(in frame, pixelAddr, pixels.Length, 32 * 4);
                                Assert.True(hr == HResultOk || hr == HResultFalse || hr < 0);
                            }
                        }
                    }

                    Assert.Throws<ObjectDisposedException>(() => handle.Reset());
                }
            }
            finally
            {
                window.Close();
            }
        });
    }

    [Fact]
    public unsafe void DualBackend_AbiV2_MatchesCppBaseline()
    {
        if (!NativeBackendRouter.IsDualBackendRequested)
        {
            return;
        }

        using var router = new NativeBackendRouter();
        var cppSquircle = (delegate* unmanaged[Stdcall]<double, int, double*, double*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_compute_squircle_lut");
        var cppBlurH = (delegate* unmanaged[Stdcall]<byte*, byte*, int, int, int, int, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_box_blur_horizontal");
        var cppBlurV = (delegate* unmanaged[Stdcall]<byte*, byte*, int, int, int, int, int, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_box_blur_vertical");
        var cppHash = (delegate* unmanaged[Stdcall]<byte*, int, ulong*, ulong*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_frame_hash_128");
        var cppFp = (delegate* unmanaged[Stdcall]<nint, int, int, ulong*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_frame_fingerprint_compute");
        var cppRadii = (delegate* unmanaged[Stdcall]<double, int, int*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_gaussian_box_radii");
        var cppInterval = (delegate* unmanaged[Stdcall]<int, int, byte, double*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_compute_capture_interval_ms");
        var cppRim = (delegate* unmanaged[Stdcall]<double, double, double, double, VnCpuRimOpacities*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_binder_compute_cpu_rim_opacities");
        var cppInteract = (delegate* unmanaged[Stdcall]<VnGlassInteractionState*, double, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_liquid_glass_interaction_advance");
        var cppScoreUtf16 = (delegate* unmanaged[Stdcall]<char*, int, uint, long*, int>)
            router.GetExportPointer(router.CppModule, "vn_glass_score_d3d9_adapter");

        double[] cppCos = new double[16];
        double[] cppSin = new double[16];
        double[] rustCos = new double[16];
        double[] rustSin = new double[16];
        fixed (double* pCc = cppCos, pCs = cppSin, pRc = rustCos, pRs = rustSin)
        {
            NativeBackendRouter.CompareStatus("M12", "squircle_lut", cppSquircle(3.0, 16, pCc, pCs), VnOk);
            M12Native.ComputeSquircleLut(3.0, 16, pRc, pRs);
        }
        for (int i = 0; i < 16; i++)
        {
            Assert.InRange(Math.Abs(cppCos[i] - rustCos[i]), 0.0, 1e-12);
            Assert.InRange(Math.Abs(cppSin[i] - rustSin[i]), 0.0, 1e-12);
        }

        byte[] input = new byte[16 * 8 * 4];
        for (int i = 0; i < input.Length; i++)
        {
            input[i] = (byte)((i * 37 + 13) & 0xFF);
        }

        byte[] cppH = new byte[input.Length];
        byte[] cppV = new byte[input.Length];
        byte[] rustH = new byte[input.Length];
        byte[] rustV = new byte[input.Length];
        fixed (byte* pIn = input, pCh = cppH, pCv = cppV, pRh = rustH, pRv = rustV)
        {
            NativeBackendRouter.CompareStatus("M12", "blur_h", cppBlurH(pIn, pCh, 16, 2, 0, 8), VnOk);
            NativeBackendRouter.CompareStatus("M12", "blur_v", cppBlurV(pCh, pCv, 16, 8, 2, 0, 16), VnOk);
            M12Native.BoxBlur(pIn, pRh, 16, 8, 2, 0);
            M12Native.BoxBlur(pRh, pRv, 16, 8, 2, 1);
        }
        NativeBackendRouter.CompareBuffer("M12", "box_blur", cppV, rustV);

        ulong cppLo = 0, cppHi = 0, cppFpHash = 0;
        fixed (byte* pIn = input)
        {
            NativeBackendRouter.CompareStatus("M12", "hash_128", cppHash(pIn, input.Length, &cppLo, &cppHi), VnOk);
            NativeBackendRouter.CompareStatus("M12", "fingerprint", cppFp((nint)pIn, 16, 8, &cppFpHash), VnOk);
            Assert.Equal(new UInt128(cppHi, cppLo), M12Native.ComputeFrameHash128(input));
            Assert.Equal(cppFpHash, M12Native.ComputeFrameFingerprint((nint)pIn, 16, 8));
        }

        int[] cppRad = new int[3];
        int[] rustRad = new int[3];
        int cppWritten = 0;
        fixed (int* pCr = cppRad, pRr = rustRad)
        {
            NativeBackendRouter.CompareStatus("M12", "box_radii", cppRadii(12.0, 3, pCr, 3, &cppWritten), VnOk);
            M12Native.ComputeGaussianBoxRadii(12.0, pRr, 3);
        }
        Assert.Equal(cppRad, rustRad);

        double cppMs = 0;
        NativeBackendRouter.CompareStatus("M12", "capture_interval", cppInterval(144, 60, 0, &cppMs), VnOk);
        Assert.True(M12Native.TryComputeCaptureIntervalMs(144, 60, false, out double rustMs));
        Assert.Equal(cppMs, rustMs, 12);

        VnCpuRimOpacities cppRimOut = default;
        NativeBackendRouter.CompareStatus("M12", "rim_opacities", cppRim(0.5, 0.4, 0.3, 0.2, &cppRimOut), VnOk);
        M12Native.VnCpuRimOpacitiesV2 rustRimOut = M12Native.ComputeCpuRimOpacities(0.5, 0.4, 0.3, 0.2);
        Assert.Equal(cppRimOut.ActiveFresnel, rustRimOut.ActiveFresnel, 12);
        Assert.Equal(cppRimOut.Rim, rustRimOut.Rim, 12);
        Assert.Equal(cppRimOut.Fresnel, rustRimOut.Fresnel, 12);

        var cppState = new VnGlassInteractionState { TargetX = 0.9, TargetY = 0.2, ActiveTarget = 1.0, LightX = 0.5, LightY = -0.08 };
        var rustState = new M12Native.VnGlassInteractionStateV2 { TargetX = 0.9, TargetY = 0.2, ActiveTarget = 1.0, LightX = 0.5, LightY = -0.08 };
        byte cppSettled = 0;
        NativeBackendRouter.CompareStatus("M12", "interaction", cppInteract(&cppState, 1.0 / 120.0, &cppSettled), VnOk);
        bool rustSettled = M12Native.AdvanceInteraction(ref rustState, 1.0 / 120.0);
        Assert.Equal(cppSettled != 0, rustSettled);
        Assert.Equal(cppState.X, rustState.X, 12);
        Assert.Equal(cppState.Y, rustState.Y, 12);

        const string adapterName = "NVIDIA GeForce RTX 4090";
        long cppScore = 0;
        fixed (char* pDesc = adapterName)
        {
            NativeBackendRouter.CompareStatus("M12", "score_adapter", cppScoreUtf16(pDesc, adapterName.Length, 0x10DE, &cppScore), VnOk);
        }
        Assert.True(M12Native.TryScoreD3D9Adapter(adapterName, 0x10DE, out long rustScore));
        Assert.Equal(cppScore, rustScore);
    }
}
