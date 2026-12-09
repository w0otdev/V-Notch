using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;
namespace VNotch;

public partial class MainWindow
{
    private Popup? _bluetoothPopup;
    private DispatcherTimer? _bluetoothMenuTimer;
    private readonly SemaphoreSlim _bluetoothMenuGate = new(1, 1);
    private bool _bluetoothRadioChanging;
    private bool IsBluetoothMenuOpen => _bluetoothPopup is { IsOpen: true };

    private void BluetoothStatus_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        if (_cleanedUp || !_isExpanded || IsGreetingInteractionBlocked) return;
        if (IsBluetoothMenuOpen) { CloseBluetoothMenu(); return; }
        CloseDisplayConfigMenu();
        CloseNetworkConfigMenu();
        CloseBatteryMenu();
        var view = new BluetoothMenuView();
        var menu = new ItemsControl { Style = (Style)FindResource("StatusBarMenuHostStyle"),
            Language = Language, FlowDirection = FlowDirection, Focusable = true };
        menu.Items.Add(view);
        AutomationProperties.SetName(menu, Loc.Get("spotlight.system.bluetooth"));
        KeyboardNavigation.SetTabNavigation(menu, KeyboardNavigationMode.Cycle);
        var popup = new Popup { PlacementTarget = BluetoothStatusButton, Placement = PlacementMode.Bottom,
            VerticalOffset = 6, HorizontalOffset = -120, AllowsTransparency = true, StaysOpen = true, Child = menu };
        menu.PreviewKeyDown += (_, key) =>
        {
            if (key.Key != Key.Escape) return;
            key.Handled = true; CloseBluetoothMenu(); BluetoothStatusButton.Focus();
        };
        view.SettingsRequested += () => { CloseBluetoothMenu(); SafeLauncher.TryOpenUrl("ms-settings:bluetooth"); };
        view.RadioRequested += enabled => ChangeBluetoothRadioAsync(view, popup, enabled).SafeFireAndForget("BLUETOOTH-MENU");
        popup.Opened += (_, _) => menu.MoveFocus(new TraversalRequest(FocusNavigationDirection.First));
        _bluetoothPopup = popup;
        popup.IsOpen = true;
        _bluetoothMenuTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(15) };
        _bluetoothMenuTimer.Tick += (_, _) => RefreshBluetoothMenuAsync(view, popup).SafeFireAndForget("BLUETOOTH-MENU");
        _bluetoothMenuTimer.Start();
        RefreshBluetoothMenuAsync(view, popup).SafeFireAndForget("BLUETOOTH-MENU");
    }

    private async Task RefreshBluetoothMenuAsync(BluetoothMenuView view, Popup popup)
    {
        await _bluetoothMenuGate.WaitAsync();
        try
        {
            if (!ReferenceEquals(_bluetoothPopup, popup) || _cleanedUp) return;
            view.SetLoading(true);
            await Task.WhenAll(RefreshDevicesAsync(view, popup), RefreshRadioAsync(view, popup));
        }
        finally { view.SetLoading(false); _bluetoothMenuGate.Release(); }
    }

    private async Task RefreshDevicesAsync(BluetoothMenuView view, Popup popup)
    {
        try
        {
            var devices = await BluetoothBatteryService.Instance.GetWirelessReadingsAsync();
            if (ReferenceEquals(_bluetoothPopup, popup) && !_cleanedUp) view.SetDevices(devices);
        }
        catch (Exception ex)
        {
            if (ReferenceEquals(_bluetoothPopup, popup)) view.ShowError("battery.wireless.unavailable");
            RuntimeLog.Warn("BLUETOOTH-MENU", ex.Message);
        }
    }

    private async Task RefreshRadioAsync(BluetoothMenuView view, Popup popup)
    {
        try
        {
            var snapshot = await Task.Run(() => BluetoothRadioNative.Read());
            if (ReferenceEquals(_bluetoothPopup, popup) && !_cleanedUp) view.SetRadio(snapshot);
        }
        catch (Exception ex)
        {
            if (ReferenceEquals(_bluetoothPopup, popup)) view.SetRadio(new(false, false, false));
            RuntimeLog.Warn("BLUETOOTH-MENU", ex.Message);
        }
    }

    private async Task ChangeBluetoothRadioAsync(BluetoothMenuView view, Popup popup, bool enabled)
    {
        if (_bluetoothRadioChanging) return;
        _bluetoothRadioChanging = true;
        view.SetRadioBusy();
        await _bluetoothMenuGate.WaitAsync();
        bool failed = false;
        try
        {
            if (!ReferenceEquals(_bluetoothPopup, popup) || _cleanedUp) return;
            view.SetRadioBusy();
            var snapshot = await Task.Run(() => BluetoothRadioNative.Read(enabled ? 2u : 1u));
            if (ReferenceEquals(_bluetoothPopup, popup)) view.SetRadio(snapshot);
        }
        catch (Exception ex) { failed = true; RuntimeLog.Warn("BLUETOOTH-MENU", ex.Message); }
        finally { _bluetoothRadioChanging = false; _bluetoothMenuGate.Release(); }
        if (!ReferenceEquals(_bluetoothPopup, popup)) return;
        await RefreshBluetoothMenuAsync(view, popup);
        if (failed && ReferenceEquals(_bluetoothPopup, popup)) view.ShowError("bluetooth.menu.changeFailed");
    }

    private void CloseBluetoothMenu()
    {
        _bluetoothMenuTimer?.Stop();
        _bluetoothMenuTimer = null;
        if (_bluetoothPopup is not { } popup) return;
        _bluetoothPopup = null;
        popup.IsOpen = false;
    }
    private bool ContainsBluetoothMenuPoint(Point point) =>
        _bluetoothPopup is { IsOpen: true, Child: ItemsControl menu }
        && menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface
        && ContainsMenuVisualPoint(surface, point);
}
