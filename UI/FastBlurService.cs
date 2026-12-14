using System;
using System.Buffers;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

public static class FastBlurService
{
    private const int MinDownscaleWidth = 64;
    private const int MinBlurRadius = 1;
    private const int MaxBlurRadius = 20;
    private const int BlurPasses = 3;
    private const float DarkenFactor = 0.96f;

    public static async Task<BitmapSource?> GetBlurredImageAsync(
        BitmapSource source,
        int downscaleWidth = 128,
        int blurRadius = 8)
    {
        if (source == null)
        {
            return null;
        }

        try
        {
            source = await ArtworkAnalysisSource.GetFrozenSnapshotAsync(source).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("FAST-BLUR", $"Could not prepare bitmap: {ex}");
            return null;
        }

        int clampedRadius = Math.Clamp(blurRadius, MinBlurRadius, MaxBlurRadius);
        return await Task.Run(() => ProcessFastBlur(source, downscaleWidth, clampedRadius)).ConfigureAwait(false);
    }

    private static BitmapSource? ProcessFastBlur(BitmapSource source, int downscaleWidth, int blurRadius)
    {
        if (!ArtworkAnalysisSource.TryRentBgra32Pixels(
                source,
                out byte[] srcPixels,
                out int srcW,
                out int srcH,
                out int srcStride,
                out int srcLen))
        {
            return null;
        }

        int dstW = Math.Max(MinDownscaleWidth, downscaleWidth);
        double scaledHeight = srcH * ((double)dstW / srcW);
        if (!double.IsFinite(scaledHeight) || scaledHeight > int.MaxValue)
        {
            ArrayPool<byte>.Shared.Return(srcPixels);
            return null;
        }

        int dstH = Math.Max(1, (int)scaledHeight);
        if (!ArtworkAnalysisSource.TryComputeBgra32BufferLayout(dstW, dstH, out int dstStride, out int dstLen))
        {
            ArrayPool<byte>.Shared.Return(srcPixels);
            return null;
        }

        byte[] dstPixels = ArrayPool<byte>.Shared.Rent(dstLen);
        try
        {
            if (!ImagingNative.DownscaleFastBlurBgra32(
                    srcPixels.AsSpan(0, srcLen),
                    srcW,
                    srcH,
                    srcStride,
                    dstPixels.AsSpan(0, dstLen),
                    dstW,
                    dstH,
                    blurRadius,
                    BlurPasses,
                    DarkenFactor))
            {
                return null;
            }

            BitmapSource result = BitmapSource.Create(dstW, dstH, 96, 96, PixelFormats.Bgra32, null, dstPixels, dstStride);
            result.Freeze();
            return result;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("FAST-BLUR", $"Image processing failed: {ex}");
            return null;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(srcPixels);
            ArrayPool<byte>.Shared.Return(dstPixels);
        }
    }
}
