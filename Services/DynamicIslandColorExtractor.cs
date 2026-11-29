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

        PaletteResult result = ExtractAdvancedPalette(bitmap);
        Palette palette;
        if (result.IsMonotone || result.Primary == default)
        {
            RuntimeLog.Debug(LogTag,
                $"FALLBACK: IsMonotone={result.IsMonotone} Primary={result.Primary} (R={result.Primary.R},G={result.Primary.G},B={result.Primary.B})");
            palette = DefaultPalette;
        }
        else
        {
            RuntimeLog.Debug(LogTag,
                $"OK: Primary=({result.Primary.R},{result.Primary.G},{result.Primary.B}) Secondary=({result.Secondary.R},{result.Secondary.G},{result.Secondary.B})");
            Color main = result.Primary;
            Color sub = result.Accent != default ? result.Accent : EnsureTextOnDarkBackground(main, Colors.Black, 4.5);
            palette = new Palette(main, sub);
        }

        _paletteCache.AddOrUpdate(bitmap, new BoxedPalette(palette));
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

        try
        {
            BitmapSource formatted = ArtworkAnalysisSource.GetBgra32(bitmap);
            var scaled = new TransformedBitmap(
                formatted,
                new ScaleTransform((double)DimSampleSize / formatted.PixelWidth, (double)DimSampleSize / formatted.PixelHeight));

            int actualW = scaled.PixelWidth;
            int actualH = scaled.PixelHeight;
            int stride = actualW * 4;
            int bufLen = actualH * stride;
            byte[] pixels = ArrayPool<byte>.Shared.Rent(bufLen);
            try
            {
                scaled.CopyPixels(pixels, stride, 0);
                double result = ImagingNative.ComputeBrightnessDim(pixels.AsSpan(0, bufLen), actualW * actualH);
                _dimCache.AddOrUpdate(bitmap, new BoxedDim(result));
                return result;
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(pixels);
            }
        }
        catch
        {
            return 0;
        }
    }

    private static PaletteResult ExtractAdvancedPalette(BitmapSource bitmap, int analysisSize = PaletteSampleSize)
    {
        PaletteResult fallback = new(Color.FromRgb(30, 30, 30), default, default, true, false, Colors.White);
        if (bitmap == null)
        {
            return fallback;
        }

        try
        {
            BitmapSource small = ArtworkAnalysisSource.GetSample(bitmap, analysisSize, analysisSize);
            int width = small.PixelWidth;
            int height = small.PixelHeight;
            if (width <= 4 || height <= 4)
            {
                return fallback;
            }

            int stride = width * 4;
            int bufLen = height * stride;
            byte[] pixels = ArrayPool<byte>.Shared.Rent(bufLen);
            try
            {
                small.CopyPixels(pixels, stride, 0);
                ImagingNative.VnPaletteResult nRes = ImagingNative.ExtractPalette(pixels.AsSpan(0, bufLen), width, height, stride);
                if (nRes.IsMonotone != 0)
                {
                    return fallback;
                }

                Color primary = Color.FromArgb(nRes.PrimaryA, nRes.PrimaryR, nRes.PrimaryG, nRes.PrimaryB);
                Color secondary = nRes.SecondaryA != 0
                    ? Color.FromArgb(nRes.SecondaryA, nRes.SecondaryR, nRes.SecondaryG, nRes.SecondaryB)
                    : default;
                Color textOnPrimary = Color.FromArgb(nRes.TextA, nRes.TextR, nRes.TextG, nRes.TextB);
                Color accent = nRes.AccentA != 0
                    ? Color.FromArgb(nRes.AccentA, nRes.AccentR, nRes.AccentG, nRes.AccentB)
                    : secondary;
                return new PaletteResult(primary, secondary, accent, false, nRes.IsFlatBg != 0, textOnPrimary);
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(pixels);
            }
        }
        catch
        {
            return fallback;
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
