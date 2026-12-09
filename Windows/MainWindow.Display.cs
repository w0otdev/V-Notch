using System.Threading;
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

namespace VNotch;

public partial class MainWindow
{
    private Popup? _displayConfigPopup;
    private Popup? _closingDisplayPopup;
    private ItemsControl? _displayConfigMenu;
    private Slider? _displayBrightnessSlider;
    private MenuItem? _nightLightRow;
    private NightLightOptionsView? _nightLightOptionsView;
    private readonly SemaphoreSlim _nightOptionsGate = new(1, 1);
    private int _nightStrengthVersion;
    private MenuItem? _displayThemeRow;
    private DisplayNative.BrightnessTarget? _displayBrightnessTarget;
    private readonly SemaphoreSlim _displayBrightnessGate = new(1, 1);
    private int _displayBrightnessVersion;
    private bool _nightLightChanging;
    private bool? _nightLightEnabled;
    private bool? _lightThemeEnabled;
    private bool _displayThemeChanging;
    private long _displayMenuInteractionUntilTick;

    private bool IsDisplayMenuOpen => _displayConfigPopup is { IsOpen: true }
        || Environment.TickCount64 < _displayMenuInteractionUntilTick;

    private void InitializeDisplayControls()
    {
        DisplayStatusButton.AddHandler(Mouse.PreviewMouseDownEvent,
            new MouseButtonEventHandler((_, e) =>
            {
                if (e.ChangedButton is not (MouseButton.Left or MouseButton.Right)) return;
                e.Handled = true;
                ToggleDisplayMenu();
            }), handledEventsToo: true);
        AddHandler(Mouse.PreviewMouseDownEvent, new MouseButtonEventHandler((_, e) =>
        {
            if (_displayConfigPopup is not { IsOpen: true }) return;
            if (e.OriginalSource is Visual v && (ReferenceEquals(v, DisplayStatusButton) || v.IsDescendantOf(DisplayStatusButton))) return;
            CloseDisplayConfigMenu();
        }), handledEventsToo: true);
        RefreshDisplayAccessibleName();
    }

    private void RefreshDisplayAccessibleName()
    {
        if (DisplayStatusButton == null) return;
        AutomationProperties.SetName(DisplayStatusButton, Loc.Get("display.title"));
        DisplayStatusButton.ToolTip = Loc.Get("display.title");
        CloseDisplayConfigMenu();
    }

