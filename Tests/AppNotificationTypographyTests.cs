using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class AppNotificationTypographyTests
{
    [Theory]
    [InlineData(96)]
    [InlineData(120)]
    [InlineData(144)]
    [InlineData(192)]
    public void NotificationReservesTheFullHeightOfVietnameseTextAndDescenders(int dpi) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("vi", greeting: false,
            configureSettings: settings =>
            {
                settings.EnableLocalOnlyMode = true;
                settings.ShowSystemNotifications = true;
                settings.AutoDismissNotifications = false;
            }, configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        window.ShowAppNotification(new AppNotificationInfo
        {
            AppName = "Ứng dụng ChatGPT", Title = "Cải thiện ảnh: Đặng Thị Quỳnh đã gửi một yêu cầu mới và đang chờ phản hồi",
            Body = "Người phụ trách đang phản hồi.\nỨng dụng đã xử lý xong ảnh.\nHãy kiểm tra kết quả gypq."
        });
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity == 1 &&
            !System.Windows.DependencyPropertyHelper.GetValueSource(window.NotchBorder, FrameworkElement.HeightProperty).IsAnimated,
            "notification text layout settles", ct);
        var size = new Size(window.NotchBorder.Width, window.NotchBorder.Height);
        window.NotchBorder.Measure(size);
        window.NotchBorder.Arrange(new Rect(size));
        window.NotchBorder.UpdateLayout();
        var contentBounds = window.AppNotificationContent.TransformToAncestor(window.NotchBorder)
            .TransformBounds(new Rect(window.AppNotificationContent.RenderSize));
        double bottomInset = window.NotchBorder.ActualHeight - contentBounds.Bottom;
        Assert.InRange(contentBounds.Top, 10, 14);
        Assert.InRange(Math.Abs(contentBounds.Top - bottomInset), 0, 1);
        Assert.Equal(Visibility.Collapsed, window.AppNotificationProgressTrack.Visibility);
        Assert.Equal(Visibility.Visible, window.AppNotificationTitleText.Visibility);
        Assert.Equal(Visibility.Visible, window.AppNotificationBodyText.Visibility);
        foreach (var label in new[] { window.AppNotificationAppNameText, window.AppNotificationTitleText, window.AppNotificationBodyText }
                     .Where(label => label.Visibility == Visibility.Visible))
        {
            Assert.Equal(FontWeights.Bold, label.FontWeight);
            Assert.Contains("SF Pro Display", label.FontFamily.Source);
            var reference = new TextBlock
            {
                Text = label.Text, FontFamily = label.FontFamily, FontSize = label.FontSize,
                FontWeight = label.FontWeight, FontStyle = label.FontStyle, FontStretch = label.FontStretch,
                TextWrapping = TextWrapping.Wrap, Padding = label.Padding,
                LineHeight = label.LineHeight, LineStackingStrategy = label.LineStackingStrategy,
                Foreground = label.Foreground
            };
            TextOptions.SetTextFormattingMode(reference, TextOptions.GetTextFormattingMode(label));
            TextOptions.SetTextHintingMode(reference, TextOptions.GetTextHintingMode(label));
            reference.Measure(new Size(label.ActualWidth, double.PositiveInfinity));
            Assert.True(label.ActualHeight >= reference.DesiredSize.Height - .1,
                $"{label.Name}: {label.ActualHeight:F2} DIP allocated, but complete glyphs need {reference.DesiredSize.Height:F2} DIP.");
            var rect = label.TransformToAncestor(window.AppNotificationBanner).TransformBounds(new Rect(label.RenderSize));
            Assert.True(rect.Bottom <= window.AppNotificationBanner.ActualHeight + .1, $"{label.Name} extends below its notification.");
            reference.Arrange(new Rect(0, 0, label.ActualWidth, label.ActualHeight));
            reference.UpdateLayout();
            var bitmap = new RenderTargetBitmap((int)Math.Ceiling(label.ActualWidth * dpi / 96),
                (int)Math.Ceiling(label.ActualHeight * dpi / 96), dpi, dpi, PixelFormats.Pbgra32);
            bitmap.Render(reference);
            int stride = bitmap.PixelWidth * 4;
            byte[] pixels = new byte[stride * bitmap.PixelHeight];
            bitmap.CopyPixels(pixels, stride, 0);
            Assert.Contains(pixels.Where((_, index) => index % 4 == 3), alpha => alpha > 8);
            for (int x = 0; x < bitmap.PixelWidth; x++)
                Assert.True(pixels[(bitmap.PixelHeight - 1) * stride + x * 4 + 3] <= 8,
                    $"{label.Name} has glyph ink touching its bottom crop at {dpi} DPI.");
        }
    });

    [Fact]
    public void OversizedTextCanScrollToTheEndAndReplacementStartsAtTheTop() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("vi", greeting: false,
            configureSettings: s => { s.EnableLocalOnlyMode = true; s.ShowSystemNotifications = true; s.AutoDismissNotifications = false; },
            configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        var longText = string.Join("\n", Enumerable.Repeat("Nội dung thông báo dài", 100));
        window.ShowAppNotification(new AppNotificationInfo { Title = "Thông báo đầu", Body = longText });
        var scroll = window.AppNotificationTextScroll;
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity == 1 && scroll.ScrollableHeight > 0,
            "long notification has a scrollable viewport", ct);
        scroll.ScrollToBottom();
        await WpfFrameWaiter.UntilAsync(() => scroll.VerticalOffset > 0 && scroll.VerticalOffset == scroll.ScrollableHeight,
            "last notification line is reachable", ct);
        window.ShowAppNotification(new AppNotificationInfo { Title = "Thông báo mới", Body = longText });
        await WpfFrameWaiter.UntilAsync(() => scroll.VerticalOffset == 0, "replacement starts at its title", ct);
    });
}
