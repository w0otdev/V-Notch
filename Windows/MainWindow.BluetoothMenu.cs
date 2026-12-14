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
    private EventHandler? _bluetoothMenuTickHandler;
    private readonly SemaphoreSlim _bluetoothMenuGate = new(1, 1);
    private bool _bluetoothRadioChanging;
    private bool IsBluetoothMenuOpen => _bluetoothPopup is { IsOpen: true };

    private void OpenBluetoothMenu(FrameworkElement anchor)
    {
        if (_cleanedUp || !_isExpanded || IsGreetingInteractionBlocked) return;
        if (IsBluetoothMenuOpen) { CloseBluetoothMenu(); return; }
        BeginStatusMenuSwitch();
        CloseDisplayConfigMenu();
        CloseNetworkConfigMenu();
        CloseBatteryMenu();
        var view = new BluetoothMenuView();
        var menu = new ItemsControl { Style = (Style)FindResource("StatusBarMenuHostStyle"),
            Language = Language, FlowDirection = FlowDirection, Focusable = true };
        menu.Items.Add(view);
        AutomationProperties.SetName(menu, Loc.Get("spotlight.system.bluetooth"));
        KeyboardNavigation.SetTabNavigation(menu, KeyboardNavigationMode.Cycle);
        var popup = new Popup { PlacementTarget = anchor, Placement = PlacementMode.Bottom,
            VerticalOffset = 6, HorizontalOffset = -120, AllowsTransparency = true, StaysOpen = true, Child = menu };
        menu.PreviewKeyDown += (_, key) =>
        {
            if (key.Key != Key.Escape) return;
            key.Handled = true; CloseBluetoothMenu(); anchor.Focus();
        };
        view.SettingsRequested += () => { CloseBluetoothMenu(); SafeLauncher.TryOpenUrl("ms-settings:bluetooth"); };
        view.RadioRequested += enabled => ChangeBluetoothRadioAsync(view, popup, enabled).SafeFireAndForget("BLUETOOTH-MENU");
        popup = PrepareStatusMenuMotion(popup, menu, anchor, focusMenu: true);
        _bluetoothPopup = popup;
        ShowStatusMenu(menu);
        _bluetoothMenuTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(15) };
        _bluetoothMenuTickHandler = (_, _) => RefreshBluetoothMenuAsync(view, popup).SafeFireAndForget("BLUETOOTH-MENU");
        _bluetoothMenuTimer.Tick += _bluetoothMenuTickHandler;
        _bluetoothMenuTimer.Start();
        RefreshBluetoothMenuAsync(view, popup).SafeFireAndForget("BLUETOOTH-MENU");
    }

    private async Task RefreshBluetoothMenuAsync(BluetoothMenuView view, Popup popup)
    {
        try { await _bluetoothMenuGate.WaitAsync(); }
        catch (ObjectDisposedException) { return; }
        try
        {
            if (!(ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true) || _cleanedUp) return;
            view.SetLoading(true);
            await Task.WhenAll(RefreshDevicesAsync(view, popup), RefreshRadioAsync(view, popup));
        }
        finally { view.SetLoading(false); ReleaseGateSafely(_bluetoothMenuGate); }
    }

    private async Task RefreshDevicesAsync(BluetoothMenuView view, Popup popup)
    {
        try
        {
            var devices = await BluetoothBatteryService.Instance.GetWirelessReadingsAsync();
            if ((ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true) && !_cleanedUp) view.SetDevices(devices);
        }
        catch (Exception ex)
        {
            if ((ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true)) view.ShowError("battery.wireless.unavailable");
            RuntimeLog.Warn("BLUETOOTH-MENU", ex.Message);
        }
    }

    private async Task RefreshRadioAsync(BluetoothMenuView view, Popup popup)
    {
        try
        {
            var snapshot = await Task.Run(() => BluetoothRadioNative.Read());
            if ((ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true) && !_cleanedUp) view.SetRadio(snapshot);
        }
        catch (Exception ex)
        {
            if ((ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true)) view.SetRadio(new(false, false, false));
            RuntimeLog.Warn("BLUETOOTH-MENU", ex.Message);
        }
    }

    private async Task ChangeBluetoothRadioAsync(BluetoothMenuView view, Popup popup, bool enabled)
    {
        if (_bluetoothRadioChanging) return;
        _bluetoothRadioChanging = true;
        view.SetRadioBusy();
        try { await _bluetoothMenuGate.WaitAsync(); }
        catch (ObjectDisposedException) { _bluetoothRadioChanging = false; return; }
        bool failed = false;
        try
        {
            if (!(ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true) || _cleanedUp) return;
            view.SetRadioBusy();
            var snapshot = await Task.Run(() => BluetoothRadioNative.Read(enabled ? 2u : 1u));
            if ((ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true)) view.SetRadio(snapshot);
        }
        catch (Exception ex) { failed = true; RuntimeLog.Warn("BLUETOOTH-MENU", ex.Message); }
        finally { _bluetoothRadioChanging = false; ReleaseGateSafely(_bluetoothMenuGate); }
        if (!(ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true)) return;
        await RefreshBluetoothMenuAsync(view, popup);
        if (failed && (ReferenceEquals(_bluetoothPopup, popup) && _statusMenuContent?.Items.Contains(view) == true)) view.ShowError("bluetooth.menu.changeFailed");
    }

    private void CloseBluetoothMenu()
    {
        if (_bluetoothMenuTimer != null)
        {
            _bluetoothMenuTimer.Stop();
            if (_bluetoothMenuTickHandler != null)
            {
                _bluetoothMenuTimer.Tick -= _bluetoothMenuTickHandler;
                _bluetoothMenuTickHandler = null;
            }
            _bluetoothMenuTimer = null;
        }
        if (_bluetoothPopup is not { } popup) return;
        _bluetoothPopup = null;
        CloseStatusMenuPopup(popup);
    }

    private void DisposeBluetoothMenu()
    {
        CloseBluetoothMenu();
        _bluetoothMenuGate.Dispose();
    }
    private bool ContainsBluetoothMenuPoint(Point point) =>
        _bluetoothPopup is { IsOpen: true } && _statusMenuContent is { } menu
        && menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface
        && ContainsMenuVisualPoint(surface, point);
}
