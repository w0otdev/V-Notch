using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ControlCenterDragTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Theory]
    [InlineData("en", false)]
    [InlineData("en", true)]
    [InlineData("ar", false)]
    public void BluetoothAndBatteryDragIndependentlyAndPersistTheirSlots(string language, bool dragBattery) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reduced = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            await using var fixture = CreateMainFixture(language);
            var window = fixture.Window;
            await ShowControlsAsync(window, false, ct);
            Assert.Same(window.StatusBar, window.WirelessBatteryStrip.Parent);
            Assert.Same(window.StatusBar, window.BatteryControlsHost.Parent);
            var button = dragBattery ? window.BatterySection
                : Assert.IsType<VNotch.Controls.ActionBorder>(window.WirelessBatteryStrip.Children[0]);
            var dragged = dragBattery ? (FrameworkElement)window.BatteryControlsHost : window.WirelessBatteryStrip;
            var stationary = dragBattery ? (FrameworkElement)window.WirelessBatteryStrip : window.BatteryControlsHost;
            var controls = Controls(window).Where(cell => cell.Control.IsVisible)
                .OrderBy(cell => Grid.GetColumn(cell.Control)).ToArray();
            int stationarySlot = Array.FindIndex(controls, cell => cell.Control == stationary);
            Invoke(window, "ControlCenter_PreviewMouseLeftButtonDown", window.StatusBar,
                new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Left)
                { RoutedEvent = UIElement.PreviewMouseLeftButtonDownEvent, Source = button });
            Assert.Same(dragged, Field<FrameworkElement>(window, "_controlCenterDragItem"));
            Assert.True((bool)Invoke(window, "BeginControlCenterDrag", dragged)!);
            double direction = Math.Sign(Center(controls[^1].Control, window.StatusBar) - Center(dragged, window.StatusBar));
            Invoke(window, "UpdateControlCenterDrag", direction * 10000);
            Assert.True(stationary.RenderTransform.Value.OffsetX * dragged.RenderTransform.Value.OffsetX <= 0,
                "The other icon may shift to its next slot but must not travel with the dragged icon.");
            Invoke(window, "EndControlCenterDrag", true);
            var reordered = controls.OrderBy(cell => Grid.GetColumn(cell.Control)).ToArray();
            Assert.Same(dragged, reordered[^1].Control);
            Assert.Same(stationary, reordered[dragBattery ? stationarySlot : stationarySlot - 1].Control);
            Assert.Equal(Grid.GetColumn(window.WirelessBatteryStrip) - 1, Grid.GetColumn(window.UpdateNotificationButton));
            Assert.NotEqual(Grid.GetColumn(window.BatteryControlsHost), Grid.GetColumn(window.WirelessBatteryStrip));
            var store = Field<ISettingsService>(window, "_settingsService");
            await WpfFrameWaiter.UntilAsync(() => store.Load().ControlCenterOrder == Settings(window).ControlCenterOrder,
                "independent Bluetooth order saved", ct);
        }
        finally { AnimationConfig.SetReduceMotion(reduced); }
    });

    [Theory]
    [InlineData("settings,display,network,battery", "settings,display,network,bluetooth,battery")]
    [InlineData("battery,network,display,settings", "bluetooth,battery,network,display,settings")]
    [InlineData("battery,network,bluetooth,display,settings", "battery,network,bluetooth,display,settings")]
    public void LegacyOrdersKeepBluetoothBesideBatteryUntilMoved(string value, string expected) =>
        Assert.Equal(expected, string.Join(',', NotchSettings.NormalizeControlCenterOrder(value)));

    [Fact]
    public void SettingsCanMoveBluetoothAwayFromBatteryWithoutChangingVisibility() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new SettingsFixture();
        var window = fixture.Window;
        bool showBattery = window.ShowBatteryCheck.IsChecked == true;
        window.MoveControlCenterIcon("bluetooth", 4);
        Assert.Equal("battery,network,display,settings,bluetooth", window.ReadSettingsFromUi().ControlCenterOrder);
        Assert.Equal(showBattery, window.ReadSettingsFromUi().ShowBatteryIndicator);
        window.ExecuteSearch("battery");
        window.ExitSearchMode();
        Assert.Equal("battery,network,display,settings,bluetooth", window.ReadSettingsFromUi().ControlCenterOrder);
    });

    [Fact]
    public void ControlCenterButtonsExpandOnlyTheirHitAreasAfterReturningFromTheTray() => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = CreateMainFixture();
        var window = fixture.Window;
        Invoke(window, "RenderWirelessBatteryStrip", true);
        Invoke(window, "PlaceSharedSettingsButton", NotchView.Secondary);
        Assert.Equal(28, window.SettingsButton.Width);
        Assert.Equal(new Thickness(), window.SettingsButton.HitTestPadding);
        Invoke(window, "PlaceSharedSettingsButton", NotchView.Media);
        var wireless = Assert.IsType<VNotch.Controls.ActionBorder>(window.WirelessBatteryStrip.Children[0]);
        foreach (var button in new[] { window.NetworkStatusButton, window.DisplayStatusButton,
            window.SettingsButton, window.UpdateNotificationButton, wireless })
        {
            double size = ReferenceEquals(button, window.UpdateNotificationButton) ? 24 : 26;
            Assert.Equal(size, button.Width);
            Assert.Equal(size, button.Height);
            Assert.Equal(new Thickness(4), button.HitTestPadding);
            Assert.NotNull(button.Background);
        }
        Assert.Equal(new Thickness(), window.BatterySection.Padding);
        Assert.Equal(0, window.BatterySection.MinWidth);
        Assert.Equal(0, window.BatterySection.MinHeight);
        Assert.Equal(new Thickness(4), window.BatterySection.HitTestPadding);
        Assert.Equal(26, window.BatteryGlyph.Width);
        Assert.Equal(16, Assert.IsType<Viewbox>(window.NetworkStatusButton.Child).Width);
        Assert.Equal(18, Assert.IsType<Viewbox>(window.DisplayStatusButton.Child).Width);
        Assert.Equal(14, Assert.IsType<Viewbox>(window.SettingsButton.Child).Width);
    });

    [Theory]
    [InlineData("en", false, false, false)]
    [InlineData("en", true, false, false)]
    [InlineData("en", false, true, false)]
    [InlineData("en", true, true, false)]
    [InlineData("en", false, false, true)]
    [InlineData("ar", false, false, false)]
    [InlineData("ar", true, false, false)]
    public void NotchDropReordersVisibleControlsAndPersistsWithoutLosingHiddenSlots(string language, bool reverse, bool hideNetwork, bool aiUsage) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reduced = AnimationConfig.ReduceMotion;
        bool? systemMotion = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            AnimationConfig.ClientAreaAnimationOverride = true;
            await using var fixture = CreateMainFixture(language, hideNetwork);
            var window = fixture.Window;
            await ShowControlsAsync(window, aiUsage, ct);
            var controls = Controls(window).Where(cell => cell.Control.IsVisible).ToArray();
            var zIndexes = Controls(window).ToDictionary(cell => cell.Control, cell => Panel.GetZIndex(cell.Control));
            var first = controls[reverse ? ^1 : 0];
            var last = controls[reverse ? 0 : ^1];
            double direction = Math.Sign(Center(last.Control, window.StatusBar) - Center(first.Control, window.StatusBar));
            string original = Settings(window).ControlCenterOrder;
            Assert.True((bool)Invoke(window, "BeginControlCenterDrag", first.Control)!);
            Invoke(window, "UpdateControlCenterDrag", direction * 10000);
            Assert.Equal(original, Settings(window).ControlCenterOrder);
            var expected = controls.Select(cell => cell.Key).ToList();
            expected.Remove(first.Key);
            expected.Insert(reverse ? 0 : expected.Count, first.Key);
            var full = NotchSettings.NormalizeControlCenterOrder(original);
            int next = 0;
            for (int index = 0; index < full.Length; index++)
                if (expected.Contains(full[index])) full[index] = expected[next++];
            Invoke(window, "EndControlCenterDrag", true);
            Assert.Equal(string.Join(',', full), Settings(window).ControlCenterOrder);
            Assert.Equal(expected, Controls(window).Where(cell => cell.Control.IsVisible)
                .OrderBy(cell => Grid.GetColumn(cell.Control)).Select(cell => cell.Key));
            var store = Field<ISettingsService>(window, "_settingsService");
            await WpfFrameWaiter.UntilAsync(() => store.Load().ControlCenterOrder == string.Join(',', full), "control center order saved", ct);
            Assert.All(Controls(window), cell => Assert.Equal(zIndexes[cell.Control], Panel.GetZIndex(cell.Control)));
            // Battery updates can re-enable motion; saving the order does not await the slide.
            await WpfFrameWaiter.UntilAsync(() => Offsets(window).All(offset => offset.X == 0), "control center drop settled", ct);
            Assert.All(Offsets(window), offset => Assert.Equal(0, offset.X));
            Capture(window.StatusBar, $"notch-{language}-{reverse}-{hideNetwork}-{aiUsage}");
        }
        finally
        {
            AnimationConfig.ClientAreaAnimationOverride = systemMotion;
            AnimationConfig.SetReduceMotion(reduced);
        }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void EscapeOrCaptureLossCancelsWithoutSavingOrCollapsing(bool captureLost) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reduced = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            await using var fixture = CreateMainFixture();
            var window = fixture.Window;
            await ShowControlsAsync(window, false, ct);
            string before = Settings(window).ControlCenterOrder;
            Assert.True((bool)Invoke(window, "BeginControlCenterDrag", window.BatteryControlsHost)!);
            Invoke(window, "UpdateControlCenterDrag", 10000d);
            if (captureLost)
                window.StatusBar.RaiseEvent(new MouseEventArgs(Mouse.PrimaryDevice, 0) { RoutedEvent = Mouse.LostMouseCaptureEvent, Source = window.StatusBar });
            else
            {
                var key = new KeyEventArgs(Keyboard.PrimaryDevice, PresentationSource.FromVisual(window)!, 0, Key.Escape)
                { RoutedEvent = Keyboard.PreviewKeyDownEvent };
                Invoke(window, "Window_PreviewKeyDown", window, key);
                Assert.True(key.Handled);
            }
            Assert.False(Field<bool>(window, "_isControlCenterDragging"));
            Assert.Equal(before, Settings(window).ControlCenterOrder);
            Assert.True(Field<NotchTransitionCoordinator>(window, "_transitionCoordinator").IsExpanded);
            await WpfFrameWaiter.UntilAsync(() => Offsets(window).All(offset => offset.X == 0), "cancelled control center drag settled", ct);
            Assert.All(Offsets(window), offset => Assert.Equal(0, offset.X));
        }
        finally { AnimationConfig.SetReduceMotion(reduced); }
    });

    [Fact]
    public void PressingSettingsOnlyArmsDraggingAndDoesNotOpenSettings() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reduced = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            await using var fixture = CreateMainFixture();
            var window = fixture.Window;
            await ShowControlsAsync(window, false, ct);
            Invoke(window, "ControlCenter_PreviewMouseLeftButtonDown", window.StatusBar,
                new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Left)
                { RoutedEvent = UIElement.PreviewMouseLeftButtonDownEvent, Source = window.SettingsButton });
            Assert.Same(window.SharedSettingsHost, Field<FrameworkElement?>(window, "_controlCenterDragItem"));
            Assert.False(Field<bool>(window, "_isControlCenterDragging"));
            Assert.True(Field<NotchTransitionCoordinator>(window, "_transitionCoordinator").IsExpanded);
            Invoke(window, "EndControlCenterDrag", false);
        }
        finally { AnimationConfig.SetReduceMotion(reduced); }
    });

    [Fact]
    public void SettingsArrowButtonsExposeBoundariesAndKeepVisibilityPreferences() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new SettingsFixture();
        var window = fixture.Window;
        window.ShowNetworkCheck.IsChecked = false;
        var rows = window.ControlCenterItems.Children.OfType<Border>().ToArray();
        Assert.False(Buttons(rows[0])[0].IsEnabled);
        Assert.False(Buttons(rows[^1])[1].IsEnabled);
        var up = Buttons(rows[^1])[0];
        Assert.Contains(Loc.Get("settings.tab.moveUp"), System.Windows.Automation.AutomationProperties.GetName(up));
        up.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Assert.Equal("bluetooth,battery,network,settings,display", window.ReadSettingsFromUi().ControlCenterOrder);
        Assert.False(window.ReadSettingsFromUi().ShowNetworkIndicator);
        Assert.True(Buttons(rows[^1])[1].IsEnabled);
        window.ExecuteSearch("battery");
        window.ExitSearchMode();
        Assert.Equal("bluetooth,battery,network,settings,display", window.ReadSettingsFromUi().ControlCenterOrder);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void SettingsDragShowsDestinationAndCanCommitOrCancel(bool cancel) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reduced = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            using var fixture = new SettingsFixture();
            var window = fixture.Window;
            window.Show();
            window.NavigateToSection("ControlCenter");
            await WpfFrameWaiter.UntilAsync(() => window.ControlCenterItems.IsVisible, "reorder settings visible", ct);
            window.UpdateLayout();
            var row = window.ControlCenterBatteryRow;
            var grip = window.ControlCenterBatteryGrip;
            Invoke(window, "ControlCenterDrag_Started", grip, new DragStartedEventArgs(0, 0));
            Invoke(window, "ControlCenterDrag_Delta", grip, new DragDeltaEventArgs(0, 10000));
            Assert.Equal(Visibility.Visible, window.ControlCenterDropMarker.Visibility);
            Assert.All(window.ControlCenterItems.Children.OfType<Border>().SelectMany(Buttons), button => Assert.False(button.IsEnabled));
            Assert.Equal(NotchSettings.DefaultControlCenterOrder, window.ReadSettingsFromUi().ControlCenterOrder);
            Capture(window.ControlCenterCard, "settings-drag");
            Invoke(window, "ControlCenterDrag_Completed", grip, new DragCompletedEventArgs(0, 10000, cancel));
            Assert.Equal(cancel ? NotchSettings.DefaultControlCenterOrder : "bluetooth,network,display,settings,battery", window.ReadSettingsFromUi().ControlCenterOrder);
            Assert.Equal(Visibility.Collapsed, window.ControlCenterDropMarker.Visibility);
            Assert.All(window.ControlCenterItems.Children.OfType<Border>(), item => Assert.Equal(0, item.RenderTransform.Value.OffsetY));
            Capture(window.ControlCenterCard, $"settings-settled-{cancel}");
        }
        finally { AnimationConfig.SetReduceMotion(reduced); }
    });

    [Theory]
    [InlineData("en")]
    [InlineData("vi")]
    [InlineData("ar")]
    [InlineData("de")]
    [InlineData("es")]
    [InlineData("fr")]
    [InlineData("hi")]
    [InlineData("id")]
    [InlineData("it")]
    [InlineData("ja")]
    [InlineData("ko")]
    [InlineData("nl")]
    [InlineData("pl")]
    [InlineData("pt")]
    [InlineData("ru")]
    [InlineData("tr")]
    [InlineData("zh")]
    public void SettingsSwitchesGripsAndArrowButtonsShareTheSameCenterLine(string language) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reduced = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            using var fixture = new SettingsFixture(language);
            var window = fixture.Window;
            window.Show();
            window.NavigateToSection("ControlCenter");
            await WpfFrameWaiter.UntilAsync(() => window.ControlCenterItems.IsVisible, "control center alignment ready", ct);
            window.UpdateLayout();
            foreach (Border row in window.ControlCenterItems.Children)
            {
                var grid = Assert.IsType<Grid>(row.Child);
                var check = grid.Children.OfType<CheckBox>().FirstOrDefault()
                    ?? grid.Children.OfType<StackPanel>().SelectMany(panel => panel.Children.OfType<CheckBox>()).FirstOrDefault();
                var toggle = check == null ? window.ControlCenterBluetoothText
                    : Assert.IsAssignableFrom<FrameworkElement>(check.Template.FindName("SwitchVisual", check));
                double center = toggle.TranslatePoint(new Point(0, toggle.ActualHeight / 2), row).Y;
                foreach (FrameworkElement control in Buttons(row).Cast<FrameworkElement>().Concat(grid.Children.OfType<Thumb>()))
                {
                    double actual = control.TranslatePoint(new Point(0, control.ActualHeight / 2), row).Y;
                    Assert.True(Math.Abs(actual - center) <= 0.5,
                        $"{row.Name}: {control.GetType().Name} is offset from the switch by {actual - center:F2} DIPs.");
                }
            }
            Capture(window.ControlCenterCard, $"settings-aligned-{language}");
        }
        finally { AnimationConfig.SetReduceMotion(reduced); }
    });

    [Fact]
    public void ExternalOrderCommitsOnlyTheOrderAndSurvivesCancelingOtherSettings() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new SettingsFixture();
        var window = fixture.Window;
        window.ShowNetworkCheck.IsChecked = false;
        window.ApplyPreview(window.ReadSettingsFromUi());
        var saved = window.CommitControlCenterOrder("settings,display,network,battery");
        saved = window.CommitNavTabOrder("clock,music");
        saved = window.CommitExpandedWidget("clock");
        Assert.Equal("clock,music", saved.NavTabOrder);
        Assert.Equal("clock", window.ReadSettingsFromUi().ExpandedWidget);
        Assert.True(saved.ShowNetworkIndicator);
        Assert.False(window.ReadSettingsFromUi().ShowNetworkIndicator);
        Assert.Equal("settings,display,network,bluetooth,battery", saved.ControlCenterOrder);
        NotchSettings? reverted = null;
        window.SettingsChanged += (_, snapshot) => reverted = snapshot;
        window.RevertLivePreviewIfNeeded();
        Assert.NotNull(reverted);
        Assert.True(reverted.ShowNetworkIndicator);
        Assert.Equal(saved.ControlCenterOrder, reverted.ControlCenterOrder);
        Assert.Equal("clock,music", reverted.NavTabOrder);
        Assert.Equal("clock", reverted.ExpandedWidget);
    });

    private static GreetingAcceptanceTests.MainWindowFixture CreateMainFixture(string language = "en", bool hideNetwork = false) => new(language, false,
        settings =>
        {
            settings.EnableLocalOnlyMode = true;
            settings.DisableMouseLeaveAutoClose = true;
            settings.ShowBatteryIndicator = settings.ShowDisplayIndicator = settings.ShowSettingsButton = true;
            settings.ShowNetworkIndicator = !hideNetwork;
        }, services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));

    private static async Task ShowControlsAsync(MainWindow window, bool aiUsage, CancellationToken ct)
    {
        window.ShowActivated = false;
        window.Show();
        window.NavigateToNotchView(aiUsage ? NotchView.AiUsage : NotchView.Media);
        var coordinator = Field<NotchTransitionCoordinator>(window, "_transitionCoordinator");
        await WpfFrameWaiter.UntilAsync(() => !coordinator.IsTransitionActive && window.StatusBar.IsVisible, "notch controls ready", ct);
        window.UpdateLayout();
    }

    private static (string Key, FrameworkElement Control)[] Controls(MainWindow window) =>
    [
        ("bluetooth", window.WirelessBatteryStrip),
        ("battery", window.BatteryControlsHost), ("network", window.NetworkStatusButton),
        ("display", window.DisplayStatusButton), ("settings", window.SharedSettingsHost)
    ];
    private static TranslateTransform[] Offsets(MainWindow window) =>
        [window.WirelessBatteryTranslate, window.BatteryTranslate, window.NetworkStatusTranslate, window.DisplayStatusTranslate, window.SettingsHostReorderTranslate];
    private static double Center(FrameworkElement control, FrameworkElement parent) => control.TranslatePoint(new Point(control.ActualWidth / 2, 0), parent).X;
    private static NotchSettings Settings(MainWindow window) => Field<NotchSettings>(window, "_settings");
    private static T Field<T>(object owner, string name) => (T)owner.GetType().GetField(name, Private)!.GetValue(owner)!;
    private static object? Invoke(object owner, string name, params object?[] args) => owner.GetType().GetMethod(name, Private)!.Invoke(owner, args);
    private static Button[] Buttons(Border row) => Assert.IsType<Grid>(row.Child).Children.OfType<StackPanel>()
        .SelectMany(panel => panel.Children.OfType<Button>()).ToArray();

    private static void Capture(FrameworkElement element, string name)
    {
        string? directory = Environment.GetEnvironmentVariable("VNOTCH_QA_ARTIFACT_DIR");
        if (string.IsNullOrEmpty(directory) || element.ActualWidth <= 0 || element.ActualHeight <= 0) return;
        System.IO.Directory.CreateDirectory(directory);
        var visual = new DrawingVisual();
        using (var drawing = visual.RenderOpen())
        {
            drawing.DrawRectangle(Brushes.Black, null, new Rect(element.RenderSize));
            drawing.DrawRectangle(new VisualBrush(element), null, new Rect(element.RenderSize));
        }
        var bitmap = new RenderTargetBitmap((int)Math.Ceiling(element.ActualWidth * 2), (int)Math.Ceiling(element.ActualHeight * 2), 192, 192, PixelFormats.Pbgra32);
        bitmap.Render(visual);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var stream = System.IO.File.Create(System.IO.Path.Combine(directory, $"control-center-{name}.png"));
        encoder.Save(stream);
    }

    private sealed class SettingsFixture : IDisposable
    {
        internal SettingsWindow Window { get; }
        internal SettingsFixture(string language = "en")
        {
            Loc.SetLanguage(language);
            BackgroundTestWindows.EnsureApplicationResources();
            Window = new SettingsWindow(new NotchSettings { Language = language, AutoCheckUpdates = false, EnableWeather = false }, new RecordingSettingsService());
            BackgroundTestWindows.ProtectInput(Window);
        }
        public void Dispose() { Window.Close(); Loc.SetLanguage("en"); }
    }

    private sealed class RecordingSettingsService : ISettingsApplicationService
    {
        public NotchSettings Load() => new();
        public Task ApplyAsync(NotchSettings settings, CancellationToken ct = default) => Task.CompletedTask;
        public Task<(NotchSettings Settings, bool RequiresRestart)> ImportAsync(string filePath, NotchSettings? currentSettings = null, CancellationToken ct = default) => throw new NotSupportedException();
        public void Export(string filePath, NotchSettings settings) => throw new NotSupportedException();
        public bool IsAutoStartEnabled() => false;
    }
}
