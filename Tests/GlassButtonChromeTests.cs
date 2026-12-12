using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Controls;
using Xunit;

namespace VNotch.Tests;

public sealed class GlassButtonChromeTests
{
    [Theory]
    [InlineData(120, 40)]
    [InlineData(32, 32)]
    public void ButtonSurfaceHasPillCornersAndOverheadLighting(int width, int height) => SharedStaTestRunner.Run(() =>
    {
        var button = new GlassButtonChrome { IsGlassEnabled = true, Background = new SolidColorBrush(Color.FromRgb(38, 38, 38)) };
        var bitmap = Render(button, width, height);

        Assert.Equal(0, Pixel(bitmap, 0, 0).A);
        Assert.Equal(255, Pixel(bitmap, width / 2, height / 2).A);
        Assert.True(Pixel(bitmap, width / 2, 1).R > Pixel(bitmap, width / 2, height - 2).R);
        Assert.Equal(255, Pixel(bitmap, height / 2, 1).A);
    });

    [Fact]
    public void ActionButtonsKeepAccentFillAndUpdateTheirShapeOnResize() => SharedStaTestRunner.Run(() =>
    {
        var button = new GlassButtonChrome { IsGlassEnabled = true, Background = Brushes.ForestGreen };
        var initial = Render(button, 120, 40);
        var center = Pixel(initial, 60, 20);
        Assert.True(center.G > center.R);
        Assert.True(center.G > center.B);

        var resized = Render(button, 80, 60);
        Assert.Equal(0, Pixel(resized, 1, 1).A);
        Assert.Equal(255, Pixel(resized, 30, 1).A);
    });

    [Fact]
    public void PaleAccentKeepsSubtleShadingWithoutChangingItsHue() => SharedStaTestRunner.Run(() =>
    {
        var button = new GlassButtonChrome
        {
            IsGlassEnabled = true,
            Background = new SolidColorBrush(Color.FromRgb(156, 190, 169))
        };
        var bitmap = Render(button, 180, 46);
        var top = Pixel(bitmap, 90, 4);
        var bottom = Pixel(bitmap, 90, 41);
        Assert.InRange(top.G - bottom.G, 1, 12);
        Assert.True(top.G > top.B && top.B > top.R);
        Assert.True(bottom.G > bottom.B && bottom.B > bottom.R);
    });

    [Fact]
    public void HoverOverlayUsesTheSamePillSilhouette() => SharedStaTestRunner.Run(() =>
    {
        var overlay = new GlassContourBorder
        {
            PowerFactor = 2,
            CornerRadius = GlassButtonChrome.PillCornerRadius,
            Background = Brushes.White
        };
        var bitmap = Render(overlay, 160, 40);
        Assert.Equal(0, Pixel(bitmap, 0, 0).A);
        Assert.Equal(255, Pixel(bitmap, 20, 1).A);
        Assert.Equal(255, Pixel(bitmap, 140, 1).A);
    });

    [Fact]
    public void StatusIconsAndUnstyledChromeKeepTheirOriginalSurface() => SharedStaTestRunner.Run(() =>
    {
        var statusIcon = new ActionBorder { Background = Brushes.Transparent };
        Assert.Equal(0, Pixel(Render(statusIcon, 26, 26), 13, 13).A);

        var surface = new GlassButtonChrome { CornerRadius = new CornerRadius(0), Background = Brushes.Black };
        var bitmap = Render(surface, 120, 40);
        Assert.Equal(Colors.Black, Pixel(bitmap, 0, 0));
        Assert.Equal(Colors.Black, Pixel(bitmap, 60, 1));
    });

    private static RenderTargetBitmap Render(FrameworkElement element, int width, int height)
    {
        element.Measure(new Size(width, height));
        element.Arrange(new Rect(0, 0, width, height));
        element.UpdateLayout();
        var bitmap = new RenderTargetBitmap(width, height, 96, 96, PixelFormats.Pbgra32);
        bitmap.Render(element);
        return bitmap;
    }

    private static Color Pixel(BitmapSource bitmap, int x, int y)
    {
        byte[] pixel = new byte[4];
        bitmap.CopyPixels(new Int32Rect(x, y, 1, 1), pixel, 4, 0);
        return Color.FromArgb(pixel[3], pixel[2], pixel[1], pixel[0]);
    }
}
