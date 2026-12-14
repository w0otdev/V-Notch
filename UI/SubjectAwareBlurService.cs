using System;
using System.Buffers;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

public static class SubjectAwareBlurService
{
    private const int MinDownscaleWidth = 64;
    private const int MinBgRadius = 1;
    private const int MaxBgRadius = 32;
    private const float BackgroundDarkenFactor = 0.78f;
    private const float SubjectBrightenFactor = 1.04f;

    public static async Task<BitmapSource?> GetSubjectBlurredAsync(
        BitmapSource source,
        SubjectBounds? subject,
        int downscaleWidth = 192,
        int backgroundBlurRadius = 16,
        int subjectBlurRadius = 6)
    {
        if (source == null)
        {
            return null;
        }

        if (subject is not SubjectBounds s)
        {
            return await FastBlurService.GetBlurredImageAsync(source, downscaleWidth, backgroundBlurRadius);
        }

        try
        {
            source = await ArtworkAnalysisSource.GetFrozenSnapshotAsync(source).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SUBJECT-BLUR", $"Could not prepare bitmap: {ex}");
            return null;
        }

        return await Task.Run(() => ProcessSubjectBlur(source, s, downscaleWidth, backgroundBlurRadius, subjectBlurRadius))
            .ConfigureAwait(false);
    }

    private static BitmapSource? ProcessSubjectBlur(
        BitmapSource source,
        SubjectBounds s,
        int downscaleWidth,
        int backgroundBlurRadius,
        int subjectBlurRadius)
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

        backgroundBlurRadius = Math.Clamp(backgroundBlurRadius, MinBgRadius, MaxBgRadius);
        subjectBlurRadius = Math.Clamp(subjectBlurRadius, 0, backgroundBlurRadius);
        byte[] dstPixels = ArrayPool<byte>.Shared.Rent(dstLen);
        try
        {
            ImagingNative.VnSubjectBounds nativeBounds = new()
            {
                CenterX = s.CenterX,
                CenterY = s.CenterY,
                Width = s.Width,
                Height = s.Height,
                Confidence = s.Confidence,
                ClassId = s.ClassId,
            };
            if (!ImagingNative.DownscaleSubjectBlurBgra32(
                    srcPixels.AsSpan(0, srcLen),
                    srcW,
                    srcH,
                    srcStride,
                    dstPixels.AsSpan(0, dstLen),
                    dstW,
                    dstH,
                    nativeBounds,
                    backgroundBlurRadius,
                    subjectBlurRadius,
                    BackgroundDarkenFactor,
                    SubjectBrightenFactor))
            {
                return null;
            }

            BitmapSource result = BitmapSource.Create(dstW, dstH, 96, 96, PixelFormats.Bgra32, null, dstPixels, dstStride);
            result.Freeze();
            return result;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SUBJECT-BLUR", $"Image processing failed: {ex}");
            return null;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(srcPixels);
            ArrayPool<byte>.Shared.Return(dstPixels);
        }
    }
}
