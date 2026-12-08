using System.Globalization;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public partial class NightLightOptionsView : UserControl
{
    private bool _updating = true;
    internal event Action<DisplayNative.NightLightPatch>? Changed;
    internal event Action? RevealGeometryChanged;
    internal bool IsRevealing => ScheduleReveal.IsAnimating || HoursReveal.IsAnimating;
    internal double PendingRevealGrowth => Math.Max(0,
        (ScheduleReveal.IsExpanded ? ScheduleReveal.ContentHeight + HoursReveal.TargetHeight - HoursReveal.PresentedHeight : 0)
        - ScheduleReveal.PresentedHeight);

    public NightLightOptionsView()
    {
        InitializeComponent();
        StrengthLabel.Text = Loc.Get("display.nightStrength");
        ScheduleSwitch.Content = Loc.Get("display.nightSchedule");
        SolarMode.Content = Loc.Get("display.nightSunset");
        CustomMode.Content = Loc.Get("display.nightCustom");
        FromLabel.Text = Loc.Get("display.nightFrom");
        ToLabel.Text = Loc.Get("display.nightTo");
        ApplyHours.Content = Loc.Get("display.nightApply");
        LocationHint.Text = Loc.Get("display.nightLocation");
        AutomationProperties.SetName(StrengthSlider, StrengthLabel.Text);
        AutomationProperties.SetName(StartTime, FromLabel.Text + " (HH:mm)");
        AutomationProperties.SetName(EndTime, ToLabel.Text + " (HH:mm)");
        ScheduleReveal.GeometryChanged += () => RevealGeometryChanged?.Invoke();
        HoursReveal.GeometryChanged += () => RevealGeometryChanged?.Invoke();
        Loaded += (_, _) => AnimateScheduleThumb(animate: false);
        IsEnabled = false;
    }

    internal void SetOptions(DisplayNative.NightLightOptions options)
    {
        _updating = true;
        try
        {
            StrengthSlider.Value = options.Strength;
            ScheduleSwitch.IsChecked = options.ScheduleEnabled;
            SolarMode.IsEnabled = options.SunAvailable;
            SolarMode.IsChecked = options.SunsetToSunrise && options.SunAvailable;
            CustomMode.IsChecked = SolarMode.IsChecked != true;
            StartTime.Text = FormatTime(options.StartMinutes);
            EndTime.Text = FormatTime(options.EndMinutes);
            LocationHint.Visibility = options.SunAvailable ? Visibility.Collapsed : Visibility.Visible;
            IsEnabled = true;
            UpdateScheduleVisibility();
        }
        finally { _updating = false; }
    }

    private static string FormatTime(int minutes) => $"{minutes / 60:00}:{minutes % 60:00}";
    private void StrengthChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!_updating && Math.Round(e.OldValue) != Math.Round(e.NewValue))
            Submit(new() { Strength = (int)Math.Round(e.NewValue) });
    }
    private void ScheduleChanged(object sender, RoutedEventArgs e)
    {
        if (_updating) return;
        UpdateScheduleVisibility();
        Submit(new() { ScheduleEnabled = ScheduleSwitch.IsChecked == true, SunsetToSunrise = SolarMode.IsChecked == true });
    }
    private void ModeChanged(object sender, RoutedEventArgs e)
    {
        if (_updating) return;
        UpdateScheduleVisibility();
        Submit(new() { SunsetToSunrise = SolarMode.IsChecked == true });
    }
    private void UpdateScheduleVisibility()
    {
        bool scheduled = ScheduleSwitch.IsChecked == true;
        bool custom = CustomMode.IsChecked == true;
        ScheduleDetails.IsEnabled = scheduled;
        CustomHours.IsEnabled = scheduled && custom;
        HoursReveal.SetExpanded(custom, animate: scheduled && ScheduleReveal.IsExpanded);
        ScheduleReveal.SetExpanded(scheduled);
        AnimateScheduleThumb(animate: !_updating);
    }

    private void AnimateScheduleThumb(bool animate)
    {
        ScheduleSwitch.ApplyTemplate();
        if (ScheduleSwitch.Template?.FindName("SwitchThumb", ScheduleSwitch) is not Border thumb) return;
        if (thumb.RenderTransform is not TranslateTransform offset || offset.IsFrozen)
        {
            offset = thumb.RenderTransform is TranslateTransform frozen ? frozen.Clone() : new TranslateTransform();
            thumb.RenderTransform = offset;
        }
        double current = offset.X;
        double target = ScheduleSwitch.IsChecked == true ? 14 : 0;
        offset.BeginAnimation(TranslateTransform.XProperty, null);
        offset.X = target;
        if (!animate || !IsLoaded || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation) return;
        var slide = new DoubleAnimation(current, target, TimeSpan.FromMilliseconds(220))
        {
            EasingFunction = AnimationPrimitives._easeThumbSpring,
            FillBehavior = FillBehavior.Stop
        };
        Timeline.SetDesiredFrameRate(slide, AnimationConfig.TargetFps);
        offset.BeginAnimation(TranslateTransform.XProperty, slide);
    }
    private void ApplyHoursClick(object sender, RoutedEventArgs e)
    {
        if (!TimeSpan.TryParseExact(StartTime.Text.Trim(), @"hh\:mm", CultureInfo.InvariantCulture, out var start)
            || !TimeSpan.TryParseExact(EndTime.Text.Trim(), @"hh\:mm", CultureInfo.InvariantCulture, out var end)
            || start == end)
        {
            ShowFeedback(Loc.Get("display.nightInvalidHours"));
            return;
        }
        Submit(new() { StartMinutes = (int)start.TotalMinutes, EndMinutes = (int)end.TotalMinutes, SunsetToSunrise = false });
    }
    private void Submit(DisplayNative.NightLightPatch patch)
    {
        Feedback.Visibility = Visibility.Collapsed;
        Changed?.Invoke(patch);
    }
    internal void ShowFeedback(string message)
    {
        Feedback.Text = message;
        Feedback.Visibility = Visibility.Visible;
    }
}
