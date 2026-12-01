using System;
using System.Buffers;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

internal static class ArtworkFrameDetector
{
    private const int MinFrameDimension = 64;

    [ThreadStatic]
    internal static int RentDownscaledPixelsCallCount;

    internal static Int32Rect? DetectFrame(BitmapSource source)
    {
        int width = source.PixelWidth;
        int height = source.PixelHeight;
        if (Math.Min(width, height) < MinFrameDimension)
        {
            return null;
        }

        (byte[] pixels, int w, int h) = RentDownscaledPixels(source, width, height);
        try
        {
            return DetectFrameFromPixels(pixels, w, h, width, height);
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }

    internal static Int32Rect? DetectFrameFromPixels(byte[] pixels, int w, int h, int width, int height)
    {
        int len = w * h * 4;
        if (pixels == null || len <= 0 || pixels.Length < len)
        {
            return null;
        }

        return ImagingNative.TryDetectFrame(pixels.AsSpan(0, len), w, h, width, height, whiteOnly: false, out var rect)
            ? new Int32Rect(rect.X, rect.Y, rect.Width, rect.Height)
            : null;
    }

    internal static Int32Rect? DetectWhiteFrame(BitmapSource source)
    {
        int width = source.PixelWidth;
        int height = source.PixelHeight;
        if (Math.Min(width, height) < MinFrameDimension)
        {
            return null;
        }

        (byte[] pixels, int w, int h) = RentDownscaledPixels(source, width, height);
        try
        {
            int len = w * h * 4;
            return ImagingNative.TryDetectFrame(pixels.AsSpan(0, len), w, h, width, height, whiteOnly: true, out var rect)
                ? new Int32Rect(rect.X, rect.Y, rect.Width, rect.Height)
                : null;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }

    internal static bool RentDownscaledPixels(
        BitmapSource source,
        out byte[]? pixels,
        out int w,
        out int h,
        out int stride,
        double maxDimension = 384.0)
    {
        if (source == null || source.PixelWidth <= 0 || source.PixelHeight <= 0)
        {
            pixels = null;
            w = 0;
            h = 0;
            stride = 0;
            return false;
        }

        (pixels, w, h) = RentDownscaledPixels(source, source.PixelWidth, source.PixelHeight, maxDimension);
        stride = w * 4;
        return true;
    }

    internal static (byte[] Pixels, int W, int H) RentDownscaledPixels(
        BitmapSource source,
        int width,
        int height,
        double maxDimension = 384.0)
    {
        RentDownscaledPixelsCallCount++;
        double scale = Math.Min(1.0, maxDimension / Math.Max(width, height));
        // Do not freeze temporary wrapper bitmaps; freezing propagates to mutable caller sources.
        BitmapSource scaled = scale < 1.0
            ? new TransformedBitmap(source, new ScaleTransform(scale, scale))
            : source;

        BitmapSource sample = scaled.Format != PixelFormats.Bgra32
            ? new FormatConvertedBitmap(scaled, PixelFormats.Bgra32, null, 0)
            : scaled;

        int w = sample.PixelWidth;
        int h = sample.PixelHeight;
        int stride = w * 4;
        byte[] pixels = ArrayPool<byte>.Shared.Rent(h * stride);
        sample.CopyPixels(pixels, stride, 0);
        return (pixels, w, h);
    }
}
