using System.Buffers;
using System.Runtime.CompilerServices;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

internal static class LyricsBackgroundBrightness
{
    private const double MaxSampleDimension = 256.0;
    private static readonly ConditionalWeakTable<BitmapSource, BitmapSource> _cache = new();

    internal static void ClearCache() => _cache.Clear();

    internal static ImageSource? Apply(ImageSource? source, bool enabled) =>
        enabled && source is BitmapSource bitmap ? _cache.GetValue(bitmap, Brighten) : source;

    private static BitmapSource Brighten(BitmapSource source)
    {
        if (!ArtworkAnalysisSource.TryRentBgra32Pixels(
                source,
                out byte[] srcPixels,
                out int srcW,
                out int srcH,
                out int srcStride,
                out int srcLen))
        {
            return source;
        }

        double scale = Math.Min(1.0, MaxSampleDimension / Math.Max(srcW, srcH));
        int dstW = Math.Max(1, (int)Math.Round(srcW * scale));
        int dstH = Math.Max(1, (int)Math.Round(srcH * scale));
        int dstStride = dstW * 4;
        int dstLen = dstH * dstStride;
        byte[] dstPixels = ArrayPool<byte>.Shared.Rent(dstLen);
        try
        {
            if (!ImagingNative.DownscaleLyricsBrightenBgra32(
                    srcPixels.AsSpan(0, srcLen),
                    srcW,
                    srcH,
                    srcStride,
                    dstPixels.AsSpan(0, dstLen),
                    dstW,
                    dstH,
                    out bool modified) || !modified)
            {
                return source;
            }

            BitmapSource result = BitmapSource.Create(dstW, dstH, 96, 96, PixelFormats.Bgra32, null, dstPixels, dstStride);
            result.Freeze();
            return result;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(srcPixels);
            ArrayPool<byte>.Shared.Return(dstPixels);
        }
    }
}
