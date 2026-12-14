using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Models;
using VNotch.Presenters;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow : IClockWidgetHost
{
    #region Clock View geometry constants (read by MainWindow.Timer.cs)

    private const double _clockViewWidth = 600;
    private const double _clockViewHeight = 376;

    #endregion

    #region ClockWidgetPresenter wiring

    private ClockWidgetPresenter? _clockWidgetPresenter;

    internal void InitializeClockWidgetPresenter()
    {
        if (_clockWidgetPresenter != null) return;

        var refs = new ClockWidgetViewRefs
        {
            ClockWidget = ClockWidget,
            WordClockWidget = WordClockWidget,
            DigitalClockWidget = DigitalClockWidget,
            WeatherWidgetContent = WeatherWidgetView,
            SystemMonitorWidgetContent = SystemMonitorWidgetContent,
            AiUsageWidgetContent = AiUsageWidgetView,
            CalendarStripContainer = CalendarStripContainer,
            MonthText = MonthText,
            DayText = DayText,
            GreetingSection = GreetingSection,
            EventText = EventText,
            CalendarWidget = CalendarWidget,
            CalendarInnerContent = CalendarInnerContent,
            ClockViewWeekHeader = ClockViewWeekHeader,
            ClockViewDayGrid = ClockViewDayGrid,
            ClockViewMonthText = ClockViewMonthText,
            TimerContent = TimerContent,
            NotchBorder = NotchBorder,
            Window = this,
        };

        _clockWidgetPresenter = new ClockWidgetPresenter(this, refs);
    }

    internal void DisposeClockWidgetPresenter()
    {
        _clockWidgetPresenter?.Dispose();
        _clockWidgetPresenter = null;
    }

    #endregion

    #region Shell shims → ClockWidgetPresenter

    private ClockWidgetPresenter EnsureClockWidgetPresenterLoaded()
    {
        if (_clockWidgetPresenter == null) InitializeClockWidgetPresenter();
        return _clockWidgetPresenter!;
    }

    private ClockWidgetPresenter EnsureClockViewFeatureLoaded()
    {
        var presenter = EnsureClockWidgetPresenterLoaded();
        presenter.BuildClockViewCalendar();
        return presenter;
    }

    private void RefreshClockView() => EnsureClockViewFeatureLoaded().RefreshClockView();

    private void RefreshClockViewLocale() => _clockWidgetPresenter?.RefreshClockViewLocale();

    private bool _clockViewCalendarBuilt => _clockWidgetPresenter?.IsCalendarBuilt ?? false;

    private void UpdateClockViewCalendar(DateTime now) => _clockWidgetPresenter?.UpdateClockViewCalendar(now);

    private void PrepareClockViewContentSize() => EnsureClockWidgetPresenterLoaded().PrepareClockViewContentSize();

    private void ApplyClockViewWindowSize() => EnsureClockWidgetPresenterLoaded().ApplyClockViewWindowSize();

    private void RestoreExpandedWindowSize() => EnsureClockWidgetPresenterLoaded().RestoreExpandedWindowSize();

    private void ResizeHostWindowHeight(double notchHeightDip)
        => EnsureClockWidgetPresenterLoaded().ResizeHostWindowHeight(notchHeightDip);

#pragma warning disable S107 // WPF notch resize transition requires source, target, timing, and callback parameters
    private void AnimateClockViewNotchResize(double fromWidth, double fromHeight,
        double toWidth, double toHeight, Duration duration, TimeSpan delay, Action? onCompleted = null, int? generation = null)
        => EnsureClockWidgetPresenterLoaded().AnimateClockViewNotchResize(
            fromWidth, fromHeight, toWidth, toHeight, duration, delay, onCompleted, generation);
#pragma warning restore S107

    #endregion

    #region IClockWidgetHost (adapter onto the shared shell state)

    NotchSettings IClockWidgetHost.Settings => _settings;
    void IClockWidgetHost.SaveSettings()
    {
        var persisted = SettingsPreparation.Active?.CommitExpandedWidget(_settings.ExpandedWidget) ?? _settings;
        _settingsService.SaveAsync(persisted).SafeFireAndForget("SETTINGS-SAVE");
    }

    private int? _clockResizeGeneration;
    bool IClockWidgetHost.IsAnimating
    {
        get => _isAnimating;
        set
        {
            _clockResizeGeneration = value ? _viewTransitionGeneration : null;
            UpdateGlassMotionState();
        }
    }
    bool IClockWidgetHost.IsSecondaryView => _isSecondaryView;
    bool IClockWidgetHost.IsExpanded => _isExpanded;
    bool IClockWidgetHost.IsTimerView => _isTimerView;
    bool IClockWidgetHost.IsLyricsActive => _isLyricsActive;
    int IClockWidgetHost.TransitionGeneration => _viewTransitionGeneration;

    Brush IClockWidgetHost.TransparentBrush => _brushTransparent;
    Brush IClockWidgetHost.WhiteBrush => VNotch.Services.UiPalette.PrimaryBrush;

    void IClockWidgetHost.SwitchToTimerView() => SwitchToTimerView();
    void IClockWidgetHost.SwitchToAiUsageView() => SwitchToAiUsageView();
    void IClockWidgetHost.CollapseNotch() => CollapseNotch();
    void IClockWidgetHost.OpenWeatherSettings()
    {
        OpenAppSettings();
        SettingsPreparation.Active?.NavigateToSection(!_settings.EnableWeather ? "System" : "Privacy");
    }
    void IClockWidgetHost.OpenAiUsageSettings()
    {
        OpenAppSettings();
        SettingsPreparation.Active?.NavigateToAiUsage();
    }

    IntPtr IClockWidgetHost.Hwnd => _hwnd;
    int IClockWidgetHost.FixedX => _fixedX;
    int IClockWidgetHost.FixedY => _fixedY;
    int IClockWidgetHost.WindowWidth => _windowWidth;
    int IClockWidgetHost.WindowHeight { get => _windowHeight; set => _windowHeight = value; }
    double IClockWidgetHost.ExpandedHeight => _expandedHeight;
    double IClockWidgetHost.MaxExpandedHeight => MaxExpandedNotchHeight;

    Window IClockWidgetHost.Window => this;

    #endregion
}
