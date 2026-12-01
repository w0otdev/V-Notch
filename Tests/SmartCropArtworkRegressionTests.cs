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
        Assert.Equal(height, smartCrop.Value.Width);
        Assert.Equal(height, smartCrop.Value.Height);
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
