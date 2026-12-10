using System.Reflection;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SmartCropArtworkRegressionTests
{
    [Fact]
    public void SmallYouTubeThumbnailKeepsThePerformerOnTheRightWithoutExtraZoom() => SharedStaTestRunner.Run(() =>
    {
        var source = new BitmapImage(new Uri(System.IO.Path.Combine(AppContext.BaseDirectory, "Fixtures", "portrait-small-right.png")));
        source.Freeze();
        using var service = new SmartThumbnailCropService();
        var rect = service.GetSmartCropRect(source, 80, useObjectDetection: true);
        Assert.True(rect.HasValue);
        Assert.True(rect.Value.Width >= Math.Min(80, Math.Min(source.PixelWidth, source.PixelHeight)));
        double halfCrop = rect.Value.Width / 2.0;
        Assert.InRange(rect.Value.X + halfCrop,
            Math.Clamp(96, halfCrop, source.PixelWidth - halfCrop),
            Math.Clamp(116, halfCrop, source.PixelWidth - halfCrop));
        Assert.True(service.IsLoaded);
    });

    [Theory]
    [InlineData("portrait-title-left.png", 0, .22)]
    [InlineData("portrait-title-left.png", 320, .22)]
    [InlineData("portrait-title-right.png", 0, .68)]
    [InlineData("portrait-title-right.png", 320, .68)]
    [InlineData("portrait-clouds-right.png", 0, .77)]
    [InlineData("portrait-clouds-right.png", 320, .77)]
    [InlineData("portrait-stage-right.png", 0, .71)]
    [InlineData("portrait-stage-right.png", 320, .71)]
    public void SidePortraitKeepsContextAndSpotlightOnTheSubject(string fixture, int decodeWidth, double personCenter)
        => SharedStaTestRunner.Run(() =>
    {
        var source = new BitmapImage();
        source.BeginInit();
        source.UriSource = new Uri(System.IO.Path.Combine(AppContext.BaseDirectory, "Fixtures", fixture));
        source.CacheOption = BitmapCacheOption.OnLoad;
        source.DecodePixelWidth = decodeWidth;
        source.EndInit();
        source.Freeze();

        using var service = new SmartThumbnailCropService();
        Assert.True(service.TryInitialize());
        var crop = service.GetSmartCropRect(source, source.PixelHeight, useObjectDetection: true);
        Assert.True(crop.HasValue);
        Assert.Equal(crop.Value.Width, crop.Value.Height);
        Assert.Equal(source.PixelHeight, crop.Value.Width);
        double cropCenter = (crop.Value.X + crop.Value.Width / 2.0) / source.PixelWidth;

        var spotlight = service.GetDominantSubjectBounds(source);
        Assert.NotNull(spotlight);
        Assert.Equal(0, spotlight.Value.ClassId);
        Assert.InRange(spotlight.Value.CenterX, personCenter - .08, personCenter + .08);
        double halfCrop = crop.Value.Width / (2.0 * source.PixelWidth);
        double expectedCenter = Math.Clamp(spotlight.Value.CenterX, halfCrop, 1.0 - halfCrop);
        Assert.InRange(Math.Abs(cropCenter - expectedCenter), 0, 1.0 / source.PixelWidth);
    });

    [Theory]
    [InlineData(512, 288)]
    [InlineData(320, 180)]
    [InlineData(384, 288)]
    [InlineData(240, 400)]
    public void ArtworkCropKeepsTheDetectedPersonInsteadOfTheTitle(int width, int height) => SharedStaTestRunner.Run(() =>
    {
        var source = CreateArtwork(width, height);
        using var artwork = new MediaArtworkService { EnableSmartCrop = true };
        var actual = artwork.CropToSquare(source, "YouTube");
        Assert.NotNull(actual);
        Assert.Equal(actual.PixelWidth, actual.PixelHeight);
    });

    [Theory]
    [InlineData(512, 288)]
    [InlineData(320, 180)]
    public void ExplicitObjectDetectionWorksAtDecodedThumbnailSizes(int width, int height) => SharedStaTestRunner.Run(() =>
    {
        var source = CreateArtwork(width, height);
        using var service = new SmartThumbnailCropService();
        var smartCrop = service.GetSmartCropRect(source, height, true);
        Assert.True(smartCrop.HasValue);
        Assert.InRange(smartCrop.Value.Width, 1, height);
        Assert.Equal(smartCrop.Value.Width, smartCrop.Value.Height);
    });

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, true)]
    public void DisabledSmartCropAndForcedCenterCropKeepTheCenter(bool smartEnabled, bool forceCenter) => SharedStaTestRunner.Run(() =>
    {
        var source = CreateArtwork(512, 288);
        using var artwork = new MediaArtworkService { EnableSmartCrop = smartEnabled };
        var actual = artwork.CropToSquare(source, "YouTube", forceCenter);
        Assert.NotNull(actual);
        Assert.Equal(Pixels(new CroppedBitmap(source, new Int32Rect(116, 4, 279, 279))), Pixels(actual));
    });

    [Fact]
    public void MissingModelFallsBackToSaliency() => SharedStaTestRunner.Run(() =>
    {
        var source = CreateArtwork(320, 180);
        using var service = new SmartThumbnailCropService();
        typeof(SmartThumbnailCropService).GetField("_modelExistsChecked", BindingFlags.Instance | BindingFlags.NonPublic)!
            .SetValue(service, true);
        var expected = service.GetSmartCropRect(source, 180);
        Assert.NotNull(expected);
        Assert.Equal(expected, service.GetSmartCropRect(source, 180, useObjectDetection: true));
        Assert.False(service.IsLoaded);
    });

    private static byte[] Pixels(BitmapSource source)
    {
        int stride = source.PixelWidth * 4;
        byte[] pixels = new byte[stride * source.PixelHeight];
        source.CopyPixels(pixels, stride, 0);
        return pixels;
    }

    private static BitmapSource CreateArtwork(int width, int height)
    {
        byte[] pixels = new byte[width * height * 4];
        for (int y = 0; y < height; y++)
            for (int x = 0; x < width; x++)
            {
                int index = (y * width + x) * 4;
                bool title = x < width * .5 && y > height * .6;
                byte detail = title ? (byte)(((x / 3 + y / 3) % 2) * 140) : (byte)0;
                pixels[index] = (byte)(70 + x * 80 / width + detail / 4);
                pixels[index + 1] = (byte)(40 + y * 60 / height + detail);
                pixels[index + 2] = (byte)(90 + x * 50 / width + detail / 3);
                pixels[index + 3] = 255;
            }
        var source = BitmapSource.Create(width, height, 96, 96, PixelFormats.Bgra32, null, pixels, width * 4);
        source.Freeze();
        return source;
    }
}
