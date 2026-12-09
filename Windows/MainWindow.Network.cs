using System;
using System.Net.NetworkInformation;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private static readonly SolidColorBrush NetworkActiveGlyphBrush = CreateFrozenBrush(Color.FromArgb(0xFF, 0xFF, 0xFF, 0xFF));
    private static readonly SolidColorBrush NetworkMutedGlyphBrush = CreateFrozenBrush(Color.FromArgb(0x73, 0xFF, 0xFF, 0xFF));
    private static readonly SolidColorBrush NetworkInactiveArcBrush = CreateFrozenBrush(Color.FromArgb(0x38, 0xFF, 0xFF, 0xFF));

    private NetworkNative.VnNetworkHeaderPod _networkHeader;
    private string _networkPrimaryTitle = string.Empty;
    private NetworkNative.NetworkStatusSnapshotDto? _cachedNetworkSnapshot;
    private bool _networkEventsSubscribed;
    private bool _networkButtonHooked;
    private int _networkHeaderRefreshQueued;
    private Popup? _networkConfigPopup;
    private Popup? _closingNetworkPopup;
    private ItemsControl? _networkConfigMenu;
    private long _networkMenuInteractionUntilTick;
    private int _networkMenuRefreshVersion;
    private string _lastMeasuredLatencyText = string.Empty;
    private object? _networkMenuEntranceToken;
    private object? _networkMenuCloseToken;
    private bool _airplaneModeChanging;

    internal bool IsNetworkMenuOpen =>
        (_networkConfigPopup is { IsOpen: true }) || Environment.TickCount64 < _networkMenuInteractionUntilTick;

    private void InitializeNetworkStatus()
    {
        if (!_networkButtonHooked && NetworkStatusButton != null)
        {
            // Match SettingsButton: intercept tunneling PreviewMouseDown (including handled events)
            // so clicks never get swallowed by ancestor drag/focus handlers or lost on MouseUp drift.
            NetworkStatusButton.AddHandler(
                Mouse.PreviewMouseDownEvent,
                new MouseButtonEventHandler(NetworkStatus_PreviewMouseButtonDown),
                handledEventsToo: true);
            AddHandler(
                Mouse.PreviewMouseDownEvent,
                new MouseButtonEventHandler(MainWindow_PreviewMouseDownForNetworkMenu),
                handledEventsToo: true);
            _networkButtonHooked = true;
        }

        if (!_networkEventsSubscribed)
        {
            NetworkChange.NetworkAddressChanged += OnOsNetworkChanged;
            NetworkChange.NetworkAvailabilityChanged += OnOsNetworkAvailabilityChanged;
            _networkEventsSubscribed = true;
        }

        RequestNetworkHeaderRefresh();
        WarmNetworkSnapshotCacheAsync();
    }

    private void WarmNetworkSnapshotCacheAsync()
    {
        Task.Run(() =>
        {
            var snap = QueryNetworkMenuSnapshot();
            if (_cleanedUp) return;
            _ = Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
            {
                if (_cleanedUp) return;
                _cachedNetworkSnapshot = snap;
                ApplyHeaderFromSnapshot(snap);
            }));
        }).SafeFireAndForget("NETWORK-WARM");
    }

    private void DisposeNetworkStatus()
    {
        if (_networkEventsSubscribed)
        {
            NetworkChange.NetworkAddressChanged -= OnOsNetworkChanged;
            NetworkChange.NetworkAvailabilityChanged -= OnOsNetworkAvailabilityChanged;
            _networkEventsSubscribed = false;
        }

        CloseNetworkConfigMenu(animate: false);
        FinishClosingNetworkPopupImmediately();
    }

    private void CloseNetworkConfigMenu(bool animate = true)
    {
        _networkMenuEntranceToken = null;
        var popup = _networkConfigPopup;
        var menu = _networkConfigMenu;
        _networkConfigPopup = null;
        _networkConfigMenu = null;

        if (menu != null)
        {
            CloseAllNetworkSubmenus(menu, animate && !_cleanedUp);
        }

        if (popup == null || !popup.IsOpen)
        {
            return;
        }

        FinishClosingNetworkPopupImmediately();

        _networkMenuInteractionUntilTick = Environment.TickCount64 + 180;
        if (!animate || _cleanedUp ||
            AnimationConfig.ReduceMotion ||
            !AnimationConfig.ClientAreaAnimation ||
            menu?.Template?.FindName("MenuSurface", menu) is not FrameworkElement surface)
        {
            popup.PopupAnimation = PopupAnimation.None;
            popup.IsOpen = false;
            return;
        }

        menu.IsHitTestVisible = false;
        if (menu.IsKeyboardFocusWithin) Keyboard.ClearFocus();
        _closingNetworkPopup = popup;
        var closeToken = new object();
        _networkMenuCloseToken = closeToken;
        MenuSurfaceSpring.Close(surface, () =>
        {
            if (!ReferenceEquals(_networkMenuCloseToken, closeToken)) return;
            _networkMenuCloseToken = null;
            if (ReferenceEquals(_closingNetworkPopup, popup))
            {
                _closingNetworkPopup = null;
            }

            CloseAllNetworkSubmenus(menu, animate: false);
            popup.IsOpen = false;
        });
    }

    private void FinishClosingNetworkPopupImmediately()
    {
        _networkMenuCloseToken = null;
        var closing = _closingNetworkPopup;
        _closingNetworkPopup = null;
        if (closing == null) return;

        if (closing.Child is ItemsControl closingMenu)
        {
            CloseAllNetworkSubmenus(closingMenu, animate: false);
            if (closingMenu.Template?.FindName("MenuSurface", closingMenu) is FrameworkElement closingSurface)
                MenuSurfaceSpring.Reset(closingSurface);
        }

        closing.IsOpen = false;
    }

    private static void CloseAllNetworkSubmenus(ItemsControl parent, bool animate = true)
    {
        for (int i = 0; i < parent.Items.Count; i++)
        {
            if (parent.Items[i] is not MenuItem item) continue;
            CloseAllNetworkSubmenus(item, animate);
            item.IsSubmenuOpen = false;
            if (!animate && item.Template?.FindName("PART_Popup", item) is Popup subPopup)
            {
                if (item.Template?.FindName("SubmenuSurface", item) is FrameworkElement surface)
                    MenuSurfaceSpring.Reset(surface);
                subPopup.IsOpen = false;
            }
        }
    }

    private void OnOsNetworkChanged(object? sender, EventArgs e) => ScheduleDelayedNetworkRefresh(300);

    private void OnOsNetworkAvailabilityChanged(object? sender, NetworkAvailabilityEventArgs e) =>
        ScheduleDelayedNetworkRefresh(200);

    private void ScheduleDelayedNetworkRefresh(int delayMs)
    {
        if (_cleanedUp) return;
        Task.Run(async () =>
        {
            await Task.Delay(delayMs).ConfigureAwait(false);
            RefreshHeaderAndOpenMenuIfNeeded();
        }).SafeFireAndForget("NETWORK-STATUS");
    }

    private void RefreshHeaderAndOpenMenuIfNeeded()
    {
        if (_cleanedUp) return;
        Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
        {
            if (_cleanedUp) return;
            if (_networkConfigPopup is { IsOpen: true })
            {
                RefreshOpenNetworkMenuAsync().SafeFireAndForget("NETWORK-LIVE-MENU");
            }
            else
            {
                RequestNetworkHeaderRefresh();
            }
        }));
    }

    internal void RequestNetworkHeaderRefresh()
    {
        if (_cleanedUp) return;
        if (Interlocked.Exchange(ref _networkHeaderRefreshQueued, 1) != 0) return;

        Task.Run(() =>
        {
            try
            {
                bool ok = NetworkNative.TryQueryHeader(out var pod, out string title);
                if (!ok || _cleanedUp) return;
                Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
                {
                    if (_cleanedUp) return;
                    ApplyNetworkHeaderState(pod, title);
                }));
            }
            finally
            {
                Interlocked.Exchange(ref _networkHeaderRefreshQueued, 0);
            }
        }).SafeFireAndForget("NETWORK-HEADER");
    }

    private void ApplyNetworkHeaderState(NetworkNative.VnNetworkHeaderPod header, string primaryTitle)
    {
        _networkHeader = header;
        _networkPrimaryTitle = primaryTitle ?? string.Empty;

        if (NetworkWifiGlyph == null || NetworkEthernetGlyph == null || NetworkOfflineGlyph == null)
        {
            return;
        }

        bool hasInternet = header.HasInternet != 0;
        if (header.Kind == NetworkNative.KindWifi)
        {
            NetworkWifiGlyph.Visibility = Visibility.Visible;
            NetworkEthernetGlyph.Visibility = Visibility.Collapsed;
            NetworkOfflineGlyph.Visibility = Visibility.Collapsed;

            Brush activeBrush = hasInternet ? NetworkActiveGlyphBrush : NetworkMutedGlyphBrush;
            byte bars = header.SignalBars;
            NetworkWifiDot.Fill = activeBrush;
            NetworkWifiArc1.Fill = bars >= 1 ? activeBrush : NetworkInactiveArcBrush;
            NetworkWifiArc2.Fill = bars >= 2 ? activeBrush : NetworkInactiveArcBrush;
            NetworkWifiNoInternetSlash.Visibility = hasInternet ? Visibility.Collapsed : Visibility.Visible;
        }
        else if (header.Kind == NetworkNative.KindEthernet)
        {
            NetworkWifiGlyph.Visibility = Visibility.Collapsed;
            NetworkEthernetGlyph.Visibility = Visibility.Visible;
            NetworkOfflineGlyph.Visibility = Visibility.Collapsed;

            Brush fill = hasInternet ? NetworkActiveGlyphBrush : NetworkMutedGlyphBrush;
            NetworkEthernetPath.Fill = fill;
            NetworkEthernetNoInternetSlash.Visibility = hasInternet ? Visibility.Collapsed : Visibility.Visible;
        }
        else
        {
            NetworkWifiGlyph.Visibility = Visibility.Collapsed;
            NetworkEthernetGlyph.Visibility = Visibility.Collapsed;
            NetworkOfflineGlyph.Visibility = Visibility.Visible;
        }

        RefreshNetworkAccessibleName();
    }

    private void RefreshNetworkAccessibleName()
    {
        if (NetworkStatusButton == null) return;

        string stateLabel = _networkHeader.Kind == NetworkNative.KindDisconnected
            ? Loc.Get("network.disconnected")
            : (_networkHeader.HasInternet != 0 ? Loc.Get("network.internet") : Loc.Get("network.noInternet"));

        string connectionName = _networkHeader.Kind switch
        {
            NetworkNative.KindWifi => string.IsNullOrWhiteSpace(_networkPrimaryTitle)
                ? Loc.Get("network.wifi")
                : _networkPrimaryTitle,
            NetworkNative.KindEthernet => string.IsNullOrWhiteSpace(_networkPrimaryTitle)
                ? Loc.Get("network.ethernet")
                : _networkPrimaryTitle,
            _ => Loc.Get("network.title")
        };

        string description = _networkHeader.Kind == NetworkNative.KindDisconnected
            ? $"{Loc.Get("network.title")}: {stateLabel}"
            : $"{connectionName} ({stateLabel})";

        AutomationProperties.SetName(NetworkStatusButton, description);
        NetworkStatusButton.ToolTip = description;
    }

    internal bool ContainsNetworkMenuPoint(Point screenPoint)
    {
        if (_networkConfigPopup is not { IsOpen: true } || _networkConfigMenu is not { IsVisible: true } menu) return false;
        var rootVisual = menu.Template?.FindName("MenuSurface", menu) as FrameworkElement ?? menu;
        return ContainsMenuVisualPoint(rootVisual, screenPoint) || ContainsNetworkSubmenuPoint(menu, screenPoint);
    }

    private static bool ContainsNetworkSubmenuPoint(ItemsControl parent, Point screenPoint)
    {
        for (int i = 0; i < parent.Items.Count; i++)
        {
            if (parent.Items[i] is not MenuItem item) continue;
            if (ContainsMenuVisualPoint(item, screenPoint)) return true;
            if (item.IsSubmenuOpen)
            {
                if (item.Template?.FindName("SubmenuSurface", item) is FrameworkElement subSurface &&
                    ContainsMenuVisualPoint(subSurface, screenPoint))
                {
                    return true;
                }

                if (ContainsNetworkSubmenuPoint(item, screenPoint)) return true;
            }
        }

        return false;
    }

    private static bool ContainsMenuVisualPoint(FrameworkElement visual, Point screenPoint)
    {
        if (!visual.IsVisible || PresentationSource.FromVisual(visual) == null) return false;
        try
        {
            return new Rect(visual.RenderSize).Contains(visual.PointFromScreen(screenPoint));
        }
        catch (InvalidOperationException)
        {
            return false;
        }
    }

    private void NetworkStatus_MouseEnter(object sender, MouseEventArgs e) => AnimateNetworkStatusHover(true);

    private void NetworkStatus_MouseLeave(object sender, MouseEventArgs e) => AnimateNetworkStatusHover(false);

    private void AnimateNetworkStatusHover(bool isEnter)
    {
        if (NetworkStatusButton == null || NetworkStatusScale == null) return;
        if (!NetworkStatusButton.IsHitTestVisible || NetworkStatusButton.Visibility != Visibility.Visible) return;

        int fps = AnimationConfig.TargetFps;
        var scaleAnim = new DoubleAnimation
        {
            To = isEnter ? 1.12 : 1.0,
            Duration = new Duration(TimeSpan.FromMilliseconds(isEnter ? 240 : 280)),
            EasingFunction = isEnter ? _easeBackOut032 : _easeExpOut5
        };
        Timeline.SetDesiredFrameRate(scaleAnim, fps);

        var bg = NetworkStatusButton.Background as SolidColorBrush;
        if (bg == null || bg.IsFrozen)
        {
            bg = new SolidColorBrush(Colors.Transparent);
            NetworkStatusButton.Background = bg;
        }

        var bgAnim = new ColorAnimation
        {
            To = isEnter ? Color.FromArgb(34, 255, 255, 255) : Color.FromArgb(1, 255, 255, 255),
            Duration = new Duration(TimeSpan.FromMilliseconds(isEnter ? 160 : 240)),
            EasingFunction = _easeQuadOut
        };
        Timeline.SetDesiredFrameRate(bgAnim, fps);

        NetworkStatusScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim, HandoffBehavior.SnapshotAndReplace);
        NetworkStatusScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim, HandoffBehavior.SnapshotAndReplace);
        bg.BeginAnimation(SolidColorBrush.ColorProperty, bgAnim, HandoffBehavior.SnapshotAndReplace);
    }

    private void MainWindow_PreviewMouseDownForNetworkMenu(object sender, MouseButtonEventArgs e)
    {
        if (_networkConfigPopup is not { IsOpen: true }) return;
        if (ReferenceEquals(e.OriginalSource, NetworkStatusButton) ||
            (e.OriginalSource is Visual v && NetworkStatusButton != null && v.IsDescendantOf(NetworkStatusButton)))
        {
            return;
        }

        CloseNetworkConfigMenu();
    }

    private void NetworkStatus_PreviewMouseButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton is not (MouseButton.Left or MouseButton.Right)) return;

        e.Handled = true;
        if (IsGreetingInteractionBlocked || _cleanedUp)
        {
            return;
        }

        PlayNetworkButtonPressFeedback();
        if (_networkConfigPopup is { IsOpen: true })
        {
            CloseNetworkConfigMenu();
            return;
        }

        OpenNetworkConfigMenuImmediate();
    }

    private void NetworkStatus_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        // Mouse clicks are handled deterministically on PreviewMouseDown above;
        // keep Click strictly for keyboard (Enter/Space) and UIA InvokeAction().
        if (InputManager.Current.MostRecentInputDevice is MouseDevice) return;
        if (IsGreetingInteractionBlocked || _cleanedUp) return;

        if (_networkConfigPopup is { IsOpen: true })
        {
            CloseNetworkConfigMenu();
            return;
        }

        PlayNetworkButtonPressFeedback();
        OpenNetworkConfigMenuImmediate();
    }

    private void PlayNetworkButtonPressFeedback()
    {
        if (NetworkStatusScale == null || AnimationConfig.ReduceMotion) return;

        int fps = AnimationConfig.TargetFps;
        var press = new DoubleAnimationUsingKeyFrames();
        press.KeyFrames.Add(new EasingDoubleKeyFrame(0.90, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(75)), _easeQuadOut));
        press.KeyFrames.Add(new EasingDoubleKeyFrame(1.0, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(240)), _easeBackOut032));
        Timeline.SetDesiredFrameRate(press, fps);

        NetworkStatusScale.BeginAnimation(ScaleTransform.ScaleXProperty, press, HandoffBehavior.SnapshotAndReplace);
        NetworkStatusScale.BeginAnimation(ScaleTransform.ScaleYProperty, press, HandoffBehavior.SnapshotAndReplace);
    }

    private void OpenNetworkConfigMenuImmediate()
    {
        if (_cleanedUp || !_isExpanded || !_settings.ShowNetworkIndicator) return;
        CloseBatteryMenu();
        CloseDisplayConfigMenu();
        CloseBluetoothMenu();

        if (_networkConfigPopup != null)
        {
            CloseNetworkConfigMenu(animate: false);
        }

        FinishClosingNetworkPopupImmediately();

        _lastMeasuredLatencyText = string.Empty;
        var initialSnapshot = BuildImmediateMenuSnapshot();
        var (popup, menu) = BuildNetworkPopup(initialSnapshot, out _);
        _networkConfigPopup = popup;
        _networkConfigMenu = menu;
        _networkMenuInteractionUntilTick = Environment.TickCount64 + 120;
        popup.IsOpen = true;

        // Hydrate live Wi-Fi scan, adapter states, and latency asynchronously in-place while open.
        RefreshOpenNetworkMenuAsync(measureLatency: true).SafeFireAndForget("NETWORK-MENU-REFRESH");
    }

    private NetworkNative.NetworkStatusSnapshotDto BuildImmediateMenuSnapshot()
    {
        if (_cachedNetworkSnapshot != null)
        {
            _cachedNetworkSnapshot.Kind = _networkHeader.Kind;
            _cachedNetworkSnapshot.HasInternet = _networkHeader.HasInternet != 0;
            _cachedNetworkSnapshot.SignalBars = _networkHeader.SignalBars;
            _cachedNetworkSnapshot.WifiSignalPercent = _networkHeader.WifiSignalPercent;
            if (!string.IsNullOrWhiteSpace(_networkPrimaryTitle))
            {
                _cachedNetworkSnapshot.PrimaryTitle = _networkPrimaryTitle;
            }

            return _cachedNetworkSnapshot;
        }

        return new NetworkNative.NetworkStatusSnapshotDto
        {
            Kind = _networkHeader.Kind,
            HasInternet = _networkHeader.HasInternet != 0,
            SignalBars = _networkHeader.SignalBars,
            WifiSignalPercent = _networkHeader.WifiSignalPercent,
            IfIndex = _networkHeader.IfIndex,
            PrimaryTitle = _networkPrimaryTitle,
            HasWifiHardware = _networkHeader.Kind == NetworkNative.KindWifi,
            WifiEnabled = _networkHeader.Kind == NetworkNative.KindWifi,
            HasEthernetHardware = _networkHeader.Kind == NetworkNative.KindEthernet
        };
    }

    private async Task RefreshOpenNetworkMenuAsync(bool measureLatency = false)
    {
        if (_networkConfigPopup is not { IsOpen: true } activePopup || _networkConfigMenu is not { } activeMenu) return;
        int refreshVer = ++_networkMenuRefreshVersion;
        var snapshot = await Task.Run(QueryNetworkMenuSnapshot).ConfigureAwait(true);
        if (_cleanedUp) return;

        _cachedNetworkSnapshot = snapshot;
        ApplyHeaderFromSnapshot(snapshot);

        if (refreshVer != _networkMenuRefreshVersion ||
            !ReferenceEquals(_networkConfigMenu, activeMenu) ||
            !ReferenceEquals(_networkConfigPopup, activePopup) ||
            !activePopup.IsOpen)
        {
            return;
        }

        PopulateNetworkMenuItems(activeMenu, snapshot, out MenuItem latencyItem);
        if (measureLatency)
        {
            UpdateMenuLatencyLiveAsync(activeMenu, latencyItem).SafeFireAndForget("NETWORK-PING");
        }
    }

    private void ApplyHeaderFromSnapshot(NetworkNative.NetworkStatusSnapshotDto snapshot)
    {
        ApplyNetworkHeaderState(
            new NetworkNative.VnNetworkHeaderPod
            {
                Kind = snapshot.Kind,
                HasInternet = snapshot.HasInternet ? (byte)1 : (byte)0,
                SignalBars = snapshot.SignalBars,
                WifiSignalPercent = snapshot.WifiSignalPercent,
                IfIndex = snapshot.IfIndex
            },
            snapshot.PrimaryTitle);
    }

    private async Task UpdateMenuLatencyLiveAsync(ItemsControl ownerMenu, MenuItem latencyItem)
    {
        string arg = _settings.EnableLocalOnlyMode ? "local_only" : string.Empty;
        string summary = await Task.Run(() =>
            NetworkNative.TryExecuteAction(NetworkNative.ActionPingTest, arg, out string res) ? res : string.Empty)
            .ConfigureAwait(true);

        if (_cleanedUp || !ReferenceEquals(_networkConfigMenu, ownerMenu) || _networkConfigPopup is not { IsOpen: true }) return;

        _lastMeasuredLatencyText = string.IsNullOrWhiteSpace(summary) || summary == "timeout"
            ? Loc.Get("network.timeout")
            : summary;
        latencyItem.InputGestureText = _lastMeasuredLatencyText;
    }

    private (Popup Popup, ItemsControl Menu) BuildNetworkPopup(
        NetworkNative.NetworkStatusSnapshotDto snap,
        out MenuItem latencyItem)
    {
        var menu = new ItemsControl
        {
            Style = (Style)FindResource("StatusBarMenuHostStyle"),
            MinWidth = 314,
            Language = Language
        };
        AutomationProperties.SetName(menu, Loc.Get("network.title"));
        menu.PreviewKeyDown += (_, e) =>
        {
            if (e.Key == Key.Escape)
            {
                e.Handled = true;
                CloseNetworkConfigMenu();
            }
        };

        PopulateNetworkMenuItems(menu, snap, out latencyItem);

        var popup = new Popup
        {
            PlacementTarget = NetworkStatusButton,
            Placement = PlacementMode.Bottom,
            VerticalOffset = 6,
            HorizontalOffset = -90,
            AllowsTransparency = true,
            PopupAnimation = PopupAnimation.None,
            StaysOpen = true,
            Focusable = false,
            Child = menu
        };
        popup.Opened += NetworkConfigPopup_Opened;
        popup.Closed += NetworkConfigPopup_Closed;
        return (popup, menu);
    }

    private void PopulateNetworkMenuItems(
        ItemsControl menu,
        NetworkNative.NetworkStatusSnapshotDto snap,
        out MenuItem latencyItem)
    {
        var existingSubmenus = new System.Collections.Generic.Dictionary<string, MenuItem>(StringComparer.Ordinal);
        for (int i = 0; i < menu.Items.Count; i++)
        {
            if (menu.Items[i] is MenuItem { Tag: string subTag } existing && subTag.StartsWith("sub:", StringComparison.Ordinal))
            {
                existingSubmenus[subTag] = existing;
            }
        }

        var nextItems = new System.Collections.Generic.List<object>(14);
        nextItems.Add(new TextBlock
        {
            Text = Loc.Get("network.title"),
            Foreground = UiPalette.PrimaryBrush,
            FontSize = 13,
            Margin = new Thickness(12, 6, 12, 7)
        });

        bool? airplaneEnabled = snap.AirplaneModeEnabled;
        MenuItem airplaneRow = null!;
        airplaneRow = CreateSelectableRow(
            Loc.Get("network.airplaneMode"),
            "NetMenuAirplaneIconGeometry",
            _airplaneModeChanging ? "..." : airplaneEnabled.HasValue
                ? Loc.Get(airplaneEnabled.Value ? "network.on" : "network.off") : string.Empty,
            isSelected: airplaneEnabled == true,
            () => ToggleAirplaneModeAsync(airplaneRow, airplaneEnabled).SafeFireAndForget("AIRPLANE-MODE"));
        airplaneRow.IsEnabled = !_airplaneModeChanging;
        nextItems.Add(airplaneRow);

        // 1. Clear top Connection Mode selector: active connection is highlighted with ✓,
        //    and switching to Ethernet or Wi-Fi is 1 click right at the top.
        AddConnectionModeRows(nextItems, snap);
        nextItems.Add(CreateMenuSeparator());

        // 2. Wi-Fi network picker & explicit adapter On/Off controls
        if (snap.HasWifiHardware || snap.Kind == NetworkNative.KindWifi)
        {
            nextItems.Add(SyncOrUseSubmenu(existingSubmenus, "sub:wifi", BuildWifiNetworksSubmenu(snap)));
        }

        if (snap.Adapters.Count > 0)
        {
            nextItems.Add(SyncOrUseSubmenu(existingSubmenus, "sub:adapters", BuildAdaptersSubmenu(snap)));
        }

        nextItems.Add(CreateMenuSeparator());

        // 3. Advanced inspection & config: 1-click Copy IPv4 (masked for privacy), Details, Quick DNS, Proxy & VPN, Diagnostics
        bool hasIpv4 = !string.IsNullOrWhiteSpace(snap.Ipv4);
        MenuItem copyIpv4Item = null!;
        copyIpv4Item = CreateNetworkActionItem(
            Loc.Get("network.copyIpv4"),
            "NetMenuCopyIconGeometry",
            string.Empty,
            () => CopyTextWithRowFeedback(copyIpv4Item, snap.Ipv4, string.Empty));
        copyIpv4Item.IsEnabled = hasIpv4;
        nextItems.Add(copyIpv4Item);

        nextItems.Add(SyncOrUseSubmenu(existingSubmenus, "sub:details", BuildNetworkDetailsSubmenu(snap)));

        var dnsSubmenu = SyncOrUseSubmenu(existingSubmenus, "sub:dns", BuildQuickDnsSubmenu(snap));
        dnsSubmenu.IsEnabled = !string.IsNullOrWhiteSpace(snap.AdapterFriendlyName);
        nextItems.Add(dnsSubmenu);

        nextItems.Add(SyncOrUseSubmenu(existingSubmenus, "sub:proxy", BuildProxyAndVpnSubmenu(snap)));
        nextItems.Add(SyncOrUseSubmenu(existingSubmenus, "sub:diag", BuildDiagnosticsSubmenu(out latencyItem)));

        nextItems.Add(CreateMenuSeparator());

        // 4. Direct jump to Windows Network & Internet Settings
        var settings = CreateNetworkActionItem(
            Loc.Get("network.settings") + "…",
            "TraySettingsIconGeometry",
            string.Empty,
            () => RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ms-settings:network-status"));
        settings.Icon = null;
        nextItems.Add(settings);

        SyncMenuItemsWithoutDetaching(menu.Items, nextItems);
    }

    private static void SyncMenuItemsWithoutDetaching(ItemCollection current, System.Collections.Generic.List<object> desired)
    {
        var previousRows = new System.Collections.Generic.Dictionary<string, MenuItem>(StringComparer.Ordinal);
        foreach (object entry in current)
        {
            if (entry is MenuItem { Header: string oldHeader } oldRow) previousRows.TryAdd(oldHeader, oldRow);
        }
        foreach (object entry in desired)
        {
            if (entry is not MenuItem { Header: string header } row || row.IsLoaded
                || !previousRows.TryGetValue(header, out var previous) || !previous.IsLoaded
                || row.IsChecked == previous.IsChecked || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation) continue;
            // Rebuilt rows enter with the previous visual state, then animate to the confirmed selection.
            bool selected = row.IsChecked;
            row.IsChecked = previous.IsChecked;
            row.Loaded += RestoreSelection;
            void RestoreSelection(object sender, RoutedEventArgs e)
            {
                row.Loaded -= RestoreSelection;
                row.Dispatcher.BeginInvoke(DispatcherPriority.Render, new Action(() => row.IsChecked = selected));
            }
        }
        var preserved = new System.Collections.Generic.HashSet<object>(System.Collections.Generic.ReferenceEqualityComparer.Instance);
        for (int i = 0; i < desired.Count; i++)
        {
            preserved.Add(desired[i]);
        }

        for (int i = current.Count - 1; i >= 0; i--)
        {
            if (!preserved.Contains(current[i]!))
            {
                current.RemoveAt(i);
            }
        }

        for (int i = 0; i < desired.Count; i++)
        {
            object target = desired[i];
            if (i < current.Count && ReferenceEquals(current[i], target))
            {
                continue;
            }

            current.Insert(i, target);
        }
    }

    private static MenuItem SyncOrUseSubmenu(
        System.Collections.Generic.Dictionary<string, MenuItem> existingByTag,
        string tag,
        MenuItem built)
    {
        built.Tag = tag;
        if (!existingByTag.TryGetValue(tag, out var target))
        {
            return built;
        }

        target.Header = built.Header;
        target.Icon = built.Icon;
        target.InputGestureText = built.InputGestureText;
        target.IsEnabled = built.IsEnabled;

        var children = new System.Collections.Generic.List<object>(built.Items.Count);
        foreach (object child in built.Items) children.Add(child);
        built.Items.Clear();
        SyncMenuItemsWithoutDetaching(target.Items, children);

        return target;
    }

    private void AddConnectionModeRows(System.Collections.Generic.List<object> items, NetworkNative.NetworkStatusSnapshotDto snap)
    {
        bool hasWifi = snap.HasWifiHardware || snap.Kind == NetworkNative.KindWifi;
        var primaryEth = FindPrimaryPhysicalEthernet(snap);

        if (!hasWifi && primaryEth == null && snap.Kind == NetworkNative.KindDisconnected)
        {
            var offlineRow = CreateNetworkActionItem(
                Loc.Get("network.disconnected"),
                "NetMenuOfflineIconGeometry",
                Loc.Get("network.offline"),
                () => { });
            offlineRow.IsEnabled = false;
            items.Add(offlineRow);
            return;
        }

        if (hasWifi)
        {
            bool wifiActive = snap.Kind == NetworkNative.KindWifi;
            string wifiTitle = wifiActive
                ? (!string.IsNullOrWhiteSpace(snap.PrimaryTitle) ? snap.PrimaryTitle : Loc.Get("network.wifi"))
                : Loc.Get("network.switchToWifi");

            string wifiDetail;
            if (wifiActive)
            {
                string reach = snap.HasInternet ? Loc.Get("network.internet") : Loc.Get("network.noInternet");
                wifiDetail = string.IsNullOrWhiteSpace(snap.LinkSpeedLabel)
                    ? reach
                    : $"{reach} · {snap.LinkSpeedLabel}";
            }
            else
            {
                wifiDetail = snap.WifiEnabled ? Loc.Get("network.ready") : Loc.Get("network.off");
            }

            string wifiAdapterName = FindFirstAdapterName(snap, NetworkNative.KindWifi);
            MenuItem wifiRow = null!;
            wifiRow = CreateSelectableRow(
                wifiTitle,
                "NetMenuWifiIconGeometry",
                wifiDetail,
                isSelected: wifiActive,
                () =>
                {
                    if (!wifiActive)
                    {
                        wifiRow.InputGestureText = "...";
                        RunNetworkActionAsync(NetworkNative.ActionSwitchToWifi, wifiAdapterName, refreshDelayMs: 1800);
                    }
                });
            items.Add(wifiRow);
        }

        if (primaryEth != null || snap.Kind == NetworkNative.KindEthernet)
        {
            bool ethActive = snap.Kind == NetworkNative.KindEthernet;
            bool ethAdminOn = primaryEth?.AdminEnabled ?? true;
            bool ethPluggedOrDisabled = !ethAdminOn || (primaryEth?.IsUp ?? ethActive) || (primaryEth?.MediaConnected ?? ethActive);

            string ethTitle = ethActive
                ? (!string.IsNullOrWhiteSpace(snap.PrimaryTitle) ? snap.PrimaryTitle : Loc.Get("network.ethernet"))
                : (ethPluggedOrDisabled ? Loc.Get("network.switchToEthernet") : Loc.Get("network.ethernet"));

            string ethDetail;
            if (ethActive)
            {
                string reach = snap.HasInternet ? Loc.Get("network.internet") : Loc.Get("network.noInternet");
                ethDetail = string.IsNullOrWhiteSpace(snap.LinkSpeedLabel)
                    ? reach
                    : $"{reach} · {snap.LinkSpeedLabel}";
            }
            else if (!ethAdminOn)
            {
                ethDetail = Loc.Get("network.disabled");
            }
            else if (ethPluggedOrDisabled)
            {
                ethDetail = !string.IsNullOrWhiteSpace(primaryEth?.LinkSpeedLabel)
                    ? $"{Loc.Get("network.ready")} · {primaryEth.LinkSpeedLabel}"
                    : Loc.Get("network.ready");
            }
            else
            {
                ethDetail = Loc.Get("network.unplugged");
            }

            string targetEthName = primaryEth?.FriendlyName ?? string.Empty;
            MenuItem ethRow = null!;
            ethRow = CreateSelectableRow(
                ethTitle,
                "NetMenuEthernetIconGeometry",
                ethDetail,
                isSelected: ethActive,
                () =>
                {
                    if (!ethActive && ethPluggedOrDisabled)
                    {
                        ethRow.InputGestureText = "...";
                        RunNetworkActionAsync(NetworkNative.ActionSwitchToEthernet, targetEthName, refreshDelayMs: 1600);
                    }
                });
            ethRow.IsEnabled = ethActive || ethPluggedOrDisabled;
            items.Add(ethRow);
        }
    }

    private static NetworkNative.NetworkAdapterDto? FindPrimaryPhysicalEthernet(NetworkNative.NetworkStatusSnapshotDto snap)
    {
        for (int i = 0; i < snap.Adapters.Count; i++)
        {
            var candidate = snap.Adapters[i];
            if (candidate.Kind == NetworkNative.KindEthernet && (candidate.IsPhysical || candidate.IsPrimary))
            {
                return candidate;
            }
        }

        return null;
    }

    private MenuItem BuildWifiNetworksSubmenu(NetworkNative.NetworkStatusSnapshotDto snap)
    {
        string activeHint = !snap.WifiEnabled
            ? Loc.Get("network.off")
            : (snap.Kind == NetworkNative.KindWifi && snap.WifiSignalPercent > 0
                ? $"{snap.WifiSignalPercent}%"
                : Loc.Get("network.on"));
        var root = CreateSubmenuRoot(Loc.Get("network.wifiNetworks"), "NetMenuWifiIconGeometry", activeHint);

        for (int i = 0; i < snap.WifiNetworks.Count; i++)
        {
            var net = snap.WifiNetworks[i];
            string targetProfile = !string.IsNullOrWhiteSpace(net.ProfileName) ? net.ProfileName : net.Ssid;
            bool isConnected = net.Connected;
            string detail = isConnected
                ? $"{Loc.Get("network.connected")} · {net.SignalPercent}%"
                : (net.HasProfile
                    ? $"{Loc.Get("network.saved")} · {net.SignalPercent}%"
                    : $"{net.SignalPercent}%");

            MenuItem ssidItem = null!;
            ssidItem = CreateSelectableRow(
                net.Ssid,
                "NetMenuWifiIconGeometry",
                detail,
                isSelected: isConnected,
                () =>
                {
                    if (!isConnected)
                    {
                        ssidItem.InputGestureText = "...";
                        RunNetworkActionAsync(NetworkNative.ActionConnectWifi, targetProfile, refreshDelayMs: 1600);
                    }
                });
            root.Items.Add(ssidItem);
        }

        if (snap.WifiNetworks.Count > 0)
        {
            root.Items.Add(CreateMenuSeparator());
        }

        if (snap.Kind == NetworkNative.KindWifi)
        {
            MenuItem disconnectItem = null!;
            disconnectItem = CreateNetworkActionItem(
                Loc.Get("network.disconnectWifi"),
                "NetMenuOfflineIconGeometry",
                string.Empty,
                () =>
                {
                    disconnectItem.InputGestureText = "...";
                    RunNetworkActionAsync(NetworkNative.ActionDisconnectWifi, string.Empty, refreshDelayMs: 900);
                });
            root.Items.Add(disconnectItem);
        }

        bool turnOn = !snap.WifiEnabled;
        MenuItem powerItem = null!;
        powerItem = CreateNetworkActionItem(
            turnOn ? Loc.Get("network.turnOnWifi") : Loc.Get("network.turnOffWifi"),
            turnOn ? "NetMenuWifiIconGeometry" : "TrayExitIconGeometry",
            snap.WifiEnabled ? Loc.Get("network.on") : Loc.Get("network.off"),
            () =>
            {
                powerItem.InputGestureText = "...";
                RunNetworkActionAsync(
                    NetworkNative.ActionSetWifiEnabled,
                    turnOn ? "1" : "0",
                    refreshDelayMs: turnOn ? 1500 : 700);
            });
        root.Items.Add(powerItem);

        return root;
    }

    private static string FindFirstAdapterName(NetworkNative.NetworkStatusSnapshotDto snap, byte kind)
    {
        for (int i = 0; i < snap.Adapters.Count; i++)
        {
            if (snap.Adapters[i].Kind == kind)
            {
                return snap.Adapters[i].FriendlyName;
            }
        }

        return string.Empty;
    }

    private MenuItem BuildNetworkDetailsSubmenu(NetworkNative.NetworkStatusSnapshotDto snap)
    {
        var root = CreateSubmenuRoot(Loc.Get("network.details"), "NetMenuInfoIconGeometry", string.Empty);

        AddCopyDetailRow(root, Loc.Get("network.adapter"), snap.AdapterDescription, snap.AdapterDescription);
        AddHiddenCopyDetailRow(root, Loc.Get("network.ipv4"), snap.Ipv4);
        if (!string.IsNullOrWhiteSpace(snap.Ipv6))
        {
            AddHiddenCopyDetailRow(root, Loc.Get("network.ipv6"), snap.Ipv6);
        }

        AddCopyDetailRow(root, Loc.Get("network.gateway"), snap.Gateway, snap.Gateway);
        AddCopyDetailRow(root, Loc.Get("network.dns"), snap.DnsSummary, snap.DnsSummary);
        AddCopyDetailRow(root, Loc.Get("network.mac"), snap.MacAddress, snap.MacAddress);
        AddCopyDetailRow(root, Loc.Get("network.linkSpeed"), snap.LinkSpeedLabel, snap.LinkSpeedLabel);

        if (!_settings.EnableLocalOnlyMode && snap.HasInternet)
        {
            root.Items.Add(CreateMenuSeparator());
            MenuItem pubIpItem = null!;
            pubIpItem = CreateNetworkActionItem(
                Loc.Get("network.copyPublicIp"),
                "NetMenuCopyIconGeometry",
                string.Empty,
                () => CopyPublicIpAsync(pubIpItem));
            root.Items.Add(pubIpItem);
        }

        return root;
    }

    private void AddHiddenCopyDetailRow(MenuItem parent, string label, string copyValue)
    {
        bool available = !string.IsNullOrWhiteSpace(copyValue);
        MenuItem item = null!;
        item = CreateNetworkActionItem(
            label,
            "NetMenuCopyIconGeometry",
            string.Empty,
            () => CopyTextWithRowFeedback(item, copyValue, string.Empty));
        item.IsEnabled = available;
        parent.Items.Add(item);
    }

    private void AddCopyDetailRow(MenuItem parent, string label, string displayValue, string copyValue)
    {
        bool available = !string.IsNullOrWhiteSpace(displayValue);
        MenuItem item = null!;
        item = CreateNetworkActionItem(
            label,
            "NetMenuCopyIconGeometry",
            available ? displayValue : "—",
            () => CopyTextWithRowFeedback(item, copyValue, displayValue));
        item.IsEnabled = available;
        parent.Items.Add(item);
    }

    private MenuItem BuildAdaptersSubmenu(NetworkNative.NetworkStatusSnapshotDto snap)
    {
        var root = CreateSubmenuRoot(Loc.Get("network.adapters"), "NetMenuAdaptersIconGeometry", snap.Adapters.Count.ToString(Loc.GetCulture()));

        for (int i = 0; i < snap.Adapters.Count; i++)
        {
            var adapter = snap.Adapters[i];
            string adapterName = adapter.FriendlyName;
            bool isWifiRow = adapter.Kind == NetworkNative.KindWifi;
            bool currentlyEnabled = isWifiRow
                ? (adapter.AdminEnabled && snap.WifiEnabled)
                : adapter.AdminEnabled;

            string detail;
            if (!currentlyEnabled)
            {
                detail = Loc.Get("network.clickToEnable");
            }
            else if (adapter.IsPrimary)
            {
                detail = Loc.Get("network.clickToDisable");
            }
            else if (!adapter.IsUp)
            {
                detail = $"{Loc.Get("network.unplugged")} · {Loc.Get("network.clickToDisable")}";
            }
            else
            {
                detail = Loc.Get("network.clickToDisable");
            }

            string iconKey = isWifiRow
                ? (currentlyEnabled ? "NetMenuWifiIconGeometry" : "NetMenuOfflineIconGeometry")
                : "NetMenuEthernetIconGeometry";

            MenuItem item = null!;
            item = CreateSelectableRow(
                adapterName,
                iconKey,
                detail,
                isSelected: currentlyEnabled && adapter.IsPrimary,
                () =>
                {
                    item.InputGestureText = "...";
                    RunNetworkActionAsync(
                        NetworkNative.ActionSetAdapterEnabled,
                        $"{(currentlyEnabled ? 0 : 1)}\n{adapterName}",
                        refreshDelayMs: 1400);
                });

            if (!string.IsNullOrWhiteSpace(adapter.Description))
            {
                item.ToolTip = adapter.Description;
            }

            root.Items.Add(item);
        }

        root.Items.Add(CreateMenuSeparator());
        root.Items.Add(CreateNetworkActionItem(
            Loc.Get("network.adapterControlPanel"),
            "TraySettingsIconGeometry",
            "ncpa.cpl",
            () => RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ncpa.cpl")));

        return root;
    }

    private MenuItem BuildQuickDnsSubmenu(NetworkNative.NetworkStatusSnapshotDto snap)
    {
        string currentBadge = snap.ActiveDnsPreset switch
        {
            NetworkNative.DnsPresetCloudflare => "1.1.1.1",
            NetworkNative.DnsPresetGoogle => "8.8.8.8",
            NetworkNative.DnsPresetQuad9 => "9.9.9.9",
            NetworkNative.DnsPresetAdGuard => "94.140.14.14",
            NetworkNative.DnsPresetDhcp => "DHCP",
            _ => string.Empty
        };

        var root = CreateSubmenuRoot(Loc.Get("network.quickDns"), "NetMenuDnsIconGeometry", currentBadge);
        string iface = snap.AdapterFriendlyName;

        root.Items.Add(CreateDnsPresetRow(Loc.Get("network.dnsAutomatic"), "DHCP", NetworkNative.DnsPresetDhcp, snap.ActiveDnsPreset, iface));
        root.Items.Add(CreateMenuSeparator());
        root.Items.Add(CreateDnsPresetRow("Cloudflare", "1.1.1.1", NetworkNative.DnsPresetCloudflare, snap.ActiveDnsPreset, iface));
        root.Items.Add(CreateDnsPresetRow("Google", "8.8.8.8", NetworkNative.DnsPresetGoogle, snap.ActiveDnsPreset, iface));
        root.Items.Add(CreateDnsPresetRow("Quad9", "9.9.9.9", NetworkNative.DnsPresetQuad9, snap.ActiveDnsPreset, iface));
        root.Items.Add(CreateDnsPresetRow("AdGuard", "94.140.14.14", NetworkNative.DnsPresetAdGuard, snap.ActiveDnsPreset, iface));

        return root;
    }

    private MenuItem CreateDnsPresetRow(string label, string hint, byte preset, byte activePreset, string interfaceName)
    {
        bool selected = activePreset == preset;
        MenuItem row = null!;
        row = CreateSelectableRow(
            label,
            "NetMenuDnsIconGeometry",
            hint,
            isSelected: selected,
            () =>
            {
                if (!selected)
                {
                    row.InputGestureText = "...";
                    RunNetworkActionAsync(NetworkNative.ActionApplyDnsPreset, $"{preset}\n{interfaceName}", refreshDelayMs: 1200);
                }
            });
        return row;
    }

    private MenuItem BuildProxyAndVpnSubmenu(NetworkNative.NetworkStatusSnapshotDto snap)
    {
        string proxySummary = snap.ProxyEnabled ? Loc.Get("network.on") : Loc.Get("network.off");
        var root = CreateSubmenuRoot(Loc.Get("network.proxyVpn"), "NetMenuProxyIconGeometry", proxySummary);

        string proxyDetail = snap.ProxyEnabled
            ? (!string.IsNullOrWhiteSpace(snap.ProxyServer)
                ? $"{snap.ProxyServer} · {Loc.Get("network.clickToDisable")}"
                : Loc.Get("network.clickToDisable"))
            : Loc.Get("network.clickToEnable");

        MenuItem proxyRow = null!;
        proxyRow = CreateSelectableRow(
            Loc.Get("network.systemProxy"),
            "NetMenuProxyIconGeometry",
            proxyDetail,
            isSelected: snap.ProxyEnabled,
            () =>
            {
                proxyRow.InputGestureText = "...";
                RunNetworkActionAsync(NetworkNative.ActionToggleProxy, string.Empty, refreshDelayMs: 250);
            });
        root.Items.Add(proxyRow);

        root.Items.Add(CreateMenuSeparator());

        root.Items.Add(CreateNetworkActionItem(
            Loc.Get("network.proxySettings"),
            "TraySettingsIconGeometry",
            string.Empty,
            () => RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ms-settings:network-proxy")));

        root.Items.Add(CreateNetworkActionItem(
            Loc.Get("network.vpnSettings"),
            "NetMenuProxyIconGeometry",
            string.Empty,
            () => RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ms-settings:network-vpn")));

        root.Items.Add(CreateNetworkActionItem(
            Loc.Get("network.hotspot"),
            "NetMenuHotspotIconGeometry",
            string.Empty,
            () => RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ms-settings:network-mobilehotspot")));

        return root;
    }

    private MenuItem BuildDiagnosticsSubmenu(out MenuItem latencyItem)
    {
        var root = CreateSubmenuRoot(Loc.Get("network.diagnostics"), "NetMenuToolsIconGeometry", string.Empty);

        string initialLatency = string.IsNullOrWhiteSpace(_lastMeasuredLatencyText)
            ? Loc.Get("network.measuring")
            : _lastMeasuredLatencyText;

        MenuItem capturedLatency = null!;
        capturedLatency = CreateNetworkActionItem(
            Loc.Get("network.testLatency"),
            "NetMenuToolsIconGeometry",
            initialLatency,
            () => CopyLivePingAsync(capturedLatency));
        latencyItem = capturedLatency;
        root.Items.Add(latencyItem);

        MenuItem flushItem = null!;
        flushItem = CreateNetworkActionItem(
            Loc.Get("network.flushDns"),
            "TrayRestartIconGeometry",
            string.Empty,
            () =>
            {
                flushItem.InputGestureText = "...";
                RunNetworkActionAsync(NetworkNative.ActionFlushDns, string.Empty, refreshDelayMs: 250);
            });
        root.Items.Add(flushItem);

        MenuItem renewItem = null!;
        renewItem = CreateNetworkActionItem(
            Loc.Get("network.renewDhcp"),
            "NetMenuAdaptersIconGeometry",
            string.Empty,
            () =>
            {
                renewItem.InputGestureText = "...";
                RunNetworkActionAsync(NetworkNative.ActionRenewDhcp, string.Empty, refreshDelayMs: 2200);
            });
        root.Items.Add(renewItem);

        root.Items.Add(CreateNetworkActionItem(
            Loc.Get("network.resetStack"),
            "TrayResetIconGeometry",
            string.Empty,
            () => RunNetworkActionAsync(NetworkNative.ActionResetStack, string.Empty, refreshDelayMs: 1500)));

        root.Items.Add(CreateMenuSeparator());

        root.Items.Add(CreateNetworkActionItem(
            Loc.Get("network.adapterControlPanel"),
            "TraySettingsIconGeometry",
            "ncpa.cpl",
            () => RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ncpa.cpl")));

        return root;
    }

    private MenuItem CreateSubmenuRoot(string header, string iconResourceKey, string rightText) =>
        new()
        {
            Style = (Style)FindResource("StatusBarMenuItemStyle"),
            Header = header,
            Icon = TryFindResource(iconResourceKey),
            InputGestureText = rightText
        };

    private MenuItem CreateNetworkActionItem(string header, string iconResourceKey, string rightText, Action onClick)
    {
        var item = new MenuItem
        {
            Style = (Style)FindResource("StatusBarMenuItemStyle"),
            Header = header,
            Icon = TryFindResource(iconResourceKey),
            InputGestureText = rightText,
            StaysOpenOnClick = true
        };
        item.Click += (_, e) =>
        {
            e.Handled = true;
            onClick();
        };
        return item;
    }

    private MenuItem CreateSelectableRow(string header, string iconResourceKey, string rightText, bool isSelected, Action onClick)
    {
        var item = new MenuItem
        {
            Style = (Style)FindResource("StatusBarMenuItemStyle"),
            Header = header,
            Icon = TryFindResource(iconResourceKey),
            InputGestureText = rightText,
            IsChecked = isSelected,
            StaysOpenOnClick = true
        };
        item.Click += (_, e) =>
        {
            e.Handled = true;
            onClick();
        };
        return item;
    }

    private Separator CreateMenuSeparator() =>
        new() { Style = (Style)FindResource("TraySeparatorStyle") };

    private void RunNetworkActionAsync(uint action, string argument, int refreshDelayMs = 450)
    {
        Task.Run(async () =>
        {
            _ = NetworkNative.TryExecuteAction(action, argument, out _);
            RefreshHeaderAndOpenMenuIfNeeded();
            if (refreshDelayMs > 0)
            {
                await Task.Delay(refreshDelayMs).ConfigureAwait(false);
                RefreshHeaderAndOpenMenuIfNeeded();
            }
        }).SafeFireAndForget("NETWORK-ACTION");
    }

    private static NetworkNative.NetworkStatusSnapshotDto QueryNetworkMenuSnapshot()
    {
        var snapshot = NetworkNative.QueryFullSnapshot();
        snapshot.AirplaneModeEnabled = DisplayNative.GetAirplaneModeEnabled();
        return snapshot;
    }

    private async Task ToggleAirplaneModeAsync(MenuItem row, bool? enabled)
    {
        if (_airplaneModeChanging) return;
        if (!enabled.HasValue)
        {
            RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ms-settings:network-airplanemode");
            return;
        }

        _airplaneModeChanging = true;
        row.IsEnabled = false;
        row.InputGestureText = "...";
        try
        {
            bool success = await Task.Run(() => DisplayNative.SetAirplaneModeEnabled(!enabled.Value));
            if (success)
                row.IsChecked = !enabled.Value;
            else
                RunNetworkActionAsync(NetworkNative.ActionOpenTarget, "ms-settings:network-airplanemode");
            await Task.Delay(450);
        }
        finally
        {
            _airplaneModeChanging = false;
            row.IsEnabled = true;
            RefreshHeaderAndOpenMenuIfNeeded();
        }
    }

    private void CopyTextWithRowFeedback(MenuItem row, string? copyValue, string restoreDisplay)
    {
        if (string.IsNullOrWhiteSpace(copyValue)) return;
        CopyTextSafely(copyValue);
        row.InputGestureText = Loc.Get("debug.copied");
        Task.Run(async () =>
        {
            await Task.Delay(1100).ConfigureAwait(false);
            if (_cleanedUp) return;
            _ = Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
            {
                if (_cleanedUp) return;
                row.InputGestureText = restoreDisplay;
            }));
        }).SafeFireAndForget("NETWORK-COPY-UI");
    }

    private void CopyPublicIpAsync(MenuItem row)
    {
        if (_settings.EnableLocalOnlyMode) return;
        row.InputGestureText = "...";
        Task.Run(() =>
        {
            if (!NetworkNative.TryExecuteAction(NetworkNative.ActionFetchPublicIp, string.Empty, out string ip) ||
                string.IsNullOrWhiteSpace(ip))
            {
                _ = Dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() => row.InputGestureText = Loc.Get("network.timeout")));
                return;
            }

            _ = Dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() => CopyTextWithRowFeedback(row, ip, string.Empty)));
        }).SafeFireAndForget("NETWORK-PUBLIC-IP");
    }

    private void CopyLivePingAsync(MenuItem row)
    {
        string arg = _settings.EnableLocalOnlyMode ? "local_only" : string.Empty;
        row.InputGestureText = Loc.Get("network.measuring");
        Task.Run(() =>
        {
            if (!NetworkNative.TryExecuteAction(NetworkNative.ActionPingTest, arg, out string ping) ||
                string.IsNullOrWhiteSpace(ping) || ping == "timeout")
            {
                _ = Dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() =>
                {
                    _lastMeasuredLatencyText = Loc.Get("network.timeout");
                    row.InputGestureText = _lastMeasuredLatencyText;
                }));
                return;
            }

            _ = Dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() =>
            {
                _lastMeasuredLatencyText = ping;
                CopyTextWithRowFeedback(row, ping, ping);
            }));
        }).SafeFireAndForget("NETWORK-PING-COPY");
    }

    private static void CopyTextSafely(string? value)
    {
        if (string.IsNullOrWhiteSpace(value)) return;
        try
        {
            Clipboard.SetDataObject(value, true);
        }
        catch (ExternalException ex)
        {
            RuntimeLog.Warn("NETWORK-COPY", ex.Message);
        }
    }

    private void NetworkConfigPopup_Opened(object? sender, EventArgs e)
    {
        if (sender is not Popup { Child: ItemsControl menu } popup) return;
        _networkMenuInteractionUntilTick = Environment.TickCount64 + 240;

        popup.PopupAnimation = PopupAnimation.None;
        menu.ApplyTemplate();
        EnsureFloatingMenuTopmost(menu);

        if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface)
        {
            var token = new object();
            _networkMenuEntranceToken = token;
            if (!AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation)
            {
                surface.BeginAnimation(OpacityProperty, null);
                surface.Opacity = 0;
            }

            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
            {
                if (!ReferenceEquals(_networkMenuEntranceToken, token) || !popup.IsOpen) return;
                ClipboardTray.AnimateMenuSurface(surface, NetworkStatusButton, fresh: true);
            }));
        }
    }

    private void NetworkConfigPopup_Closed(object? sender, EventArgs e)
    {
        _networkMenuInteractionUntilTick = Environment.TickCount64 + 180;

        if (sender is Popup { Child: ItemsControl menu })
        {
            CloseAllNetworkSubmenus(menu, animate: false);
            if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface)
            {
                MenuSurfaceSpring.Reset(surface);
            }
        }

        if (ReferenceEquals(_networkConfigPopup, sender))
        {
            _networkConfigPopup = null;
            _networkConfigMenu = null;
        }

        if (_isExpanded && !NotchWrapper.IsMouseOver && !_settings.DisableMouseLeaveAutoClose)
        {
            _hoverCollapseTimer.Stop();
            _hoverCollapseTimer.Interval = TimeSpan.FromMilliseconds(_settings.HoverCollapseDelay);
            _hoverCollapseTimer.Start();
        }
    }

    private void NetworkSubmenu_Opened(object sender, EventArgs e)
    {
        if (sender is not Popup { Child: FrameworkElement child } popup) return;
        EnsureFloatingMenuTopmost(child);

        if (popup.TemplatedParent is MenuItem item &&
            item.Template?.FindName("SubmenuSurface", item) is FrameworkElement surface)
        {
            if (!AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation)
            {
                surface.BeginAnimation(OpacityProperty, null);
                surface.Opacity = 0;
            }

            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
            {
                if (!popup.IsOpen || !TrayMotion.GetPopupOpen(popup)) return;
                ClipboardTray.AnimateMenuSurface(surface, popup.PlacementTarget as FrameworkElement, fresh: true, submenu: true);
            }));
        }
    }

    private void NetworkSubmenu_Closed(object sender, EventArgs e)
    {
        if (sender is not Popup popup) return;
        if (popup.TemplatedParent is MenuItem item)
        {
            item.SetCurrentValue(MenuItem.IsSubmenuOpenProperty, false);
            if (item.Template?.FindName("SubmenuSurface", item) is FrameworkElement surface)
                MenuSurfaceSpring.Reset(surface);
        }

        popup.PopupAnimation = PopupAnimation.None;
    }

    private void EnsureFloatingMenuTopmost(FrameworkElement element)
    {
        void Promote()
        {
            if (_cleanedUp || !element.IsVisible) return;
            if (PresentationSource.FromVisual(element) is HwndSource source && source.Handle != IntPtr.Zero)
            {
                Win32Interop.SetWindowPos(
                    source.Handle,
                    Win32Interop.HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    Win32Interop.SWP_NOMOVE | Win32Interop.SWP_NOSIZE | Win32Interop.SWP_NOACTIVATE | Win32Interop.SWP_SHOWWINDOW);
            }
        }

        Promote();
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(Promote));
    }

    private void StatusBarMenuItem_MouseEnter(object sender, MouseEventArgs e)
    {
        if (sender is not MenuItem hovered || _networkConfigPopup is not { IsOpen: true }) return;
        if (ItemsControl.ItemsControlFromItemContainer(hovered) is not ItemsControl parent) return;

        for (int i = 0; i < parent.Items.Count; i++)
        {
            if (parent.Items[i] is MenuItem sibling && !ReferenceEquals(sibling, hovered) && sibling.IsSubmenuOpen)
            {
                CloseAllNetworkSubmenus(sibling);
                sibling.IsSubmenuOpen = false;
            }
        }

        if (hovered.HasItems && !hovered.IsSubmenuOpen)
        {
            hovered.IsSubmenuOpen = true;
        }
    }

    private void StatusBarMenuItem_Pressed(object sender, RoutedEventArgs e) => SetStatusBarMenuRowOpacity(sender, 0.7);

    private void StatusBarMenuItem_Released(object sender, RoutedEventArgs e) => SetStatusBarMenuRowOpacity(sender, 1.0);

    private static void SetStatusBarMenuRowOpacity(object sender, double opacity)
    {
        if (sender is MenuItem item && item.Template?.FindName("MenuRow", item) is Border row)
        {
            TrayMotion.SetOpacity(row, opacity);
            TrayMotion.SetScale(row, opacity < 1 ? .985 : 1);
        }
    }
}
