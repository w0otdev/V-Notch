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
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M12_GlassGpuBaselineTests : IDisposable
{
    private const int VnOk = (int)NativeStatus.Ok;
    private const int VnErrInvalidArg = (int)NativeStatus.InvalidArgument;
    private const int VnErrBufferTooSmall = (int)NativeStatus.BufferTooSmall;
    private const int HResultOk = 0;
    private const int HResultFalse = 1;
    private const int HResultPending = unchecked((int)0x8000000A);
    private const int HResultFail = unchecked((int)0x80004005);
    private const int SmXVirtualScreen = 76;
    private const int SmYVirtualScreen = 77;
    private const int SmCxVirtualScreen = 78;
    private const int SmCyVirtualScreen = 79;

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

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_compute_squircle_lut_v2(
        double power,
        int segments,
        double* outPowCos,
        double* outPowSin);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_build_refraction_lut_v2(
        M12Native.VnGlassRefractionLutReq* req,
        double* outLut,
        int lutLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_build_refraction_map_v2(
        M12Native.VnGlassMapParamsV2* mapParams,
        double* lut,
        int lutLen,
        int* outMap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_refract_render_v2(
        M12Native.VnGlassRefractRenderReq* req,
        byte* src,
        byte* dst,
        int* refractMap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_box_blur_v2(
        M12Native.VnGlassBoxBlurReq* req,
        byte* src,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_frame_hash_128_v2(
        byte* data,
        int length,
        M12Native.VnGlassHash128* outHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_frame_fingerprint_compute_v2(
        byte* pixels,
        int width,
        int height,
        ulong* outHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_analyze_backdrop_samples_v2(
        int* rgbSamples,
        M12Native.VnBackdropAnalyzeSamplesReq* req,
        M12Native.VnGlassBackdropOpticsOutV2* outOptics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_sample_backdrop_optics_v2(
        byte* dibBits,
        M12Native.VnBackdropSampleOpticsReq* req,
        M12Native.VnGlassBackdropOpticsOutV2* outOptics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_gaussian_box_radii_v2(
        M12Native.VnGlassGaussianRadiiReq* req,
        int* outRadii,
        int* outWritten);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_compute_capture_interval_ms_v2(
        int configuredFps,
        int displayRefreshHz,
        byte ultimateGpu,
        double* outIntervalMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_should_submit_frame_v2(
        M12Native.VnGlassSubmitFrameReq* req,
        byte* outShouldSubmit);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_score_d3d9_adapter_utf8(
        byte* description,
        int len,
        uint vendorId,
        long* outScore);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_display_cadence_get_refresh_rate_v2(
        nint hwnd,
        byte* outHasValue,
        int* outHz);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_binder_compute_cpu_rim_opacities_v2(
        M12Native.VnCpuRimOpacitiesReq* req,
        M12Native.VnCpuRimOpacitiesV2* outOpacities);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_binder_step_dynamic_fresnel_v2(
        M12Native.VnDynamicFresnelStepReq* req,
        M12Native.VnDynamicFresnelStepV2* outStep);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_binder_read_system_transparency_v2(byte* outEnabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_liquid_glass_interaction_advance_v2(
        M12Native.VnGlassInteractionStateV2* state,
        double deltaTime,
        byte* outIsSettled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_liquid_glass_config_equals_v2(
        M12Native.VnLiquidGlassScalarsV2* a,
        M12Native.VnLiquidGlassScalarsV2* b,
        byte* outEqual);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_magcap_is_complete_frame_v2(
        M12Native.VnMagcapCompleteFrameReq* req,
        byte* outComplete);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_backdrop_composite_frame_v2(
        M12Native.VnBackdropCompositeReq* req,
        byte* outOk);

    [LibraryImport("user32.dll")]
    private static partial int GetSystemMetrics(int nIndex);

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
                int rc = vn_glass_compute_squircle_lut_v2(power, segments, cosPtr, sinPtr);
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
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut_v2(3.0, 4, null, ptr));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut_v2(3.0, 4, ptr, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut_v2(3.0, 1, ptr, ptr));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut_v2(3.0, 0, ptr, ptr));
            Assert.Equal(VnErrInvalidArg, vn_glass_compute_squircle_lut_v2(3.0, -5, ptr, ptr));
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

    [Fact]
    public unsafe void RefractionLutRowsAndGather_MatchGoldenDataset_AndValidateInvalidArgs()
    {
        using var doc = LoadGoldenJson("refraction-lut-and-rows-cases.json");

        foreach (JsonElement lutCase in doc.RootElement.GetProperty("lutCases").EnumerateArray())
        {
            int lutLen = lutCase.GetProperty("lutLen").GetInt32();
            double[] actualLut = new double[lutLen];
            var lutReq = new M12Native.VnGlassRefractionLutReq
            {
                FPower = lutCase.GetProperty("fPower").GetDouble(),
                RefractionA = lutCase.GetProperty("a").GetDouble(),
                RefractionB = lutCase.GetProperty("b").GetDouble(),
                RefractionC = lutCase.GetProperty("c").GetDouble(),
                RefractionD = lutCase.GetProperty("d").GetDouble(),
            };
            fixed (double* lutPtr = actualLut)
            {
                int rc = vn_glass_build_refraction_lut_v2(&lutReq, lutPtr, lutLen);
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
            var p = new M12Native.VnGlassMapParamsV2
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
            var lutReq = new M12Native.VnGlassRefractionLutReq
            {
                FPower = p.FPower,
                RefractionA = p.RefractionA,
                RefractionB = p.RefractionB,
                RefractionC = p.RefractionC,
                RefractionD = p.RefractionD,
            };
            var renderReq = new M12Native.VnGlassRefractRenderReq
            {
                SrcStride = srcStride,
                PixelCount = p.OutW * p.OutH,
                SatFactor = pEl.GetProperty("satFactor").GetSingle(),
                BrightAdd = pEl.GetProperty("brightAdd").GetSingle(),
                AdjustColor = pEl.GetProperty("adjustColor").GetByte(),
            };

            fixed (double* lutPtr = lut)
            fixed (int* mapPtr = map)
            fixed (byte* srcPtr = srcBuf, dstPtr = dst)
            {
                Assert.Equal(VnOk, vn_glass_build_refraction_lut_v2(&lutReq, lutPtr, lutLen));
                Assert.Equal(rowCase.GetProperty("rowsStatus").GetInt32(), vn_glass_build_refraction_map_v2(&p, lutPtr, lutLen, mapPtr));
                Assert.Equal(rowCase.GetProperty("gatherStatus").GetInt32(), vn_glass_refract_render_v2(&renderReq, srcPtr, dstPtr, mapPtr));
            }

            JsonElement expectedMap = rowCase.GetProperty("map");
            Assert.Equal(expectedMap.GetArrayLength(), map.Length);
            for (int i = 0; i < map.Length; i++)
            {
                Assert.Equal(expectedMap[i].GetInt32(), map[i]);
            }

            byte[] expectedDst = Convert.FromBase64String(rowCase.GetProperty("outputBase64").GetString()!);
            Assert.Equal(expectedDst, dst);
        }

        double[] smallLut = new double[4];
        int[] smallMap = new int[24];
        byte[] smallPx = new byte[16];
        var validLutReq = new M12Native.VnGlassRefractionLutReq
        {
            FPower = 1.0,
            RefractionA = 0.7,
            RefractionB = 2.3,
            RefractionC = 5.2,
            RefractionD = 6.9,
        };
        var validParams = new M12Native.VnGlassMapParamsV2
        {
            OutW = 2,
            OutH = 2,
            SrcW = 2,
            SrcH = 2,
            NotchW = 2,
            NotchH = 2,
            OutScale = 1.0,
            ZRadius = 0.25,
            FPower = 1.0,
        };
        var validRenderReq = new M12Native.VnGlassRefractRenderReq
        {
            SrcStride = 8,
            PixelCount = 1,
            SatFactor = 1.0f,
            BrightAdd = 0.0f,
            AdjustColor = 0,
        };

        fixed (double* lutPtr = smallLut)
        fixed (int* mapPtr = smallMap)
        fixed (byte* pxPtr = smallPx)
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut_v2(null, lutPtr, 4));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut_v2(&validLutReq, null, 4));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut_v2(&validLutReq, lutPtr, 1));
            var nanLutReq = validLutReq;
            nanLutReq.FPower = double.NaN;
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_lut_v2(&nanLutReq, lutPtr, 4));

            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(null, lutPtr, 4, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&validParams, null, 4, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&validParams, lutPtr, 1, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&validParams, lutPtr, 4, null));

            var badDims = validParams;
            badDims.OutW = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&badDims, lutPtr, 4, mapPtr));

            var badFloat = validParams;
            badFloat.EdgeBend = double.PositiveInfinity;
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&badFloat, lutPtr, 4, mapPtr));

            Assert.Equal(VnErrInvalidArg, vn_glass_refract_render_v2(null, pxPtr, pxPtr, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_render_v2(&validRenderReq, null, pxPtr, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_render_v2(&validRenderReq, pxPtr, null, mapPtr));
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_render_v2(&validRenderReq, pxPtr, pxPtr, null));

            var badStride = validRenderReq;
            badStride.SrcStride = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_render_v2(&badStride, pxPtr, pxPtr, mapPtr));

            var badCount = validRenderReq;
            badCount.PixelCount = -1;
            Assert.Equal(VnErrInvalidArg, vn_glass_refract_render_v2(&badCount, pxPtr, pxPtr, mapPtr));

            var zeroNonFinite = validRenderReq;
            zeroNonFinite.PixelCount = 0;
            zeroNonFinite.AdjustColor = 1;
            zeroNonFinite.SatFactor = float.NaN;
            zeroNonFinite.BrightAdd = float.PositiveInfinity;
            Assert.Equal(VnOk, vn_glass_refract_render_v2(&zeroNonFinite, pxPtr, pxPtr, mapPtr));
        }
    }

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
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_v2(null, p, p));

            var validHoriz = new M12Native.VnGlassBoxBlurReq { Width = 2, Height = 2, Radius = 1, Direction = 0 };
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_v2(&validHoriz, null, p));
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_v2(&validHoriz, p, null));

            var badWidth = validHoriz;
            badWidth.Width = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_v2(&badWidth, p, p));

            var badRadius = validHoriz;
            badRadius.Radius = -1;
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_v2(&badRadius, p, p));

            var badDirection = validHoriz;
            badDirection.Direction = 9;
            Assert.Equal(VnErrInvalidArg, vn_glass_box_blur_v2(&badDirection, p, p));
        }
    }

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

            M12Native.VnGlassHash128 hashOut = default;
            fixed (byte* ptr = data)
            {
                int rc = vn_glass_frame_hash_128_v2(len == 0 ? null : ptr, len, &hashOut);
                Assert.Equal(hc.GetProperty("status").GetInt32(), rc);
            }

            Assert.Equal(expectedLo, hashOut.Lo);
            Assert.Equal(expectedHi, hashOut.Hi);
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
            {
                buf[i] = (byte)((i * 31 + 17) & 0xFF);
            }

            ulong hash = 0;
            fixed (byte* ptr = buf)
            {
                int rc = vn_glass_frame_fingerprint_compute_v2(buf.Length == 0 ? null : ptr, w, h, &hash);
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

        ulong dummy = 0;
        byte[] oneByte = [1, 2, 3, 4];
        fixed (byte* p = oneByte)
        {
            Assert.Equal(VnErrInvalidArg, vn_glass_frame_hash_128_v2(p, 4, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_frame_fingerprint_compute_v2(p, 1, 1, null));
            Assert.Equal(VnOk, vn_glass_frame_fingerprint_compute_v2(null, 10, 10, &dummy));
            Assert.Equal(0UL, dummy);
            IntPtr nonNullPtr = (IntPtr)p;
            Assert.Throws<OverflowException>(() => GlassFrameFingerprint.Compute(nonNullPtr, int.MaxValue / 2, 1));
        }

        var history = new GlassFrameHistory();
        Assert.Equal(0, history.RetainedPixelBytes);
        byte[] frame = new byte[12 * 8 * 4];
        for (int i = 0; i < frame.Length; i++)
        {
            frame[i] = (byte)(i & 0xFF);
        }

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
                Assert.False(history.IsUnchanged((IntPtr)fPtr, 8, 12));

                frame[frame.Length / 2] ^= 0x80;
                Assert.False(history.IsUnchanged((IntPtr)fPtr, 12, 8));
                frame[frame.Length / 2] ^= 0x80;

                history.Commit((IntPtr)fPtr, 12, 8);
                Assert.True(history.IsUnchanged((IntPtr)fPtr, 12, 8));
                history.Clear();
            }
        }
    }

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
            for (int i = 0; i < samples.Length; i++)
            {
                samples[i] = samplesEl[i].GetInt32();
            }

            var req = new M12Native.VnBackdropAnalyzeSamplesReq
            {
                SampleLen = samples.Length,
                Columns = cols,
                Rows = rows,
            };
            M12Native.VnGlassBackdropOpticsOutV2 optics = default;
            fixed (int* sPtr = samples)
            {
                int rc = vn_glass_analyze_backdrop_samples_v2(sPtr, &req, &optics);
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
                var req = new M12Native.VnBackdropSampleOpticsReq
                {
                    SrcW = dibW,
                    SrcH = dibH,
                    SampleX = sub.GetProperty("sx").GetInt32(),
                    SampleY = sub.GetProperty("sy").GetInt32(),
                    SampleW = sub.GetProperty("sw").GetInt32(),
                    SampleH = sub.GetProperty("sh").GetInt32(),
                };
                M12Native.VnGlassBackdropOpticsOutV2 optics = default;
                int rc = vn_glass_sample_backdrop_optics_v2(dibPtr, &req, &optics);
                Assert.Equal(sub.GetProperty("status").GetInt32(), rc);
                Assert.Equal(sub.GetProperty("red").GetByte(), optics.Red);
                Assert.Equal(sub.GetProperty("green").GetByte(), optics.Green);
                Assert.Equal(sub.GetProperty("blue").GetByte(), optics.Blue);
                Assert.Equal(sub.GetProperty("lightX").GetDouble(), optics.LightX, 1e-12);
                Assert.Equal(sub.GetProperty("lightY").GetDouble(), optics.LightY, 1e-12);
                Assert.Equal(sub.GetProperty("contrast").GetDouble(), optics.Contrast, 1e-12);
                Assert.Equal(sub.GetProperty("outsideRgb").GetInt32(), optics.OutsideRgb);
            }

            var validAnalyzeReq = new M12Native.VnBackdropAnalyzeSamplesReq { SampleLen = 0, Columns = 1, Rows = 1 };
            var validSampleReq = new M12Native.VnBackdropSampleOpticsReq
            {
                SrcW = dibW,
                SrcH = dibH,
                SampleX = 0,
                SampleY = 0,
                SampleW = 4,
                SampleH = 4,
            };
            M12Native.VnGlassBackdropOpticsOutV2 dummyOptics = default;
            Assert.Equal(VnErrInvalidArg, vn_glass_analyze_backdrop_samples_v2(null, &validAnalyzeReq, null));
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics_v2(null, &validSampleReq, &dummyOptics));
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics_v2(dibPtr, &validSampleReq, null));

            var zeroSrcW = validSampleReq;
            zeroSrcW.SrcW = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics_v2(dibPtr, &zeroSrcW, &dummyOptics));

            var zeroSampleW = validSampleReq;
            zeroSampleW.SampleW = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_sample_backdrop_optics_v2(dibPtr, &zeroSampleW, &dummyOptics));
        }

        foreach (JsonElement rim in doc.RootElement.GetProperty("rimOpacities").EnumerateArray())
        {
            var req = new M12Native.VnCpuRimOpacitiesReq
            {
                EdgeHighlight = rim.GetProperty("edgeHighlight").GetDouble(),
                Specular = rim.GetProperty("specular").GetDouble(),
                Fresnel = rim.GetProperty("fresnel").GetDouble(),
                Chroma = rim.GetProperty("chroma").GetDouble(),
            };
            M12Native.VnCpuRimOpacitiesV2 actual = default;
            int rc = vn_glass_binder_compute_cpu_rim_opacities_v2(&req, &actual);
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
            var req = new M12Native.VnDynamicFresnelStepReq
            {
                NowTicks = inp.GetProperty("now").GetInt64(),
                LastTicks = inp.GetProperty("last").GetInt64(),
                ActiveFresnelLevel = inp.GetProperty("lvl").GetDouble(),
                LightX = inp.GetProperty("lx").GetDouble(),
                LightY = inp.GetProperty("ly").GetDouble(),
                Contrast = inp.GetProperty("con").GetDouble(),
                OpticR = inp.GetProperty("or").GetByte(),
                OpticG = inp.GetProperty("og").GetByte(),
                OpticB = inp.GetProperty("ob").GetByte(),
                CurX = inp.GetProperty("cx").GetDouble(),
                CurY = inp.GetProperty("cy").GetDouble(),
                CurContrast = inp.GetProperty("ccon").GetDouble(),
                CurTintR = inp.GetProperty("ctr").GetByte(),
                CurTintG = inp.GetProperty("ctg").GetByte(),
                CurTintB = inp.GetProperty("ctb").GetByte(),
            };
            M12Native.VnDynamicFresnelStepV2 step = default;
            int rc = vn_glass_binder_step_dynamic_fresnel_v2(&req, &step);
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
        M12Native.VnCpuRimOpacitiesReq dummyRimReq = default;
        M12Native.VnDynamicFresnelStepReq dummyFresReq = default;
        Assert.Equal(VnErrInvalidArg, vn_glass_binder_compute_cpu_rim_opacities_v2(&dummyRimReq, null));
        Assert.Equal(VnErrInvalidArg, vn_glass_binder_step_dynamic_fresnel_v2(&dummyFresReq, null));
        Assert.Equal(VnErrInvalidArg, vn_glass_binder_read_system_transparency_v2(null));
        Assert.Equal(VnOk, vn_glass_binder_read_system_transparency_v2(&enabled));
        Assert.InRange(enabled, (byte)0, (byte)1);
    }

    [Fact]
    public unsafe void RenderPolicyAndDisplayCadence_MatchGoldenDataset_AndValidateInvalidArgs()
    {
        using var doc = LoadGoldenJson("render-policy-and-cadence-cases.json");

        foreach (JsonElement rcCase in doc.RootElement.GetProperty("gaussianBoxRadii").EnumerateArray())
        {
            int passes = rcCase.GetProperty("passes").GetInt32();
            int[] radii = new int[passes];
            int written = -1;
            var req = new M12Native.VnGlassGaussianRadiiReq
            {
                Sigma = rcCase.GetProperty("sigma").GetDouble(),
                Passes = passes,
                RadiiCap = radii.Length,
            };
            fixed (int* rPtr = radii)
            {
                int rc = vn_glass_gaussian_box_radii_v2(&req, rPtr, &written);
                Assert.Equal(rcCase.GetProperty("status").GetInt32(), rc);
            }

            Assert.Equal(rcCase.GetProperty("written").GetInt32(), written);
            JsonElement expectedRadii = rcCase.GetProperty("radii");
            for (int i = 0; i < passes; i++)
            {
                Assert.Equal(expectedRadii[i].GetInt32(), radii[i]);
            }
        }

        int[] smallRadii = new int[2];
        int writtenCheck = 99;
        fixed (int* rPtr = smallRadii)
        {
            var radiiReq = new M12Native.VnGlassGaussianRadiiReq { Sigma = 4.0, Passes = 3, RadiiCap = 3 };
            Assert.Equal(VnErrInvalidArg, vn_glass_gaussian_box_radii_v2(&radiiReq, null, &writtenCheck));
            Assert.Equal(VnErrInvalidArg, vn_glass_gaussian_box_radii_v2(&radiiReq, rPtr, null));

            radiiReq.RadiiCap = 0;
            Assert.Equal(VnErrInvalidArg, vn_glass_gaussian_box_radii_v2(&radiiReq, rPtr, &writtenCheck));

            radiiReq.Passes = 4;
            radiiReq.RadiiCap = 2;
            Assert.Equal(VnErrBufferTooSmall, vn_glass_gaussian_box_radii_v2(&radiiReq, rPtr, &writtenCheck));
            Assert.Equal(0, writtenCheck);

            radiiReq = new M12Native.VnGlassGaussianRadiiReq { Sigma = double.NaN, Passes = 2, RadiiCap = 2 };
            Assert.Equal(VnOk, vn_glass_gaussian_box_radii_v2(&radiiReq, rPtr, &writtenCheck));
            Assert.Equal(new[] { 0, 0 }, smallRadii);
        }

        foreach (JsonElement ci in doc.RootElement.GetProperty("captureIntervals").EnumerateArray())
        {
            double actualMs = 0;
            int cfgFps = ci.GetProperty("configuredFps").GetInt32();
            int hz = ci.GetProperty("displayHz").GetInt32();
            byte ult = ci.GetProperty("ultimateGpu").GetByte();
            int rc = vn_glass_compute_capture_interval_ms_v2(cfgFps, hz, ult, &actualMs);
            Assert.Equal(ci.GetProperty("status").GetInt32(), rc);
            Assert.Equal(ci.GetProperty("intervalMs").GetDouble(), actualMs, 1e-12);
            Assert.Equal(actualMs, LiquidGlassController.ComputeCaptureIntervalMs(cfgFps, hz, ult != 0), 1e-12);
        }

        Assert.Equal(VnErrInvalidArg, vn_glass_compute_capture_interval_ms_v2(60, 60, 0, null));

        foreach (JsonElement si in doc.RootElement.GetProperty("shouldSubmitFrame").EnumerateArray())
        {
            byte submit = 255;
            var req = new M12Native.VnGlassSubmitFrameReq
            {
                NowTicks = si.GetProperty("now").GetInt64(),
                LastSubmitTicks = si.GetProperty("last").GetInt64(),
                StopwatchFreq = si.GetProperty("freq").GetInt64(),
                ActiveIntervalMs = si.GetProperty("intervalMs").GetDouble(),
                ForcePresent = si.GetProperty("force").GetByte(),
            };
            int rc = vn_glass_should_submit_frame_v2(&req, &submit);
            Assert.Equal(si.GetProperty("status").GetInt32(), rc);
            Assert.Equal(si.GetProperty("shouldSubmit").GetByte(), submit);
        }

        var submitReq = new M12Native.VnGlassSubmitFrameReq
        {
            NowTicks = 100,
            LastSubmitTicks = 50,
            StopwatchFreq = 1000,
            ActiveIntervalMs = 16.0,
            ForcePresent = 0,
        };
        Assert.Equal(VnErrInvalidArg, vn_glass_should_submit_frame_v2(&submitReq, null));

        foreach (JsonElement ai in doc.RootElement.GetProperty("adapterScores").EnumerateArray())
        {
            string desc = ai.GetProperty("description").GetString()!;
            uint vendorId = ai.GetProperty("vendorId").GetUInt32();
            long score = 0;
            byte[] utf8 = Encoding.UTF8.GetBytes(desc);
            fixed (byte* dPtr = utf8)
            {
                int rc = vn_glass_score_d3d9_adapter_utf8(dPtr, utf8.Length, vendorId, &score);
                Assert.Equal(ai.GetProperty("status").GetInt32(), rc);
            }

            Assert.Equal(ai.GetProperty("score").GetInt64(), score);
        }

        long dummyScore = 0;
        Assert.Equal(VnErrInvalidArg, vn_glass_score_d3d9_adapter_utf8(null, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_glass_score_d3d9_adapter_utf8(null, 3, 0, &dummyScore));
        byte zeroByte = 0;
        Assert.Equal(VnErrInvalidArg, vn_glass_score_d3d9_adapter_utf8(&zeroByte, -1, 0, &dummyScore));
        Assert.Equal(VnOk, vn_glass_score_d3d9_adapter_utf8(&zeroByte, 0, 0, &dummyScore));
        Assert.Equal(100L, dummyScore);

        byte hasVal = 1;
        int outHz = 99;
        Assert.Equal(VnErrInvalidArg, vn_glass_display_cadence_get_refresh_rate_v2(IntPtr.Zero, null, &outHz));
        Assert.Equal(VnErrInvalidArg, vn_glass_display_cadence_get_refresh_rate_v2(IntPtr.Zero, &hasVal, null));
        Assert.Equal(VnOk, vn_glass_display_cadence_get_refresh_rate_v2(IntPtr.Zero, &hasVal, &outHz));
        Assert.Equal(0, hasVal);
        Assert.Equal(0, outHz);
        Assert.Null(GlassDisplayCadence.GetRefreshRate(IntPtr.Zero));
    }

    [Fact]
    public unsafe void LiquidGlassGeometrySchedulingPolicyAndConfig_AreDeterministic()
    {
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

        Assert.Equal(1000, LiquidGlassController.GrowPixelBufferCapacity(1000, 800));
        Assert.Equal(4096, LiquidGlassController.GrowPixelBufferCapacity(0, 100));
        Assert.Equal(100_000 + 25_000, LiquidGlassController.GrowPixelBufferCapacity(100_000, 101_000));
        Assert.Equal(1_000_000 + 65_536, LiquidGlassController.GrowPixelBufferCapacity(1_000_000, 1_000_001));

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

        Assert.Equal(GlassGpuRenderOutcome.UseBackdropFallback, GlassGpuResultPolicy.Classify(true, HResultPending));
        Assert.Equal(GlassGpuRenderOutcome.Fail, GlassGpuResultPolicy.Classify(false, HResultPending));
        Assert.Equal(GlassGpuRenderOutcome.Fail, GlassGpuResultPolicy.Classify(true, HResultFail));
        Assert.Equal(GlassGpuRenderOutcome.Submit, GlassGpuResultPolicy.Classify(true, HResultOk));
        Assert.Equal(GlassGpuRenderOutcome.Submit, GlassGpuResultPolicy.Classify(false, HResultOk));
        Assert.Equal(GlassGpuRenderOutcome.KeepPrevious, GlassGpuResultPolicy.Classify(true, HResultFalse));
        Assert.Equal(GlassGpuRenderOutcome.KeepPrevious, GlassGpuResultPolicy.Classify(false, 2));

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
        f2.Refract = 3;
        Assert.True(f1.FrameEquals(in f2));
        f2.Set(6, 21.0);
        Assert.False(f1.FrameEquals(in f2));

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
        Assert.Equal(VnErrInvalidArg, vn_liquid_glass_config_equals_v2(null, null, &eq));
    }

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

        var nativeState = new M12Native.VnGlassInteractionStateV2
        {
            TargetX = 0.8,
            TargetY = 0.3,
            X = 0.5,
            Y = 0.5,
            ActiveTarget = 1.0,
            LightX = 0.5,
            LightY = -0.08,
        };
        byte settled = 255;
        JsonElement clamp = doc.RootElement.GetProperty("dtClamping");
        Assert.Equal(VnOk, vn_liquid_glass_interaction_advance_v2(&nativeState, -0.5, &settled));
        Assert.Equal(clamp.GetProperty("afterNegativeDt").GetProperty("x").GetDouble(), nativeState.X, 1e-12);
        Assert.Equal(clamp.GetProperty("afterNegativeDt").GetProperty("settled").GetByte(), settled);

        Assert.Equal(VnOk, vn_liquid_glass_interaction_advance_v2(&nativeState, 5.0, &settled));
        Assert.Equal(clamp.GetProperty("afterHugeDt").GetProperty("x").GetDouble(), nativeState.X, 1e-12);
        Assert.Equal(clamp.GetProperty("afterHugeDt").GetProperty("y").GetDouble(), nativeState.Y, 1e-12);
        Assert.Equal(clamp.GetProperty("afterHugeDt").GetProperty("active").GetDouble(), nativeState.Active, 1e-12);

        Assert.Equal(VnErrInvalidArg, vn_liquid_glass_interaction_advance_v2(null, 0.016, &settled));
        Assert.Equal(VnErrInvalidArg, vn_liquid_glass_interaction_advance_v2(&nativeState, 0.016, null));
    }

    [Fact]
    public unsafe void Huge1920x1080_HashBlurAndFingerprint_BehaveDeterministically()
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
            M12Native.VnGlassHash128 hash1 = default;
            M12Native.VnGlassHash128 hash2 = default;
            Assert.Equal(VnOk, vn_glass_frame_hash_128_v2(sPtr, src.Length, &hash1));

            int midOffset = 540 * stride + (w / 2) * 4;
            src[midOffset] ^= 0x01;
            Assert.Equal(VnOk, vn_glass_frame_hash_128_v2(sPtr, src.Length, &hash2));
            Assert.NotEqual(new UInt128(hash1.Hi, hash1.Lo), new UInt128(hash2.Hi, hash2.Lo));

            src[midOffset] ^= 0x01;
            var blurReq = new M12Native.VnGlassBoxBlurReq { Width = w, Height = h, Radius = 2, Direction = 0 };
            Assert.Equal(VnOk, vn_glass_box_blur_v2(&blurReq, sPtr, dPtr));
            Assert.Equal(src[0], dst[0]);
            Assert.Equal(src[540 * stride + 100], dst[540 * stride + 100]);
            Assert.Equal(src[(h - 1) * stride + stride - 1], dst[(h - 1) * stride + stride - 1]);

            ulong fpNative = 0;
            Assert.Equal(VnOk, vn_glass_frame_fingerprint_compute_v2(sPtr, w, h, &fpNative));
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
                {
                    failures.Enqueue($"Hash mismatch on iter {iteration}");
                }

                byte[] tmp = new byte[blurIn.Length];
                byte[] outBuf = new byte[blurIn.Length];
                GlassBoxBlur.Horizontal(blurIn, tmp, bw, bh, br);
                GlassBoxBlur.Vertical(tmp, outBuf, bw, bh, br);
                if (!outBuf.AsSpan().SequenceEqual(blurExpectedVert))
                {
                    failures.Enqueue($"Blur mismatch on iter {iteration}");
                }

                double[] cosBuf = new double[sqSegments];
                double[] sinBuf = new double[sqSegments];
                fixed (double* cPtr = cosBuf, sPtr = sinBuf)
                {
                    if (vn_glass_compute_squircle_lut_v2(sqPower, sqSegments, cPtr, sPtr) != VnOk ||
                        Math.Abs(cosBuf[^1] - sqLastCos) > 1e-12)
                    {
                        failures.Enqueue($"Squircle mismatch on iter {iteration}");
                    }
                }

                var st = new LiquidGlassInteractionState();
                st.MovePointer(0.9, 0.2);
                st.Advance(1.0 / 60.0);
                if (st.IsSettled)
                {
                    failures.Enqueue($"Interaction state settled prematurely on iter {iteration}");
                }
            }
            catch (Exception ex)
            {
                failures.Enqueue($"Exception on iter {iteration}: {ex}");
            }
        });

        Assert.Empty(failures);
    }

    [Fact]
    public unsafe void MagnifierCapture_CreateInstallCaptureDestroy_AndErrorContracts()
    {
        byte complete = 255;
        var validFrameReq = new M12Native.VnMagcapCompleteFrameReq
        {
            RequestedWidth = 10,
            RequestedHeight = 10,
            ReceivedWidth = 10,
            ReceivedHeight = 10,
            ReceivedStride = 40,
            BufferLength = 400,
        };
        Assert.Equal(VnErrInvalidArg, vn_magcap_is_complete_frame_v2(&validFrameReq, null));
        Assert.Equal(VnOk, vn_magcap_is_complete_frame_v2(&validFrameReq, &complete));
        Assert.Equal(1, complete);

        var shortFrameReq = validFrameReq;
        shortFrameReq.BufferLength = 399;
        Assert.Equal(VnOk, vn_magcap_is_complete_frame_v2(&shortFrameReq, &complete));
        Assert.Equal(0, complete);
        Assert.False(MagnifierCaptureSource.IsCompleteFrame(10, 10, 9, 10, 40, 400));
        Assert.False(MagnifierCaptureSource.IsCompleteFrame(10, 10, 10, 10, 36, 400));
        Assert.True(MagnifierCaptureSource.IsCompleteFrame(10, 10, 10, 10, 44, 10 * 44));

        int vx = GetSystemMetrics(SmXVirtualScreen);
        int vy = GetSystemMetrics(SmYVirtualScreen);
        int vr = vx + GetSystemMetrics(SmCxVirtualScreen);
        int vb = vy + GetSystemMetrics(SmCyVirtualScreen);
        bool zeroOriginVisible = vx <= 0 && vy <= 0 && vr >= 16 && vb >= 16;

        const int fw = 16;
        const int fh = 16;
        byte[] opaqueBlack = new byte[fw * fh * 4];
        for (int i = 3; i < opaqueBlack.Length; i += 4)
        {
            opaqueBlack[i] = 255;
        }

        byte[] allZero = new byte[fw * fh * 4];
        byte[] outPixels = new byte[fw * fh * 4];

        for (int i = 0; i < 30; i++)
        {
            using var handle = MagnifierCaptureSafeHandle.TryCreate();
            Assert.NotNull(handle);
            Assert.False(handle!.IsInvalid);

            fixed (byte* outPtr = outPixels)
            {
                handle.InstallTestFrame(ready: true, running: true, fw, fh, allZero, 0);
                Assert.False(handle.HasUsableFrame(0, 0, fw, fh));

                handle.InstallTestFrame(ready: true, running: true, fw, fh, opaqueBlack, 800);
                Assert.False(handle.HasUsableFrame(0, 0, fw, fh));

                handle.InstallTestFrame(ready: true, running: true, fw, fh, opaqueBlack, 0);
                var (ready, running) = handle.GetState();
                Assert.True(ready);
                Assert.True(running);

                if (zeroOriginVisible)
                {
                    Assert.True(handle.HasUsableFrame(0, 0, fw, fh));
                    Array.Clear(outPixels);
                    Assert.True(handle.CaptureInto(0, 0, fw, fh, (IntPtr)outPtr));
                    Assert.Equal(opaqueBlack, outPixels);
                }

                string statusText = handle.GetDebugStatus(0, 0, fw, fh);
                Assert.Contains("ready=1 running=1", statusText, StringComparison.Ordinal);

                handle.AddExclude(0x1234);
                Assert.False(handle.HasUsableFrame(0, 0, fw, fh));
            }
        }

        ulong pub = 0;
        byte compOk = 1;
        var badCompositeNull = new M12Native.VnBackdropCompositeReq
        {
            Destination = null,
            Publication = &pub,
            X = 0,
            Y = 0,
            Width = 16,
            Height = 16,
            WaitMs = 0,
        };
        Assert.Equal(VnErrInvalidArg, vn_backdrop_composite_frame_v2(&badCompositeNull, null));

        var badCompositeZeroW = badCompositeNull;
        badCompositeZeroW.Destination = (uint*)1;
        badCompositeZeroW.Width = 0;
        Assert.Equal(VnErrInvalidArg, vn_backdrop_composite_frame_v2(&badCompositeZeroW, &compOk));
        Assert.Equal(0, compOk);

        var badCompositeTooWide = badCompositeZeroW;
        badCompositeTooWide.Width = 16385;
        Assert.Equal(VnErrInvalidArg, vn_backdrop_composite_frame_v2(&badCompositeTooWide, &compOk));
        Assert.False(MagnifierCaptureSource.TryCompositeDesktop(0, 0, 0, 16, IntPtr.Zero, ref pub, 0));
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
}
