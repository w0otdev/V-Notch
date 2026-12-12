using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow
{
    private void AttachControlCenterHover(Border button)
    {
        if (button.Child is not FrameworkElement glyph) return;
        double idleOpacity = glyph.Opacity;
        button.MouseEnter += (_, _) => AnimateIconOpacity(glyph, 1, animate: true);
        button.MouseLeave += (_, _) => AnimateIconOpacity(glyph, idleOpacity, animate: true);
    }

    private void ApplyControlCenterSettings(NotchSettings? previous)
    {
        EndControlCenterDrag(commit: false);
        ApplyControlCenterLayout(animate: previous != null && _isExpanded && !_isMusicExpanded);
        if (!_isExpanded && !_isMusicExpanded && !_isAnimating)
            HideCollapsedControlCenter();
        if (!_isExpanded || _isMusicExpanded || (previous != null
            && previous.ShowBatteryIndicator == _settings.ShowBatteryIndicator
            && previous.ShowNetworkIndicator == _settings.ShowNetworkIndicator
            && previous.ShowDisplayIndicator == _settings.ShowDisplayIndicator
            && previous.ShowSettingsButton == _settings.ShowSettingsButton)) return;
        AnimateStatusBarReveal(show: true);
    }

    private void ApplyControlCenterLayout(bool animate = false)
    {
        var order = NotchSettings.NormalizeControlCenterOrder(_settings.ControlCenterOrder).ToList();
        int updateColumn = order.IndexOf("bluetooth");
        order.Insert(updateColumn, "update");
        var cells = GetControlCenterCells();
        bool orderChanged = cells.Any(cell => Grid.GetColumn(cell.Control)
            != order.IndexOf(cell.Key));
        animate &= orderChanged && StatusBar.IsVisible && StatusBar.ActualWidth > 0
            && !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation;
        // Capture the rendered position, including an unfinished reorder, before
        // arranging the new slots. Only render transforms move on subsequent frames.
        var positions = animate
            ? cells.Where(cell => cell.Control.IsVisible)
                .ToDictionary(cell => cell.Control, cell => cell.Control.TranslatePoint(new Point(), this).X)
            : null;
        BatteryPercent.Visibility = _settings.ShowBatteryPercentage ? Visibility.Visible : Visibility.Collapsed;
        foreach (var cell in cells)
            Grid.SetColumn(cell.Control, order.IndexOf(cell.Key));
        Grid.SetColumn(UpdateNotificationButton, updateColumn);
        if (!orderChanged) return; // A reveal/layout refresh must not restart an active slide.

        var duration = new Duration(TimeSpan.FromMilliseconds(360));
        foreach (var cell in cells)
            RetargetChromeValue(cell.Offset, TranslateTransform.XProperty, 0, duration, animate: false);
        if (positions == null) return;
        StatusBar.UpdateLayout();
        foreach (var cell in cells)
        {
            if (!positions.TryGetValue(cell.Control, out double from)) continue;
            cell.Offset.X = from - cell.Control.TranslatePoint(new Point(), this).X;
            RetargetChromeValue(cell.Offset, TranslateTransform.XProperty, 0, duration, animate: true,
                easing: AnimationPrimitives._easeMoveSpring);
        }
    }

    private (string Key, FrameworkElement Control, TranslateTransform Offset)[] GetControlCenterCells() =>
    [
        ("bluetooth", WirelessBatteryStrip, WirelessBatteryTranslate),
        ("battery", BatteryControlsHost, BatteryTranslate),
        ("network", NetworkStatusButton, NetworkStatusTranslate),
        ("display", DisplayStatusButton, DisplayStatusTranslate),
        ("settings", SharedSettingsHost, SettingsHostReorderTranslate)
    ];

    private void CollapseStatusBarHostIfEmpty()
    {
        if (StatusBar.Children.OfType<UIElement>().All(control => control.Visibility == Visibility.Collapsed))
            ExpandedStatusBarHost.Visibility = Visibility.Collapsed;
    }

    private void HideCollapsedControlCenter()
    {
        EndControlCenterDrag(commit: false);
        SetWirelessBatteryPolling(false);
        StatusBar.Visibility = Visibility.Collapsed;
        ExpandedStatusBarHost.Visibility = Visibility.Collapsed;
        foreach (var offset in new[] { WirelessBatteryTranslate, BatteryTranslate, NetworkStatusTranslate, DisplayStatusTranslate, SettingsHostReorderTranslate })
            RetargetChromeValue(offset, TranslateTransform.XProperty, 0, new Duration(TimeSpan.Zero), animate: false);
    }
}
