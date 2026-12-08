using System;
using System.Globalization;
using System.Windows;
using System.Windows.Markup;

namespace VNotch.Services;

internal static class LocalizedPresentation
{
    private static bool _initialized;

    internal static void Initialize()
    {
        if (_initialized)
        {
            return;
        }

        _initialized = true;
        EventManager.RegisterClassHandler(
            typeof(Window),
            FrameworkElement.LoadedEvent,
            new RoutedEventHandler((sender, _) => Apply((Window)sender)));
        Loc.LanguageChanged += RefreshWindows;
    }

    private static void RefreshWindows()
    {
        Application? app = Application.Current;
        if (app is null || app.Dispatcher.HasShutdownStarted)
        {
            return;
        }

        if (!app.Dispatcher.CheckAccess())
        {
            app.Dispatcher.BeginInvoke(new Action(RefreshWindows));
            return;
        }

        foreach (Window window in app.Windows)
        {
            Apply(window);
        }
    }

    internal static void Apply(FrameworkElement element)
    {
        CultureInfo culture = Loc.GetCulture();
        string tag = culture.IetfLanguageTag;
        if (!string.Equals(element.Language?.IetfLanguageTag, tag, StringComparison.OrdinalIgnoreCase))
        {
            element.SetCurrentValue(FrameworkElement.LanguageProperty, XmlLanguage.GetLanguage(tag));
        }

        FlowDirection flowDir = culture.TextInfo.IsRightToLeft ? FlowDirection.RightToLeft : FlowDirection.LeftToRight;
        if (element.FlowDirection != flowDir)
        {
            element.SetCurrentValue(FrameworkElement.FlowDirectionProperty, flowDir);
        }
    }
}
