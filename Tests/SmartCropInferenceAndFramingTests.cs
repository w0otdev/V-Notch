using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SmartCropInferenceAndFramingTests
{
    private const BindingFlags Private = BindingFlags.NonPublic | BindingFlags.Instance;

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

    [Fact]
    public void SaliencySubjectBoundsAreCachedWithoutLoadingModel() => SharedStaTestRunner.Run(() =>
    {
        using var service = new SmartThumbnailCropService();
        var image = Image(400, 200, true);
        var salBounds = service.GetDominantSubjectBounds(image);
        Assert.True(salBounds.HasValue);
        Assert.False(Get<bool>(service, "_modelExistsChecked"));
        Assert.Equal(salBounds, service.GetDominantSubjectBounds(image));
    });

    [Theory]
    [InlineData(256, 256)]
    [InlineData(400, 200)]
    [InlineData(200, 400)]
    public void GetDominantSubjectBoundsUsesSaliencyWithoutLoadingOnnxSessionAndClearCachesReleasesState(int width, int height) => SharedStaTestRunner.Run(() =>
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
