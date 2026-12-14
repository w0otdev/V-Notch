using VNotch.Models;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Controls;
using VNotch.Services;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class AccentControlCoverageTests
{
    [Fact]
    public void ActiveControlCenterControlsFollowAccentChangesWithoutReopening() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false);
        var panel = new StackPanel();
        var rows = new[] { "StatusBarMenuItemStyle", "DisplayControlMenuItemStyle" }.Select(key => new MenuItem
        {
            Style = (Style)fixture.Window.FindResource(key), Header = "Active", IsChecked = true,
            Icon = fixture.Window.FindResource(key == "StatusBarMenuItemStyle"
                ? "NetMenuEthernetIconGeometry" : "DisplayMonitorIconGeometry")
        }).ToArray();
        foreach (var row in rows) panel.Children.Add(row);
        var bluetooth = new BluetoothMenuView();
        bluetooth.SetRadio(new VNotch.Interop.BluetoothRadioNative.Snapshot(true, true, true));
        bluetooth.SetDevices([new("Headphones", BluetoothDeviceType.Headphones, 80, null, false, false, null)]);
        panel.Children.Add(bluetooth);
        var nightLight = new NightLightOptionsView();
        nightLight.ScheduleSwitch.IsChecked = true;
        panel.Children.Add(nightLight);
        var brightness = new ElasticSlider { Style = (Style)fixture.Window.FindResource("DisplayBrightnessSliderStyle"), Value = 50 };
        panel.Children.Add(brightness);
        var host = new BackgroundWindow { Content = panel, Width = 400, Height = 650 };
        try
        {
            host.Show();
            host.UpdateLayout();
            var badges = rows.Select(row => Assert.IsType<Border>(row.Template.FindName("IconBadge", row))).ToArray();
            var icons = rows.Select(row => Assert.IsType<System.Windows.Shapes.Path>(row.Template.FindName("BadgeGlyph", row))).ToArray();
            Assert.True(icons[0].Data.FillContains(new Point(256, 256)));
            Assert.True(icons[1].Data.FillContains(new Point(12, 12)));
            foreach (var row in rows)
            {
                var icon = Assert.IsType<Viewbox>(row.Template.FindName("MenuIcon", row));
                Assert.Equal(1, TrayMotion.GetOpacity(icon));
                row.IsChecked = false;
                Assert.Equal(row.IsMouseOver || row.IsHighlighted ? 1 : 0.45, TrayMotion.GetOpacity(icon));
                row.IsChecked = true;
            }
            var radioTrack = Assert.IsType<Border>(bluetooth.RadioToggle.Template.FindName("Track", bluetooth.RadioToggle));
            var radioThumb = Assert.IsType<System.Windows.Shapes.Ellipse>(bluetooth.RadioToggle.Template.FindName("Thumb", bluetooth.RadioToggle));
            var scheduleTrack = Assert.IsType<Border>(nightLight.ScheduleSwitch.Template.FindName("SwitchTrack", nightLight.ScheduleSwitch));
            var scheduleThumb = Assert.IsType<Border>(nightLight.ScheduleSwitch.Template.FindName("SwitchThumb", nightLight.ScheduleSwitch));
            nightLight.CustomMode.IsChecked = true;
            nightLight.CustomMode.ApplyTemplate();
            var scheduleChoice = Assert.IsType<Border>(nightLight.CustomMode.Template.FindName("Segment", nightLight.CustomMode));
            var devicePresenter = Assert.IsType<ContentPresenter>(bluetooth.DevicesList.ItemContainerGenerator.ContainerFromIndex(0));
            var deviceBadge = Assert.IsType<Border>(devicePresenter.ContentTemplate.FindName("DeviceBadge", devicePresenter));
            var deviceIcon = Assert.IsType<System.Windows.Shapes.Path>(devicePresenter.ContentTemplate.FindName("DeviceGlyph", devicePresenter));
            foreach (var swatch in AccentTheme.Swatches)
            {
                AccentTheme.Apply(swatch.Id);
                await WpfFrameWaiter.UntilAsync(() => badges.All(badge => ((SolidColorBrush)badge.Background).Color == swatch.Color)
                    && ((SolidColorBrush)scheduleTrack.Background).Color == swatch.Color
                    && ((SolidColorBrush)scheduleChoice.Background).Color == Color.FromArgb(30, swatch.Color.R, swatch.Color.G, swatch.Color.B),
                    "active Control Center accents update", ct);
                Assert.Equal(swatch.Color, Assert.IsType<SolidColorBrush>(radioTrack.Background).Color);
                Assert.Equal(swatch.Color, Assert.IsType<SolidColorBrush>(deviceBadge.Background).Color);
                Assert.Equal(swatch.Color, Assert.IsType<SolidColorBrush>(brightness.Foreground).Color);
                Assert.Equal(swatch.Strong, Assert.IsType<SolidColorBrush>(nightLight.CustomMode.Foreground).Color);
                Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(radioThumb.Fill).Color);
                Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(scheduleThumb.Background).Color);
                foreach (var icon in icons.Append(deviceIcon))
                    Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(icon.Fill).Color);
            }
            rows[0].IsChecked = false;
            await WpfFrameWaiter.UntilAsync(() => ((SolidColorBrush)badges[0].Background).Color == Color.FromArgb(32, 255, 255, 255),
                "inactive badges return to their neutral fill", ct);
        }
        finally { host.Close(); AccentTheme.Apply("default"); }
    });

    [Fact]
    public void WhiteNoiseChipsAndVolumeFollowAccentWhileAChipIsAlreadyActive() => SharedStaTestRunner.RunAsync(async ct =>
    {
        int previousKind = WhiteNoiseService.PlayingKind;
        WhiteNoiseService.SetPlayingKindForTest(0);
        var strip = new WhiteNoiseStrip();
        var window = new BackgroundWindow { Content = strip, Width = 640, Height = 120 };
        try
        {
            window.Show();
            window.UpdateLayout();

            static TextBlock GetChipLabel(Grid chipRoot)
            {
                var surface = Assert.IsType<Border>(chipRoot.Children[0]);
                var contentHost = Assert.IsType<Grid>(surface.Child);
                return Assert.IsType<TextBlock>(contentHost.Children[0]);
            }

            var chip0 = Assert.IsType<Grid>(strip.ChipHost.Children[0]);
            var chip1 = Assert.IsType<Grid>(strip.ChipHost.Children[1]);
            var chip2 = Assert.IsType<Grid>(strip.ChipHost.Children[2]);
            double initialX = chip0.TranslatePoint(new Point(), strip.ChipTrack).X;
            await WpfFrameWaiter.UntilAsync(
                () => strip.ChipSelection.Opacity == 1 && Math.Abs(strip.ChipSelectionOffset.X - initialX) < 0.01,
                "the selection to align with the first white noise chip", ct);
            Assert.True(strip.ChipSelection.Width > 0);

            foreach (string id in new[] { "purple", "green", "orange", "default" })
            {
                AccentTheme.Apply(id);
                var swatch = AccentTheme.GetSwatch(id);
                Assert.Equal(swatch.Color, Assert.IsType<SolidColorBrush>(strip.VolumeFill.Background).Color);
                Assert.Equal(swatch.Color, Assert.IsType<SolidColorBrush>(strip.ChipSelection.Background).Color);
                Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(GetChipLabel(chip0).Foreground).Color);
                Assert.Equal(swatch.Strong, Assert.IsType<SolidColorBrush>(GetChipLabel(chip1).Foreground).Color);
            }

            double targetX = chip2.TranslatePoint(new Point(), strip.ChipTrack).X;
            Assert.NotEqual(initialX, targetX);
            WhiteNoiseService.SetPlayingKindForTest(2);
            strip.RefreshForTest();
            await WpfFrameWaiter.UntilAsync(
                () => Math.Abs(strip.ChipSelectionOffset.X - targetX) < 0.01,
                "the selection to align with the third white noise chip", ct);
            Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(GetChipLabel(chip2).Foreground).Color);
        }
        finally
        {
            window.Close();
            WhiteNoiseService.SetPlayingKindForTest(previousKind);
            AccentTheme.Apply("default");
        }
    });

    [Fact]
    public void SelectedClipboardTabAndMovingSelectionPillFollowAccent() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var tray = new ClipboardTray();
        var category = new ClipboardCategoryViewModel(TrayIconKind.Files) { IsSelected = true };
        var button = new Button { Style = (Style)tray.FindResource("CategoryButton"), DataContext = category, Content = "Files" };
        var panel = new StackPanel();
        panel.Children.Add(tray);
        panel.Children.Add(button);
        var window = new Window { Content = panel };
        try
        {
            window.Show();
            await Task.Delay(50, ct);
            window.Measure(new Size(1000, 600));
            window.Arrange(new Rect(0, 0, 1000, 600));
            window.UpdateLayout();
            foreach (string id in new[] { "blue", "pink", "green", "default" })
            {
                AccentTheme.Apply(id);
                var swatch = AccentTheme.GetSwatch(id);
                Assert.Equal(AccentTheme.ForegroundColor, Assert.IsType<SolidColorBrush>(button.Foreground).Color);
                var tint = Assert.IsType<SolidColorBrush>(tray.CategorySelection.Background).Color;
                Assert.Equal(swatch.Color, tint);
            }
        }
        finally { window.Close(); AccentTheme.Apply("default"); }
    });
}
