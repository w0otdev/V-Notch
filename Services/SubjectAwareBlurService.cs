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
        try
        {
            int width = Math.Max(MinDownscaleWidth, downscaleWidth);
            int height = Math.Max(1, (int)(source.PixelHeight * ((double)width / source.PixelWidth)));
            backgroundBlurRadius = Math.Clamp(backgroundBlurRadius, MinBgRadius, MaxBgRadius);
            subjectBlurRadius = Math.Clamp(subjectBlurRadius, 0, backgroundBlurRadius);

            BitmapSource formatted = ArtworkAnalysisSource.GetBgra32(source);
            var small = new TransformedBitmap(
                formatted,
                new ScaleTransform((double)width / formatted.PixelWidth, (double)height / formatted.PixelHeight));

            int actualW = small.PixelWidth;
            int actualH = small.PixelHeight;
            int stride = actualW * 4;
            int bufLen = actualH * stride;

            byte[] background = ArrayPool<byte>.Shared.Rent(bufLen);
            byte[] subjectLayer = ArrayPool<byte>.Shared.Rent(bufLen);
            byte[] tmp = ArrayPool<byte>.Shared.Rent(bufLen);
            try
            {
                small.CopyPixels(background, stride, 0);
                ImagingNative.VnSubjectBounds nativeBounds = new()
                {
                    CenterX = s.CenterX,
                    CenterY = s.CenterY,
                    Width = s.Width,
                    Height = s.Height,
                    Confidence = s.Confidence,
                    ClassId = s.ClassId,
                };
                _ = ImagingNative.SubjectBlurBgra32(
                    background.AsSpan(0, bufLen),
                    subjectLayer.AsSpan(0, bufLen),
                    tmp.AsSpan(0, bufLen),
                    actualW,
                    actualH,
                    stride,
                    nativeBounds,
                    backgroundBlurRadius,
                    subjectBlurRadius,
                    BackgroundDarkenFactor,
                    SubjectBrightenFactor);

                var wb = new WriteableBitmap(actualW, actualH, 96, 96, PixelFormats.Bgra32, null);
                wb.WritePixels(new Int32Rect(0, 0, actualW, actualH), background, stride, 0);
                wb.Freeze();
                return wb;
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(background);
                ArrayPool<byte>.Shared.Return(subjectLayer);
                ArrayPool<byte>.Shared.Return(tmp);
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SUBJECT-BLUR", $"Image processing failed: {ex}");
            return null;
        }
    }
}
