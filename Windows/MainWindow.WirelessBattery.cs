using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Services;
using Path = System.Windows.Shapes.Path;

namespace VNotch;

public partial class MainWindow
{
    private ActionBorder? _wirelessDevicesButton;
    private DispatcherTimer? _wirelessBatteryTimer;
    private bool _wirelessBatteryRefreshing;
    private WirelessBatteryReading[] _wirelessReadings = [];

    private void SetWirelessBatteryPolling(bool visible)
    {
        if (visible)
        {
            _wirelessBatteryTimer ??= new DispatcherTimer(DispatcherPriority.Background)
            {
                Interval = TimeSpan.FromSeconds(15)
            };
            if (_wirelessBatteryTimer.IsEnabled) return;
            _wirelessBatteryTimer.Tick += WirelessBatteryTimer_Tick;
            _wirelessBatteryTimer.Start();
            RenderWirelessBatteryStrip(true);
            WirelessBatteryTimer_Tick(null, EventArgs.Empty);
        }
        else if (_wirelessBatteryTimer is { IsEnabled: true } timer)
        {
            timer.Stop();
            timer.Tick -= WirelessBatteryTimer_Tick;
            if (ReferenceEquals(_batteryPopup?.PlacementTarget, _wirelessDevicesButton)) CloseBatteryMenu();
            _wirelessReadings = [];
            RenderWirelessBatteryStrip(true);
        }
    }

    private void WirelessBatteryTimer_Tick(object? sender, EventArgs e) =>
        RefreshWirelessBatteryStripAsync().SafeFireAndForget("WIRELESS-BATTERY");

    private async Task RefreshWirelessBatteryStripAsync()
    {
        if (_wirelessBatteryRefreshing || _cleanedUp) return;
        _wirelessBatteryRefreshing = true;
        try
        {
            var readings = await BluetoothBatteryService.Instance.GetWirelessReadingsAsync();
            if (_wirelessBatteryTimer is not { IsEnabled: true } || _cleanedUp || _wirelessReadings.SequenceEqual(readings)) return;
            _wirelessReadings = readings;
            RenderWirelessBatteryStrip(true);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("WIRELESS-BATTERY", $"Could not read wireless batteries: {ex.Message}");
        }
        finally { _wirelessBatteryRefreshing = false; }
    }

    private void RenderWirelessBatteryStrip(bool force = false)
    {
        if (WirelessBatteryStrip == null) return;
        if (_wirelessDevicesButton == null)
        {
            _wirelessDevicesButton = new ActionBorder
            {
                Width = 26,
                Height = 26,
                HitTestPadding = new Thickness(4),
                CornerRadius = new CornerRadius(8),
                Background = Brushes.Transparent,
                Cursor = Cursors.Hand,
                Child = CreateWirelessGlyph((Geometry)FindResource("WirelessBluetoothIconGeometry"),
                    UiPalette.PrimaryBrush, 15, strokeThickness: 0.75)
            };
            EnableControlIconHover(_wirelessDevicesButton);
            _wirelessDevicesButton.Click += (_, _) => ToggleBatteryMenu(_wirelessDevicesButton);
            _wirelessDevicesButton.MouseEnter += (_, _) => _wirelessDevicesButton.Background = _wirelessButtonHover;
            _wirelessDevicesButton.MouseLeave += (_, _) => _wirelessDevicesButton.Background = Brushes.Transparent;
            WirelessBatteryStrip.Children.Add(_wirelessDevicesButton);
        }
        AutomationProperties.SetName(_wirelessDevicesButton, Loc.Get("battery.wireless.title"));
        _wirelessDevicesButton.ToolTip = Loc.Get("battery.wireless.title");
        WirelessBatteryStrip.Visibility = Visibility.Visible;
        if (force) _refreshBatteryMenuSummary?.Invoke();
    }

    private static readonly Brush _wirelessButtonHover = CreateWirelessButtonHover();

    private static Brush CreateWirelessButtonHover()
    {
        var hover = new SolidColorBrush(Color.FromArgb(22, 255, 255, 255));
        hover.Freeze();
        return hover;
    }

    private Viewbox CreateWirelessBatteryGlyph(WirelessBatteryReading reading, double size) =>
        CreateWirelessGlyph((Geometry)(TryFindResource($"WirelessBatteryIcon{reading.Kind}") ?? FindResource("WirelessBluetoothIconGeometry")),
            reading.Asleep ? UiPalette.SecondaryBrush : UiPalette.PrimaryBrush, size);

    private static Viewbox CreateWirelessGlyph(Geometry geometry, Brush fill, double size,
        double strokeThickness = 0) => new()
    {
        Stretch = Stretch.Uniform,
        Width = size,
        Height = size,
        VerticalAlignment = VerticalAlignment.Center,
        IsHitTestVisible = false,
        Child = new Path
        {
            Data = geometry,
            Fill = fill,
            Stroke = strokeThickness > 0 ? fill : null,
            StrokeThickness = strokeThickness,
            StrokeLineJoin = PenLineJoin.Round,
            Stretch = Stretch.Uniform,
            Width = 16,
            Height = 16
        }
    };

    private static string WirelessBatteryName(WirelessBatteryReading reading) =>
        reading.ControllerNumber is int number ? Loc.Get("battery.wireless.controller", number) : reading.Name;

    private static string WirelessBatteryValue(WirelessBatteryReading reading) => reading.Percentage is int percent
        ? (percent / 100d).ToString("P0", Loc.GetCulture())
        : reading.Level == null ? "—" : Loc.Get($"battery.wireless.level.{reading.Level}");

    private static string WirelessBatteryDetails(WirelessBatteryReading reading)
    {
        string value = WirelessBatteryValue(reading);
        string? state = reading.Asleep ? Loc.Get("battery.wireless.asleep") : reading.Charging ? Loc.Get("battery.charging") : null;
        return state == null ? value : $"{value} · {state}";
    }
}
