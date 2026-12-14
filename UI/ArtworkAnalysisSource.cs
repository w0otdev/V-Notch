using System.Buffers;
using System.Runtime.CompilerServices;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace VNotch.Services;

internal static class ArtworkAnalysisSource
{
    internal const long MaxBgra32ByteLength = 128L * 1024 * 1024;
    private static readonly ConditionalWeakTable<BitmapSource, Dictionary<(int, int), BitmapSource>> Samples = new();

    internal static bool TryComputeBgra32BufferLayout(int width, int height, out int stride, out int totalBytes)
    {
        stride = 0;
        totalBytes = 0;
        if (width <= 0 || height <= 0) return false;

        long total = (long)width * height * 4L;
        if (total <= 0 || total > MaxBgra32ByteLength) return false;

        stride = (int)((long)width * 4L);
        totalBytes = (int)total;
        return true;
    }

    internal static void ClearCache()
    {
        Samples.Clear();
    }

    internal static BitmapSource GetSample(BitmapSource source, int width, int height)
    {
        width = Math.Clamp(width, 1, 512); height = Math.Clamp(height, 1, 512);
        if (!source.IsFrozen) return Build();
        var samples = Samples.GetValue(source, _ => new());
        lock (samples)
        {
            if (samples.TryGetValue((width, height), out var cached)) return cached;
            var image = Build();
            if (samples.Count < 8) samples[(width, height)] = image;
            return image;
        }
        BitmapSource Build()
        {
            BitmapSource scaled = source.PixelWidth == width && source.PixelHeight == height ? source :
                new TransformedBitmap(source, new ScaleTransform((double)width / source.PixelWidth, (double)height / source.PixelHeight));
            var copy = new WriteableBitmap(GetBgra32(scaled));
            copy.Freeze();
            return copy;
        }
    }

    internal static async Task<BitmapSource> GetFrozenSnapshotAsync(BitmapSource source)
    {
        // IsFrozen itself verifies access for mutable Freezables. Read it only
        // on the owner; frozen sources have no dispatcher and are safe to share.
        if (source.Dispatcher is not { } dispatcher || dispatcher.CheckAccess()) return Snapshot();
        return await dispatcher.InvokeAsync(Snapshot).Task.ConfigureAwait(false);

        BitmapSource Snapshot()
        {
            if (source.IsFrozen) return source;
            // Keep the caller's bitmap editable; only the worker's copy is frozen.
            var snapshot = source.CloneCurrentValue();
            snapshot.Freeze();
            return snapshot;
        }
    }

    internal static BitmapSource GetBgra32(BitmapSource source)
    {
        if (source.Format == PixelFormats.Bgra32) return source;
        return new FormatConvertedBitmap(source, PixelFormats.Bgra32, null, 0);
    }

    internal static bool TryRentBgra32Pixels(
        BitmapSource? source,
        out byte[] rented,
        out int width,
        out int height,
        out int stride,
        out int byteLen)
    {
        rented = [];
        width = 0;
        height = 0;
        stride = 0;
        byteLen = 0;
        if (source == null) return false;

        width = source.PixelWidth;
        height = source.PixelHeight;
        if (!TryComputeBgra32BufferLayout(width, height, out stride, out byteLen))
        {
            width = 0;
            height = 0;
            return false;
        }

        BitmapSource formatted = GetBgra32(source);
        rented = ArrayPool<byte>.Shared.Rent(byteLen);
        try
        {
            formatted.CopyPixels(rented, stride, 0);
            return true;
        }
        catch
        {
            ArrayPool<byte>.Shared.Return(rented);
            rented = [];
            return false;
        }
    }
}
