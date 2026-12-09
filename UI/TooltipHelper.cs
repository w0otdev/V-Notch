using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;

namespace VNotch.Services;

public static class TooltipHelper
{
    private static readonly HashSet<ToolTip> OpenTooltips = [];

    static TooltipHelper()
    {
        EventManager.RegisterClassHandler(typeof(ToolTip), ToolTip.OpenedEvent,
            new RoutedEventHandler(OnOpened));
        EventManager.RegisterClassHandler(typeof(ToolTip), ToolTip.ClosedEvent,
            new RoutedEventHandler(OnClosed));
        EventManager.RegisterClassHandler(typeof(ToolTip), FrameworkElement.UnloadedEvent,
            new RoutedEventHandler(OnClosed));
    }

    internal static void Initialize() { }

    internal static bool IsOpenFor(Window window) => OpenTooltips.Any(tooltip =>
        tooltip.PlacementTarget is DependencyObject target && Window.GetWindow(target) == window);

    private static void OnOpened(object sender, RoutedEventArgs e)
    {
        var tooltip = (ToolTip)sender;
        OpenTooltips.Add(tooltip);
        if (tooltip.Placement != PlacementMode.Bottom) return;

        tooltip.CustomPopupPlacementCallback = static (popupSize, targetSize, offset) =>
        {
            // The template's shadow margin supplies the gap from the hovered control.
            double x = (targetSize.Width - popupSize.Width) / 2 + offset.X;
            return
            [
                new(new Point(x, targetSize.Height + offset.Y), PopupPrimaryAxis.Horizontal),
                new(new Point(x, -popupSize.Height + offset.Y), PopupPrimaryAxis.Horizontal)
            ];
        };
        tooltip.SetCurrentValue(ToolTip.PlacementProperty, PlacementMode.Custom);
    }

    private static void OnClosed(object sender, RoutedEventArgs e) => OpenTooltips.Remove((ToolTip)sender);

    public static void SetLocalizedTooltip(FrameworkElement element, string localizationKey)
    {
        if (element == null || string.IsNullOrEmpty(localizationKey))
            return;

        var tooltipText = Loc.Get(localizationKey);
        if (!string.IsNullOrEmpty(tooltipText) && tooltipText != localizationKey)
        {
            var tooltip = new ToolTip
            {
                Content = tooltipText,
                Tag = localizationKey
            };
            element.ToolTip = tooltip;
        }
    }

    public static void RefreshTooltips(DependencyObject parent)
    {
        if (parent == null)
            return;

        // Refresh tooltips recursively
        int childCount = System.Windows.Media.VisualTreeHelper.GetChildrenCount(parent);
        for (int i = 0; i < childCount; i++)
        {
            var child = System.Windows.Media.VisualTreeHelper.GetChild(parent, i);

            if (child is FrameworkElement element && element.ToolTip is ToolTip tooltip && tooltip.Tag is string locKey)
            {
                tooltip.Content = Loc.Get(locKey);
            }

            RefreshTooltips(child);
        }
    }
}
