using System;
using System.Buffers;
using System.Runtime.CompilerServices;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

internal readonly record struct ArtworkFingerprint(ulong ContentHash, int PixelWidth, int PixelHeight)
{
    private sealed record Cached(ArtworkFingerprint Value);

    private static readonly ConditionalWeakTable<BitmapSource, Cached> _fingerprints = new();
    private const int SampleEdge = 64;

    public static ArtworkFingerprint Create(BitmapSource source)
    {
        ArgumentNullException.ThrowIfNull(source);
        return source.IsFrozen
            ? _fingerprints.GetValue(source, static bitmap => new Cached(Calculate(bitmap))).Value
            : Calculate(source);
    }

    internal static void SeedCache(BitmapSource source, ulong contentHash)
    {
        if (source is { IsFrozen: true } && contentHash != 0)
        {
            _fingerprints.AddOrUpdate(source, new Cached(new ArtworkFingerprint(contentHash, source.PixelWidth, source.PixelHeight)));
        }
    }

    private static ArtworkFingerprint Calculate(BitmapSource source)
    {
        ArgumentNullException.ThrowIfNull(source);

        int sourceWidth = source.PixelWidth;
        int sourceHeight = source.PixelHeight;
        if (sourceWidth <= 0 || sourceHeight <= 0)
        {
            return new ArtworkFingerprint(0, sourceWidth, sourceHeight);
        }

        BitmapSource sampled = source;
        double scale = Math.Min(1.0, (double)SampleEdge / Math.Max(sourceWidth, sourceHeight));
        if (scale < 1.0)
        {
            // Do not freeze temporary resize wrapper; freezing propagates to mutable caller sources.
            sampled = new TransformedBitmap(source, new ScaleTransform(scale, scale));
        }

        if (sampled.Format != PixelFormats.Bgra32)
        {
            // Do not freeze temporary format conversion wrapper.
            sampled = new FormatConvertedBitmap(sampled, PixelFormats.Bgra32, null, 0);
        }

        int stride = sampled.PixelWidth * 4;
        int byteCount = stride * sampled.PixelHeight;
        byte[] pixels = ArrayPool<byte>.Shared.Rent(byteCount);
        try
        {
            sampled.CopyPixels(pixels, stride, 0);
            ulong hash = ImagingNative.ComputeArtworkFingerprint(
                pixels.AsSpan(0, byteCount),
                sourceWidth,
                sourceHeight,
                sampled.PixelWidth,
                sampled.PixelHeight);
            return new ArtworkFingerprint(hash, sourceWidth, sourceHeight);
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }
}
