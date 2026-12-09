using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Controls;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ActionBorderHitTestTests
{
    [Fact]
    public void HitTestPaddingExtendsInputWithoutChangingLayoutOrRendering() => SharedStaTestRunner.Run(() =>
    {
        var button = new ActionBorder { Width = 26, Height = 26, Background = Brushes.Red };
        var root = new Canvas { Width = 100, Height = 100, Background = Brushes.Transparent };
        Canvas.SetLeft(button, 30);
        Canvas.SetTop(button, 30);
        root.Children.Add(button);
        var window = new BackgroundWindow { Content = root, SizeToContent = SizeToContent.WidthAndHeight };
        byte[] Pixels()
        {
            var bitmap = new RenderTargetBitmap(100, 100, 96, 96, PixelFormats.Pbgra32);
            bitmap.Render(root);
            var pixels = new byte[100 * 100 * 4];
            bitmap.CopyPixels(pixels, 100 * 4, 0);
            return pixels;
        }
        try
        {
            window.Show();
            window.UpdateLayout();
            var before = Pixels();
            Point[] paddingPoints = [new(28, 43), new(58, 43), new(43, 28), new(43, 58)];
            foreach (var point in paddingPoints) Assert.NotSame(button, root.InputHitTest(point));
            var size = button.RenderSize;
            var desiredSize = button.DesiredSize;
            var position = button.TranslatePoint(new Point(), root);
            button.HitTestPadding = new Thickness(4);
            window.UpdateLayout();
            Assert.Equal(size, button.RenderSize);
            Assert.Equal(desiredSize, button.DesiredSize);
            Assert.Equal(position, button.TranslatePoint(new Point(), root));
            Assert.Equal(before, Pixels());
            foreach (var point in paddingPoints) Assert.Same(button, root.InputHitTest(point));
            Assert.NotSame(button, root.InputHitTest(new Point(25, 43)));
            button.IsHitTestVisible = false;
            foreach (var point in paddingPoints) Assert.NotSame(button, root.InputHitTest(point));
            button.IsHitTestVisible = true;
            button.HitTestPadding = new Thickness();
            window.UpdateLayout();
            foreach (var point in paddingPoints) Assert.NotSame(button, root.InputHitTest(point));
        }
        finally { window.Close(); }
    });
}
