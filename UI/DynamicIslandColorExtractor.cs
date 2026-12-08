using System;
using System.Buffers;
using System.Runtime.CompilerServices;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

internal static class DynamicIslandColorExtractor
{
    public readonly record struct Palette(Color Main, Color Sub);

    public readonly record struct PaletteResult(
        Color Primary,
        Color Secondary,
        Color Accent,
        bool IsMonotone,
        bool IsFlatBg,
        Color TextOnPrimary);

    private const string LogTag = "COLOR-PICK";
    private const int DimSampleSize = 32;
    private const int PaletteSampleSize = 36;
    private static readonly Palette DefaultPalette = new(Color.FromRgb(34, 34, 34), Color.FromRgb(180, 180, 180));

    private sealed class BoxedPalette(Palette palette)
    {
        public readonly Palette Palette = palette;
    }

    private sealed class BoxedDim(double dim)
    {
        public readonly double Dim = dim;
    }

    private static readonly ConditionalWeakTable<BitmapSource, BoxedPalette> _paletteCache = new();
    private static readonly ConditionalWeakTable<BitmapSource, BoxedDim> _dimCache = new();

    internal static void ClearCache()
    {
        _paletteCache.Clear();
        _dimCache.Clear();
    }

    public static Task<Palette> PreloadDynamicIslandPaletteAsync(BitmapSource bitmap)
    {
        if (bitmap == null)
        {
            return Task.FromResult(DefaultPalette);
        }

        if (_paletteCache.TryGetValue(bitmap, out BoxedPalette? cachedBox))
        {
            return Task.FromResult(cachedBox.Palette);
        }

        if (!bitmap.CheckAccess())
        {
            return PreloadOnOwnerAsync(bitmap);
        }

        return TryFreezeBitmap(bitmap)
            ? Task.Run(() => GetDynamicIslandPalette(bitmap))
            : Task.FromResult(GetDynamicIslandPalette(bitmap));
    }

    private static async Task<Palette> PreloadOnOwnerAsync(BitmapSource bitmap)
    {
        try
        {
            var dispatcher = bitmap.Dispatcher;
            if (dispatcher == null)
            {
                return await Task.Run(() => GetDynamicIslandPalette(bitmap)).ConfigureAwait(false);
            }

            Task<Palette> pending = await dispatcher.InvokeAsync(
                () => PreloadDynamicIslandPaletteAsync(bitmap)).Task.ConfigureAwait(false);
            return await pending.ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is InvalidOperationException or OperationCanceledException)
        {
            return DefaultPalette;
        }
    }

    private static bool TryFreezeBitmap(BitmapSource bitmap)
    {
        if (!bitmap.CheckAccess())
        {
            return false;
        }

        if (bitmap.IsFrozen)
        {
            return true;
        }

        try
        {
            if (bitmap.CanFreeze)
            {
                bitmap.Freeze();
            }
        }
        catch (InvalidOperationException)
        {
            // Bitmap cannot be frozen on current thread.
        }

        return bitmap.IsFrozen;
    }

    public static Palette GetDynamicIslandPalette(BitmapSource bitmap)
    {
        if (bitmap == null || !bitmap.CheckAccess())
        {
            return DefaultPalette;
        }

        if (_paletteCache.TryGetValue(bitmap, out BoxedPalette? cachedBox))
        {
            return cachedBox.Palette;
        }

        AnalyzeAndCache(bitmap, out Palette palette, out _);
        return palette;
    }

    public static double GetAdaptiveBlurOpacity(double luminance, double brightnessBoost = 1.0) =>
        ImagingNative.GetAdaptiveBlurOpacity(luminance, brightnessBoost);

    public static double GetBrightnessDimOverlay(BitmapSource bitmap)
    {
        if (bitmap == null)
        {
            return 0;
        }

        if (_dimCache.TryGetValue(bitmap, out BoxedDim? cachedDim))
        {
            return cachedDim.Dim;
        }

        if (!bitmap.CheckAccess())
        {
            return 0;
        }

        AnalyzeAndCache(bitmap, out _, out double dim);
        return dim;
    }

    private static void AnalyzeAndCache(BitmapSource bitmap, out Palette palette, out double dim)
    {
        palette = DefaultPalette;
        dim = 0;

        if (!ArtworkAnalysisSource.TryRentBgra32Pixels(
                bitmap,
                out byte[] rented,
                out int width,
                out int height,
                out int stride,
                out int byteLen))
        {
            return;
        }

        try
        {
            if (!ImagingNative.TryAnalyzeArtworkUnified(
                    rented.AsSpan(0, byteLen),
                    width,
                    height,
                    stride,
                    out ImagingNative.VnUnifiedArtworkAnalysis res))
            {
                return;
            }

            dim = res.BrightnessDim;
            _dimCache.AddOrUpdate(bitmap, new BoxedDim(dim));
            if (bitmap.IsFrozen)
            {
                ArtworkFingerprint.SeedCache(bitmap, res.Fingerprint);
            }

            if (res.Palette.IsMonotone != 0 || res.Palette.PrimaryA == 0)
            {
                RuntimeLog.Debug(LogTag,
                    $"FALLBACK: IsMonotone={res.Palette.IsMonotone} Primary=({res.Palette.PrimaryR},{res.Palette.PrimaryG},{res.Palette.PrimaryB})");
                palette = DefaultPalette;
            }
            else
            {
                Color main = Color.FromArgb(res.Palette.PrimaryA, res.Palette.PrimaryR, res.Palette.PrimaryG, res.Palette.PrimaryB);
                Color sub = Color.FromRgb(res.ResolvedSubR, res.ResolvedSubG, res.ResolvedSubB);
                palette = new Palette(main, sub);
            }

            _paletteCache.AddOrUpdate(bitmap, new BoxedPalette(palette));
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    public static Color EnsureTextOnDarkBackground(Color color, Color background, double minRatio)
    {
        (byte r, byte g, byte b) = ImagingNative.EnsureTextOnDarkBg(
            color.R, color.G, color.B,
            background.R, background.G, background.B,
            minRatio);
        return Color.FromRgb(r, g, b);
    }
}
