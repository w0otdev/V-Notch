using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 POD structs and stateless M12 Glass/GPU/Optics/Backdrop P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnGlassMapParams
    {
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
        internal int BevelMode;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnGlassBackdropOpticsOut
    {
        internal byte Red;
        internal byte Green;
        internal byte Blue;
        internal byte Reserved;
        internal double LightX;
        internal double LightY;
        internal double Contrast;
        internal int OutsideRgb;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnCpuRimOpacities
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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnDynamicFresnelStep
    {
        internal double FresnelX;
        internal double FresnelY;
        internal double FresnelContrast;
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
        internal double OriginX;
        internal double OriginY;
        internal double RadiusX;
        internal double RadiusY;
        internal double BloomOpacity;
        internal double FresnelOpacity;
        internal double InnerFresnelOpacity;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnGlassInteractionState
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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnLiquidGlassScalars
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
        internal int CornerRadius;
        internal double ZRadius;
        internal double Opacity;
        internal double Saturation;
        internal double Brightness;
        internal double ShadowOpacity;
        internal int ShadowSpread;
        internal int BevelMode;
        internal int TargetFps;
        internal int Variant;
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
        internal byte HideFromScreenCapture;
        internal byte UseGpuRefraction;
        internal byte UseUltimateGpu;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_score_d3d9_adapter_utf8(
        byte* description,
        int len,
        uint vendorId,
        long* outScore);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_should_submit_frame(
        long nowTicks,
        long lastSubmitTicks,
        long stopwatchFreq,
        double activeIntervalMs,
        byte forcePresent,
        byte* outShouldSubmit);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_compute_capture_interval_ms(
        int configuredFps,
        int displayRefreshHz,
        byte ultimateGpu,
        double* outIntervalMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_display_cadence_get_refresh_rate(
        nint hwnd,
        byte* outHasValue,
        int* outHz);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_compute_squircle_lut(
        double power,
        int segments,
        double* outPowCos,
        double* outPowSin);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_build_refraction_lut(
        double fPower,
        double refractionA,
        double refractionB,
        double refractionC,
        double refractionD,
        double* outLut,
        int lutLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_build_refraction_rows(
        VnGlassMapParams* mapParams,
        double* lut,
        int lutLen,
        int yStart,
        int yEnd,
        int* outMap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_refract_gather(
        byte* src,
        byte* dst,
        int* refractMap,
        int srcStride,
        int startPixel,
        int endPixel,
        byte adjustColor,
        float satFactor,
        float brightAdd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_box_blur_horizontal(
        byte* src,
        byte* dst,
        int w,
        int radius,
        int y0,
        int y1);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_box_blur_vertical(
        byte* src,
        byte* dst,
        int w,
        int h,
        int radius,
        int x0,
        int x1);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_hash_128(
        byte* data,
        int length,
        ulong* outLo,
        ulong* outHi);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_fingerprint_compute(
        nint pixels,
        int width,
        int height,
        ulong* outHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_analyze_backdrop_samples(
        int* rgbSamples,
        int sampleLen,
        int columns,
        int rows,
        VnGlassBackdropOpticsOut* outOptics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_sample_backdrop_optics(
        byte* dibBits,
        int srcW,
        int srcH,
        int sampleX,
        int sampleY,
        int sampleW,
        int sampleH,
        VnGlassBackdropOpticsOut* outOptics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gaussian_box_radii(
        double sigma,
        int passes,
        int* outRadii,
        int radiiCap,
        int* outWritten);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_binder_compute_cpu_rim_opacities(
        double edgeHighlight,
        double specular,
        double fresnel,
        double chroma,
        VnCpuRimOpacities* outOpacities);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_binder_step_dynamic_fresnel(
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
        byte curTintB,
        VnDynamicFresnelStep* outStep);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_binder_read_system_transparency(byte* outEnabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_liquid_glass_interaction_advance(
        VnGlassInteractionState* state,
        double deltaTime,
        byte* outIsSettled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_is_complete_frame(
        int requestedWidth,
        int requestedHeight,
        int receivedWidth,
        int receivedHeight,
        int receivedStride,
        int bufferLength,
        byte* outComplete);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_backdrop_composite_frame(
        int x,
        int y,
        int width,
        int height,
        nint destination,
        ulong* publication,
        int waitMs,
        byte* outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_backdrop_shutdown();

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_liquid_glass_config_equals(
        VnLiquidGlassScalars* a,
        VnLiquidGlassScalars* b,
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
        byte shouldSubmit = 0;
        byte forceFlag = forcePresent ? (byte)1 : (byte)0;
        int rc = vn_glass_should_submit_frame(
            nowTicks,
            lastSubmitTicks,
            stopwatchFreq,
            activeIntervalMs,
            forceFlag,
            &shouldSubmit);
        return rc != (int)NativeStatus.Ok || shouldSubmit != 0;
    }

    internal static bool TryComputeCaptureIntervalMs(
        int configuredFps,
        int displayRefreshHz,
        bool ultimateGpu,
        out double intervalMs)
    {
        double localInterval = 0;
        int rc = vn_glass_compute_capture_interval_ms(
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
        if (vn_glass_display_cadence_get_refresh_rate(hwnd, &hasVal, &hz) == (int)NativeStatus.Ok && hasVal != 0)
        {
            return hz;
        }

        return null;
    }

    internal static void ComputeSquircleLut(double power, int segments, double* outPowCos, double* outPowSin) =>
        _ = vn_glass_compute_squircle_lut(power, segments, outPowCos, outPowSin);

    internal static void BuildRefractionLut(
        double fPower,
        double refractionA,
        double refractionB,
        double refractionC,
        double refractionD,
        double* outLut,
        int lutLen) =>
        _ = vn_glass_build_refraction_lut(
            fPower,
            refractionA,
            refractionB,
            refractionC,
            refractionD,
            outLut,
            lutLen);

    internal static void BuildRefractionRows(
        in VnGlassMapParams mapParams,
        double* lut,
        int lutLen,
        int yStart,
        int yEnd,
        int* outMap)
    {
        fixed (VnGlassMapParams* pParams = &mapParams)
        {
            _ = vn_glass_build_refraction_rows(pParams, lut, lutLen, yStart, yEnd, outMap);
        }
    }

    internal static void RefractGather(
        byte* src,
        byte* dst,
        int* refractMap,
        int srcStride,
        int startPixel,
        int endPixel,
        byte adjustColor,
        float satFactor,
        float brightAdd) =>
        _ = vn_glass_refract_gather(
            src,
            dst,
            refractMap,
            srcStride,
            startPixel,
            endPixel,
            adjustColor,
            satFactor,
            brightAdd);

    internal static void BoxBlurHorizontal(byte* src, byte* dst, int w, int radius, int y0, int y1) =>
        _ = vn_glass_box_blur_horizontal(src, dst, w, radius, y0, y1);

    internal static void BoxBlurVertical(byte* src, byte* dst, int w, int h, int radius, int x0, int x1) =>
        _ = vn_glass_box_blur_vertical(src, dst, w, h, radius, x0, x1);

    internal static UInt128 ComputeFrameHash128(ReadOnlySpan<byte> data)
    {
        if (data.IsEmpty)
        {
            return default;
        }

        ulong lo = 0;
        ulong hi = 0;
        fixed (byte* ptr = data)
        {
            _ = vn_glass_frame_hash_128(ptr, data.Length, &lo, &hi);
        }

        return new UInt128(hi, lo);
    }

    internal static ulong ComputeFrameFingerprint(nint pixels, int width, int height)
    {
        if (pixels == 0 || width <= 0 || height <= 0)
        {
            return 0;
        }

        _ = checked(width * 4);
        ulong hash = 0;
        _ = vn_glass_frame_fingerprint_compute(pixels, width, height, &hash);
        return hash;
    }

    internal static bool TryAnalyzeBackdropSamples(
        int* rgbSamples,
        int sampleLen,
        int columns,
        int rows,
        out VnGlassBackdropOpticsOut outOptics)
    {
        VnGlassBackdropOpticsOut local = default;
        int rc = vn_glass_analyze_backdrop_samples(rgbSamples, sampleLen, columns, rows, &local);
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
        out VnGlassBackdropOpticsOut outOptics)
    {
        VnGlassBackdropOpticsOut local = default;
        int rc = vn_glass_sample_backdrop_optics(
            dibBits,
            srcW,
            srcH,
            sampleX,
            sampleY,
            sampleW,
            sampleH,
            &local);
        outOptics = local;
        return rc == (int)NativeStatus.Ok;
    }

    internal static void ComputeGaussianBoxRadii(double sigma, int* outRadii, int count)
    {
        int written = 0;
        _ = vn_glass_gaussian_box_radii(sigma, count, outRadii, count, &written);
    }

    internal static VnCpuRimOpacities ComputeCpuRimOpacities(
        double edgeHighlight,
        double specular,
        double fresnel,
        double chroma)
    {
        VnCpuRimOpacities local = default;
        _ = vn_glass_binder_compute_cpu_rim_opacities(edgeHighlight, specular, fresnel, chroma, &local);
        return local;
    }

    internal static VnDynamicFresnelStep StepDynamicFresnel(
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
        VnDynamicFresnelStep step = default;
        _ = vn_glass_binder_step_dynamic_fresnel(
            nowTicks,
            lastTicks,
            activeFresnelLevel,
            lightX,
            lightY,
            contrast,
            opticR,
            opticG,
            opticB,
            curX,
            curY,
            curContrast,
            curTintR,
            curTintG,
            curTintB,
            &step);
        return step;
    }

    internal static bool ReadSystemTransparencySetting()
    {
        byte enabled = 1;
        return vn_glass_binder_read_system_transparency(&enabled) != (int)NativeStatus.Ok || enabled != 0;
    }

    internal static bool AdvanceInteraction(ref VnGlassInteractionState state, double deltaTime)
    {
        byte settled = 0;
        fixed (VnGlassInteractionState* pState = &state)
        {
            _ = vn_liquid_glass_interaction_advance(pState, deltaTime, &settled);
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
        byte complete = 0;
        return vn_magcap_is_complete_frame(
            requestedWidth,
            requestedHeight,
            receivedWidth,
            receivedHeight,
            receivedStride,
            bufferLength,
            &complete) == (int)NativeStatus.Ok && complete != 0;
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
        int rc = vn_backdrop_composite_frame(x, y, width, height, destination, &localPub, waitMs, &ok);
        publication = localPub;
        return rc == (int)NativeStatus.Ok && ok != 0;
    }

    internal static void ShutdownBackdrop() => _ = vn_backdrop_shutdown();

    internal static bool LiquidGlassConfigEquals(in VnLiquidGlassScalars a, in VnLiquidGlassScalars b)
    {
        byte equal = 0;
        VnLiquidGlassScalars left = a;
        VnLiquidGlassScalars right = b;
        return vn_liquid_glass_config_equals(&left, &right, &equal) == (int)NativeStatus.Ok && equal != 0;
    }
}
