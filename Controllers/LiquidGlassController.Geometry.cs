#pragma warning disable S6640 // Direct unmanaged memory pointers and DIB raster processing are required for high-performance real-time glass rendering

using System;
using VNotch.Interop;
using static VNotch.Services.Win32Interop;

namespace VNotch.Controllers;

public sealed partial class LiquidGlassController : IDisposable
{
    internal static double ScaleRefractionB(GlassParams p) =>
        p.RefractionB * (p.Refraction > 1e-4 ? (0.15 + 1.15 * Math.Clamp(p.Refraction, 0.0, 3.0)) : 0.0);

    internal static double ScaleRefractionD(GlassParams p) =>
        Math.Clamp(p.RefractionD * (0.25 / Math.Clamp(double.IsFinite(p.ZRadius) ? p.ZRadius : 0.25, 0.04, 1.0)), 1.2, 24.0);

    private GpuGeometry CreateGpuGeometry(GlassParams p, CaptureRegion region, FrameDimensions dims)
    {
        double topR = Math.Clamp(p.TopCornerRadius * _outScale, 0.0, dims.MinHalf);
        double bottomR = Math.Clamp(p.BottomCornerRadius * _outScale, 0.0, dims.MinHalf);

        // The origin can be clamped to a monitor edge or retained across a resize.
        // A padding value alone is not the offset into that captured desktop frame.
        double offX = region.X - dims.SrcX + region.SubX;
        double offY = region.Y - dims.SrcY + region.SubY;

        return new GpuGeometry(
            dims.SrcW, dims.SrcH, dims.OutW, dims.OutH, offX, offY,
            topR, bottomR,
            p.PowerFactor, p.RefractionA,
            ScaleRefractionB(p),
            p.RefractionC,
            ScaleRefractionD(p),
            p.FPower, p.Noise,
            Math.Clamp(p.Specular * 1.15 + p.EdgeHighlight * 0.65 + p.GlowWeight * 0.12, 0.0, 2.5),
            Math.Clamp(p.Fresnel * 1.15 + p.EdgeHighlight * 0.40 + Math.Max(0.0, p.GlowBias), 0.0, 2.5),
            Math.Clamp(p.Distortion, 0.0, 2.0),
            p.GlowEdge1,
            Math.Clamp(p.ChromaticAberration, 0.0, 2.0),
            (double.IsFinite(p.EdgeBend) ? Math.Max(0.0, p.EdgeBend) : 0.0) * (p.Refraction > 1e-4 ? (0.25 + 0.95 * Math.Clamp(p.Refraction, 0.0, 3.0)) : 0.0),
            1.0 + p.Saturation, p.Brightness,
            p.BevelMode >= 1 ? 1.0 : 0.0,
            dims.SrcX, dims.SrcY);
    }

    private bool ProcessCpuFrame(
        GlassParams p, int srcW, int srcH, bool mapsChanged, double blurSigma, int[] blurPassRadii, long refreshVersion)
    {
        bool sourceUnchanged = _frameHistory.IsUnchanged(_dibBits, srcW, srcH);
        long cpuNowTicks = Environment.TickCount64;
        bool cpuUnchanged = _hasPresentedCpuFrame && !ForceRefreshNeeded && !mapsChanged &&
            sourceUnchanged &&
            Math.Abs(_presentSubX - _lastPresentedSubX) < 0.001 &&
            Math.Abs(_presentSubY - _lastPresentedSubY) < 0.001 &&
            Math.Abs(p.Saturation - _lastPresentedSaturation) < 0.001 &&
            Math.Abs(p.Brightness - _lastPresentedBrightness) < 0.001;
        if (cpuUnchanged)
            return false;

        byte[]? blurredSource = blurSigma > 0 && blurPassRadii.Length > 0 && blurPassRadii[^1] > 0
            ? BlurCapturedSource(srcW, srcH, blurPassRadii)
            : null;
        Refract(p, blurredSource);

        _hasPresentedCpuFrame = true;
        CompleteRefresh(refreshVersion);
        _frameHistory.CommitCheckedFrame();
        _lastPresentedSubX = _presentSubX;
        _lastPresentedSubY = _presentSubY;
        _lastPresentedSaturation = p.Saturation;
        _lastPresentedBrightness = p.Brightness;
        _lastPresentTicks = cpuNowTicks;
        return true;
    }

    private static int ClampCaptureOriginToVirtualDesktop(int requested, int captureLength, bool horizontal)
    {
        int desktopOrigin = GetSystemMetrics(horizontal ? SM_XVIRTUALSCREEN : SM_YVIRTUALSCREEN);
        int desktopLength = GetSystemMetrics(horizontal ? SM_CXVIRTUALSCREEN : SM_CYVIRTUALSCREEN);
        return ClampCaptureOrigin(requested, captureLength, desktopOrigin, desktopLength);
    }

    internal static int ClampCaptureOrigin(
        int requested, int captureLength, int desktopOrigin, int desktopLength) =>
        M12Native.ClampCaptureOrigin(requested, captureLength, desktopOrigin, desktopLength);

    internal static double ComputeRimWidth(double normalizedRadius, double outputScale, double minHalf) =>
        M12Native.ComputeRimWidth(normalizedRadius, outputScale, minHalf);

    internal static double RefractionAmplitude(
        double rimWidth, double refraction, int bevelMode = 0, double edgeBend = 1.0) =>
        M12Native.RefractionAmplitude(rimWidth, refraction, bevelMode, edgeBend);

    internal static double EdgeBendGain(double edgeBend) =>
        M12Native.EdgeBendGain(edgeBend);

    internal static int ComputeSamplingMargin(double rimWidth, double refraction, double chroma,
        double distortion, int bevelMode, double edgeBend = 1.0) =>
        M12Native.ComputeSamplingMargin(rimWidth, refraction, chroma, distortion, bevelMode, edgeBend);

}
