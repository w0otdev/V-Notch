using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using VNotch.Controls;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ChangelogBlurWaveTests
{
    [Theory]
    [InlineData(280, 300)]
    [InlineData(160, 140)]
    public void ResizedCapturePreservesTheDisplayedWaveAndSurfaceBackdrop(double width, double height) => SharedStaTestRunner.Run(() =>
    {
        bool oldMotion = AnimationConfig.ReduceMotion;
        var oldSystem = AnimationConfig.ClientAreaAnimationOverride;
        var page = new Border { Background = Brushes.Red };
        var wave = new ChangelogBlurWave
        {
            Width = 220, Height = 220,
            HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top
        };
        var host = new Grid { Width = 220, Height = 220, Children = { page, wave } };
        var window = new BackgroundWindow { Content = host, SizeToContent = SizeToContent.WidthAndHeight };
        try
        {
            AnimationConfig.SetReduceMotion(false);
            AnimationConfig.ClientAreaAnimationOverride = true;
            window.Show();
            window.UpdateLayout();
            wave.Capture(host, Orientation.Vertical, true);
            page.Background = Brushes.Blue;
            var clock = (AnimationClock)typeof(ChangelogBlurWave)
                .GetField("_clock", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(wave)!;
            clock.Controller!.SeekAlignedToLastTick(TimeSpan.FromMilliseconds(175), TimeSeekOrigin.BeginTime);
            byte[] Pixels(FrameworkElement element, int w, int h)
            {
                var bitmap = new RenderTargetBitmap(w, h, 96, 96, PixelFormats.Pbgra32);
                bitmap.Render(element);
                var pixels = new byte[w * h * 4];
                bitmap.CopyPixels(pixels, w * 4, 0);
                return pixels;
            }
            var before = Pixels(host, 220, 220);
            wave.Capture(host, Orientation.Vertical, false, skipRapidRequests: false,
                snapshotSize: new Size(width, height), backdrop: Brushes.Black);
            clock = (AnimationClock)typeof(ChangelogBlurWave)
                .GetField("_clock", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(wave)!;
            clock.Controller!.SeekAlignedToLastTick(TimeSpan.Zero, TimeSeekOrigin.BeginTime);
            window.UpdateLayout();
            Assert.True(wave.IsVisible);
            Assert.Equal(new Size(width, height), wave.RenderSize);
            var after = Pixels(wave, (int)width, (int)height);
            for (int y = 10; y < Math.Min(210, height); y += 20)
                for (int x = 10; x < Math.Min(210, width); x += 20)
                    for (int channel = 0; channel < 4; channel++)
                        Assert.InRange(Math.Abs(before[(y * 220 + x) * 4 + channel]
                            - after[(y * (int)width + x) * 4 + channel]), 0, 2);
            if (width > 220 && height > 220)
            {
                int corner = (((int)height - 2) * (int)width + (int)width - 2) * 4;
                Assert.Equal(new byte[] { 0, 0, 0, 255 }, after[corner..(corner + 4)]);
            }
        }
        finally
        {
            window.Close();
            AnimationConfig.ClientAreaAnimationOverride = oldSystem;
            AnimationConfig.SetReduceMotion(oldMotion);
        }
    });

    [Theory]
    [InlineData(Orientation.Horizontal, true, 1.0)]
    [InlineData(Orientation.Horizontal, false, 1.0)]
    [InlineData(Orientation.Vertical, true, 1.0)]
    [InlineData(Orientation.Vertical, false, 1.0)]
    [InlineData(Orientation.Horizontal, true, 1.25)]
    [InlineData(Orientation.Horizontal, false, 1.25)]
    [InlineData(Orientation.Vertical, true, 1.25)]
    [InlineData(Orientation.Vertical, false, 1.25)]
    public void OnlyTheMovingBandSoftensTheOutgoingPage(Orientation axis, bool forward, double dpiScale) => SharedStaTestRunner.Run(() =>
    {
        bool oldMotion = AnimationConfig.ReduceMotion;
        var oldSystem = AnimationConfig.ClientAreaAnimationOverride;
        const int length = 280;
        var host = new Grid { Width = length, Height = length };
        var page = new Border();
        var wave = new ChangelogBlurWave();
        host.Children.Add(page);
        host.Children.Add(wave);
        var window = new BackgroundWindow { Content = host, SizeToContent = SizeToContent.WidthAndHeight };
        try
        {
            AnimationConfig.SetReduceMotion(false);
            AnimationConfig.ClientAreaAnimationOverride = true;
            var pattern = new DrawingGroup();
            using (var dc = pattern.Open())
            {
                dc.DrawRectangle(Brushes.Black, null, new Rect(0, 0, length, length));
                for (int i = 0; i < length; i += 4)
                    dc.DrawRectangle(Brushes.White, null, axis == Orientation.Horizontal
                        ? new Rect(i, 0, 2, length) : new Rect(0, i, length, 2));
            }
            page.Background = new DrawingBrush(pattern);
            window.Show();
            VisualTreeHelper.SetRootDpi(window, new DpiScale(dpiScale, dpiScale));
            window.UpdateLayout();
            wave.Capture(host, axis, forward);
            page.Background = Brushes.Blue;
            window.UpdateLayout();
            var clock = (AnimationClock)typeof(ChangelogBlurWave)
                .GetField("_clock", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(wave)!;
            clock.Controller!.SeekAlignedToLastTick(TimeSpan.FromMilliseconds(axis == Orientation.Horizontal ? 200 : 175), TimeSeekOrigin.BeginTime);
            double progress = wave.Progress;
            Assert.InRange(progress, .22, .80);
            var bitmap = new RenderTargetBitmap(length, length, 96, 96, PixelFormats.Pbgra32);
            bitmap.Render(host);
            var pixels = new byte[length * length * 4];
            bitmap.CopyPixels(pixels, length * 4, 0);
            int Red(int coord) => pixels[Pixel(coord) + 2];
            int Pixel(int coord)
            {
                int p = forward ? coord : length - 1 - coord;
                return (axis == Orientation.Horizontal ? length * (length / 2) + p : length * p + length / 2) * 4;
            }
            Assert.Equal(255, pixels[Pixel(0)]);
            Assert.Equal(0, Red(0));
            Assert.True(Math.Abs(Red(length - 1) - Red(length - 3)) > 180, "Untouched text should remain sharp.");
            int softCore = (int)Math.Round((length + 84) * progress - 84 * .54);
            for (int i = softCore - 2; i <= softCore + 2; i++)
                Assert.InRange(Red(i), 48, 210);
            wave.Capture(host, axis, !forward);
            wave.Capture(host, axis, forward);
            Assert.False(wave.IsVisible);
            wave.Capture(host, axis, !forward, skipRapidRequests: false);
            Assert.True(wave.IsVisible);
            wave.Capture(host, axis, forward, skipRapidRequests: false);
            Assert.True(wave.IsVisible);
        }
        finally
        {
            window.Close();
            AnimationConfig.ClientAreaAnimationOverride = oldSystem;
            AnimationConfig.SetReduceMotion(oldMotion);
        }
    });
}
