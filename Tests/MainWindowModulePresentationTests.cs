using System.Reflection;
using System.Windows;
using System.Windows.Media;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowModulePresentationTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PrivacyDotTracksActivitySuppressesDuringNotificationsAndRestoresItsPosition(bool island) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        settings.EnablePrivacyIndicators = true;
        settings.EnableDynamicIslandMode = island;
        foreach (var state in new[] { PrivacyIndicatorState.Empty with { MicrophoneInUse = true }, PrivacyIndicatorState.Empty with { CameraInUse = true },
            PrivacyIndicatorState.Empty with { ScreenRecordingActive = true }, PrivacyIndicatorState.Empty with { LocationInUse = true } })
        {
            Invoke(window, "UpdatePrivacyIndicators", state);
            Assert.Equal(Visibility.Visible, window.PrivacyIndicatorPanel.Visibility);
            var expected = MainWindow.GetPrivacyDotColor(state);
            await WpfFrameWaiter.UntilAsync(() => window.PrivacyDotBrush.Color.R == expected.R && window.PrivacyDotBrush.Color.G == expected.G && window.PrivacyDotBrush.Color.B == expected.B, "privacy dot color", ct);
            Assert.True(window.PrivacyDot.HasAnimatedProperties);
        }
        Set(window, "_isMusicCompactMode", true);
        Invoke(window, "UpdatePrivacyDotPosition", true);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.PrivacyIndicatorPanel.Margin.Right - 34) < 1e-6, "privacy dot follows compact music", ct);
        Set(window, "_isVolumeIndicatorActive", true);
        Invoke(window, "SyncPrivacyDotVisibilityForCurrentView");
        Assert.Equal(Visibility.Collapsed, window.PrivacyIndicatorPanel.Visibility);
        Assert.False(window.PrivacyDot.HasAnimatedProperties);
        Set(window, "_isVolumeIndicatorActive", false);
        Invoke(window, "SyncPrivacyDotVisibilityForCurrentView");
        Assert.Equal(Visibility.Visible, window.PrivacyIndicatorPanel.Visibility);
        Invoke(window, "UpdatePrivacyIndicators", PrivacyIndicatorState.Empty);
        await WpfFrameWaiter.UntilAsync(() => window.PrivacyIndicatorPanel.Visibility == Visibility.Collapsed, "privacy activity ended", ct);
        Assert.Equal(Visibility.Collapsed, window.PrivacyDot.Visibility);
        settings.EnablePrivacyIndicators = false;
        Invoke(window, "PrivacyModule_StateChanged", null, PrivacyIndicatorState.Empty with { MicrophoneInUse = true });
        await WpfFrameWaiter.NextAsync(ct);
        Assert.False(Field<bool>(window, "_privacyIndicatorsVisible"));
    });

    [Fact]
    public void OwnCameraPreviewDoesNotProduceAFalsePrivacyCameraNotification() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = CreateFixture();
        var window = fixture.Window;
        Field<NotchSettings>(window, "_settings").EnablePrivacyIndicators = true;
        var camera = Field<WebcamCaptureController>(window, "_camera");
        camera.SetTestActiveOverride(true);
        Invoke(window, "UpdatePrivacyIndicators", PrivacyIndicatorState.Empty with { CameraInUse = true, CameraConsumers = new[] { "V-Notch" } });
        Assert.False(Field<PrivacyIndicatorState>(window, "_lastPrivacyState").CameraInUse);
        Assert.Empty(Field<PrivacyIndicatorState>(window, "_lastPrivacyState").CameraConsumers);
        Assert.False(Field<bool>(window, "_privacyIndicatorsVisible"));
        Invoke(window, "UpdatePrivacyIndicators", PrivacyIndicatorState.Empty with { CameraInUse = true, MicrophoneInUse = true });
        Assert.Equal(MainWindow.GetPrivacyDotColor(PrivacyIndicatorState.Empty with { MicrophoneInUse = true }), window.PrivacyDotBrush.Color);
        Invoke(window, "StopCameraPreviewForViewExit", false);
    });

    [Theory]
    [InlineData(true, BluetoothDeviceType.Headphones)]
    [InlineData(false, BluetoothDeviceType.Headphones)]
    [InlineData(true, BluetoothDeviceType.Speaker)]
    [InlineData(false, BluetoothDeviceType.Keyboard)]
    [InlineData(true, BluetoothDeviceType.Mouse)]
    [InlineData(false, BluetoothDeviceType.GameController)]
    [InlineData(true, BluetoothDeviceType.Phone)]
    [InlineData(false, BluetoothDeviceType.Unknown)]
    public void BluetoothEventsShowDeviceStatusAndDismissOrCancelWithoutLeavingAStalePill(bool connected, BluetoothDeviceType type) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var device = new BluetoothDeviceInfo { Id = "fixture-device", Name = "Fixture audio device", DeviceType = type };
        Invoke(window, connected ? "BluetoothModule_DeviceConnected" : "BluetoothModule_DeviceDisconnected", null, device);
        await WpfFrameWaiter.UntilAsync(() => Field<bool>(window, "_isBluetoothNotificationVisible"), "bluetooth notification entered", ct);
        var grid = connected ? window.BluetoothNotification : window.BluetoothDisconnectNotification;
        Assert.Equal(Visibility.Visible, grid.Visibility);
        Assert.Equal(device.Name, connected ? window.BluetoothDeviceName.Text : window.BluetoothDisconnectDeviceName.Text);
        Assert.Equal(Loc.Get(connected ? "bluetooth.connected" : "bluetooth.disconnected"), connected ? window.BluetoothStatusText.Text : window.BluetoothDisconnectStatusText.Text);
        Assert.NotNull(connected ? window.BluetoothIcon.Data : window.BluetoothDisconnectIcon.Data);
        Invoke(window, "BluetoothController_DismissRequested");
        await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_isBluetoothNotificationVisible"), "bluetooth notification dismissed", ct);
        Assert.Equal(Visibility.Collapsed, grid.Visibility);
        Assert.Equal(0, Field<int>(window, "_bluetoothNotificationToken"));
        Invoke(window, "BluetoothController_ShowRequested", device, !connected);
        await WpfFrameWaiter.UntilAsync(() => Field<bool>(window, "_isBluetoothNotificationVisible"), "replacement bluetooth notification", ct);
        Invoke(window, "CancelBluetoothNotificationImmediate");
        Assert.Equal(Visibility.Collapsed, window.BluetoothNotification.Visibility);
        Assert.Equal(Visibility.Collapsed, window.BluetoothDisconnectNotification.Visibility);
        Assert.False(Field<bool>(window, "_isBluetoothNotificationVisible"));
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void WeatherRevealStopsSkeletonAndHandlesUnavailableState(bool reducedMotion) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            await using var fixture = CreateFixture();
            var window = fixture.Window;
            var widget = window.WeatherWidgetView;
            widget.ApplySettings(true);
            Assert.Equal(Visibility.Visible, widget.WeatherWidgetSkeleton.Visibility);
            var weather = new WeatherInfo { City = "Bangkok", Temperature = 31, High = 35, Low = 26, WeatherCode = 3, IsDay = true };
            widget.Present(weather);
            await WpfFrameWaiter.UntilAsync(() => Math.Abs(widget.WeatherActualContent.Opacity - 1) < 1e-6 && Math.Abs(widget.WeatherWidgetTranslate.Y) < 1e-6, "weather content revealed", ct);
            Assert.Equal("Bangkok", widget.WeatherLocationText.Text);
            Assert.Equal("31°", widget.WeatherTempText.Text);
            Assert.Equal(WeatherConditionFormatter.Format(3), widget.WeatherConditionText.Text);
            Assert.Equal(Visibility.Collapsed, widget.WeatherWidgetSkeleton.Visibility);
            Assert.False(widget.WeatherWidgetSkeleton.HasAnimatedProperties);
            widget.Present(new WeatherInfo { Temperature = 30, High = 35, Low = 25, WeatherCode = 0 });
            Assert.Equal("—", widget.WeatherLocationText.Text);
            widget.Present(null);
            Assert.Equal(Loc.Get("weather.unavailable"), widget.WeatherLocationText.Text);
            widget.ApplySettings(false);
            widget.Present(null);
            Assert.Equal(Loc.Get("weather.disabled"), widget.WeatherLocationText.Text);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void IdleWidgetsShareWeatherAndYieldToCompactFeedback(bool island) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture();
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        settings.EnableDynamicIslandMode = island;
        settings.IdleWidget = "both";
        settings.NotchFillColor = "#F4F4F4";
        settings.EnableNotchBorder = true;
        settings.NotchBorderColor = "#225588";
        window.ShowActivated = false;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() => window.IdleClock.IsVisible && window.IdleClock.Text.Length > 0,
            "compact clock visible", ct);
        Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(window.IdleClock.Foreground).Color);
        Assert.Equal(Color.FromRgb(244, 244, 244), Assert.IsType<SolidColorBrush>(window.NotchBackground.Background).Color);
        Assert.True(window.NotchColorBorder.IsVisible);
        Assert.True(System.Windows.Controls.Panel.GetZIndex(window.NotchBorder) >
            System.Windows.Controls.Panel.GetZIndex(window.RightEar));
        Assert.Equal(Colors.Transparent, Assert.IsType<SolidColorBrush>(window.ExpandedContent.Background).Color);
        window.ExpandedContent.Visibility = Visibility.Visible;
        window.ExpandedContent.Opacity = 0.5;
        Assert.Same(window.Resources["NotchGradient"], window.NotchBackground.Background);
        window.ExpandedContent.Visibility = Visibility.Collapsed;
        window.ExpandedContent.Opacity = 0;
        Assert.Same(window.Resources["IdleNotchFill"], window.NotchBackground.Background);
        Assert.Equal(Color.FromRgb(34, 85, 136), Assert.IsType<SolidColorBrush>(window.NotchColorBorder.BorderBrush).Color);
        Assert.False(window.IdleTemperature.IsVisible);
        window.WeatherWidgetView.ApplySettings(true);
        window.WeatherWidgetView.Present(new WeatherInfo { Temperature = -4, WeatherCode = 71 });
        await WpfFrameWaiter.UntilAsync(() => window.IdleTemperature.IsVisible && window.IdleTemperature.Text == "-4°",
            "compact forecast visible", ct);
        Assert.Equal(WeatherConditionFormatter.Icon(71, false), window.IdleWeatherIcon.Text);

        window.CollapsedContent.Visibility = Visibility.Collapsed;
        Assert.False(window.IdleClock.IsVisible);
        Assert.False(window.IdleTemperature.IsVisible);
        window.CollapsedContent.Visibility = Visibility.Visible;
        Assert.True(window.IdleTemperature.IsVisible);
        window.WeatherWidgetView.ApplySettings(false);
        Assert.False(window.IdleTemperature.IsVisible);
        Assert.True(window.IdleClock.IsVisible);

        settings.IdleShowSeconds = true;
        settings.IdleShowDate = true;
        settings.IdleOpacity = 65;
        Invoke(window, "ApplyNotchAppearance");
        Assert.Equal(0.65, window.IdleWidgets.Opacity, 6);
        var parts = window.IdleClock.Text.Split("  ", StringSplitOptions.None);
        Assert.Equal(2, parts.Length);
        Assert.Equal(DateTime.Now.ToString("HH:mm:ss").Length, parts[0].Length);
        Assert.Equal(DateTime.Now.ToString("d"), parts[1]);

        settings.IdleHoverOnly = true;
        Invoke(window, "ApplyNotchAppearance");
        await WpfFrameWaiter.UntilAsync(() => window.IdleClock.IsVisible == window.NotchWrapper.IsMouseOver,
            "compact clock follows notch hover", ct);

        settings.IdleWidget = "none";
        settings.EnableNotchBorder = false;
        Invoke(window, "ApplyNotchAppearance");
        Assert.False(window.IdleClock.IsVisible);
        Assert.False(window.IdleWeather.IsVisible);
        Assert.False(window.NotchColorBorder.IsVisible);
    });

    [Fact]
    public void ClockStylesAreExclusiveWithoutOpeningCamera() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = CreateFixture();
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        foreach (string style in new[] { "digital", "wordclock", "analog", "unknown" })
        {
            settings.ClockPageStyle = style;
            window.ApplyClockPageStyle();
            Assert.Equal(style == "digital" ? Visibility.Visible : Visibility.Collapsed, window.ClockViewDigitalClock.Visibility);
            Assert.Equal(style == "wordclock" ? Visibility.Visible : Visibility.Collapsed, window.ClockViewWordClock.Visibility);
            Assert.Equal(style is "analog" or "unknown" ? Visibility.Visible : Visibility.Collapsed, window.ClockViewClock.Visibility);
        }
        Assert.False(Field<WebcamCaptureController>(window, "_camera").IsLifecycleActive);
    });

    private static GreetingAcceptanceTests.MainWindowFixture CreateFixture() => new("en", greeting: false,
        configureSettings: settings => { settings.EnableLocalOnlyMode = true; },
        configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
    private static T Field<T>(MainWindow window, string name) => (T)typeof(MainWindow).GetField(name, Private)!.GetValue(window)!;
    private static void Set(MainWindow window, string name, object value) => typeof(MainWindow).GetField(name, Private)!.SetValue(window, value);
    private static void Invoke(MainWindow window, string name, params object?[] args) => typeof(MainWindow).GetMethod(name, Private)!.Invoke(window, args);
}
