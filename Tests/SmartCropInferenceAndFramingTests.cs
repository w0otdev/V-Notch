using System.Buffers;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Services;
using Xunit;
using Detection = VNotch.Services.SmartThumbnailCropService.Detection;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed partial class SmartCropInferenceAndFramingTests
{
    private const BindingFlags Private = BindingFlags.NonPublic | BindingFlags.Instance;

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnCropRect
    {
        public int X, Y, Width, Height;
        public readonly Int32Rect ToRect() => new(X, Y, Width, Height);
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSubjectBounds
    {
        public float CenterX, CenterY, Width, Height, Confidence;
        public int ClassId;
        public readonly SubjectBounds ToSubjectBounds() => new(CenterX, CenterY, Width, Height, Confidence, ClassId);
    }

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_smartcrop_preprocess_bgra32(
        ReadOnlySpan<byte> pixels, int length, int width, int height, int stride,
        Span<float> tensor, int capacity, out float scale);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_smartcrop_try_detect_text_crop_rect(
        ReadOnlySpan<byte> pixels, int w, int h, int stride,
        int imgWidth, int imgHeight, int cropSize,
        out VnCropRect outRect, out byte outFound);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_smartcrop_get_portrait_crop_rect(
        Detection* face, int width, int height, out VnCropRect outRect);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_smartcrop_find_best_subject_bounds(
        Detection* detections, int count, int imgWidth, int imgHeight,
        out VnSubjectBounds outBounds, out byte outFound);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_smartcrop_partition_hybrid_candidates(
        Detection* src, int srcCount,
        Detection* outCandidates, int cap,
        out int outPersonCount, out int outObjectCount, out int outKeptCount, out byte outIsPersonMode);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_smartcrop_get_single_person_crop_rect(
        Detection* person, int imgWidth, int imgHeight, int targetSize, out VnCropRect outRect);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_smartcrop_get_group_person_crop_rect(
        Detection* persons, int count, int imgWidth, int imgHeight, int targetSize, out VnCropRect outRect);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_smartcrop_get_best_object_crop_rect(
        Detection* objects, int count, int imgWidth, int imgHeight, int targetSize, out VnCropRect outRect);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_smartcrop_compute_saliency_crop_rect(
        ReadOnlySpan<byte> pixels, int w, int h, int stride,
        int imgWidth, int imgHeight, int targetSize, out VnCropRect outRect);

    [Fact]
    public unsafe void PortraitFramingLeavesHairAndUpperTorsoSpace()
    {
        var face = new Detection { X1 = 1160, Y1 = 211, X2 = 1443, Y2 = 656 };
        Assert.Equal(0, vn_smartcrop_get_portrait_crop_rect(&face, 2080, 1121, out var crop));

        Assert.True(crop.Y < 62); // Top of the hair in the reported portrait.
        Assert.True(crop.Y + crop.Height > 900); // Include shoulders and upper torso.
        Assert.True(crop.X > 800); // Leave the title artwork outside the frame.
        Assert.True(crop.X + crop.Width > 1650); // Preserve the back of the hair.
        Assert.Equal(crop.Width, crop.Height);
    }

    [Theory]
    [InlineData(0, 0, 100, 120)]
    [InlineData(500, 180, 600, 300)]
    public unsafe void PortraitFramingStaysInsideImage(float x1, float y1, float x2, float y2)
    {
        var face = new Detection { X1 = x1, Y1 = y1, X2 = x2, Y2 = y2 };
        Assert.Equal(0, vn_smartcrop_get_portrait_crop_rect(&face, 600, 300, out var crop));

        Assert.InRange(crop.X, 0, 600 - crop.Width);
        Assert.InRange(crop.Y, 0, 300 - crop.Height);
        Assert.Equal(crop.Width, crop.Height);
    }

    [Fact]
    public void BundledModelRunsOfflineAndReusesInferenceUntilItsIdleSessionIsReleased() => SharedStaTestRunner.Run(() =>
    {
        using var service = new SmartThumbnailCropService();
        Assert.True(service.TryInitialize());
        var image = new BitmapImage(new Uri(Path.Combine(AppContext.BaseDirectory, "Fixtures", "white-mat-artwork.png")));
        image.Freeze();
        var first = service.GetSmartCropRect(image, 256, useObjectDetection: true);
        Assert.True(first.HasValue);
        AssertCrop(first.Value, image.PixelWidth, image.PixelHeight);
        var engine = Get<object>(service, "_engine");
        Assert.NotNull(engine);
        Assert.Equal(first, service.GetSmartCropRect(image, 256, useObjectDetection: true));
        Assert.Same(engine, Get<object>(service, "_engine"));
        _ = service.GetDominantSubjectBounds(image);
        Assert.Same(engine, Get<object>(service, "_engine"));
        service.Unload();
        Assert.Equal(first, service.GetSmartCropRect(image, 256, useObjectDetection: true));
        service.Dispose();
        Assert.False(service.TryInitialize());
        Assert.Null(service.GetDominantSubjectBounds(image));
        Assert.Null(service.GetSmartCropRect(image, 256, true));
    });

    [Theory]
    [InlineData(0, .31f)]
    [InlineData(16, .5f)]
    [InlineData(41, .5f)]
    public unsafe void CachedDetectionsProduceNormalizedSubjectBoundsWithoutAnotherInference(int classId, float expectedY) => SharedStaTestRunner.Run(() =>
    {
        Detection[] detections =
        [
            new() { X1 = 100, Y1 = 50, X2 = 300, Y2 = 150, Confidence = .9f, ClassId = classId },
            new() { X1 = 10, Y1 = 10, X2 = 10, Y2 = 10, Confidence = .99f, ClassId = classId }
        ];
        fixed (Detection* pDet = detections)
        {
            Assert.Equal(0, vn_smartcrop_find_best_subject_bounds(pDet, detections.Length, 400, 200, out var bounds, out byte found));
            Assert.Equal((byte)1, found);
            var expected = new SubjectBounds(.5f, expectedY, .5f, .5f, .9f, classId);
            Assert.Equal(expected, bounds.ToSubjectBounds());
        }

        using var service = new SmartThumbnailCropService();
        var image = Image(400, 200, true);
        var salBounds = service.GetDominantSubjectBounds(image);
        Assert.True(salBounds.HasValue);
        Assert.False(Get<bool>(service, "_modelExistsChecked"));
        Assert.Equal(salBounds, service.GetDominantSubjectBounds(image));
    });

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(3)]
    public void HybridFramingPreservesPortraitGroupsObjectsAndTextWithinTheImage(int scenario) => SharedStaTestRunner.Run(() =>
    {
        var image = Image(400, 200, scenario == 3);
        Detection[] detections = scenario switch
        {
            0 => [new() { X1 = 130, Y1 = 20, X2 = 230, Y2 = 185, Confidence = .9f, ClassId = 0 }, new() { X1 = 350, Y1 = 40, X2 = 390, Y2 = 100, Confidence = .1f, ClassId = 0 }],
            1 => [new() { X1 = 100, Y1 = 20, X2 = 160, Y2 = 180, Confidence = .9f, ClassId = 0 }, new() { X1 = 200, Y1 = 20, X2 = 260, Y2 = 180, Confidence = .85f, ClassId = 0 }],
            2 => [new() { X1 = 160, Y1 = 40, X2 = 240, Y2 = 160, Confidence = .9f, ClassId = 16 }, new() { X1 = 350, Y1 = 10, X2 = 390, Y2 = 50, Confidence = .4f, ClassId = 41 }],
            _ => []
        };
        Int32Rect crop = EvaluateHybridCrop(detections, image, 400, 200, 160);
        AssertCrop(crop, 400, 200);
        Assert.InRange(200, crop.X, crop.X + crop.Width);
        if (scenario == 0) Assert.True(crop.Y <= 20);
    });

    private static unsafe Int32Rect EvaluateHybridCrop(Detection[] detections, BitmapSource source, int imgWidth, int imgHeight, int targetSize)
    {
        int bufLen = Math.Max(1, detections.Length);
        Detection* buffer = stackalloc Detection[bufLen];
        int objectCount;
        int keptCount;
        byte isPersonMode;
        fixed (Detection* pSrc = detections)
        {
            Assert.Equal(0, vn_smartcrop_partition_hybrid_candidates(
                pSrc, detections.Length, buffer, bufLen,
                out _, out objectCount, out keptCount, out isPersonMode));
        }

        if (isPersonMode != 0)
        {
            if (keptCount == 1)
            {
                Assert.Equal(0, vn_smartcrop_get_single_person_crop_rect(buffer, imgWidth, imgHeight, targetSize, out var singleRect));
                return singleRect.ToRect();
            }

            Assert.Equal(0, vn_smartcrop_get_group_person_crop_rect(buffer, keptCount, imgWidth, imgHeight, targetSize, out var groupRect));
            return groupRect.ToRect();
        }

        if (objectCount > 0)
        {
            Assert.Equal(0, vn_smartcrop_get_best_object_crop_rect(buffer, keptCount, imgWidth, imgHeight, targetSize, out var objRect));
            return objRect.ToRect();
        }

        Assert.True(ArtworkFrameDetector.RentDownscaledPixels(source, out byte[]? pixels, out int w, out int h, out int stride, 128.0));
        try
        {
            ReadOnlySpan<byte> span = pixels.AsSpan(0, h * stride);
            if (vn_smartcrop_try_detect_text_crop_rect(span, w, h, stride, imgWidth, imgHeight, Math.Min(targetSize, Math.Min(imgWidth, imgHeight)), out var textRect, out byte found) == 0 && found != 0)
            {
                return textRect.ToRect();
            }

            Assert.Equal(0, vn_smartcrop_compute_saliency_crop_rect(span, w, h, stride, imgWidth, imgHeight, targetSize, out var salRect));
            return salRect.ToRect();
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels!);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void TextAnalysisDistinguishesFlatArtworkFromDenseContrastingEdges(bool edges) => SharedStaTestRunner.Run(() =>
    {
        var image = Image(256, 128, edges);
        Assert.True(ArtworkFrameDetector.RentDownscaledPixels(image, out byte[]? pixels, out int w, out int h, out int stride, 128.0));
        try
        {
            Assert.Equal(0, vn_smartcrop_try_detect_text_crop_rect(pixels.AsSpan(0, h * stride), w, h, stride, 256, 128, 128, out var rect, out byte found));
            Int32Rect? crop = found != 0 ? rect.ToRect() : null;
            Assert.Equal(edges, crop.HasValue);
            if (crop.HasValue) AssertCrop(crop.Value, 256, 128);
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels!);
        }
    });

    [Theory]
    [InlineData(400, 200)]
    [InlineData(200, 400)]
    public void ModelInputKeepsBgrValuesAndUses114ForLetterboxedPixels(int width, int height) => SharedStaTestRunner.Run(() =>
    {
        var image = Image(width, height, false);
        int stride = width * 4;
        byte[] pixels = new byte[height * stride];
        image.CopyPixels(pixels, stride, 0);

        const int plane = 416 * 416;
        float[] tensor = new float[3 * plane];
        Assert.Equal(0, vn_smartcrop_preprocess_bgra32(pixels, pixels.Length, width, height, stride, tensor, tensor.Length, out float scale));
        Assert.Equal(416f / Math.Max(width, height), scale, 5);
        Assert.Equal(30, tensor[0]);
        Assert.Equal(20, tensor[plane]);
        Assert.Equal(10, tensor[2 * plane]);
        Assert.Equal(114, tensor[plane - 1]);
        Assert.Equal(114, tensor[2 * plane - 1]);
        Assert.Equal(114, tensor[3 * plane - 1]);
    });

    [Theory]
    [InlineData(256, 256)]
    [InlineData(400, 200)]
    [InlineData(200, 400)]
    public void GetDominantSubjectBoundsUsesCpp26SaliencyWithoutLoadingOnnxSessionAndClearCachesReleasesState(int width, int height) => SharedStaTestRunner.Run(() =>
    {
        using var service = new SmartThumbnailCropService();
        var textured = Image(width, height, true);
        var flat = Image(width, height, false);

        var bounds = service.GetDominantSubjectBounds(textured);
        Assert.NotNull(bounds);
        Assert.InRange(bounds.Value.CenterX, 0f, 1f);
        Assert.InRange(bounds.Value.CenterY, 0f, 1f);
        Assert.InRange(bounds.Value.Width, 0.08, 0.92);
        Assert.InRange(bounds.Value.Height, 0.08, 0.92);
        Assert.InRange(bounds.Value.Confidence, 0f, 1f);
        Assert.Equal(bounds, service.GetDominantSubjectBounds(textured));
        Assert.Null(service.GetDominantSubjectBounds(flat));
        Assert.Null(service.GetDominantSubjectBounds(Image(63, 256, true)));
        Assert.False(Get<bool>(service, "_modelExistsChecked"));

        service.ClearCaches();

        Assert.Equal(bounds, service.GetDominantSubjectBounds(textured));
        Assert.False(Get<bool>(service, "_modelExistsChecked"));
    });

    private static BitmapImage Image(int width, int height, bool edges)
    {
        byte[] pixels = new byte[width * height * 3];
        for (int y = 0; y < height; y++) for (int x = 0; x < width; x++)
        {
            int index = (y * width + x) * 3;
            byte value = (byte)((x / 4 + y / 4) % 2 == 0 ? 255 : 0);
            pixels[index] = edges ? value : (byte)10;
            pixels[index + 1] = edges ? value : (byte)20;
            pixels[index + 2] = edges ? value : (byte)30;
        }
        var source = BitmapSource.Create(width, height, 96, 96, PixelFormats.Rgb24, null, pixels, width * 3);
        using var stream = new MemoryStream();
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(source));
        encoder.Save(stream);
        stream.Position = 0;
        var image = new BitmapImage();
        image.BeginInit(); image.CacheOption = BitmapCacheOption.OnLoad; image.StreamSource = stream; image.EndInit(); image.Freeze();
        return image;
    }
    private static void AssertCrop(Int32Rect crop, int width, int height)
    {
        Assert.True(crop.Width > 0);
        Assert.Equal(crop.Width, crop.Height);
        Assert.InRange(crop.X, 0, width - crop.Width);
        Assert.InRange(crop.Y, 0, height - crop.Height);
    }
    private static T Get<T>(SmartThumbnailCropService service, string name) => (T)typeof(SmartThumbnailCropService).GetField(name, Private)!.GetValue(service)!;
}