    private void DisplayStatus_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        if (InputManager.Current.MostRecentInputDevice is not MouseDevice) ToggleDisplayMenu();
    }

    private void DisplayStatus_MouseEnter(object sender, MouseEventArgs e) => AnimateDisplayHover(1.12);
    private void DisplayStatus_MouseLeave(object sender, MouseEventArgs e) => AnimateDisplayHover(1);
    private void AnimateDisplayHover(double scale)
    {
        var animation = new DoubleAnimation(scale, TimeSpan.FromMilliseconds(AnimationConfig.ReduceMotion ? 0 : 180));
        DisplayStatusScale.BeginAnimation(ScaleTransform.ScaleXProperty, animation);
        DisplayStatusScale.BeginAnimation(ScaleTransform.ScaleYProperty, animation);
    }

    private void ToggleDisplayMenu()
    {
        if (_cleanedUp || !_isExpanded || !_settings.ShowDisplayIndicator || IsGreetingInteractionBlocked) return;
        if (_displayConfigPopup is { IsOpen: true }) { CloseDisplayConfigMenu(); return; }
        FinishClosingDisplayPopupImmediately();
        CloseBatteryMenu();
        CloseNetworkConfigMenu();
        CloseBluetoothMenu();
        ++_displayBrightnessVersion;
        _displayBrightnessTarget = null;
        _nightLightEnabled = null;
        _lightThemeEnabled = null;
        var menu = new ItemsControl { Style = (Style)FindResource("StatusBarMenuHostStyle"), Language = Language, Focusable = true };
        AutomationProperties.SetName(menu, Loc.Get("display.title"));
        var brightness = new StackPanel { Margin = new Thickness(12, 6, 12, 4), Width = 260 };
        var label = new TextBlock { Text = Loc.Get("display.title"), Foreground = UiPalette.PrimaryBrush, FontSize = 13 };
        var slider = new ElasticSlider
        {
            Style = (Style)FindResource("DisplayBrightnessSliderStyle"),
            Minimum = 0, Maximum = 100, SmallChange = 1, LargeChange = 10,
            IsSnapToTickEnabled = false, TickFrequency = 0.1, IsMoveToPointEnabled = true,
            IsEnabled = false, Margin = new Thickness(0, 7, 0, 0), ToolTip = Loc.Get("display.brightness")
        };
        AutomationProperties.SetName(slider, Loc.Get("display.brightness"));
        ToolTipService.SetShowOnDisabled(slider, true);
        slider.ValueChanged += (_, e) =>
        {
            if (_displayBrightnessTarget is not { } target || !slider.IsEnabled) return;
            if (Math.Round(e.OldValue) == Math.Round(e.NewValue)) return;
            int percent = (int)Math.Round(slider.Value);
            SetDisplayBrightnessAsync(target, percent, ++_displayBrightnessVersion, menu).SafeFireAndForget("DISPLAY-BRIGHTNESS");
        };
        brightness.Children.Add(label);
        brightness.Children.Add(slider);
        menu.Items.Add(brightness);
        menu.Items.Add(CreateMenuSeparator());
        var rowStyle = (Style)FindResource("DisplayControlMenuItemStyle");
        var theme = CreateSelectableRow(Loc.Get("display.darkModeToggle"), "DisplayAppearanceIconGeometry", "...", false,
            () => ToggleDisplayThemeAsync().SafeFireAndForget("DISPLAY-THEME"));
        theme.Style = rowStyle;
        theme.IsEnabled = false;
        menu.Items.Add(theme);
        var nightLight = CreateSelectableRow(Loc.Get("display.nightLight"), "DisplayNightLightIconGeometry", "...", false,
            () => ToggleNightLightAsync().SafeFireAndForget("NIGHT-LIGHT"));
        nightLight.Style = rowStyle;
        nightLight.IsEnabled = false;
        menu.Items.Add(nightLight);
        var nightOptions = new NightLightOptionsView();
        TrayMotion.SetOpacity(nightOptions, 0.45);
        nightOptions.Resources["DisplayBrightnessSliderStyle"] = FindResource("DisplayBrightnessSliderStyle");
        nightOptions.Changed += patch => ApplyNightOptionsAsync(nightOptions, patch).SafeFireAndForget("NIGHT-LIGHT-OPTIONS");
        menu.Items.Add(nightOptions);
        menu.Items.Add(CreateMenuSeparator());
        var settings = CreateNetworkActionItem(Loc.Get("display.settings") + "…", "TraySettingsIconGeometry", string.Empty,
            () => OpenDisplaySettings("ms-settings:display"));
        settings.Style = rowStyle;
        settings.Icon = null;
        menu.Items.Add(settings);
        menu.PreviewKeyDown += (_, e) => { if (e.Key == Key.Escape) { e.Handled = true; CloseDisplayConfigMenu(); DisplayStatusButton.Focus(); } };
        var popup = new Popup
        {
            PlacementTarget = DisplayStatusButton, Placement = PlacementMode.Bottom,
            VerticalOffset = 6, HorizontalOffset = -110,
            AllowsTransparency = true, StaysOpen = true, Child = menu
        };
        bool geometryQueued = false;
        nightOptions.RevealGeometryChanged += () =>
        {
            if (geometryQueued || _cleanedUp || !popup.IsOpen) return;
            geometryQueued = true;
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
            {
                geometryQueued = false;
                if (_cleanedUp || !ReferenceEquals(_displayConfigPopup, popup) || !popup.IsOpen) return;
                if (menu.Template?.FindName("MenuSurface", menu) is not FrameworkElement surface) return;
                // Keep the HWND envelope steady while the visible surface and its rows change height.
                double margin = surface.Parent is FrameworkElement root ? root.Margin.Top + root.Margin.Bottom : 0;
                menu.MinHeight = nightOptions.IsRevealing
                    ? Math.Max(menu.MinHeight, surface.ActualHeight + margin + nightOptions.PendingRevealGrowth)
                    : 0;
            }));
        };
        _displayConfigPopup = popup;
        _displayConfigMenu = menu;
        _displayBrightnessSlider = slider;
        _nightLightRow = nightLight;
        _nightLightOptionsView = nightOptions;
        _displayThemeRow = theme;
        menu.ApplyTemplate();
        if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement initialSurface)
        {
            initialSurface.VerticalAlignment = VerticalAlignment.Top;
            if (!AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation) initialSurface.Opacity = 0;
        }
        popup.Opened += (_, _) =>
        {
            menu.ApplyTemplate();
            EnsureFloatingMenuTopmost(menu);
            // Placement and initial layout must finish before resolving the opening anchor.
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
            {
                if (!ReferenceEquals(_displayConfigPopup, popup) || !popup.IsOpen) return;
                if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface)
                    ClipboardTray.AnimateMenuSurface(surface, DisplayStatusButton, fresh: true);
            }));
            menu.Focus();
        };
        popup.IsOpen = true;
        nint window = new WindowInteropHelper(this).Handle;
        LoadDisplayControlsAsync(menu, window).SafeFireAndForget("DISPLAY-LOAD");
    }

    private async Task LoadDisplayControlsAsync(ItemsControl menu, nint window)
    {
        await Task.WhenAll(LoadDisplayBrightnessAsync(menu, window), LoadDisplayAppearanceAsync(menu));
    }

    private async Task LoadDisplayBrightnessAsync(ItemsControl menu, nint window)
    {
        DisplayNative.BrightnessTarget? target = null;
        try { target = await Task.Run(() => DisplayNative.QueryBrightness(window)).WaitAsync(TimeSpan.FromSeconds(4)); }
        catch (TimeoutException) { RuntimeLog.Warn("DISPLAY-BRIGHTNESS", "Monitor brightness query timed out."); }
        if (_cleanedUp || !ReferenceEquals(menu, _displayConfigMenu)) return;
        _displayBrightnessSlider!.Value = target?.Percent ?? 0;
        _displayBrightnessTarget = target;
        _displayBrightnessSlider.IsEnabled = target != null;
        _displayBrightnessSlider.ToolTip = target == null ? Loc.Get("display.brightnessUnavailable")
            : Loc.Get("display.brightness");
    }

    private async Task LoadDisplayAppearanceAsync(ItemsControl menu)
    {
        var state = await Task.Run(() => (NightLight: DisplayNative.QueryNightLightOptions(), LightTheme: DisplayNative.GetLightThemeEnabled()));
        if (_cleanedUp || !ReferenceEquals(menu, _displayConfigMenu)) return;
        _nightLightEnabled = state.NightLight?.Enabled;
        if (state.NightLight != null) _nightLightOptionsView?.SetOptions(state.NightLight);
        else _nightLightOptionsView?.ShowFeedback(Loc.Get("display.nightUnavailable"));
        _lightThemeEnabled = state.LightTheme;
        UpdateNightLightRow();
        UpdateDisplayThemeRow();
    }

    private async Task SetDisplayBrightnessAsync(DisplayNative.BrightnessTarget target, int percent, int version, ItemsControl menu)
    {
        await Task.Delay(100);
        await _displayBrightnessGate.WaitAsync();
        try
        {
            if (_cleanedUp || version != _displayBrightnessVersion) return;
            bool success = await Task.Run(() => DisplayNative.SetBrightness(target, percent));
            if (!success && ReferenceEquals(menu, _displayConfigMenu) && version == _displayBrightnessVersion)
            {
                _displayBrightnessSlider!.IsEnabled = false;
                _displayBrightnessSlider.ToolTip = Loc.Get("display.brightnessUnavailable");
            }
        }
        finally { _displayBrightnessGate.Release(); }
    }

    private async Task ToggleNightLightAsync()
    {
        if (_nightLightChanging) return;
        if (!_nightLightEnabled.HasValue) return;
        _nightLightChanging = true;
        UpdateNightLightRow();
        try
        {
            if (!await Task.Run(DisplayNative.ToggleNightLight))
            {
                _nightLightOptionsView?.ShowFeedback(Loc.Get("display.nightSaveFailed"));
                return;
            }
            await Task.Delay(500);
            _nightLightEnabled = await Task.Run(DisplayNative.GetNightLightEnabled);
        }
        finally { _nightLightChanging = false; UpdateNightLightRow(); }
    }

    private void UpdateNightLightRow()
    {
        if (_nightLightOptionsView != null)
        {
            bool enabled = _nightLightEnabled == true && !_nightLightChanging;
            _nightLightOptionsView.IsEnabled = enabled;
            TrayMotion.SetOpacity(_nightLightOptionsView, enabled ? 1 : 0.45);
        }
        if (_nightLightRow == null) return;
        _nightLightRow.IsEnabled = !_nightLightChanging && _nightLightEnabled.HasValue;
        _nightLightRow.IsChecked = _nightLightEnabled == true;
        _nightLightRow.InputGestureText = _nightLightChanging ? "..." : _nightLightEnabled.HasValue
            ? Loc.Get(_nightLightEnabled.Value ? "network.on" : "network.off") : Loc.Get("display.nightUnavailable");
    }

    private async Task ApplyNightOptionsAsync(NightLightOptionsView owner, DisplayNative.NightLightPatch patch)
    {
        int strengthVersion = _nightStrengthVersion;
        if (patch.Strength.HasValue)
        {
            strengthVersion = ++_nightStrengthVersion;
            await Task.Delay(140);
        }
        await _nightOptionsGate.WaitAsync();
        try
        {
            if (_cleanedUp || !ReferenceEquals(owner, _nightLightOptionsView) || !owner.IsEnabled
                || (patch.Strength.HasValue && strengthVersion != _nightStrengthVersion)) return;
            var updated = await Task.Run(() => DisplayNative.SetNightLightOptions(patch));
            if (updated == null && ReferenceEquals(owner, _nightLightOptionsView))
                owner.ShowFeedback(Loc.Get("display.nightSaveFailed"));
        }
        finally { _nightOptionsGate.Release(); }
    }

    private void OpenDisplaySettings(string uri)
    {
        CloseDisplayConfigMenu();
        SafeLauncher.TryOpenUrl(uri);
    }

    private async Task ToggleDisplayThemeAsync()
    {
        if (_displayThemeChanging) return;
        if (!_lightThemeEnabled.HasValue) { OpenDisplaySettings("ms-settings:colors"); return; }
        bool light = !_lightThemeEnabled.Value;
        _displayThemeChanging = true;
        UpdateDisplayThemeRow();
        try
        {
            if (!await Task.Run(() => DisplayNative.SetLightThemeEnabled(light))) { OpenDisplaySettings("ms-settings:colors"); return; }
            _lightThemeEnabled = light;
        }
        finally { _displayThemeChanging = false; UpdateDisplayThemeRow(); }
    }

    private void UpdateDisplayThemeRow()
    {
        if (_displayThemeRow == null) return;
        _displayThemeRow.IsEnabled = !_displayThemeChanging;
        _displayThemeRow.IsChecked = _lightThemeEnabled == false;
        _displayThemeRow.InputGestureText = _displayThemeChanging ? "..." : _lightThemeEnabled.HasValue
            ? Loc.Get(_lightThemeEnabled.Value ? "network.off" : "network.on") : Loc.Get("display.openSettings");
    }

    private void CloseDisplayConfigMenu(bool animate = true)
    {
        var popup = _displayConfigPopup;
        var menu = _displayConfigMenu;
        _displayConfigPopup = null;
        _displayConfigMenu = null;
        _nightLightRow = null;
        _nightLightOptionsView = null;
        _displayThemeRow = null;
        _displayBrightnessSlider = null;
        if (popup is not { IsOpen: true })
        {
            if (!animate || _cleanedUp) FinishClosingDisplayPopupImmediately();
            return;
        }
        FinishClosingDisplayPopupImmediately();
        _displayMenuInteractionUntilTick = Environment.TickCount64 + 180;
        if (!animate || _cleanedUp || menu?.Template?.FindName("MenuSurface", menu) is not FrameworkElement surface)
        {
            popup.IsOpen = false;
            return;
        }
        menu.IsHitTestVisible = false;
        if (menu.IsKeyboardFocusWithin) Keyboard.ClearFocus();
        _closingDisplayPopup = popup;
        MenuSurfaceSpring.Close(surface, () =>
        {
            if (!ReferenceEquals(_closingDisplayPopup, popup)) return;
            _closingDisplayPopup = null;
            popup.IsOpen = false;
        });
    }

    private void FinishClosingDisplayPopupImmediately()
    {
        var popup = _closingDisplayPopup;
        _closingDisplayPopup = null;
        if (popup == null) return;
        if (popup.Child is ItemsControl menu && menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface)
            MenuSurfaceSpring.Reset(surface);
        popup.IsOpen = false;
    }

    private bool ContainsDisplayMenuPoint(Point point)
    {
        if (_displayConfigPopup is not { IsOpen: true } || _displayConfigMenu is not { } menu) return false;
        var surface = menu.Template?.FindName("MenuSurface", menu) as FrameworkElement ?? menu;
        return ContainsMenuVisualPoint(surface, point);
    }
}
