using System.Buffers;
using System.Runtime.CompilerServices;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

internal static class LyricsBackgroundBrightness
{
    private const double MaxSampleDimension = 512.0;
    private static readonly ConditionalWeakTable<BitmapSource, BitmapSource> _cache = new();

    internal static void ClearCache() => _cache.Clear();

    internal static ImageSource? Apply(ImageSource? source, bool enabled) =>
        enabled && source is BitmapSource bitmap ? _cache.GetValue(bitmap, Brighten) : source;

    private static BitmapSource Brighten(BitmapSource source)
    {
        double scale = Math.Min(1, MaxSampleDimension / Math.Max(source.PixelWidth, source.PixelHeight));
        BitmapSource sample = scale < 1
            ? new TransformedBitmap(source, new ScaleTransform(scale, scale))
            : source;
        var converted = new FormatConvertedBitmap(sample, PixelFormats.Bgra32, null, 0);
        int width = converted.PixelWidth;
        int height = converted.PixelHeight;
        int stride = width * 4;
        int byteCount = height * stride;
        byte[] pixels = ArrayPool<byte>.Shared.Rent(byteCount);
        try
        {
            converted.CopyPixels(pixels, stride, 0);
            if (!ImagingNative.LyricsBrightenInPlace(pixels.AsSpan(0, byteCount)))
            {
                return source;
            }

            BitmapSource result = BitmapSource.Create(width, height, 96, 96, PixelFormats.Bgra32, null, pixels, stride);
            result.Freeze();
            return result;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }
}
