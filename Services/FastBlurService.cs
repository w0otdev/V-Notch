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
    private const int BlurPasses = 2;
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
        try
        {
            int width = Math.Max(MinDownscaleWidth, downscaleWidth);
            int height = Math.Max(1, (int)(source.PixelHeight * ((double)width / source.PixelWidth)));
            BitmapSource formattedBitmap = ArtworkAnalysisSource.GetBgra32(source);
            var smallBitmap = new TransformedBitmap(
                formattedBitmap,
                new ScaleTransform((double)width / formattedBitmap.PixelWidth, (double)height / formattedBitmap.PixelHeight));

            int actualW = smallBitmap.PixelWidth;
            int actualH = smallBitmap.PixelHeight;
            int stride = actualW * 4;
            int bufferSize = actualH * stride;
            byte[] pixels = ArrayPool<byte>.Shared.Rent(bufferSize);
            byte[] target = ArrayPool<byte>.Shared.Rent(bufferSize);
            try
            {
                smallBitmap.CopyPixels(pixels, stride, 0);
                _ = ImagingNative.FastBlurBgra32(
                    pixels.AsSpan(0, bufferSize),
                    target.AsSpan(0, bufferSize),
                    actualW,
                    actualH,
                    blurRadius,
                    BlurPasses,
                    DarkenFactor);

                var writeableBitmap = new WriteableBitmap(actualW, actualH, 96, 96, PixelFormats.Bgra32, null);
                writeableBitmap.WritePixels(new Int32Rect(0, 0, actualW, actualH), pixels, stride, 0);
                writeableBitmap.Freeze();
                return writeableBitmap;
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(pixels);
                ArrayPool<byte>.Shared.Return(target);
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("FAST-BLUR", $"Image processing failed: {ex}");
            return null;
        }
    }
}
