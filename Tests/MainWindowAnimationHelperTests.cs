using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;
using Path = System.Windows.Shapes.Path;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowAnimationHelperTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.Static | BindingFlags.NonPublic;

    [Theory]
    [InlineData(false, true, false)]
    [InlineData(true, false, true)]
    [InlineData(false, false, false)]
    [InlineData(false, false, true)]
    public void ControlCenterIconsHonorIndependentVisibility(bool network, bool display, bool settingsButton) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            await using var fixture = CreateFixture();
            var window = fixture.Window;
            var settings = Field<NotchSettings>(window, "_settings");
            settings.ShowBatteryIndicator = false;
            settings.ShowNetworkIndicator = network;
            settings.ShowDisplayIndicator = display;
            settings.ShowSettingsButton = settingsButton;
            settings.ShowBatteryPercentage = false;
            settings.ControlCenterOrder = "settings,display,network,battery";
            Set(window, "_isUpdateAvailable", false);
            Invoke(window, "AnimateStatusBarReveal", true);
            Assert.Equal(network ? Visibility.Visible : Visibility.Collapsed, window.NetworkStatusButton.Visibility);
            Assert.Equal(network, window.NetworkStatusButton.IsHitTestVisible);
            Assert.Equal(display ? Visibility.Visible : Visibility.Collapsed, window.DisplayStatusButton.Visibility);
            Assert.Equal(display, window.DisplayStatusButton.IsHitTestVisible);
            Assert.Equal(settingsButton ? Visibility.Visible : Visibility.Collapsed, window.SettingsButton.Visibility);
            Assert.Equal(settingsButton, window.SettingsButton.IsHitTestVisible);
            Assert.Equal(network || display || settingsButton, window.ExpandedStatusBarHost.IsHitTestVisible);
            Assert.Equal(0, Grid.GetColumn(window.SharedSettingsHost));
            Assert.Equal(1, Grid.GetColumn(window.DisplayStatusButton));
            Assert.Equal(2, Grid.GetColumn(window.NetworkStatusButton));
            Assert.Equal(3, Grid.GetColumn(window.UpdateNotificationButton));
            Assert.Equal(4, Grid.GetColumn(window.WirelessBatteryStrip));
            Assert.Equal(5, Grid.GetColumn(window.BatteryControlsHost));
            Assert.Equal(new Thickness(3, 0, 3, 0), window.UpdateNotificationButton.Margin);
            Assert.Equal(Visibility.Collapsed, window.WirelessBatteryStrip.Visibility);
            Assert.False(window.WirelessBatteryStrip.IsHitTestVisible);
            Assert.Equal(Visibility.Collapsed, window.BatteryPercent.Visibility);
        }
        finally { AnimationConfig.SetReduceMotion(previousMotion); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ControlCenterReorderContinuesFromRenderedPositionsAndHonorsReducedMotion(bool reduced) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        bool? previousClientAnimation = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            AnimationConfig.ClientAreaAnimationOverride = true;
            await using var fixture = CreateFixture();
            var window = fixture.Window;
            var settings = Field<NotchSettings>(window, "_settings");
            settings.ControlCenterOrder = NotchSettings.DefaultControlCenterOrder;
            settings.ShowBatteryIndicator = settings.ShowNetworkIndicator = settings.ShowDisplayIndicator = settings.ShowSettingsButton = true;
            window.ShowActivated = false;
            window.Opacity = 0;
            BackgroundTestWindows.ProtectInput(window);
            window.Show();
            Field<VNotch.Controllers.NotchTransitionCoordinator>(window, "_transitionCoordinator")
                .ForceState(NotchView.Media, NotchShapeState.Expanded, "ControlCenterReorderTest");
            Invoke(window, "AnimateStatusBarReveal", true);
            window.UpdateLayout();
            Assert.True(window.StatusBar.IsVisible);
            var controls = new FrameworkElement[] { window.BatterySection, window.NetworkStatusButton, window.DisplayStatusButton, window.SharedSettingsHost };
            var offsets = new[] { window.BatteryTranslate, window.NetworkStatusTranslate, window.DisplayStatusTranslate, window.SettingsHostReorderTranslate };
            double[] Positions() => controls.Select(control => control.TranslatePoint(new Point(), window).X).ToArray();
            AnimationConfig.SetReduceMotion(reduced);
            var previous = settings.Clone();
            var before = Positions();
            settings.ControlCenterOrder = "settings,display,network,battery";
            Invoke(window, "ApplyControlCenterSettings", previous);
            if (!reduced)
            {
                AssertPositions(before, Positions());
                double initialOffset = Math.Abs(window.BatteryTranslate.X);
                Assert.True(initialOffset > 1);
                await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.BatteryTranslate.X) < initialOffset * 0.8
                    && Math.Abs(window.BatteryTranslate.X) > 0.5, "icons slide through intermediate positions", ct);
                previous = settings.Clone();
                before = Positions();
                settings.ControlCenterOrder = NotchSettings.DefaultControlCenterOrder;
                Invoke(window, "ApplyControlCenterSettings", previous);
                AssertPositions(before, Positions());
                Invoke(window, "ApplyControlCenterLayout", false);
                Assert.Contains(offsets, offset => offset.HasAnimatedProperties);
                await WpfFrameWaiter.UntilAsync(() => offsets.All(offset => !offset.HasAnimatedProperties), "reordered icons settle and release clocks", ct);
            }
            window.UpdateLayout();
            Assert.All(offsets, offset => Assert.Equal(0, offset.X));
            var final = Positions();
            Assert.True(reduced ? final[3] < final[2] && final[2] < final[1] && final[1] < final[0]
                : final[0] < final[1] && final[1] < final[2] && final[2] < final[3]);
        }
        finally
        {
            AnimationConfig.SetReduceMotion(previousMotion);
            AnimationConfig.ClientAreaAnimationOverride = previousClientAnimation;
        }
    });

    private static void AssertPositions(double[] expected, double[] actual)
    {
        for (int i = 0; i < expected.Length; i++)
            Assert.InRange(Math.Abs(expected[i] - actual[i]), 0, 0.25);
    }

    [Fact]
    public void CompactSettingsPreviewHidesStatusIconsAndClearsReorderOffsets() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        Field<VNotch.Controllers.NotchTransitionCoordinator>(window, "_transitionCoordinator")
            .ForceState(NotchView.Compact, NotchShapeState.Collapsed, "CompactControlCenterTest");
        window.StatusBar.Visibility = window.ExpandedStatusBarHost.Visibility = Visibility.Visible;
        var offsets = new[] { window.BatteryTranslate, window.NetworkStatusTranslate, window.DisplayStatusTranslate, window.SettingsHostReorderTranslate };
        foreach (var offset in offsets)
        {
            offset.X = 24;
            offset.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(24, 0, TimeSpan.FromSeconds(1)));
        }
        Invoke(window, "ApplyControlCenterSettings", Field<NotchSettings>(window, "_settings").Clone());
        Assert.Equal(Visibility.Collapsed, window.StatusBar.Visibility);
        Assert.Equal(Visibility.Collapsed, window.ExpandedStatusBarHost.Visibility);
        Assert.All(offsets, offset => Assert.Equal(0, offset.X));
        Invoke(window, "AnimateStatusBarReveal", true);
        Assert.Equal(Visibility.Visible, window.StatusBar.Visibility);
    });

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void SkipArrowsReturnToTheirOriginalPositionAndVisibilityAfterEachAnimation(bool next) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var incoming = new Path { Opacity = 0 };
        var outgoing = new Path { Opacity = 1 };
        string method = next ? "PlayNextSkipAnimation" : "PlayPrevSkipAnimation";
        for (int i = 0; i < 2; i++)
        {
            Invoke(fixture.Window, method, incoming, outgoing);
            Assert.True(outgoing.HasAnimatedProperties);
            await WpfFrameWaiter.UntilAsync(() => !outgoing.HasAnimatedProperties && !incoming.HasAnimatedProperties
                && !outgoing.RenderTransform.HasAnimatedProperties && !incoming.RenderTransform.HasAnimatedProperties,
                "skip arrow animation completes and clears its clocks", ct);
            await WpfFrameWaiter.NextAsync(ct);
            Assert.Equal(1, outgoing.Opacity);
            Assert.Equal(0, incoming.Opacity);
            Assert.Equal(0, ((TranslateTransform)outgoing.RenderTransform).X);
            Assert.Equal(0, ((TranslateTransform)incoming.RenderTransform).X);
            Assert.False(outgoing.HasAnimatedProperties);
        }
        Invoke(fixture.Window, method);
        var arrow = next ? fixture.Window.MediaPlayback.NextArrow1 : fixture.Window.MediaPlayback.PrevArrow2;
        await WpfFrameWaiter.UntilAsync(() => !arrow.HasAnimatedProperties, "media playback skip arrow animation completes", ct);
        Assert.Equal(1, arrow.Opacity);
    });

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void ModeTransitionInterpolatesGeometryAndCommitsCollapsedTarget(bool island) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        settings.EnableDynamicIslandMode = island;
        settings.DynamicIslandWidth = 240;
        settings.DynamicIslandHeight = 32;
        Set(window, "_collapsedWidth", island ? 240d : 300d);
        Set(window, "_collapsedHeight", island ? 32d : 40d);
        Set(window, "_cornerRadiusCollapsed", island ? 16d : 20d);
        Invoke(window, "AnimateModeTransition", 60);
        Assert.True(Field<bool>(window, "_isModeTransitioning"));
        await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_isModeTransitioning"), "mode transition final geometry", ct);
        Assert.Equal(island ? 240 : 300, window.NotchBorder.Width);
        Assert.Equal(island ? 32 : 40, window.NotchBorder.Height);
        Assert.Equal(island ? new CornerRadius(16) : new CornerRadius(0, 0, 20, 20), window.NotchBorder.CornerRadius);
        Assert.Equal(window.NotchBorder.CornerRadius, window.InnerClipBorder.CornerRadius);
        Assert.Equal(island ? Visibility.Collapsed : Visibility.Visible, window.LeftEar.Visibility);
        Assert.Equal(island ? Visibility.Collapsed : Visibility.Visible, window.RightEar.Visibility);
        window.ModeTransitionT = 0.5;
        Assert.Equal(270, window.NotchBorder.Width);
        Assert.Equal(36, window.NotchBorder.Height);
        Assert.Equal(new CornerRadius(8, 8, 18, 18), window.NotchBorder.CornerRadius);
        Invoke(window, "FinalizeModeTransition", island);
        Assert.Equal(island ? 240 : 300, window.NotchBorder.Width);
    });

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void CompactArtworkHoverExpandsAndRestoresGeometryAndTextMarquee(bool island) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        Field<NotchSettings>(window, "_settings").EnableDynamicIslandMode = island;
        Set(window, "_isMusicCompactMode", true);
        Set(window, "_currentMediaInfo", new MediaInfo { CurrentTrack = new string('W', 120), CurrentArtist = "Fixture artist" });
        Set(window, "_isCompactThumbnailHovered", true);
        Invoke(window, "AnimateThumbnailHover", true);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.CompactThumbnailScale.ScaleX - (island ? 1.28 : 1.5)) < 1e-6, "compact artwork hover geometry", ct);
        Assert.Equal(Visibility.Visible, window.CompactHoverInfo.Visibility);
        Assert.NotNull(window.CompactHoverInfo.OpacityMask);
        Assert.True(window.CompactTitleMarqueeTranslate.HasAnimatedProperties);
        Assert.True(window.NotchBorder.Width > Field<double>(window, "_collapsedWidth"));
        Set(window, "_currentMediaInfo", new MediaInfo { CurrentTrack = "Short" });
        Invoke(window, "UpdateCompactMarquee");
        Assert.Null(window.CompactHoverInfo.OpacityMask);
        Assert.False(window.CompactTitleMarqueeTranslate.HasAnimatedProperties);
        Set(window, "_isCompactThumbnailHovered", false);
        Invoke(window, "AnimateThumbnailHover", false);
        await WpfFrameWaiter.UntilAsync(() => window.CompactHoverInfo.Visibility == Visibility.Collapsed && Math.Abs(window.CompactThumbnailScale.ScaleX - 1) < 1e-6, "compact artwork hover exit", ct);
        Assert.Equal(Field<double>(window, "_collapsedWidth"), window.NotchBorder.Width);
        Invoke(window, "ApplyCompactTitleContainerWidth", double.NaN);
        Assert.True(double.IsFinite(window.CompactTitleScrollContainer.Width));
    });

    [Theory]
    [InlineData("PlayButtonPressAnimation")]
    [InlineData("PlayGentleButtonPressAnimation")]
    public void ButtonPressCreatesAReusableScaleAndReturnsToUnitSize(string method) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var button = new Border();
        Invoke(fixture.Window, method, button);
        var transform = Assert.IsType<ScaleTransform>(button.RenderTransform);
        await WpfFrameWaiter.UntilAsync(() => transform.ScaleX < 0.99, "button press squish", ct);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(transform.ScaleX - 1) < 1e-6 && Math.Abs(transform.ScaleY - 1) < 1e-6, "button press restored", ct);
        Assert.Equal(new Point(0.5, 0.5), button.RenderTransformOrigin);
        Invoke(fixture.Window, "MediaButton_MouseEnter", button, new System.Windows.Input.MouseEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0));
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(transform.ScaleX - 1.18) < 1e-6 && Math.Abs(transform.ScaleY - 1.18) < 1e-6, "button hover scale", ct);
        Invoke(fixture.Window, "MediaButton_MouseLeave", button, new System.Windows.Input.MouseEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0));
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(transform.ScaleX - 1) < 1e-6 && Math.Abs(transform.ScaleY - 1) < 1e-6, "button hover restored", ct);
    });

    [Fact]
    public void IconSwitchHidesThePreviousGlyphAndRestoresItsTransformForReuse() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var from = new Canvas();
        var to = new Canvas { Visibility = Visibility.Collapsed };
        Invoke(fixture.Window, "AnimateIconSwitch", from, to, TimeSpan.FromMilliseconds(100), new CubicEase());
        await WpfFrameWaiter.UntilAsync(() => from.Visibility == Visibility.Collapsed && Math.Abs(to.Opacity - 1) < 1e-6, "playback icon switched", ct);
        Assert.Equal(Visibility.Visible, to.Visibility);
        Assert.Equal(1, ((ScaleTransform)from.RenderTransform).ScaleX);
        Assert.Equal(1, ((ScaleTransform)to.RenderTransform).ScaleY);
        Assert.False(from.HasAnimatedProperties);
        Invoke(fixture.Window, "AnimateIconSwitch", to, from, TimeSpan.FromMilliseconds(100), new CubicEase());
        await WpfFrameWaiter.UntilAsync(() => to.Visibility == Visibility.Collapsed && Math.Abs(from.Opacity - 1) < 1e-6, "playback icon switch reversed", ct);
    });

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void ProgressHoverEnlargesTheBarAndTimeLabelsThenRestoresControls(bool blur) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        Field<NotchSettings>(window, "_settings").EnableBlurEffects = blur;
        window.MediaPlayback.EnableBlurEffects = blur;
        Invoke(window, "AnimateProgressBarHover", true);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.MediaPlayback.ProgressBarBg.Height - 10) < 1e-6 && Math.Abs(window.MediaPlayback.ProgressBarMainScale.ScaleX - 1.04) < 0.000001 && Math.Abs(window.MediaPlayback.MediaControls.Opacity - 0.45) < 0.000001, "progress hover targets", ct);
        Assert.Equal(5, window.MediaPlayback.ProgressBarClip.RadiusX);
        var labels = Assert.IsType<TransformGroup>(window.MediaPlayback.CurrentTimeText.RenderTransform);
        Assert.Equal(1.22, ((ScaleTransform)labels.Children[0]).ScaleX);
        Assert.Equal(3, ((TranslateTransform)labels.Children[1]).Y);
        if (blur) Assert.Equal(4, Assert.IsType<System.Windows.Media.Effects.BlurEffect>(window.MediaPlayback.MediaControls.Effect).Radius);
        else Assert.IsType<System.Windows.Media.Effects.DropShadowEffect>(window.MediaPlayback.MediaControls.Effect);
        Invoke(window, "AnimateProgressBarHover", false);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.MediaPlayback.ProgressBarBg.Height - 4) < 1e-6 && Math.Abs(window.MediaPlayback.ProgressBarMainScale.ScaleX - 1) < 1e-6 && Math.Abs(window.MediaPlayback.MediaControls.Opacity - 1) < 1e-6, "progress hover restored", ct);
        Assert.Equal(2, window.MediaPlayback.ProgressBarClip.RadiusY);
        Assert.Equal(1, ((ScaleTransform)labels.Children[0]).ScaleY);
        Assert.Equal(0, ((TranslateTransform)labels.Children[1]).Y);
        Field<NotchSettings>(window, "_settings").EnableBlurEffects = false;
        window.MediaPlayback.EnableBlurEffects = false;
        Invoke(window, "AnimateProgressBarHover", true);
        Assert.IsType<System.Windows.Media.Effects.DropShadowEffect>(window.MediaPlayback.MediaControls.Effect);
    });

    [Theory]
    [InlineData(true, true)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(false, false)]
    public void StatusRevealHonorsBatteryVisibilityAndAnimatesUpdateAndSettingsIcons(bool island, bool battery) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        settings.EnableDynamicIslandMode = island;
        settings.ShowBatteryIndicator = battery;
        Set(window, "_isUpdateAvailable", true);
        Invoke(window, "AnimateStatusBarReveal", true);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.SettingsRotate.Angle - 45) < 1e-6 && Math.Abs(window.SettingsScale.ScaleX - 1) < 1e-6, "status icons revealed", ct);
        Assert.Equal(battery ? Visibility.Visible : Visibility.Collapsed, window.BatterySection.Visibility);
        Assert.Equal(battery, window.BatterySection.IsHitTestVisible);
        Assert.Equal(battery, window.WirelessBatteryStrip.IsHitTestVisible);
        Assert.Equal(battery ? Visibility.Visible : Visibility.Collapsed, window.WirelessBatteryStrip.Visibility);
        Assert.Equal(island ? 5 : 0, window.NavIconsTranslate.Y);
        Assert.Equal(1, window.UpdateNotificationButton.Opacity);
        Assert.True(window.UpdateNotificationButton.IsHitTestVisible);
        Invoke(window, "AnimateStatusBarReveal", false);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.SettingsButton.Opacity) < 1e-6 && Math.Abs(window.NavIconsPanel.Opacity) < 1e-6 && Math.Abs(window.SettingsRotate.Angle - 20) < 1e-6 && Math.Abs(window.UpdateNotificationButton.Opacity) < 1e-6, "status icons hidden", ct);
        Assert.False(window.UpdateNotificationButton.IsHitTestVisible);
        Assert.Equal(0, window.UpdateNotificationButton.Opacity);
        Assert.Equal(-6, window.SettingsTranslate.Y);
    });

    private static GreetingAcceptanceTests.MainWindowFixture CreateFixture()
    {
        var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
            configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        fixture.Window.NotchBorder.Width = 300;
        fixture.Window.NotchBorder.Height = 40;
        return fixture;
    }
    private static T Field<T>(MainWindow window, string name)
    {
        var mediaField = typeof(Controls.MediaPlaybackView).GetField(name, Private);
        return mediaField != null ? (T)mediaField.GetValue(window.MediaPlayback)! : (T)(typeof(MainWindow).GetField(name, Private)?.GetValue(window) ?? typeof(MainWindow).GetProperty(name, Private)!.GetValue(window))!;
    }
    private static void Set(MainWindow window, string name, object value)
    {
        if (typeof(Controls.MediaPlaybackView).GetField(name, Private) is { } mediaField)
        {
            mediaField.SetValue(window.MediaPlayback, value);
            typeof(MainWindow).GetField(name, Private)?.SetValue(window, value);
        }
        else if (typeof(MainWindow).GetField(name, Private) is { } field) field.SetValue(window, value);
        else typeof(MainWindow).GetProperty(name, Private)!.SetValue(window, value);
    }
    private static void Invoke(MainWindow window, string name, params object?[] args)
    {
        var mediaMethod = typeof(Controls.MediaPlaybackView).GetMethods(Private)
            .SingleOrDefault(method => method.Name == name && method.GetParameters().Length == args.Length);
        if (mediaMethod != null) mediaMethod.Invoke(window.MediaPlayback, args);
        else typeof(MainWindow).GetMethods(Private).Single(method => method.Name == name && method.GetParameters().Length == args.Length).Invoke(window, args);
    }
}
