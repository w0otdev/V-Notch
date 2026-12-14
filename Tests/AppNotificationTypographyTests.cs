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
    [Fact]
    public void PreviewCapitalizesSentencesAndKeepsLineBreaksAndOriginalText() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("vi", greeting: false,
            configureSettings: s => { s.EnableLocalOnlyMode = true; s.ShowSystemNotifications = true; s.AutoDismissNotifications = false; },
            configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        const string body = "đã gửi. bạn nhận được chưa?\r\n• đã lưu trên GitHub\n🔔 nhắc lại\niOS 27\nhttps://example.org/aB";
        var notification = new AppNotificationInfo { AppName = "ChatGPT", Title = "tin mới", Body = body };
        window.ShowAppNotification(notification);
        Assert.Equal("Tin mới", window.AppNotificationTitleText.Text);
        Assert.Equal("Bây giờ", window.AppNotificationTimeText.Text);
        Assert.Equal("Đã gửi. Bạn nhận được chưa?\n• Đã lưu trên GitHub\n🔔 Nhắc lại\niOS 27\nhttps://example.org/aB",
            window.AppNotificationBodyText.Text);
        Assert.Equal("tin mới", notification.Title);
        Assert.Equal(body, notification.Body);

        window.ShowAppNotification(new AppNotificationInfo { AppName = "iMessage", Title = "đã nhận\nvừa xong" });
        Assert.Equal("iMessage", window.AppNotificationTitleText.Text);
        Assert.Equal("Đã nhận\nVừa xong", window.AppNotificationBodyText.Text);
    });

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

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void WrappedNotificationFitsAboveProgressAndShrinksForTheNextMessage(bool autoDismiss) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("vi", greeting: false,
            configureSettings: s => { s.EnableLocalOnlyMode = true; s.ShowSystemNotifications = true; s.AutoDismissNotifications = autoDismiss; },
            configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        const string body = "Mình là Codex, đang chạy model GPT-6.3 Astra (gpt-6.3-astra).";
        var message = string.Join("\n", Enumerable.Repeat(body, 4));
        window.ShowAppNotification(new AppNotificationInfo { AppName = "ChatGPT", Title = "Bạn là ai", Body = message });
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity == 1 &&
            !DependencyPropertyHelper.GetValueSource(window.NotchBorder, FrameworkElement.HeightProperty).IsAnimated,
            "wrapped notification reaches its full size", ct);
        var size = new Size(window.NotchBorder.Width, window.NotchBorder.Height);
        window.NotchBorder.Measure(size);
        window.NotchBorder.Arrange(new Rect(size));
        window.NotchBorder.UpdateLayout();
        Assert.Equal(message, window.AppNotificationBodyText.Text);
        var label = window.AppNotificationBodyText;
        var textBottom = label.TranslatePoint(new Point(0, label.ActualHeight), window.AppNotificationBanner).Y;
        double limit = autoDismiss
            ? window.AppNotificationProgressTrack.TranslatePoint(new Point(), window.AppNotificationBanner).Y
                - window.AppNotificationProgressTrack.Margin.Top
            : window.AppNotificationBanner.ActualHeight;
        Assert.True(textBottom <= limit + .1);
        window.ShowAppNotification(new AppNotificationInfo { AppName = "ChatGPT", Title = "Xong", Body = "Đã gửi" });
        await WpfFrameWaiter.UntilAsync(() => !DependencyPropertyHelper.GetValueSource(window.NotchBorder,
            FrameworkElement.HeightProperty).IsAnimated, "short replacement settles", ct);
        Assert.True(window.NotchBorder.Height < size.Height);
        Assert.True(window.NotchBorder.Width < size.Width);
    });

    [Theory]
    [InlineData(true, true)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(false, false)]
    public void OversizedPreviewFitsItsSummaryAndActivatesTheOriginal(bool longTitle, bool autoDismiss) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("vi", greeting: false,
            configureSettings: s => { s.EnableLocalOnlyMode = true; s.ShowSystemNotifications = true; s.AutoDismissNotifications = autoDismiss; },
            configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        var longText = string.Join(" ", Enumerable.Repeat("Nội dung thông báo dài", 100));
        var original = new AppNotificationInfo
        {
            AppName = "ChatGPT", Title = longTitle ? longText : "Bạn là ai", Body = longTitle ? "Trả lời" : longText
        };
        window.ShowAppNotification(original);
        Assert.Equal("ChatGPT", window.AppNotificationTitleText.Text);
        Assert.Equal("Bạn có thông báo mới", window.AppNotificationBodyText.Text);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity == 1 &&
            !DependencyPropertyHelper.GetValueSource(window.NotchBorder, FrameworkElement.HeightProperty).IsAnimated,
            "summary reaches its final size", ct);
        var size = new Size(window.NotchBorder.Width, window.NotchBorder.Height);
        window.NotchBorder.Measure(size);
        window.NotchBorder.Arrange(new Rect(size));
        window.NotchBorder.UpdateLayout();
        FrameworkElement lastRow = autoDismiss ? window.AppNotificationProgressTrack : window.AppNotificationTextPanel;
        var bottom = lastRow.TranslatePoint(new Point(0, lastRow.ActualHeight), window.NotchBorder).Y;
        Assert.InRange(Math.Abs(size.Height - bottom - window.AppNotificationBanner.Margin.Bottom), 0, 1);

        AppNotificationInfo? activated = null;
        window.OpenNotificationSourceAsync = item => { activated = item; return Task.FromResult(true); };
        await window.ActivateAppNotificationAsync(keyboard: true).WaitAsync(ct);
        Assert.Same(original, activated);
        window.ShowAppNotification(new AppNotificationInfo { Title = "Tin nhắn", Body = "Chào bạn" });
        Assert.Equal("Chào bạn", window.AppNotificationBodyText.Text);
    });
}
