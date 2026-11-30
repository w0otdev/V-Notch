using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// Naturally aligned ABI 2.2 POD structs and stateless M12 Glass/GPU/Optics/Backdrop
/// <c>[LibraryImport]</c> wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M12Native
{
    private const int Utf8StackThreshold = 256;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGpuFrame
    {
        internal int X;
        internal int Y;
        internal int Width;
        internal int Height;
        internal float Blur;
        internal int Refract;
        internal fixed float Lens[128];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGpuDiagnostics
    {
        internal int CaptureBackend;
        internal int CaptureHresult;
        internal int BorderlessHresult;
        internal int FenceHresult;
        internal ulong ConsumerStalls;
        internal ulong CaptureFramesDelta;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassPresenterCreateRequest
    {
        internal nint Hwnd;
        internal byte* AdapterNameUtf8;
        internal int SurfaceWidth;
        internal int SurfaceHeight;
        internal uint NameCap;
        internal uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassPresenterRecreateRequest
    {
        internal nint Hwnd;
        internal byte* AdapterNameUtf8;
        internal uint NameCap;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassPresenterOpenResult
    {
        internal long Handle;
        internal nint Surface9Ptr;
        internal uint OutNameLen;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPixelUploadSlice
    {
        internal byte* Pixels;
        internal int Length;
        internal int Stride;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMagcapRect
    {
        internal int X;
        internal int Y;
        internal int Width;
        internal int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMagcapCaptureReq
    {
        internal int X;
        internal int Y;
        internal int Width;
        internal int Height;
        internal int DstCap;
        internal int Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMagcapCompleteFrameReq
    {
        internal int RequestedWidth;
        internal int RequestedHeight;
        internal int ReceivedWidth;
        internal int ReceivedHeight;
        internal int ReceivedStride;
        internal int BufferLength;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMagcapInstallFrameReq
    {
        internal byte* Pixels;
        internal long FrameAgeMs;
        internal int Width;
        internal int Height;
        internal int PixelBytes;
        internal byte Ready;
        internal byte Running;
        internal fixed byte Reserved[2];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBackdropCompositeReq
    {
        internal uint* Destination;
        internal ulong* Publication;
        internal int X;
        internal int Y;
        internal int Width;
        internal int Height;
        internal int WaitMs;
        internal int Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassMapParamsV2
    {
        internal double OutScale;
        internal double TopCornerRadius;
        internal double BottomCornerRadius;
        internal double EdgeBend;
        internal double ChromaticAberration;
        internal double Distortion;
        internal double FPower;
        internal double RefractionA;
        internal double RefractionB;
        internal double RefractionC;
        internal double RefractionD;
        internal double Refraction;
        internal double ZRadius;
        internal int OutW;
        internal int OutH;
        internal int SrcW;
        internal int SrcH;
        internal int Margin;
        internal int NotchW;
        internal int NotchH;
        internal int NotchOffX;
        internal int NotchOffY;
        internal int CaptureShiftX;
        internal int CaptureShiftY;
        internal int BevelMode;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassBoxBlurReq
    {
        internal int Width;
        internal int Height;
        internal int Radius;
        internal int Direction;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassRefractRenderReq
    {
        internal int SrcStride;
        internal int PixelCount;
        internal float SatFactor;
        internal float BrightAdd;
        internal byte AdjustColor;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassGaussianRadiiReq
    {
        internal double Sigma;
        internal int Passes;
        internal int RadiiCap;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassRefractionLutReq
    {
        internal double FPower;
        internal double RefractionA;
        internal double RefractionB;
        internal double RefractionC;
        internal double RefractionD;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassHash128
    {
        internal ulong Lo;
        internal ulong Hi;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassSubmitFrameReq
    {
        internal long NowTicks;
        internal long LastSubmitTicks;
        internal long StopwatchFreq;
        internal double ActiveIntervalMs;
        internal byte ForcePresent;
        internal fixed byte Reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBackdropSampleOpticsReq
    {
        internal int SrcW;
        internal int SrcH;
        internal int SampleX;
        internal int SampleY;
        internal int SampleW;
        internal int SampleH;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBackdropAnalyzeSamplesReq
    {
        internal int SampleLen;
        internal int Columns;
        internal int Rows;
        internal int Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassBackdropOpticsOutV2
    {
        internal double LightX;
        internal double LightY;
        internal double Contrast;
        internal int OutsideRgb;
        internal byte Red;
        internal byte Green;
        internal byte Blue;
        internal byte Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCpuRimOpacitiesReq
    {
        internal double EdgeHighlight;
        internal double Specular;
        internal double Fresnel;
        internal double Chroma;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCpuRimOpacitiesV2
    {
        internal double ActiveFresnel;
        internal double Rim;
        internal double DepthRim;
        internal double FresnelBloom;
        internal double Fresnel;
        internal double InnerFresnel;
        internal double Specular;
        internal double CoolRim;
        internal double WarmRim;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDynamicFresnelStepReq
    {
        internal long NowTicks;
        internal long LastTicks;
        internal double ActiveFresnelLevel;
        internal double LightX;
        internal double LightY;
        internal double Contrast;
        internal double CurX;
        internal double CurY;
        internal double CurContrast;
        internal byte OpticR;
        internal byte OpticG;
        internal byte OpticB;
        internal byte CurTintR;
        internal byte CurTintG;
        internal byte CurTintB;
        internal fixed byte Reserved[2];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDynamicFresnelStepV2
    {
        internal double FresnelX;
        internal double FresnelY;
        internal double FresnelContrast;
        internal double OriginX;
        internal double OriginY;
        internal double RadiusX;
        internal double RadiusY;
        internal double BloomOpacity;
        internal double FresnelOpacity;
        internal double InnerFresnelOpacity;
        internal byte TintR;
        internal byte TintG;
        internal byte TintB;
        internal byte BrightR;
        internal byte BrightG;
        internal byte BrightB;
        internal byte MidR;
        internal byte MidG;
        internal byte MidB;
        internal byte InnerShadowA;
        internal fixed byte Reserved[6];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassInteractionStateV2
    {
        internal double TargetX;
        internal double TargetY;
        internal double X;
        internal double Y;
        internal double VelocityX;
        internal double VelocityY;
        internal double Active;
        internal double ActiveTarget;
        internal double ActiveVelocity;
        internal double Press;
        internal double PressTarget;
        internal double PressVelocity;
        internal double LightX;
        internal double LightY;
        internal double LightVelocityX;
        internal double LightVelocityY;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassFrameHistoryState
    {
        internal ulong CommittedLo;
        internal ulong CommittedHi;
        internal ulong CheckedLo;
        internal ulong CheckedHi;
        internal int Width;
        internal int Height;
        internal int CheckedWidth;
        internal int CheckedHeight;
        internal byte HasFrame;
        internal byte HasCheckedFrame;
        internal fixed byte Reserved[6];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassFrameCheckReq
    {
        internal byte* Pixels;
        internal int Width;
        internal int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassClampOriginReq
    {
        internal int Requested;
        internal int CaptureLength;
        internal int DesktopOrigin;
        internal int DesktopLength;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassRefractionAmpReq
    {
        internal double RimWidth;
        internal double Refraction;
        internal double EdgeBend;
        internal int BevelMode;
        internal int Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGlassSamplingMarginReq
    {
        internal double RimWidth;
        internal double Refraction;
        internal double Chroma;
        internal double Distortion;
        internal double EdgeBend;
        internal int BevelMode;
        internal int Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLiquidGlassScalarsV2
    {
        internal double BlurAmount;
        internal double Refraction;
        internal double EdgeBend;
        internal double ChromaticAberration;
        internal double EdgeHighlight;
        internal double TouchLight;
        internal double Specular;
        internal double Fresnel;
        internal double Distortion;
        internal double ZRadius;
        internal double Opacity;
        internal double Saturation;
        internal double Brightness;
        internal double ShadowOpacity;
        internal double PowerFactor;
        internal double RefractionA;
        internal double RefractionB;
        internal double RefractionC;
        internal double RefractionD;
        internal double FPower;
        internal double Noise;
        internal double GlowWeight;
        internal double GlowBias;
        internal double GlowEdge0;
        internal double GlowEdge1;
        internal int CornerRadius;
        internal int ShadowSpread;
        internal int BevelMode;
        internal int TargetFps;
        internal int Variant;
        internal byte HideFromScreenCapture;
        internal byte UseGpuRefraction;
        internal byte UseUltimateGpu;
        internal byte Reserved;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_score_d3d9_adapter_utf8(
        byte* description,
        int len,
        uint vendorId,
        long* outScore);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_should_submit_frame_v2(
        VnGlassSubmitFrameReq* req,
        byte* outShouldSubmit);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_compute_capture_interval_ms_v2(
        int configuredFps,
        int displayRefreshHz,
        byte ultimateGpu,
        double* outIntervalMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_display_cadence_get_refresh_rate_v2(
        nint hwnd,
        byte* outHasValue,
        int* outHz);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_compute_squircle_lut_v2(
        double power,
        int segments,
        double* outPowCos,
        double* outPowSin);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_build_refraction_lut_v2(
        VnGlassRefractionLutReq* req,
        double* outLut,
        int lutLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_build_refraction_map_v2(
        VnGlassMapParamsV2* mapParams,
        double* lut,
        int lutLen,
        int* outMap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_refract_render_v2(
        VnGlassRefractRenderReq* req,
        byte* src,
        byte* dst,
        int* refractMap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_box_blur_v2(
        VnGlassBoxBlurReq* req,
        byte* src,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_hash_128_v2(
        byte* data,
        int length,
        VnGlassHash128* outHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_fingerprint_compute_v2(
        byte* pixels,
        int width,
        int height,
        ulong* outHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_analyze_backdrop_samples_v2(
        int* rgbSamples,
        VnBackdropAnalyzeSamplesReq* req,
        VnGlassBackdropOpticsOutV2* outOptics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_sample_backdrop_optics_v2(
        byte* dibBits,
        VnBackdropSampleOpticsReq* req,
        VnGlassBackdropOpticsOutV2* outOptics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gaussian_box_radii_v2(
        VnGlassGaussianRadiiReq* req,
        int* outRadii,
        int* outWritten);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_binder_compute_cpu_rim_opacities_v2(
        VnCpuRimOpacitiesReq* req,
        VnCpuRimOpacitiesV2* outOpacities);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_binder_step_dynamic_fresnel_v2(
        VnDynamicFresnelStepReq* req,
        VnDynamicFresnelStepV2* outStep);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_binder_read_system_transparency_v2(byte* outEnabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_liquid_glass_interaction_advance_v2(
        VnGlassInteractionStateV2* state,
        double deltaTime,
        byte* outIsSettled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_history_step_v2(
        VnGlassFrameHistoryState* state,
        VnGlassFrameCheckReq* req,
        byte* outUnchanged);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_history_commit_v2(VnGlassFrameHistoryState* state);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_history_clear_v2(VnGlassFrameHistoryState* state);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_clamp_capture_origin_v2(
        VnGlassClampOriginReq* req,
        int* outOrigin);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_compute_rim_width_v2(
        double normalizedRadius,
        double outputScale,
        double minHalf,
        double* outRimWidth);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_refraction_amplitude_v2(
        VnGlassRefractionAmpReq* req,
        double* outAmp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_edge_bend_gain_v2(
        double edgeBend,
        double* outGain);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_compute_sampling_margin_v2(
        VnGlassSamplingMarginReq* req,
        int* outMargin);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_prepare_gpu_frame_v2(VnGpuFrame* inoutFrame);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_is_complete_frame_v2(
        VnMagcapCompleteFrameReq* req,
        byte* outComplete);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_backdrop_composite_frame_v2(
        VnBackdropCompositeReq* req,
        byte* outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_backdrop_shutdown_v2();

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_liquid_glass_config_equals_v2(
        VnLiquidGlassScalarsV2* a,
        VnLiquidGlassScalarsV2* b,
        byte* outEqual);

    internal static bool TryScoreD3D9Adapter(string? description, uint vendorId, out long score)
    {
        long localScore = 0;
        if (string.IsNullOrEmpty(description))
        {
            bool ok = vn_glass_score_d3d9_adapter_utf8(null, 0, vendorId, &localScore) == (int)NativeStatus.Ok;
            score = localScore;
            return ok;
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(description.Length);
        byte[]? rented = maxBytes > Utf8StackThreshold ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> buf = rented ?? stackalloc byte[Utf8StackThreshold];
        try
        {
            int written = Encoding.UTF8.GetBytes(description, buf);
            fixed (byte* p = buf)
            {
                bool ok = vn_glass_score_d3d9_adapter_utf8(p, written, vendorId, &localScore) == (int)NativeStatus.Ok;
                score = localScore;
                return ok;
            }
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal static bool ShouldSubmitFrame(
        long nowTicks,
        long lastSubmitTicks,
        long stopwatchFreq,
        double activeIntervalMs,
        bool forcePresent)
    {
        var req = new VnGlassSubmitFrameReq
        {
            NowTicks = nowTicks,
            LastSubmitTicks = lastSubmitTicks,
            StopwatchFreq = stopwatchFreq,
            ActiveIntervalMs = activeIntervalMs,
            ForcePresent = forcePresent ? (byte)1 : (byte)0
        };
        byte shouldSubmit = 0;
        int rc = vn_glass_should_submit_frame_v2(&req, &shouldSubmit);
        return rc != (int)NativeStatus.Ok || shouldSubmit != 0;
    }

    internal static bool TryComputeCaptureIntervalMs(
        int configuredFps,
        int displayRefreshHz,
        bool ultimateGpu,
        out double intervalMs)
    {
        double localInterval = 0;
        int rc = vn_glass_compute_capture_interval_ms_v2(
            configuredFps,
            displayRefreshHz,
            ultimateGpu ? (byte)1 : (byte)0,
            &localInterval);
        intervalMs = localInterval;
        return rc == (int)NativeStatus.Ok && localInterval > 0.0;
    }

    internal static int? GetDisplayRefreshRate(nint hwnd)
    {
        if (hwnd == 0)
        {
            return null;
        }

        byte hasVal = 0;
        int hz = 0;
        if (vn_glass_display_cadence_get_refresh_rate_v2(hwnd, &hasVal, &hz) == (int)NativeStatus.Ok && hasVal != 0)
        {
            return hz;
        }

        return null;
    }

    internal static void ComputeSquircleLut(double power, int segments, double* outPowCos, double* outPowSin) =>
        _ = vn_glass_compute_squircle_lut_v2(power, segments, outPowCos, outPowSin);

    internal static void BuildRefractionLut(
        double fPower,
        double refractionA,
        double refractionB,
        double refractionC,
        double refractionD,
        double* outLut,
        int lutLen)
    {
        var req = new VnGlassRefractionLutReq
        {
            FPower = fPower,
            RefractionA = refractionA,
            RefractionB = refractionB,
            RefractionC = refractionC,
            RefractionD = refractionD
        };
        _ = vn_glass_build_refraction_lut_v2(&req, outLut, lutLen);
    }

    internal static void BuildRefractionMap(
        in VnGlassMapParamsV2 mapParams,
        double* lut,
        int lutLen,
        int* outMap)
    {
        VnGlassMapParamsV2 localParams = mapParams;
        _ = vn_glass_build_refraction_map_v2(&localParams, lut, lutLen, outMap);
    }

    internal static void RefractRender(
        byte* src,
        byte* dst,
        int* refractMap,
        int srcStride,
        int pixelCount,
        byte adjustColor,
        float satFactor,
        float brightAdd)
    {
        var req = new VnGlassRefractRenderReq
        {
            SrcStride = srcStride,
            PixelCount = pixelCount,
            SatFactor = satFactor,
            BrightAdd = brightAdd,
            AdjustColor = adjustColor
        };
        _ = vn_glass_refract_render_v2(&req, src, dst, refractMap);
    }

    internal static void BoxBlur(byte* src, byte* dst, int width, int height, int radius, int direction)
    {
        var req = new VnGlassBoxBlurReq
        {
            Width = width,
            Height = height,
            Radius = radius,
            Direction = direction
        };
        _ = vn_glass_box_blur_v2(&req, src, dst);
    }

    internal static UInt128 ComputeFrameHash128(ReadOnlySpan<byte> data)
    {
        if (data.IsEmpty)
        {
            return default;
        }

        VnGlassHash128 hash = default;
        fixed (byte* ptr = data)
        {
            _ = vn_glass_frame_hash_128_v2(ptr, data.Length, &hash);
        }

        return new UInt128(hash.Hi, hash.Lo);
    }

    internal static ulong ComputeFrameFingerprint(nint pixels, int width, int height)
    {
        if (pixels == 0 || width <= 0 || height <= 0)
        {
            return 0;
        }

        _ = checked(width * 4);
        ulong hash = 0;
        _ = vn_glass_frame_fingerprint_compute_v2((byte*)pixels, width, height, &hash);
        return hash;
    }

    internal static bool StepFrameHistory(ref VnGlassFrameHistoryState state, nint pixels, int width, int height)
    {
        var req = new VnGlassFrameCheckReq
        {
            Pixels = (byte*)pixels,
            Width = width,
            Height = height
        };
        byte unchanged = 0;
        fixed (VnGlassFrameHistoryState* pState = &state)
        {
            return vn_glass_frame_history_step_v2(pState, &req, &unchanged) == (int)NativeStatus.Ok
                && unchanged != 0;
        }
    }

    internal static void CommitFrameHistory(ref VnGlassFrameHistoryState state)
    {
        fixed (VnGlassFrameHistoryState* pState = &state)
        {
            _ = vn_glass_frame_history_commit_v2(pState);
        }
    }

    internal static void ClearFrameHistory(ref VnGlassFrameHistoryState state)
    {
        fixed (VnGlassFrameHistoryState* pState = &state)
        {
            _ = vn_glass_frame_history_clear_v2(pState);
        }
    }

    internal static int ClampCaptureOrigin(int requested, int captureLength, int desktopOrigin, int desktopLength)
    {
        var req = new VnGlassClampOriginReq
        {
            Requested = requested,
            CaptureLength = captureLength,
            DesktopOrigin = desktopOrigin,
            DesktopLength = desktopLength
        };
        int origin = requested;
        _ = vn_glass_clamp_capture_origin_v2(&req, &origin);
        return origin;
    }

    internal static double ComputeRimWidth(double normalizedRadius, double outputScale, double minHalf)
    {
        double rimWidth = 0;
        _ = vn_glass_compute_rim_width_v2(normalizedRadius, outputScale, minHalf, &rimWidth);
        return rimWidth;
    }

    internal static double RefractionAmplitude(double rimWidth, double refraction, int bevelMode, double edgeBend)
    {
        var req = new VnGlassRefractionAmpReq
        {
            RimWidth = rimWidth,
            Refraction = refraction,
            EdgeBend = edgeBend,
            BevelMode = bevelMode
        };
        double amp = 0;
        _ = vn_glass_refraction_amplitude_v2(&req, &amp);
        return amp;
    }

    internal static double EdgeBendGain(double edgeBend)
    {
        double gain = 0;
        _ = vn_glass_edge_bend_gain_v2(edgeBend, &gain);
        return gain;
    }

    internal static int ComputeSamplingMargin(
        double rimWidth,
        double refraction,
        double chroma,
        double distortion,
        int bevelMode,
        double edgeBend)
    {
        var req = new VnGlassSamplingMarginReq
        {
            RimWidth = rimWidth,
            Refraction = refraction,
            Chroma = chroma,
            Distortion = distortion,
            EdgeBend = edgeBend,
            BevelMode = bevelMode
        };
        int margin = 12;
        _ = vn_glass_compute_sampling_margin_v2(&req, &margin);
        return margin;
    }

    internal static void PrepareGpuFrame(ref VnGpuFrame frame)
    {
        fixed (VnGpuFrame* pFrame = &frame)
        {
            NativeResult.RequireSuccess(
                vn_glass_prepare_gpu_frame_v2(pFrame),
                nameof(vn_glass_prepare_gpu_frame_v2));
        }
    }

    internal static bool TryAnalyzeBackdropSamples(
        int* rgbSamples,
        int sampleLen,
        int columns,
        int rows,
        out VnGlassBackdropOpticsOutV2 outOptics)
    {
        var req = new VnBackdropAnalyzeSamplesReq
        {
            SampleLen = sampleLen,
            Columns = columns,
            Rows = rows
        };
        VnGlassBackdropOpticsOutV2 local = default;
        int rc = vn_glass_analyze_backdrop_samples_v2(rgbSamples, &req, &local);
        outOptics = local;
        return rc == (int)NativeStatus.Ok;
    }

    internal static bool TrySampleBackdropOptics(
        byte* dibBits,
        int srcW,
        int srcH,
        int sampleX,
        int sampleY,
        int sampleW,
        int sampleH,
        out VnGlassBackdropOpticsOutV2 outOptics)
    {
        var req = new VnBackdropSampleOpticsReq
        {
            SrcW = srcW,
            SrcH = srcH,
            SampleX = sampleX,
            SampleY = sampleY,
            SampleW = sampleW,
            SampleH = sampleH
        };
        VnGlassBackdropOpticsOutV2 local = default;
        int rc = vn_glass_sample_backdrop_optics_v2(dibBits, &req, &local);
        outOptics = local;
        return rc == (int)NativeStatus.Ok;
    }

    internal static void ComputeGaussianBoxRadii(double sigma, int* outRadii, int count)
    {
        var req = new VnGlassGaussianRadiiReq
        {
            Sigma = sigma,
            Passes = count,
            RadiiCap = count
        };
        int written = 0;
        _ = vn_glass_gaussian_box_radii_v2(&req, outRadii, &written);
    }

    internal static VnCpuRimOpacitiesV2 ComputeCpuRimOpacities(
        double edgeHighlight,
        double specular,
        double fresnel,
        double chroma)
    {
        var req = new VnCpuRimOpacitiesReq
        {
            EdgeHighlight = edgeHighlight,
            Specular = specular,
            Fresnel = fresnel,
            Chroma = chroma
        };
        VnCpuRimOpacitiesV2 local = default;
        _ = vn_glass_binder_compute_cpu_rim_opacities_v2(&req, &local);
        return local;
    }

    internal static VnDynamicFresnelStepV2 StepDynamicFresnel(
        long nowTicks,
        long lastTicks,
        double activeFresnelLevel,
        double lightX,
        double lightY,
        double contrast,
        byte opticR,
        byte opticG,
        byte opticB,
        double curX,
        double curY,
        double curContrast,
        byte curTintR,
        byte curTintG,
        byte curTintB)
    {
        var req = new VnDynamicFresnelStepReq
        {
            NowTicks = nowTicks,
            LastTicks = lastTicks,
            ActiveFresnelLevel = activeFresnelLevel,
            LightX = lightX,
            LightY = lightY,
            Contrast = contrast,
            CurX = curX,
            CurY = curY,
            CurContrast = curContrast,
            OpticR = opticR,
            OpticG = opticG,
            OpticB = opticB,
            CurTintR = curTintR,
            CurTintG = curTintG,
            CurTintB = curTintB
        };
        VnDynamicFresnelStepV2 step = default;
        _ = vn_glass_binder_step_dynamic_fresnel_v2(&req, &step);
        return step;
    }

    internal static bool ReadSystemTransparencySetting()
    {
        byte enabled = 1;
        return vn_glass_binder_read_system_transparency_v2(&enabled) != (int)NativeStatus.Ok || enabled != 0;
    }

    internal static bool AdvanceInteraction(ref VnGlassInteractionStateV2 state, double deltaTime)
    {
        byte settled = 0;
        fixed (VnGlassInteractionStateV2* pState = &state)
        {
            _ = vn_liquid_glass_interaction_advance_v2(pState, deltaTime, &settled);
        }

        return settled != 0;
    }

    internal static bool IsCompleteMagnifierFrame(
        int requestedWidth,
        int requestedHeight,
        int receivedWidth,
        int receivedHeight,
        int receivedStride,
        int bufferLength)
    {
        var req = new VnMagcapCompleteFrameReq
        {
            RequestedWidth = requestedWidth,
            RequestedHeight = requestedHeight,
            ReceivedWidth = receivedWidth,
            ReceivedHeight = receivedHeight,
            ReceivedStride = receivedStride,
            BufferLength = bufferLength
        };
        byte complete = 0;
        return vn_magcap_is_complete_frame_v2(&req, &complete) == (int)NativeStatus.Ok && complete != 0;
    }

    internal static bool TryCompositeBackdrop(
        int x,
        int y,
        int width,
        int height,
        nint destination,
        ref ulong publication,
        int waitMs)
    {
        if (destination == 0 || width <= 0 || height <= 0)
        {
            return false;
        }

        byte ok = 0;
        ulong localPub = publication;
        var req = new VnBackdropCompositeReq
        {
            Destination = (uint*)destination,
            Publication = &localPub,
            X = x,
            Y = y,
            Width = width,
            Height = height,
            WaitMs = waitMs
        };
        int rc = vn_backdrop_composite_frame_v2(&req, &ok);
        publication = localPub;
        return rc == (int)NativeStatus.Ok && ok != 0;
    }

    internal static void ShutdownBackdrop() => _ = vn_backdrop_shutdown_v2();

    internal static bool LiquidGlassConfigEquals(in VnLiquidGlassScalarsV2 a, in VnLiquidGlassScalarsV2 b)
    {
        byte equal = 0;
        VnLiquidGlassScalarsV2 left = a;
        VnLiquidGlassScalarsV2 right = b;
        return vn_liquid_glass_config_equals_v2(&left, &right, &equal) == (int)NativeStatus.Ok && equal != 0;
    }
}
