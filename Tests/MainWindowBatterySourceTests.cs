using System.Reflection;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowBatterySourceTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Fact]
    public void ClickingInlineBatteryTextCanPrepareControlCenterDragging() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false);
        var window = fixture.Window;
        window.SetDebugViewLock(true);
        window.ShowActivated = false;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() =>
            (bool)typeof(MainWindow).GetField("_isStartupLayoutReady", Private)!.GetValue(window)!,
            "notch startup before inline click", ct);
        window.SetDebugViewState("MediaExpanded");
        await WpfFrameWaiter.UntilAsync(() => window.BatteryControlsHost.IsVisible &&
            !(bool)typeof(MainWindow).GetProperty("_isAnimating", Private)!.GetValue(window)!,
            "control center ready for an inline click", ct);
        var original = window.BatterySection.Child;
        try
        {
            var run = new System.Windows.Documents.Run("72%");
            var text = new TextBlock(run);
            window.BatterySection.Child = text;
            text.UpdateLayout();
            var click = new System.Windows.Input.MouseButtonEventArgs(
                System.Windows.Input.Mouse.PrimaryDevice, Environment.TickCount, System.Windows.Input.MouseButton.Left)
            {
                RoutedEvent = UIElement.PreviewMouseLeftButtonDownEvent,
                Source = run
            };
            Assert.True((bool)typeof(MainWindow).GetProperty("_isExpanded", Private)!.GetValue(window)!);
            Assert.False((bool)typeof(MainWindow).GetProperty("_isMusicExpanded", Private)!.GetValue(window)!);
            Assert.Same(run, click.OriginalSource);
            typeof(MainWindow).GetMethod("ControlCenter_PreviewMouseLeftButtonDown", Private)!.Invoke(window, [window.StatusBar, click]);
            Assert.Same(window.BatteryControlsHost,
                typeof(MainWindow).GetField("_controlCenterDragItem", Private)!.GetValue(window));
        }
        finally
        {
            window.BatterySection.Child = original;
            typeof(MainWindow).GetMethod("EndControlCenterDrag", Private)!.Invoke(window, [false]);
        }
    });

    [Fact]
    public void BatteryControlsGroupDevicesToTheLeftOfTheSystemBattery() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        window.SetDebugViewLock(true);
        window.ShowActivated = false;
        window.Show();
        var startupReady = typeof(MainWindow).GetField("_isStartupLayoutReady", Private)!;
        await WpfFrameWaiter.UntilAsync(() => (bool)startupReady.GetValue(window)!, "notch startup", ct);
        window.SetDebugViewState("MediaExpanded");
        await WpfFrameWaiter.UntilAsync(() => window.BatterySection.IsVisible && window.BatterySection.IsHitTestVisible,
            "battery control visible", ct);
        var popupField = typeof(MainWindow).GetField("_batteryPopup", Private)!;
        var timer = Assert.IsType<DispatcherTimer>(typeof(MainWindow).GetField("_wirelessBatteryTimer", Private)!.GetValue(window));
        Assert.True(timer.IsEnabled);
        typeof(MainWindow).GetMethod("BatteryModule_BatteryUpdated", Private)!.Invoke(window,
            [null, new BatteryInfo { Percentage = 100, IsPluggedIn = true }]);

        window.BatterySection.InvokeAction();
        var popup = Assert.IsType<Popup>(popupField.GetValue(window));
        Assert.True(popup.IsOpen);
        Assert.Same(window.BatterySection, popup.PlacementTarget);
        var menu = Assert.IsType<ItemsControl>(typeof(MainWindow).GetField("_statusMenuContent", Private)!.GetValue(window));
        Assert.Equal(Loc.Get("settings.batteryDevice.system"), AutomationProperties.GetName(menu));
        var systemSummary = Assert.IsType<TextBlock>(menu.Items[0]);
        Assert.Contains("100%", systemSummary.Text);
        Assert.Contains(Loc.Get("battery.menu.ac"), systemSummary.Text);
        Assert.DoesNotContain(Loc.Get("battery.fullyCharged"), systemSummary.Text);

        var windowsPlans = PowerPlanNative.ReadPlans();
        Assert.NotEmpty(windowsPlans);
        await WpfFrameWaiter.UntilAsync(() => menu.Items.OfType<ScrollViewer>().Any(), "Windows power plans", ct);
        var planList = Assert.IsType<ItemsControl>(Assert.Single(menu.Items.OfType<ScrollViewer>()).Content);
        Assert.Equal(windowsPlans.Select(plan => plan.Name), planList.Items.OfType<MenuItem>().Select(item => item.Header as string));
        Guid? active = PowerPlanNative.ReadActive();
        Assert.Equal(Assert.Single(windowsPlans, plan => plan.Id == active).Name,
            Assert.Single(planList.Items.OfType<MenuItem>(), item => item.IsChecked).Header);
        await WpfFrameWaiter.UntilAsync(() => menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface
            && surface.Opacity >= 0.999, "battery menu entrance settled", ct);
        await WpfFrameWaiter.NextAsync(ct);
        menu.UpdateLayout();
        SaveBatteryMenuPreview(window.BatteryControlsHost, menu, "system-battery-menu.png");

        window.BatterySection.InvokeAction();
        Assert.False(popup.IsOpen);
        Assert.Null(popupField.GetValue(window));

        typeof(MainWindow).GetMethod("SetWirelessBatteryPolling", Private)!.Invoke(window, [false]);
        var readings = typeof(MainWindow).GetField("_wirelessReadings", Private)!;
        var render = typeof(MainWindow).GetMethod("RenderWirelessBatteryStrip", Private)!;
        readings.SetValue(window, new WirelessBatteryReading[]
        {
            new("Test keyboard", BluetoothDeviceType.Keyboard, 72, null, false, false, null),
            new("Test mouse", BluetoothDeviceType.Mouse, 51, null, true, false, null)
        });
        render.Invoke(window, [false]);
        var button = Assert.IsType<ActionBorder>(Assert.Single(window.WirelessBatteryStrip.Children.Cast<object>()));
        Assert.Equal(Loc.Get("battery.wireless.title"), AutomationProperties.GetName(button));
        var glyph = Assert.IsType<Viewbox>(button.Child);
        foreach (var control in new[] { button, window.BatterySection, window.NetworkStatusButton,
            window.DisplayStatusButton, window.SettingsButton, window.UpdateNotificationButton })
        {
            var child = Assert.IsAssignableFrom<FrameworkElement>(control.Child);
            Assert.Equal(0.45, child.Opacity);
            control.RaiseEvent(new System.Windows.Input.MouseEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0)
                { RoutedEvent = UIElement.MouseEnterEvent });
            Assert.Equal(1d, child.GetAnimationBaseValue(UIElement.OpacityProperty));
            control.RaiseEvent(new System.Windows.Input.MouseEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0)
                { RoutedEvent = UIElement.MouseLeaveEvent });
            Assert.Equal(0.45, child.GetAnimationBaseValue(UIElement.OpacityProperty));
        }
        var glyphCanvas = Assert.IsType<Canvas>(glyph.Child);
        var path = Assert.IsType<System.Windows.Shapes.Path>(Assert.Single(glyphCanvas.Children.Cast<object>()));
        Assert.Null(path.Fill);
        Assert.Same(UiPalette.PrimaryBrush, path.Stroke);
        var networkView = Assert.IsType<Viewbox>(window.NetworkStatusButton.Child);
        double referenceStroke = window.NetworkEthernetPath.StrokeThickness * networkView.Width / window.NetworkEthernetGlyph.Width;
        Assert.Equal(referenceStroke, path.StrokeThickness * glyph.Width / glyphCanvas.Width, 6);
        var displayView = Assert.IsType<Viewbox>(window.DisplayStatusButton.Child);
        var displayCanvas = Assert.IsType<Canvas>(displayView.Child);
        var displayPath = Assert.IsType<System.Windows.Shapes.Path>(Assert.Single(displayCanvas.Children.Cast<object>()));
        foreach (var icon in new[] { window.NetworkEthernetPath, displayPath })
        {
            Assert.Same(UiPalette.PrimaryBrush, icon.Fill);
            Assert.Equal(1, icon.Opacity);
            Assert.Null(icon.Stroke);
            Assert.True(icon.Data.FillContains(new Point(12, 12)));
        }
        Assert.Same(window.StatusBar, window.WirelessBatteryStrip.Parent);
        Assert.Same(window.BatterySection, Assert.Single(window.BatteryControlsHost.Children.Cast<object>()));
        window.UpdateLayout();
        Assert.True(button.TranslatePoint(new Point(), window.StatusBar).X < window.BatterySection.TranslatePoint(new Point(), window.StatusBar).X);
        button.InvokeAction();
        var devicePopup = Assert.IsType<Popup>(popupField.GetValue(window));
        Assert.Same(button, devicePopup.PlacementTarget);
        var deviceMenu = Assert.IsType<ItemsControl>(typeof(MainWindow).GetField("_statusMenuContent", Private)!.GetValue(window));
        Assert.Equal("Bluetooth", AutomationProperties.GetName(deviceMenu));
        Assert.IsType<ScrollViewer>(deviceMenu.Items[0]);
        Assert.Contains(deviceMenu.Items.OfType<MenuItem>(), item => Equals(item.Header, Loc.Get("battery.wireless.bluetoothSettings")));
        var deviceScroll = Assert.Single(deviceMenu.Items.OfType<ScrollViewer>());
        var deviceRows = Assert.IsType<StackPanel>(deviceScroll.Content);
        Assert.Equal(2, deviceRows.Children.Count);
        var keyboardRow = Assert.IsType<Border>(deviceRows.Children[0]);
        var mouseRow = Assert.IsType<Border>(deviceRows.Children[1]);
        var mouseContent = Assert.IsType<DockPanel>(mouseRow.Child);
        Assert.Contains("Test keyboard", AutomationProperties.GetName(keyboardRow));
        Assert.Contains((0.72).ToString("P0", Loc.GetCulture()), AutomationProperties.GetName(keyboardRow));
        Assert.Contains("Test mouse", AutomationProperties.GetName(mouseRow));
        Assert.Contains(Loc.Get("battery.charging"), AutomationProperties.GetName(mouseRow));
        Assert.Equal("Test mouse", Assert.IsType<TextBlock>(mouseContent.Children[2]).Text);
        deviceMenu.UpdateLayout();
        var mouseGlyph = Assert.IsType<Viewbox>(Assert.IsType<Border>(mouseContent.Children[1]).Child);
        var mousePercent = Assert.IsType<TextBlock>(mouseContent.Children[0]);
        double glyphCenter = mouseGlyph.TranslatePoint(new Point(0, mouseGlyph.ActualHeight / 2), mouseRow).Y;
        double textCenter = mousePercent.TranslatePoint(new Point(0, mousePercent.ActualHeight / 2), mouseRow).Y;
        Assert.InRange(Math.Abs(glyphCenter - textCenter), 0, 1);
        SaveBatteryMenuPreview(window.BatteryControlsHost, deviceMenu);

        readings.SetValue(window, new WirelessBatteryReading[]
        {
            new("ATK wireless mouse", BluetoothDeviceType.Mouse, null, null, false, true, null)
        });
        render.Invoke(window, [true]);
        Assert.True(devicePopup.IsOpen);
        var sleepingMouse = Assert.IsType<Border>(Assert.Single(deviceRows.Children.Cast<object>()));
        Assert.Contains("—", AutomationProperties.GetName(sleepingMouse));
        Assert.Contains(Loc.Get("battery.wireless.asleep"), AutomationProperties.GetName(sleepingMouse));
        Assert.Equal(0.45, button.Child.GetAnimationBaseValue(UIElement.OpacityProperty));

        readings.SetValue(window, Enumerable.Range(1, 30)
            .Select(number => new WirelessBatteryReading($"Speaker {number}", BluetoothDeviceType.Speaker, 68, null, false, false, null))
            .ToArray());
        render.Invoke(window, [true]);
        Assert.True(devicePopup.IsOpen);
        Assert.Equal(30, deviceRows.Children.Count);
        Assert.Equal(230, deviceScroll.MaxHeight);
        Assert.Equal(ScrollBarVisibility.Auto, deviceScroll.VerticalScrollBarVisibility);
        Assert.Single(window.WirelessBatteryStrip.Children.Cast<object>());
        Assert.Equal(0.45, button.Child.GetAnimationBaseValue(UIElement.OpacityProperty));

        readings.SetValue(window, Array.Empty<WirelessBatteryReading>());
        render.Invoke(window, [true]);
        Assert.Equal(Loc.Get("battery.wireless.empty"), Assert.IsType<TextBlock>(Assert.Single(deviceRows.Children.Cast<object>())).Text);
        button.InvokeAction();
        Assert.False(devicePopup.IsOpen);
    });

    private static void SaveBatteryMenuPreview(FrameworkElement strip, FrameworkElement menu, string fileName = "wireless-battery-menu.png")
    {
        double width = Math.Max(strip.ActualWidth, menu.ActualWidth) + 24;
        double height = strip.ActualHeight + menu.ActualHeight + 32;
        var visual = new DrawingVisual();
        using (var drawing = visual.RenderOpen())
        {
            drawing.DrawRectangle(Brushes.Black, null, new Rect(0, 0, width, height));
            drawing.DrawRectangle(new VisualBrush(strip), null, new Rect(12, 8, strip.ActualWidth, strip.ActualHeight));
            drawing.DrawRectangle(new VisualBrush(menu), null, new Rect(2, strip.ActualHeight + 16, menu.ActualWidth, menu.ActualHeight));
        }
        var bitmap = new RenderTargetBitmap((int)Math.Ceiling(width * 2), (int)Math.Ceiling(height * 2), 192, 192, PixelFormats.Pbgra32);
        bitmap.Render(visual);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var output = System.IO.File.Create(System.IO.Path.Combine(AppContext.BaseDirectory, fileName));
        encoder.Save(output);
    }

    [Theory]
    [InlineData(100, true, false)]
    [InlineData(100, true, true)]
    [InlineData(73, true, true)]
    [InlineData(73, false, false)]
    public void BatteryDetailsKeepPowerAndHealthWithoutRepeatingFullyCharged(int percentage, bool pluggedIn, bool charging) => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        var battery = new BatteryInfo { Percentage = percentage, IsPluggedIn = pluggedIn, IsCharging = charging };
        typeof(MainWindow).GetField("_displayedBattery", Private)!.SetValue(window, battery);
        typeof(MainWindow).GetMethod("RefreshBatteryAccessibleName", Private)!.Invoke(window, null);
        string summary = (string)typeof(MainWindow).GetMethod("FormatSystemBatteryMenu", Private)!.Invoke(window, [77])!;
        string help = AutomationProperties.GetHelpText(window.BatterySection);
        Assert.Null(window.BatterySection.ToolTip);
        Assert.Contains(battery.GetPercentageText(), summary);
        Assert.Contains(Loc.Get("battery.menu.health", 77), summary);
        Assert.DoesNotContain(Loc.Get("battery.fullyCharged"), summary);
        Assert.DoesNotContain(Loc.Get("battery.fullyCharged"), help);
        Assert.Equal(help, AutomationProperties.GetHelpText(window.BatterySection));
        if (pluggedIn)
        {
            Assert.Contains(Loc.Get("battery.menu.ac"), summary);
            if (battery.IsFullyCharged) Assert.Contains(Loc.Get("battery.menu.ac"), help);
        }
        if (charging && !battery.IsFullyCharged) Assert.Contains(Loc.Get("battery.charging"), summary);
        if (!pluggedIn && !charging) Assert.Contains(Loc.Get("battery.onBattery"), summary);
    });

    [Fact]
    public void ScreenReaderAndBluetoothIconFollowTheDisplayedSource() => SharedStaTestRunner.RunAsync(async () =>
    {
        bool reducedMotion = AnimationConfig.ReduceMotion;
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        try
        {
            var window = fixture.Window;
            var update = typeof(MainWindow).GetMethod("BatteryModule_BatteryUpdated", Private)!;
            update.Invoke(window, [null, new BatteryInfo { DeviceId = "headset", DeviceName = "Headphones", Percentage = 42 }]);
            Assert.Equal("Headphones, 42%", AutomationProperties.GetName(window.BatterySection));
            Assert.Equal(Visibility.Visible, window.LinkedDeviceBatteryIconView.Visibility);
            update.Invoke(window, [null, new BatteryInfo { DeviceId = "headset", DeviceName = "Headphones", Percentage = -1, HasBattery = false }]);
            Assert.Contains(Loc.Get("settings.batteryDevice.unavailable", "Headphones"), AutomationProperties.GetName(window.BatterySection));
            update.Invoke(window, [null, new BatteryInfo { Percentage = 87 }]);
            Assert.Equal($"{Loc.Get("settings.batteryDevice.system")}, 87%", AutomationProperties.GetName(window.BatterySection));
            Assert.Equal(Visibility.Collapsed, window.LinkedDeviceBatteryIconView.Visibility);
        }
        finally { AnimationConfig.SetReduceMotion(reducedMotion); }
    });
}
