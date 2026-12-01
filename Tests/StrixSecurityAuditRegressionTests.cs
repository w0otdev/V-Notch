using System;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class StrixSecurityAuditRegressionTests
{
    [Fact]
    public void Vuln02_CrashReporterAndVersionFormatting_NeverOverreadStackBuffer()
    {
        string hugeDuration = SecurityNative.FormatDuration(1e100);
        Assert.EndsWith("s", hugeDuration, StringComparison.Ordinal);

        Assert.Equal("0.0s", SecurityNative.FormatDuration(double.NaN));

        string ver = SecurityNative.ResolveAppVersion(
            new Version(1, int.MaxValue, int.MaxValue, int.MaxValue),
            null);
        Assert.False(string.IsNullOrWhiteSpace(ver));
    }

    [Fact]
    public unsafe void Vuln03_PixelAndStrideExports_RejectInvalidStridesAndNonFiniteInputs()
    {
        byte[] pixels = new byte[16 * 16 * 4];

        fixed (byte* pPixels = pixels)
        {
            // Stride smaller than sw * 4 or negative, or invalid dims must fail
            Assert.False(M10Native.TryDetectArtworkBounds(pixels, 4, 16, 16, 100, 100, 1.0, 1.0, out _));
            Assert.False(M10Native.TryDetectArtworkBounds(pixels, -64, 16, 16, 100, 100, 1.0, 1.0, out _));
            Assert.False(M10Native.TryDetectArtworkBounds(pixels, 64, 16, 16, 0, 100, 1.0, 1.0, out _));

            // Non-finite or non-positive scale_x / scale_y normalize safely to 1.0 without UB or out-of-range bounds
            Assert.True(M10Native.TryDetectArtworkBounds(pixels, 64, 16, 16, 100, 100, 0.0, 1.0, out var zeroScaleBounds));
            Assert.InRange(zeroScaleBounds.W, 0, 100);
            Assert.InRange(zeroScaleBounds.H, 0, 100);
            Assert.True(M10Native.TryDetectArtworkBounds(pixels, 64, 16, 16, 100, 100, double.NaN, 1.0, out var nanScaleBounds));
            Assert.InRange(nanScaleBounds.W, 0, 100);
            Assert.InRange(nanScaleBounds.H, 0, 100);

            byte[] dst = new byte[pixels.Length];
            fixed (byte* pDst = dst)
            {
                // SubjectAwareBlurService must handle NaN factor/coordinates and reject stride < width * 4
                var brightenReq = new ImagingNative.VnBlurRequest
                {
                    Background = (nint)pDst,
                    ByteLen = dst.Length,
                    Mode = ImagingNative.BlurModeBrighten,
                    SubBrighten = float.NaN,
                };
                Assert.Equal(0, ImagingNative.vn_blur_process_bgra32_v2(&brightenReq));

                var badStrideComposite = new ImagingNative.VnBlurRequest
                {
                    Background = (nint)pDst,
                    SubjectLayer = (nint)pPixels,
                    Width = 16,
                    Height = 16,
                    Stride = 16,
                    Mode = ImagingNative.BlurModeComposite,
                    CenterX = 0.5f,
                    CenterY = 0.5f,
                    SubWidth = 0.5f,
                    SubHeight = 0.5f,
                };
                Assert.True(ImagingNative.vn_blur_process_bgra32_v2(&badStrideComposite) < 0);

                var nanComposite = new ImagingNative.VnBlurRequest
                {
                    Background = (nint)pDst,
                    SubjectLayer = (nint)pPixels,
                    Width = 16,
                    Height = 16,
                    Stride = 64,
                    Mode = ImagingNative.BlurModeComposite,
                    CenterX = float.NaN,
                    CenterY = float.PositiveInfinity,
                    SubWidth = -1.0f,
                    SubHeight = float.NaN,
                };
                Assert.Equal(0, ImagingNative.vn_blur_process_bgra32_v2(&nanComposite));
            }

            // ArtworkFrameDetector must reject dimensions smaller than 8x8
            var frameReq = new ImagingNative.VnArtworkDetectRequest
            {
                Pixels = (nint)pPixels,
                ByteLen = pixels.Length,
                Width = 100,
                Height = 100,
                Stride = 16,
                SampledWidth = 4,
                SampledHeight = 4,
                Mode = ImagingNative.ArtworkModeAnyFrame,
            };
            ImagingNative.VnCoreRect rect = default;
            byte found = 0;
            Assert.True(ImagingNative.vn_artwork_frame_detect_v2(&frameReq, &rect, &found) < 0);
        }
    }

    [Fact]
    public void Vuln06_WeatherServiceCleanCity_StripsControlCharOnlyInputToEmpty()
    {
        string controlOnly = "\u0001\u0002\u007F \t";
        Assert.Equal(string.Empty, WeatherService.CleanCity(controlOnly));

        string whitespaceOnly = " \t\r\n ";
        Assert.Null(WeatherService.CleanCity(whitespaceOnly));

        string cityWithControl = "  Hanoi\u0007 ";
        Assert.Equal("Hanoi", WeatherService.CleanCity(cityWithControl));
    }
}
