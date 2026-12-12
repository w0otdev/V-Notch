using System.Reflection;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class AppNotificationMotionTests
{
    [Fact]
    public void BrowserTrackChangesSkipMusicBanner() => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        Get<NotchSettings>(window, "_settings").ShowMusicNotifications = true;
        foreach (string track in new[] { "First", "Second" })
        {
            window.ApplyMediaUpdate(new MediaInfo
            {
                SourceAppId = "chrome.exe",
                IsBrowserSession = true,
                CurrentTrack = track,
                CurrentArtist = "Artist",
                IsPlaying = true,
                IsAnyMediaPlaying = true
            });
            Assert.False(window.IsAppNotificationBannerActive);
        }
    });

    [Theory]
    [InlineData(true, false)]
    [InlineData(false, false)]
    [InlineData(true, true)]
    public void MusicChangesHonorTheirOwnNotificationSwitch(bool enabled, bool pendingMetadata) => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var settings = Get<NotchSettings>(window, "_settings");
        settings.ShowSystemNotifications = false;
        settings.ShowMusicNotifications = enabled;
        window.ApplyMediaUpdate(new MediaInfo { CurrentTrack = "First", CurrentArtist = "Artist", IsPlaying = true, IsAnyMediaPlaying = true });
        Assert.False(window.IsAppNotificationBannerActive);
        if (pendingMetadata)
        {
            window.ApplyMediaUpdate(new MediaInfo { IsMetadataPending = true, IsPlaying = true, IsAnyMediaPlaying = true });
            Assert.False(window.IsAppNotificationBannerActive);
        }
        window.ApplyMediaUpdate(new MediaInfo { CurrentTrack = "Second", CurrentArtist = "Artist", IsPlaying = true, IsAnyMediaPlaying = true });
        Assert.Equal(enabled, window.IsAppNotificationBannerActive);
        if (enabled) Assert.Equal("Second", window.AppNotificationTitleText.Text);
    });

    [Fact]
    public void ContentAppearsImmediatelyWithTheMainViewOpeningMotion() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        await Task.Delay(120, ct);
        await WpfFrameWaiter.NextAsync(ct);
        Assert.True(window.AppNotificationBanner.Opacity > .2, "The notification must reveal with the shell, without a separate waiting phase.");
        await WpfFrameWaiter.UntilAsync(() => !DependencyPropertyHelper.GetValueSource(window.NotchBorder, FrameworkElement.WidthProperty).IsAnimated,
            "notification finishes the main view geometry motion", ct);
    });

    [Fact]
    public void EntranceStartsFromTheCurrentNotchWithoutFlashingTheFinalFrame() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        double initialWidth = window.NotchBorder.Width;
        double initialHeight = window.NotchBorder.Height;
        window.ShowAppNotification(Notification());
        Assert.Equal(initialWidth, window.NotchBorder.Width);
        Assert.Equal(initialHeight, window.NotchBorder.Height);
        Assert.Equal(0, window.AppNotificationBanner.Opacity);
        Assert.True(window.AppNotificationBannerScale.ScaleX < 1);
        Assert.True(window.AppNotificationBannerTranslate.Y < 0);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity is > .2 and < .8,
            "notification reveals its content during the morph", ct);
        double widthProgress = (window.NotchBorder.Width - initialWidth) /
            (Get<double>(window, "_appNotificationBaseWidth") - initialWidth);
        double heightProgress = (window.NotchBorder.Height - initialHeight) /
            (Get<double>(window, "_appNotificationBaseHeight") - initialHeight);
        Assert.True(widthProgress > heightProgress, "The notch opens sideways ahead of the content unfolding.");
        Assert.Equal(1, window.AppNotificationAppNameText.Opacity);
        Assert.Equal(1, window.AppNotificationTitleText.Opacity);
        Assert.Equal(1, window.AppNotificationBodyText.Opacity);
        Assert.Equal(1, window.AppNotificationIconScale.ScaleX);
        Assert.Equal(0, window.AppNotificationIconRotate.Angle);
    });

    [Fact]
    public void EntranceSettlesWithoutOvershootingOrReversing() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        double targetWidth = Get<double>(window, "_appNotificationBaseWidth");
        double targetHeight = Get<double>(window, "_appNotificationBaseHeight");
        var shell = window.NotchBorder;
        var scale = window.AppNotificationBannerScale;
        var slide = window.AppNotificationBannerTranslate;
        double width = shell.Width, height = shell.Height;
        double scaleX = scale.ScaleX, scaleY = scale.ScaleY, offsetY = slide.Y;

        await WpfFrameWaiter.UntilAsync(() =>
        {
            Assert.InRange(shell.Width, width, targetWidth);
            Assert.InRange(shell.Height, height, targetHeight);
            Assert.InRange(scale.ScaleX, scaleX, 1);
            Assert.InRange(scale.ScaleY, scaleY, 1);
            Assert.InRange(slide.Y, offsetY, 0);
            width = shell.Width;
            height = shell.Height;
            scaleX = scale.ScaleX;
            scaleY = scale.ScaleY;
            offsetY = slide.Y;
            return !DependencyPropertyHelper.GetValueSource(shell, FrameworkElement.WidthProperty).IsAnimated &&
                width == targetWidth && height == targetHeight && scaleX == 1 && scaleY == 1 && offsetY == 0;
        }, "notification shell and content reach their resting bounds together", ct);
    });

    [Fact]
    public void HoverDuringEntranceKeepsTheSameSizeAndNeverFloatsTheContent() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        double width = Get<double>(window, "_appNotificationBaseWidth");
        window.AnimateAppNotificationHover(true);
        await WpfFrameWaiter.UntilAsync(() => window.NotchBorder.Width == width && window.AppNotificationBannerTranslate.Y == 0,
            "notification entrance settles at its original size", ct);
        window.AnimateAppNotificationHover(false);
        window.AnimateAppNotificationHover(true);
        await Task.Delay(350, ct);
        Assert.Equal(width, window.NotchBorder.Width);
        Assert.Equal(0, window.AppNotificationBannerTranslate.Y);
        Assert.Equal(1, window.AppNotificationBannerScale.ScaleX);
        Assert.Equal(1, window.NotchScale.ScaleX);
        Assert.Equal(1, window.AppNotificationTitleText.Opacity);
        Assert.InRange(window.AppNotificationHoverSurface.Opacity, .03, .04);
        Assert.False(window.AppNotificationHoverSurface.IsHitTestVisible);
        Assert.True(window.AppNotificationIconScale.ScaleX > 1);
        Assert.Equal(window.AppNotificationIconScale.ScaleX, window.AppNotificationIconScale.ScaleY);
        Assert.True(window.AppNotificationIconTranslate.Y < 0);
        Assert.Equal(0, window.AppNotificationTitleTranslate.Y);
        Assert.Equal(0, window.AppNotificationBodyTranslate.Y);
        Assert.Null(window.FindName("AppNotificationCloseButton"));
        Assert.Equal(Colors.White, Assert.IsType<SolidColorBrush>(window.AppNotificationHoverSurface.Background).Color);
        Assert.Equal(new Thickness(0), window.AppNotificationHoverSurface.BorderThickness);
        Assert.Null(window.AppNotificationHoverSurface.BorderBrush);
        Assert.Equal(new Thickness(0), window.HoverGlow.BorderThickness);
        Assert.Null(window.HoverGlow.BorderBrush);

        window.AnimateAppNotificationHover(false);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationHoverSurface.Opacity == 0 &&
            window.AppNotificationIconScale.ScaleX == 1 && window.AppNotificationIconTranslate.Y == 0 &&
            window.AppNotificationHoverLight.Opacity == 0,
            "notification hover feedback returns to rest", ct);
        Assert.Equal(width, window.NotchBorder.Width);
    });

    [Fact]
    public void HoverLightTracksThePointerAndClearsWhenDraggingOrDismissed() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        window.AnimateAppNotificationHover(true);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationHoverLight.Opacity > 0 &&
            !DependencyPropertyHelper.GetValueSource(window.NotchBorder, FrameworkElement.HeightProperty).IsAnimated,
            "notification hover light appears", ct);
        var size = new Size(window.NotchBorder.Width, window.NotchBorder.Height);
        window.NotchBorder.Measure(size);
        window.NotchBorder.Arrange(new Rect(size));
        window.NotchBorder.UpdateLayout();
        var light = window.AppNotificationHoverLight;
        Assert.False(light.IsHitTestVisible);
        window.UpdateAppNotificationHoverLight(new Point(light.ActualWidth * .25, light.ActualHeight * .75));
        Assert.Equal(-.25, window.AppNotificationLightOffset.X, 5);
        Assert.Equal(.25, window.AppNotificationLightOffset.Y, 5);
        window.UpdateAppNotificationHoverLight(new Point(light.ActualWidth * .75, 0));
        Assert.Equal(.25, window.AppNotificationLightOffset.X, 5);
        Assert.Equal(0, window.HoverGlow.Opacity);

        window.BeginAppNotificationInteraction(new Point(0, 0), 0);
        window.UpdateAppNotificationInteraction(new Point(28, 10), 200);
        await WpfFrameWaiter.UntilAsync(() => light.Opacity == 0 && window.AppNotificationIconTranslate.Y == 0,
            "drag takes over from hover", ct);
        Assert.False(window.EndAppNotificationInteraction(new Point(28, 10), 400));
        await WpfFrameWaiter.UntilAsync(() => light.Opacity > 0, "hover resumes after drag", ct);
        window.CancelAppNotificationBannerImmediate();
        Assert.Equal(0, light.Opacity);
        Assert.Equal(0, window.AppNotificationLightOffset.X);
        Assert.Equal(0, window.AppNotificationLightOffset.Y);
    });

    [Fact]
    public void PressAndReleaseKeepTextAtFullSizeAndRestoreTheHoveredSurface() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity == 1 &&
            window.AppNotificationBannerTranslate.Y == 0, "notification is ready to interact with", ct);
        window.AnimateAppNotificationHover(true);
        window.BeginAppNotificationInteraction(new Point(0, 0), 0);
        Assert.True(window.AppNotificationBadgePulse.HasAnimatedProperties);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationPressTranslate.Y == 1,
            "press receives a small positional response", ct);
        Assert.Equal(1, window.AppNotificationBanner.Opacity);
        Assert.Equal(1, window.AppNotificationBannerScale.ScaleX);
        Assert.True(window.AppNotificationIconScale.ScaleX < 1);
        Assert.InRange(window.AppNotificationHoverSurface.Opacity, .06, .07);
        Assert.True(window.EndAppNotificationInteraction(new Point(1, 0), 250));
        Assert.False(window.AppNotificationShellTranslate.HasAnimatedProperties);
        window.AnimateAppNotificationHover(false);
        window.AnimateAppNotificationHover(true);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationPressTranslate.Y == 0 &&
            window.AppNotificationHoverSurface.Opacity == .035, "release settles into the current hover state", ct);
        Assert.Equal(1, window.AppNotificationBannerScale.ScaleX);
        Assert.Equal(1, window.AppNotificationBanner.Opacity);
        Assert.True(window.IsAppNotificationBannerActive);
    });

    [Fact]
    public void HoverPausesAndResumesTheRemainingDismissTime() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(autoDismiss: true);
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        Assert.True(window.AppNotificationProgressReveal.ScaleX < 1);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationProgressReveal.ScaleX == 1,
            "progress fill finishes its entrance", ct);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationProgressScale.ScaleX < .98, "dismiss countdown starts", ct);
        window.AnimateAppNotificationHover(true);
        double progress = window.AppNotificationProgressScale.ScaleX;
        int remaining = Get<int>(window, "_appNotificationRemainingMs");
        Assert.Null(Get<object?>(window, "_appNotificationDismissTimer"));
        await Task.Delay(180, ct);
        Assert.Equal(progress, window.AppNotificationProgressScale.ScaleX, 5);
        Assert.True(window.AppNotificationProgressFill.Opacity < 1);
        Assert.True(window.AppNotificationProgressHover.ScaleY > 1);
        Assert.Equal(1, window.AppNotificationProgressHover.ScaleX);
        window.AnimateAppNotificationHover(false);
        Assert.NotNull(Get<object?>(window, "_appNotificationDismissTimer"));
        Assert.InRange(Get<int>(window, "_appNotificationRemainingMs"), remaining - 10, remaining);
        await Task.Delay(220, ct);
        await WpfFrameWaiter.NextAsync(ct);
        Assert.Equal(1, window.AppNotificationProgressFill.Opacity);
        Assert.True(window.AppNotificationProgressScale.ScaleX < progress - .01,
            $"progress={progress}->{window.AppNotificationProgressScale.ScaleX}; hover={Get<bool>(window, "_isAppNotificationHovered")}; remaining={Get<int>(window, "_appNotificationRemainingMs")}; timer={Get<object?>(window, "_appNotificationDismissTimer") != null}");
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationProgressHover.ScaleY == 1,
            "progress bar returns to its normal thickness", ct);
    });

    [Fact]
    public void ReplacementUnderThePointerKeepsTheHoverPoseAndPausesTheNewCountdown() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(autoDismiss: true);
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        window.AnimateAppNotificationHover(true);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationIconTranslate.Y < -1 &&
            window.AppNotificationHoverLight.Opacity > 0 && window.AppNotificationProgressHover.ScaleY > 1,
            "notification is lifting under the pointer", ct);
        double light = window.AppNotificationHoverLight.Opacity;
        double lift = window.AppNotificationIconTranslate.Y;
        double thickness = window.AppNotificationProgressHover.ScaleY;
        window.ShowAppNotification(new AppNotificationInfo { Title = "Next notification", Body = "New message" });
        Assert.Equal(light, window.AppNotificationHoverLight.Opacity, 5);
        Assert.Equal(lift, window.AppNotificationIconTranslate.Y, 5);
        Assert.Equal(thickness, window.AppNotificationProgressHover.ScaleY, 5);
        Assert.Equal(1, window.AppNotificationProgressScale.ScaleX);
        Assert.Null(Get<object?>(window, "_appNotificationDismissTimer"));
        window.AnimateAppNotificationHover(false);
        Assert.NotNull(Get<object?>(window, "_appNotificationDismissTimer"));
    });

    [Fact]
    public void ShortDragReturnsTheShellAndShadowWithoutActivatingOrDismissing() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        window.BeginAppNotificationInteraction(new Point(0, 0), 0);
        window.UpdateAppNotificationInteraction(new Point(28, 10), 200);
        Assert.True(window.AppNotificationShellTranslate.X > 0);
        Assert.True(window.AppNotificationIconRotate.Angle > 0);
        Assert.Equal(window.AppNotificationShellTranslate.X, window.AppNotificationShadowTranslate.X);
        Assert.False(window.EndAppNotificationInteraction(new Point(28, 10), 400));
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationShellTranslate.X == 0 &&
            window.AppNotificationShadowTranslate.X == 0 && window.AppNotificationBannerScale.ScaleX == 1 &&
            window.AppNotificationIconRotate.Angle == 0,
            "short notification drag springs back", ct);
        Assert.True(window.IsAppNotificationBannerActive);
        Assert.Equal(0, window.AppNotificationShellTranslate.Y);
        Assert.Equal(1, window.AppNotificationBanner.Opacity);
    });

    [Theory]
    [InlineData(100, 300)]
    [InlineData(-100, 300)]
    [InlineData(24, 20)]
    public void ALongDragOrQuickFlickDismissesTheNotification(double distance, long elapsed) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        window.BeginAppNotificationInteraction(new Point(0, 0), 0);
        window.UpdateAppNotificationInteraction(new Point(distance, 0), elapsed);
        Assert.False(window.EndAppNotificationInteraction(new Point(distance, 0), elapsed + 1));
        await WpfFrameWaiter.UntilAsync(() => !window.IsAppNotificationBannerActive, "notification swipe dismisses", ct);
        Assert.Equal(Visibility.Collapsed, window.AppNotificationBanner.Visibility);
        Assert.Equal(0, window.AppNotificationShellTranslate.X);
        Assert.Equal(0, window.AppNotificationShadowTranslate.X);
    });

    [Fact]
    public void ReplacementDuringSwipeReturnsToCenterFromTheVisibleOffset() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        window.BeginAppNotificationInteraction(new Point(0, 0), 0);
        window.UpdateAppNotificationInteraction(new Point(100, 0), 300);
        window.EndAppNotificationInteraction(new Point(100, 0), 301);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBannerTranslate.X > 1,
            "swiped content starts moving out", ct);
        double shellX = window.AppNotificationShellTranslate.X;
        double bannerX = window.AppNotificationBannerTranslate.X;
        window.ShowAppNotification(Notification());
        Assert.Equal(shellX, window.AppNotificationShellTranslate.X, 5);
        Assert.Equal(shellX, window.AppNotificationShadowTranslate.X, 5);
        Assert.Equal(bannerX, window.AppNotificationBannerTranslate.X, 5);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationShellTranslate.X == 0 &&
            window.AppNotificationBannerTranslate.X == 0, "replacement settles at the center", ct);
        Assert.True(window.IsAppNotificationBannerActive);
    });

    [Fact]
    public void ReplacementDuringExitSurvivesThePreviousCompletion() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        window.ShowAppNotification(Notification());
        window.AnimateAppNotificationHover(true);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationHoverSurface.Opacity > .02,
            "notification hover surface appears before dismissal", ct);
        window.DismissAppNotificationBanner();
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBannerTranslate.Y < -2 &&
            window.AppNotificationBanner.Opacity is > 0 and < 1,
            "outgoing banner tucks back into the notch", ct);
        double opacity = window.AppNotificationBanner.Opacity;
        double offset = window.AppNotificationBannerTranslate.Y;
        double scale = window.AppNotificationBannerScale.ScaleX;
        double width = window.NotchBorder.Width;
        window.ShowAppNotification(new AppNotificationInfo { AppName = "Second app", Title = "Latest notification", Body = "New content" });
        Assert.Equal(opacity, window.AppNotificationBanner.Opacity, 5);
        Assert.Equal(offset, window.AppNotificationBannerTranslate.Y, 5);
        Assert.Equal(scale, window.AppNotificationBannerScale.ScaleX, 5);
        Assert.Equal(width, window.NotchBorder.Width, 5);
        await WpfFrameWaiter.UntilAsync(() => window.AppNotificationBanner.Opacity == 1 && window.AppNotificationBodyText.Opacity == 1,
            "replacement notification enters", ct);
        await Task.Delay(250, ct);
        Assert.True(window.IsAppNotificationBannerActive);
        Assert.Equal("Latest notification", window.AppNotificationTitleText.Text);
        Assert.Equal(Visibility.Visible, window.AppNotificationBanner.Visibility);
        Assert.False(Get<bool>(window, "_isAppNotificationBannerExiting"));
        Assert.Equal(0, window.AppNotificationHoverSurface.Opacity);
        Assert.Equal(1, window.AppNotificationIconScale.ScaleX);
    });

    [Fact]
    public void ReducedMotionKeepsTranslationsAndScaleStillAndEscapeDismissesImmediately() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(autoDismiss: true);
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(true);
        try
        {
            var window = fixture.Window;
            window.ShowAppNotification(Notification());
            Assert.False(window.AppNotificationProgressReveal.HasAnimatedProperties);
            Assert.Equal(1, window.AppNotificationProgressReveal.ScaleX);
            window.AnimateAppNotificationHover(true);
            Assert.Equal(0, window.AppNotificationBannerTranslate.Y);
            Assert.False(window.AppNotificationBannerScale.HasAnimatedProperties);
            Assert.Equal(0, window.AppNotificationTitleTranslate.Y);
            Assert.Equal(0, window.AppNotificationIconTranslate.Y);
            Assert.Equal(1, window.AppNotificationProgressHover.ScaleY);
            Assert.Equal(0, window.AppNotificationHoverLight.Opacity);
            Assert.Equal(0, window.AppNotificationIconRotate.Angle);
            Assert.Equal(1, window.AppNotificationIconScale.ScaleX);
            window.BeginAppNotificationInteraction(new Point(0, 0), 0);
            Assert.False(window.AppNotificationBadgePulse.HasAnimatedProperties);
            Assert.Equal(0, window.AppNotificationPressTranslate.Y);
            Assert.Equal(1, window.AppNotificationIconScale.ScaleX);
            window.UpdateAppNotificationInteraction(new Point(28, 10), 200);
            Assert.Equal(0, window.AppNotificationIconRotate.Angle);
            var keyboard = new KeyEventArgs(Keyboard.PrimaryDevice, new TestPresentationSource(), 0, Key.Escape)
            { RoutedEvent = Keyboard.KeyDownEvent };
            window.AppNotificationBanner.RaiseEvent(keyboard);
            Assert.False(window.IsAppNotificationBannerActive);
            Assert.Equal(Visibility.Collapsed, window.AppNotificationBanner.Visibility);
            Assert.Equal(Visibility.Collapsed, window.AppNotificationHoverSurface.Visibility);
            Assert.Equal(0, window.AppNotificationHoverSurface.Opacity);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void ActivationUsesTheDisplayedNotificationAndKeepsAFailedClickRetryable() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var first = new AppNotificationInfo { Id = 71, AppId = "Chrome", Title = "Message" };
        var second = new AppNotificationInfo { Id = 72, AppId = "Chrome", Title = "Message" };
        var pending = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
        var activations = new List<AppNotificationInfo>();
        window.OpenNotificationSourceAsync = item =>
        {
            activations.Add(item);
            return pending.Task;
        };

        window.ShowAppNotification(first);
        Task firstClick = window.ActivateAppNotificationAsync(keyboard: true);
        Assert.Same(first, Assert.Single(activations));
        await window.ActivateAppNotificationAsync(keyboard: true);
        window.ShowAppNotification(second);
        window.ShowAppNotification(new AppNotificationInfo
        {
            Id = 70, Title = "Delayed icon", CreationTime = second.CreationTime.AddSeconds(-1)
        });
        pending.SetResult(true);
        await firstClick.WaitAsync(ct);
        Assert.True(window.IsAppNotificationBannerActive);
        Assert.Same(first, Assert.Single(activations));

        window.OpenNotificationSourceAsync = item =>
        {
            Assert.Same(second, item);
            return Task.FromResult(false);
        };
        await window.ActivateAppNotificationAsync(keyboard: true);
        Assert.True(window.IsAppNotificationBannerActive);
        window.OpenNotificationSourceAsync = item => Task.FromResult(ReferenceEquals(second, item));
        await window.ActivateAppNotificationAsync(keyboard: true);
        Assert.False(window.IsAppNotificationBannerActive);
    });

    private static AppNotificationInfo Notification() => new()
    { AppName = "Test notification app", Title = "Your download is ready", Body = "Open the application to continue." };
    private static GreetingAcceptanceTests.MainWindowFixture CreateFixture(bool autoDismiss = false) => new("en", greeting: false,
        configureSettings: settings =>
        {
            settings.EnableLocalOnlyMode = true;
            settings.ShowSystemNotifications = true;
            settings.AutoDismissNotifications = autoDismiss;
            settings.NotificationDuration = 5000;
        }, configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
    private static T Get<T>(MainWindow window, string field) => (T)typeof(MainWindow)
        .GetField(field, BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(window)!;

    private sealed class TestPresentationSource : PresentationSource
    {
        public override System.Windows.Media.Visual RootVisual { get; set; } = null!;
        public override bool IsDisposed => false;
        protected override System.Windows.Media.CompositionTarget GetCompositionTargetCore() => null!;
    }
}
