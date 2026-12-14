using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Services;
namespace VNotch.Controls;

public partial class BluetoothMenuView : UserControl
{
    private static readonly SolidColorBrush HoverBackground = CreateFrozenHoverBackground();

    private static SolidColorBrush CreateFrozenHoverBackground()
    {
        var brush = new SolidColorBrush(Color.FromArgb(18, 255, 255, 255));
        brush.Freeze();
        return brush;
    }

    internal event Action<bool>? RadioRequested;
    internal event Action? SettingsRequested;
    internal BluetoothMenuView()
    {
        InitializeComponent();
        TitleText.Text = Loc.Get("spotlight.system.bluetooth");
        SettingsText.Text = Loc.Get("battery.wireless.bluetoothSettings");
        DevicesText.Text = Loc.Get("bluetooth.menu.devices");
        AutomationProperties.SetName(RadioToggle, TitleText.Text);
        AutomationProperties.SetName(SettingsAction, SettingsText.Text);
        SettingsAction.MouseEnter += (_, _) => SettingsAction.Background = HoverBackground;
        SettingsAction.MouseLeave += (_, _) => SettingsAction.Background = Brushes.Transparent;
        SetLoading(true);
    }
    internal void SetLoading(bool loading) => LoadingText.Text = loading ? Loc.Get("bluetooth.menu.loading") : "";
    internal void SetRadio(BluetoothRadioNative.Snapshot snapshot)
    {
        RadioToggle.IsChecked = snapshot.Enabled;
        RadioToggle.IsEnabled = snapshot.Supported && snapshot.CanChange;
    }
    internal void SetRadioBusy() => RadioToggle.IsEnabled = false;
    internal void ShowError(string key)
    {
        SetLoading(false);
        StatusText.Text = Loc.Get(key);
        StatusText.Visibility = Visibility.Visible;
    }
    internal void SetDevices(WirelessBatteryReading[] devices)
    {
        DevicesList.ItemsSource = devices.Select(Present).ToArray();
        StatusText.Text = devices.Length == 0 ? Loc.Get("bluetooth.menu.empty") : "";
        StatusText.Visibility = devices.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
    }
    private static DeviceRow Present(WirelessBatteryReading device)
    {
        string name = device.ControllerNumber is int n ? Loc.Get("battery.wireless.controller", n) : device.Name;
        string battery = device.Percentage is int p ? (p / 100d).ToString("P0", Loc.GetCulture())
            : device.Level is string level ? Loc.Get("battery.wireless.level." + level) : "";
        string state = Loc.Get(device.Asleep ? "battery.wireless.asleep" : device.Charging ? "battery.charging" : "bluetooth.connected");
        Brush ink = device.Percentage <= 20 ? Brushes.OrangeRed : UiPalette.PrimaryBrush;
        return new(name, state, battery, BluetoothNotificationController.GetIconGeometry(device.Kind), ink, $"{name}, {state}, {battery}");
    }
    private sealed record DeviceRow(string Name, string State, string Battery, Geometry Icon, Brush BatteryBrush, string Description);
    private void RadioToggle_Click(object sender, RoutedEventArgs e) => RadioRequested?.Invoke(RadioToggle.IsChecked == true);
    private void Settings_Click(object sender, System.Windows.Input.MouseButtonEventArgs e) => SettingsRequested?.Invoke();
}
