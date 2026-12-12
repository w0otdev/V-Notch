using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private string _selectedAccent = "default";
    private bool _loadingAccent;

    private void LoadAccentColor()
    {
        _loadingAccent = true;
        try
        {
            _selectedAccent = AccentTheme.GetSwatch(_settings.AccentColor).Id;
            PopulateSwatches(AccentColorChoices, "AppAccentColor", AccentColor_Checked);

            foreach (RadioButton choice in AccentColorChoices.Children)
                choice.IsChecked = (string)choice.Tag == _selectedAccent;
            AccentTheme.Apply(_selectedAccent, animate: IsLoaded);
            LocalizeAccentColor();
        }
        finally { _loadingAccent = false; }
    }

    private void PopulateSwatches(WrapPanel panel, string group, RoutedEventHandler onChecked)
    {
        if (panel.Children.Count != 0) return;
        foreach (var swatch in AccentTheme.Swatches)
        {
            bool black = panel == NotchFillChoices && swatch.Id == "default";
            var choice = new RadioButton
            {
                Tag = swatch.Id,
                GroupName = group,
                Background = AccentTheme.Brush(black ? Colors.Black : swatch.Color),
                Style = (Style)FindResource("AccentSwatchStyle"),
            };
            if (black) choice.Foreground = UiPalette.PrimaryBrush;
            choice.Checked += onChecked;
            panel.Children.Add(choice);
        }
    }

    private void LoadNotchAppearance()
    {
        var appearance = SettingsStoreSafeHandle.ResolveNotchAppearance(_settings);
        IdleWidgetCombo.SelectedValue = appearance.IdleWidget;
        IdleShowSecondsCheck.IsChecked = _settings.IdleShowSeconds;
        IdleShowDateCheck.IsChecked = _settings.IdleShowDate;
        IdleHoverOnlyCheck.IsChecked = _settings.IdleHoverOnly;
        IdleOpacitySlider.Value = _settings.IdleOpacity;
        UpdateIdleOptions(appearance, animate: false);
        EnableNotchBorderCheck.IsChecked = _settings.EnableNotchBorder;
        AnimateCollapsibleRow(NotchBorderOptions, _settings.EnableNotchBorder);
        PopulateSwatches(NotchFillChoices, nameof(NotchFillChoices), NotchColor_Checked);
        PopulateSwatches(NotchBorderChoices, nameof(NotchBorderChoices), NotchColor_Checked);
        SetNotchColor(NotchFillInput, NotchFillChoices, NotchFillError, appearance.Fill);
        SetNotchColor(NotchBorderInput, NotchBorderChoices, NotchBorderError, appearance.Border);
    }

    private void LocalizeNotchAppearance()
    {
        IdleWidgetLabel.Text = Loc.Get("settings.idleWidget");
        IdleWidgetHint.Text = Loc.Get("settings.idleWidget.hint", Loc.Get("settings.nav.system"), Loc.Get("settings.nav.privacy"));
        IdleWidgetNone.Content = Loc.Get("settings.widget.none");
        IdleWidgetTime.Content = Loc.Get("settings.widget.clock");
        IdleWidgetWeather.Content = Loc.Get("settings.widget.weather");
        IdleWidgetBoth.Content = Loc.Get("settings.idleWidget.both");
        IdleShowSecondsCheck.Content = Loc.Get("settings.idleWidget.showSeconds");
        IdleShowDateCheck.Content = Loc.Get("settings.idleWidget.showDate");
        IdleHoverOnlyCheck.Content = Loc.Get("settings.idleWidget.hoverOnly");
        IdleOpacitySlider.Label = Loc.Get("settings.opacity");
        NotchFillLabel.Text = Loc.Get("settings.notchFill");
        NotchFillHint.Text = Loc.Get("settings.notchFill.hint");
        EnableNotchBorderCheck.Content = Loc.Get("settings.notchBorder");
        AutomationProperties.SetName(NotchFillInput, NotchFillLabel.Text);
        AutomationProperties.SetName(NotchBorderInput, Loc.Get("settings.notchBorder"));
        foreach (var (input, error) in new[] { (NotchFillInput, NotchFillError), (NotchBorderInput, NotchBorderError) })
        {
            if (error.Visibility == Visibility.Visible) ShowAiUsageColorError(input, error);
            else ClearAiUsageColorError(input, error, "settings.notchColor.hint");
        }
    }

    private void UpdateIdleOptions(SettingsStoreSafeHandle.NotchAppearance appearance, bool animate)
    {
        AnimateCollapsibleRow(IdleClockOptions, appearance.ShowTime, animate);
        AnimateCollapsibleRow(IdleWidgetOptions, appearance.ShowIdleOptions, animate);
    }

    private void IdleWidget_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_isLoadingSettings || IdleWidgetCombo.SelectedValue is not string mode) return;
        var preview = _settings.Clone();
        preview.IdleWidget = mode;
        UpdateIdleOptions(SettingsStoreSafeHandle.ResolveNotchAppearance(preview), animate: true);
        PushLivePreview();
    }

    private void IdleOption_Changed(object sender, RoutedEventArgs e) => PushLivePreview();

    private void IdleOpacitySlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e) =>
        PushLivePreview();

    private void NotchBorder_Changed(object sender, RoutedEventArgs e)
    {
        if (_isLoadingSettings) return;
        AnimateCollapsibleRow(NotchBorderOptions, EnableNotchBorderCheck.IsChecked == true, animate: true);
        PushLivePreview();
    }

    private static string SwatchHex(RadioButton choice)
    {
        var color = ((SolidColorBrush)choice.Background).Color;
        return $"#{color.R:X2}{color.G:X2}{color.B:X2}";
    }

    private void SetNotchColor(TextBox input, WrapPanel panel, TextBlock error, string hex)
    {
        _loadingAccent = true;
        try
        {
            input.Text = hex;
            ClearAiUsageColorError(input, error, "settings.notchColor.hint");
            foreach (RadioButton choice in panel.Children)
                choice.IsChecked = SwatchHex(choice) == hex;
        }
        finally { _loadingAccent = false; }
    }

    private void NotchColor_Checked(object sender, RoutedEventArgs e)
    {
        if (_loadingAccent || _isLoadingSettings || sender is not RadioButton choice) return;
        if (choice.Parent == NotchFillChoices)
            SetNotchColor(NotchFillInput, NotchFillChoices, NotchFillError, SwatchHex(choice));
        else
            SetNotchColor(NotchBorderInput, NotchBorderChoices, NotchBorderError, SwatchHex(choice));
        ApplyPreview(ReadSettingsFromUi());
    }

    private void NotchColor_Blur(object sender, KeyboardFocusChangedEventArgs e)
    {
        if (_isLoadingSettings || _isClosing || sender is not TextBox input) return;
        var colors = SettingsStoreSafeHandle.ResolveNotchAppearance(_settings, NotchFillInput.Text, NotchBorderInput.Text);
        bool fill = input == NotchFillInput;
        var error = fill ? NotchFillError : NotchBorderError;
        bool valid = fill ? colors.ValidFill : colors.ValidBorder;
        if (!valid)
        {
            ShowAiUsageColorError(input, error);
            return;
        }
        SetNotchColor(input, fill ? NotchFillChoices : NotchBorderChoices, error, fill ? colors.Fill : colors.Border);
        ApplyPreview(ReadSettingsFromUi());
    }

    private void ReadNotchColors(NotchSettings snapshot)
    {
        if (snapshot.NotchFillColor == NotchFillInput.Text && snapshot.NotchBorderColor == NotchBorderInput.Text) return;
        var colors = SettingsStoreSafeHandle.ResolveNotchAppearance(snapshot, NotchFillInput.Text, NotchBorderInput.Text);
        if (colors.ValidFill) snapshot.NotchFillColor = colors.Fill;
        if (colors.ValidBorder) snapshot.NotchBorderColor = colors.Border;
    }

    private void AccentColor_Checked(object sender, RoutedEventArgs e)
    {
        if (_loadingAccent || _isLoadingSettings || sender is not RadioButton { Tag: string id }) return;
        _selectedAccent = id;
        AccentColorValue.Text = Loc.Get("settings.accentColor." + id);
        ApplyPreview(ReadSettingsFromUi());
    }

    private void LocalizeAccentColor()
    {
        AccentColorLabel.Text = Loc.Get("settings.accentColor");
        AccentColorHint.Text = Loc.Get("settings.accentColor.hint");
        AccentColorValue.Text = Loc.Get("settings.accentColor." + _selectedAccent);
        foreach (var panel in new[] { AccentColorChoices, NotchFillChoices, NotchBorderChoices })
        {
            foreach (RadioButton choice in panel.Children)
                AutomationProperties.SetName(choice, Loc.Get("settings.accentColor." + (string)choice.Tag));
        }
    }
}
