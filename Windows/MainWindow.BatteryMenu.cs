using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow
{
    private Popup? _batteryPopup;
    private Action? _refreshBatteryMenuSummary;
    private bool IsBatteryMenuOpen => _batteryPopup is { IsOpen: true };

    private void ToggleBatteryMenu(ActionBorder anchor)
    {
        if (_cleanedUp || !_isExpanded || !_settings.ShowBatteryIndicator || IsGreetingInteractionBlocked) return;
        bool toggledOff = IsBatteryMenuOpen && ReferenceEquals(_batteryPopup?.PlacementTarget, anchor);
        if (!toggledOff) BeginStatusMenuSwitch();
        CloseBatteryMenu();
        if (toggledOff) return;
        CloseDisplayConfigMenu();
        CloseNetworkConfigMenu();
        CloseBluetoothMenu();

        bool isSystemIndicator = ReferenceEquals(anchor, BatterySection);
        var menu = new ItemsControl
        {
            Style = (Style)FindResource("StatusBarMenuHostStyle"),
            Width = 294,
            Language = Language,
            FlowDirection = FlowDirection,
            Focusable = true
        };
        KeyboardNavigation.SetTabNavigation(menu, KeyboardNavigationMode.Cycle);
        var popup = new Popup
        {
            PlacementTarget = anchor,
            Placement = PlacementMode.Bottom,
            VerticalOffset = 6,
            HorizontalOffset = -68,
            AllowsTransparency = true,
            StaysOpen = true,
            Child = menu
        };
        popup = PrepareStatusMenuMotion(popup, menu, anchor, focusMenu: true);
        menu.PreviewKeyDown += (_, e) =>
        {
            if (e.Key != Key.Escape) return;
            e.Handled = true;
            CloseBatteryMenu();
            anchor.Focus();
        };
        _batteryPopup = popup;
        if (!isSystemIndicator) PopulateWirelessDevicesMenu(menu, anchor);
        else PopulateBatteryMenu(menu, popup);
        ShowStatusMenu(menu);
    }

    private void PopulateBatteryMenu(ItemsControl menu, Popup popup)
    {
        string title = !string.IsNullOrEmpty(_displayedBattery?.DeviceName) ? _displayedBattery.DeviceName
            : Loc.Get("settings.batteryDevice.system");
        AutomationProperties.SetName(menu, title);
        var summary = CreateBatteryMenuText();
        summary.Margin = new Thickness(10, 6, 10, 4);
        menu.Items.Add(summary);
        if (!string.IsNullOrEmpty(_displayedBattery?.DeviceId))
        {
            _refreshBatteryMenuSummary = () => summary.Text = title;
            _refreshBatteryMenuSummary.Invoke();
            return;
        }

        int? health = null;
        _refreshBatteryMenuSummary = () => summary.Text = FormatSystemBatteryMenu(health);
        _refreshBatteryMenuSummary.Invoke();

        var error = CreateBatteryMenuText(12);
        error.Margin = new Thickness(10, 3, 10, 4);
        error.Visibility = Visibility.Collapsed;
        var separator = CreateMenuSeparator();
        var settings = CreateNetworkActionItem(Loc.Get("battery.wireless.settings"), "TraySettingsIconGeometry", "", () =>
        {
            CloseBatteryMenu();
            SafeLauncher.TryOpenUrl("ms-settings:batterysaver");
        });
        settings.Style = (Style)FindResource("DisplayControlMenuItemStyle");
        settings.IsTabStop = true;
        menu.Items.Add(error);
        menu.Items.Add(settings);
        LoadPlansAsync().SafeFireAndForget("POWER-PLAN");

        async Task LoadPlansAsync()
        {
            var (plans, active, capacity) = await Task.Run(() =>
                (PowerPlanNative.ReadPlans(), PowerPlanNative.ReadActive(), PowerPlanNative.ReadBatteryHealth()));
            if ((!ReferenceEquals(_batteryPopup, popup) || !ReferenceEquals(_statusMenuContent, menu))) return;
            health = capacity;
            _refreshBatteryMenuSummary?.Invoke();
            if (plans.Count == 0) return;
            menu.Items.Insert(1, CreateMenuSeparator());
            var rows = new List<(Guid Id, MenuItem Item)>(plans.Count);
            var planPanel = new ItemsControl();
            menu.Items.Insert(2, new ScrollViewer
            {
                Content = planPanel,
                MaxHeight = 220,
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
            });
            foreach (var plan in plans)
            {
                string icon = plan.Id.ToString("D") switch
                {
                    "381b4222-f694-41f0-9685-ff5bb260df2e" => "BalancedPlanIcon",
                    "a1841308-3541-4fab-bc81-f71556f20b4a" => "SaverPlanIcon",
                    "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c" or "e9a42b02-d5df-448d-aa00-03f14749eb61" => "PerformancePlanIcon",
                    _ => "DisplayMonitorIconGeometry"
                };
                var row = CreateSelectableRow(plan.Name, icon, "", active == plan.Id,
                    () => ActivateAsync(plan.Id).SafeFireAndForget("POWER-PLAN"));
                row.Style = (Style)FindResource("DisplayControlMenuItemStyle");
                row.IsTabStop = true;
                planPanel.Items.Add(row);
                rows.Add((plan.Id, row));
            }
            menu.Items.Insert(menu.Items.IndexOf(settings), separator);

            async Task ActivateAsync(Guid id)
            {
                if (rows.Any(row => row.Id == id && row.Item.IsChecked)) return;
                foreach (var row in rows) row.Item.IsEnabled = false;
                var (activated, selected) = await Task.Run(() =>
                    (PowerPlanNative.TryActivate(id), PowerPlanNative.ReadActive()));
                if ((!ReferenceEquals(_batteryPopup, popup) || !ReferenceEquals(_statusMenuContent, menu))) return;
                foreach (var row in rows)
                {
                    row.Item.IsEnabled = true;
                    row.Item.IsChecked = row.Id == selected;
                }
                error.Text = Loc.Get("battery.menu.planError");
                error.Visibility = activated ? Visibility.Collapsed : Visibility.Visible;
            }
        }
    }

    private void PopulateWirelessDevicesMenu(ItemsControl menu, ActionBorder anchor)
    {
        AutomationProperties.SetName(menu, Loc.Get("spotlight.system.bluetooth"));
        var rows = new StackPanel();
        menu.Items.Add(new ScrollViewer
        {
            Content = rows,
            MaxHeight = 230,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled
        });
        menu.Items.Add(CreateMenuSeparator());
        var bluetooth = CreateNetworkActionItem(Loc.Get("spotlight.system.bluetooth"), "WirelessBluetoothIconGeometry", "",
            () => OpenBluetoothMenu(anchor));
        bluetooth.Style = (Style)FindResource("DisplayControlMenuItemStyle");
        bluetooth.IsTabStop = true;
        menu.Items.Add(bluetooth);
        var settings = CreateNetworkActionItem(Loc.Get("battery.wireless.bluetoothSettings"), "TraySettingsIconGeometry", "", () =>
        {
            CloseBatteryMenu();
            SafeLauncher.TryOpenUrl("ms-settings:bluetooth");
        });
        settings.Style = (Style)FindResource("DisplayControlMenuItemStyle");
        settings.IsTabStop = true;
        menu.Items.Add(settings);
        _refreshBatteryMenuSummary = () => RenderWirelessDeviceRows(rows);
        _refreshBatteryMenuSummary.Invoke();
    }

    private void RenderWirelessDeviceRows(StackPanel rows)
    {
        rows.Children.Clear();
        if (_wirelessReadings.Length == 0)
        {
            var empty = CreateBatteryMenuText(12);
            empty.Text = Loc.Get("battery.wireless.empty");
            empty.Margin = new Thickness(10, 5, 10, 10);
            rows.Children.Add(empty);
            return;
        }
        foreach (var reading in _wirelessReadings)
        {
            var row = new DockPanel();
            var value = CreateBatteryMenuText(12);
            value.Text = WirelessBatteryValue(reading);
            value.Foreground = reading.Asleep ? UiPalette.SecondaryBrush : reading.Charging ? _brushCharging
                : reading.Percentage <= 20 ? _brushLowBattery : UiPalette.PrimaryBrush;
            value.Margin = new Thickness(12, 0, 0, 0);
            DockPanel.SetDock(value, Dock.Right);
            row.Children.Add(value);
            var glyph = CreateWirelessBatteryGlyph(reading, 14);
            TrayMotion.SetOpacity(glyph, 0.45);
            var badge = new Border
            {
                Width = 24,
                Height = 24,
                CornerRadius = new CornerRadius(12),
                VerticalAlignment = VerticalAlignment.Center,
                Margin = new Thickness(0, 0, 10, 0),
                Background = (Brush)FindResource("DeviceMenuBadgeBrush"),
                Child = glyph
            };
            row.Children.Add(badge);
            var label = CreateBatteryMenuText();
            label.Text = WirelessBatteryName(reading);
            label.Foreground = reading.Asleep ? UiPalette.SecondaryBrush : UiPalette.PrimaryBrush;
            label.TextWrapping = TextWrapping.NoWrap;
            label.TextTrimming = TextTrimming.CharacterEllipsis;
            var surface = new Border { Style = (Style)FindResource("DeviceMenuRowStyle"), Child = row };
            surface.MouseEnter += (_, _) => TrayMotion.SetOpacity(glyph, 1);
            surface.MouseLeave += (_, _) => TrayMotion.SetOpacity(glyph, 0.45);
            AutomationProperties.SetName(surface, $"{label.Text} · {WirelessBatteryDetails(reading)}");
            row.Children.Add(label);
            rows.Children.Add(surface);
        }
    }

    private string FormatSystemBatteryMenu(int? health)
    {
        var battery = _displayedBattery;
        if (battery == null) return Loc.Get("settings.batteryDevice.system");
        if (!string.IsNullOrEmpty(battery.DeviceId))
            return $"{battery.DeviceName}\n{battery.GetPercentageText()}";
        var values = new List<string>();
        if (battery.HasBattery && battery.Percentage >= 0) values.Add(battery.GetPercentageText());
        if (battery.IsPluggedIn) values.Add(Loc.Get("battery.menu.ac"));
        if (battery.IsCharging && !battery.IsFullyCharged) values.Add(Loc.Get("battery.charging"));
        else if (battery.HasBattery && !battery.IsPluggedIn) values.Add(Loc.Get("battery.onBattery"));
        string status = values.Count == 0 ? Loc.Get("settings.batteryDevice.system") : string.Join(" · ", values);
        return health is int value ? $"{status}\n{Loc.Get("battery.menu.health", value)}" : status;
    }

    private static TextBlock CreateBatteryMenuText(double size = 13) => new()
    {
        FontSize = size,
        Foreground = UiPalette.SecondaryBrush,
        TextWrapping = TextWrapping.Wrap,
        FontWeight = FontWeights.SemiBold,
        VerticalAlignment = VerticalAlignment.Center
    };

    private void CloseBatteryMenu()
    {
        if (_batteryPopup is not { } popup) return;
        _batteryPopup = null;
        _refreshBatteryMenuSummary = null;
        CloseStatusMenuPopup(popup);
    }

    private void CloseStatusMenuPopup(Popup popup, bool animate = true)
    {
        if (_statusMenuSwitching) return;
        StopStatusMenuMotion();
        if (animate && !_cleanedUp && !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation
            && InputManager.Current.MostRecentInputDevice is not KeyboardDevice)
            popup.PopupAnimation = PopupAnimation.Fade;
        popup.IsOpen = false;
    }

    private bool ContainsBatteryMenuPoint(Point point) =>
        _batteryPopup is { IsOpen: true } && _statusMenuContent is { } menu
        && menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface
        && ContainsMenuVisualPoint(surface, point);
}
