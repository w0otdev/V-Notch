using System;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;
using static VNotch.Services.Win32Interop;

namespace VNotch.Presenters;

public interface IClockWidgetHost
{
    NotchSettings Settings { get; }
    void SaveSettings();

    bool IsAnimating { get; set; }
    bool IsSecondaryView { get; }
    bool IsExpanded { get; }
    bool IsTimerView { get; }
    bool IsLyricsActive { get; }
    int TransitionGeneration { get; }

    Brush TransparentBrush { get; }
    Brush WhiteBrush { get; }

    void SwitchToTimerView();
    void SwitchToAiUsageView() { }
    void CollapseNotch();
    void OpenWeatherSettings() { }
    void OpenAiUsageSettings() { }

    IntPtr Hwnd { get; }
    int FixedX { get; }
    int FixedY { get; }
    int WindowWidth { get; }
    int WindowHeight { get; set; }
    double ExpandedHeight { get; }
    double MaxExpandedHeight { get; }

    Window Window { get; }
}

public sealed class ClockWidgetViewRefs
{
    public required UIElement ClockWidget { get; init; }
    public UIElement? WordClockWidget { get; init; }
    public UIElement? DigitalClockWidget { get; init; }
    public UIElement? WeatherWidgetContent { get; init; }
    public UIElement? SystemMonitorWidgetContent { get; init; }
    public UIElement? AiUsageWidgetContent { get; init; }
    public required UIElement CalendarStripContainer { get; init; }
    public UIElement? MonthText { get; init; }
    public UIElement? DayText { get; init; }
    public UIElement? GreetingSection { get; init; }
    public TextBlock? EventText { get; init; }
    public required UIElement CalendarWidget { get; init; }
    public UIElement? CalendarInnerContent { get; init; }

    public Panel? ClockViewWeekHeader { get; init; }
    public Panel? ClockViewDayGrid { get; init; }
    public TextBlock? ClockViewMonthText { get; init; }
    public FrameworkElement? TimerContent { get; init; }
    public required FrameworkElement NotchBorder { get; init; }

    public required Window Window { get; init; }
}

public sealed class ClockWidgetPresenter : IDisposable
{
    private readonly IClockWidgetHost _host;
    private readonly ClockWidgetViewRefs _refs;
    private bool _disposed;

    public ClockWidgetPresenter(IClockWidgetHost host, ClockWidgetViewRefs refs)
    {
        _host = host ?? throw new ArgumentNullException(nameof(host));
        _refs = refs ?? throw new ArgumentNullException(nameof(refs));
        Initialize();
    }

    public void Initialize()
    {
        _refs.CalendarWidget.LostMouseCapture -= OnCalendarWidgetLostMouseCapture;
        _refs.CalendarWidget.LostMouseCapture += OnCalendarWidgetLostMouseCapture;
        if (_refs.AiUsageWidgetContent is VNotch.Controls.AiUsageStatWidget usage)
        {
            usage.OpenDetailsRequested -= OnAiUsageOpenDetailsRequested;
            usage.OpenDetailsRequested += OnAiUsageOpenDetailsRequested;
        }
    }

    private void OnAiUsageOpenDetailsRequested()
    {
        if (_disposed || _host.IsAnimating || _host.IsSecondaryView || !IsAiUsageWidgetMode) return;
        if (!_host.Settings.EnableAiUsageMonitoring || (!_host.Settings.AiUsageShowCodex && !_host.Settings.AiUsageShowClaude)) _host.OpenAiUsageSettings();
        else _host.SwitchToAiUsageView();
    }

    private void OnCalendarWidgetLostMouseCapture(object sender, MouseEventArgs e)
    {
        if (!_isWidgetDragging) return;
        _isWidgetDragging = false;
        if (!_widgetDragSwitched) SnapBackWidgetDragOffset();
    }

    #region Expanded Widget (Calendar / Clock / Word Clock)

    private static readonly string[] _expandedWidgetOrder = { "calendar", "clock", "wordclock", "digitalclock", "weather", "sysmon", "aiusage" };
    private int _expandedWidgetSwitchVersion;

    private bool IsClockWidgetMode =>
        string.Equals(_host.Settings.ExpandedWidget, "clock", StringComparison.OrdinalIgnoreCase);

    private bool IsWordClockWidgetMode =>
        string.Equals(_host.Settings.ExpandedWidget, "wordclock", StringComparison.OrdinalIgnoreCase);

    private bool IsDigitalClockWidgetMode =>
        string.Equals(_host.Settings.ExpandedWidget, "digitalclock", StringComparison.OrdinalIgnoreCase);

    private bool IsWeatherWidgetMode =>
        string.Equals(_host.Settings.ExpandedWidget, "weather", StringComparison.OrdinalIgnoreCase);

    private bool IsSystemMonitorWidgetMode =>
        string.Equals(_host.Settings.ExpandedWidget, "sysmon", StringComparison.OrdinalIgnoreCase);

    private bool IsAnyClockWidgetMode => IsClockWidgetMode || IsWordClockWidgetMode || IsDigitalClockWidgetMode;
    private bool IsNoWidgetMode => string.Equals(_host.Settings.ExpandedWidget, "none", StringComparison.OrdinalIgnoreCase);

    private bool IsAiUsageWidgetMode =>
        string.Equals(_host.Settings.ExpandedWidget, "aiusage", StringComparison.OrdinalIgnoreCase);
    private bool IsNonCalendarWidgetMode => IsAnyClockWidgetMode || IsWeatherWidgetMode || IsSystemMonitorWidgetMode || IsAiUsageWidgetMode;

    public void ApplyExpandedWidgetMode()
    {
        if (_refs.ClockWidget == null || _refs.CalendarStripContainer == null) return;

        bool useAnalogClock = IsClockWidgetMode;
        bool useWordClock = IsWordClockWidgetMode;
        bool useDigitalClock = IsDigitalClockWidgetMode;
        bool useWeather = IsWeatherWidgetMode;
        bool useSystemMonitor = IsSystemMonitorWidgetMode;
        bool useCalendar = !IsNoWidgetMode && !IsNonCalendarWidgetMode;
        _refs.CalendarWidget.Visibility = IsNoWidgetMode || _host.IsLyricsActive ? Visibility.Collapsed : Visibility.Visible;

        SetWidgetVisible(_refs.ClockWidget, useAnalogClock);
        SetWidgetVisible(_refs.WordClockWidget, useWordClock);
        SetWidgetVisible(_refs.DigitalClockWidget, useDigitalClock);
        SetWidgetVisible(_refs.WeatherWidgetContent, useWeather);
        SetWidgetVisible(_refs.SystemMonitorWidgetContent, useSystemMonitor);
        SetWidgetVisible(_refs.AiUsageWidgetContent, IsAiUsageWidgetMode);
        SetWidgetVisible(_refs.CalendarStripContainer, useCalendar);

        SetWidgetVisible(_refs.MonthText, !((IsNoWidgetMode || useWeather || useSystemMonitor || IsAiUsageWidgetMode)));
        SetWidgetVisible(_refs.DayText, (useWordClock || useDigitalClock));

        if (_refs.EventText != null && _refs.GreetingSection is FrameworkElement greetingSection)
        {
            if (useDigitalClock)
            {
                _refs.EventText.HorizontalAlignment = HorizontalAlignment.Center;
                _refs.EventText.Margin = new Thickness(0, 0, 4, 0);
                greetingSection.Margin = new Thickness(0, -6, 4, 0);
            }
            else
            {
                _refs.EventText.HorizontalAlignment = HorizontalAlignment.Left;
                _refs.EventText.Margin = new Thickness(6, 0, 0, 0);
                greetingSection.Margin = new Thickness(4, -6, 0, 0);
            }
        }

        UpdateGreetingVisibilityForWidget();
    }

    private static void SetWidgetVisible(UIElement? widget, bool visible)
    {
        if (widget != null) widget.Visibility = visible ? Visibility.Visible : Visibility.Collapsed;
    }

    private void UpdateGreetingVisibilityForWidget()
    {
        if (_refs.GreetingSection == null) return;

        bool show = !IsNoWidgetMode && (!IsNonCalendarWidgetMode || IsDigitalClockWidgetMode) && !_host.IsLyricsActive;
        _refs.GreetingSection.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        if (show && _refs.GreetingSection.Opacity < 0.01)
        {
            _refs.GreetingSection.Opacity = 1.0;
        }
    }

    #endregion

    #region Drag-to-switch widget

    private bool _isWidgetDragging;
    private bool _widgetDragSwitched;
    private Point _widgetDragStart;

    private const double WidgetDragSwitchThreshold = 22.0;
    private const double WidgetDragIntentThreshold = 12.0;
    private const double WidgetTapThreshold = 6.0;

    public void OnCalendarWidgetMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        e.Handled = true;

        if (_host.IsAnimating || _host.IsSecondaryView) return;

        _isWidgetDragging = true;
        _widgetDragSwitched = false;
        _widgetDragStart = e.GetPosition(_refs.Window);
        _refs.CalendarWidget.CaptureMouse();
        VNotch.Services.RuntimeLog.Log("WIDGET-DRAG", "down");
    }

    public void OnCalendarWidgetMouseMoveDrag(MouseEventArgs e)
    {
        if (!_isWidgetDragging || _widgetDragSwitched) return;

        double dx = e.GetPosition(_refs.Window).X - _widgetDragStart.X;
        if (Math.Abs(dx) >= WidgetDragSwitchThreshold)
        {
            CycleExpandedWidget(dx < 0 ? 1 : -1);
            _widgetDragSwitched = true;
            return;
        }

        if (!AnimationConfig.ReduceMotion && Math.Abs(dx) > 2.0 && _refs.CalendarInnerContent is { } content)
        {
            if (content.RenderTransform is not TranslateTransform translate)
            {
                translate = new TranslateTransform();
                content.RenderTransform = translate;
            }
            translate.BeginAnimation(TranslateTransform.XProperty, null);
            translate.X = Math.Sign(dx) * Math.Min(10.0, Math.Abs(dx) * 0.42);
        }
    }

    public void OnCalendarWidgetMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        if (!_isWidgetDragging) return;
        _isWidgetDragging = false;
        if (_refs.CalendarWidget.IsMouseCaptured) _refs.CalendarWidget.ReleaseMouseCapture();
        e.Handled = true;

        if (_widgetDragSwitched) return;

        double dx = e.GetPosition(_refs.Window).X - _widgetDragStart.X;
        double dy = e.GetPosition(_refs.Window).Y - _widgetDragStart.Y;

        if (Math.Abs(dx) >= WidgetDragIntentThreshold && Math.Abs(dx) > Math.Abs(dy))
        {
            CycleExpandedWidget(dx < 0 ? 1 : -1);
            return;
        }

        SnapBackWidgetDragOffset();

        if (Math.Abs(dx) < WidgetTapThreshold && Math.Abs(dy) < WidgetTapThreshold)
        {
            if (IsAnyClockWidgetMode && _host.IsExpanded && !_host.IsSecondaryView && !_host.IsTimerView)
            {
                _host.SwitchToTimerView();
            }
            else if (IsAiUsageWidgetMode)
            {
                OnAiUsageOpenDetailsRequested();
            }
            else if (IsWeatherWidgetMode)
            {
                if (!_host.Settings.EnableWeather || _host.Settings.EnableLocalOnlyMode || !_host.Settings.AllowOnlineWeather)
                    _host.OpenWeatherSettings();
                else if (_refs.WeatherWidgetContent is not VNotch.Controls.WeatherWidget weatherWidget || !weatherWidget.RetryIfUnavailable())
                    _host.CollapseNotch();
            }
            else if (!IsNonCalendarWidgetMode && !IsNoWidgetMode)
            {
                if (_refs.Window is MainWindow mainWindow)
                    mainWindow.ResetCalendarScroll();
            }
        }
    }

    private void SnapBackWidgetDragOffset()
    {
        if (_refs.CalendarInnerContent?.RenderTransform is not TranslateTransform translate) return;
        double currentX = translate.X;
        if (Math.Abs(currentX) < 0.1) return;

        if (AnimationConfig.ReduceMotion)
        {
            translate.BeginAnimation(TranslateTransform.XProperty, null);
            translate.X = 0;
            return;
        }

        var snap = new DoubleAnimation(currentX, 0, new Duration(TimeSpan.FromMilliseconds(180)))
        {
            EasingFunction = _easeExpOut6
        };
        Timeline.SetDesiredFrameRate(snap, AnimationConfig.TargetFps);
        snap.Completed += (_, _) =>
        {
            translate.X = 0;
            translate.BeginAnimation(TranslateTransform.XProperty, null);
        };
        translate.BeginAnimation(TranslateTransform.XProperty, snap, HandoffBehavior.SnapshotAndReplace);
    }

    private void CycleExpandedWidget(int direction)
    {
        int count = _expandedWidgetOrder.Length;
        int current = Array.FindIndex(_expandedWidgetOrder,
            w => string.Equals(w, _host.Settings.ExpandedWidget, StringComparison.OrdinalIgnoreCase));
        if (current < 0) current = 0;

        int next = (((current + direction) % count) + count) % count;
        if (next == current) return;

        _host.Settings.ExpandedWidget = _expandedWidgetOrder[next];

        AnimateExpandedWidgetSwitch(direction);

        _host.SaveSettings();
    }

    private void AnimateExpandedWidgetSwitch(int direction)
    {
        var content = _refs.CalendarInnerContent;
        if (content == null)
        {
            ApplyExpandedWidgetMode();
            return;
        }

        if (content.RenderTransform is not TranslateTransform translate)
        {
            translate = new TranslateTransform();
            content.RenderTransform = translate;
        }

        int version = ++_expandedWidgetSwitchVersion;
        double exitX = direction > 0 ? -16 : 16;
        double enterX = direction > 0 ? 16 : -16;
        double currentOpacity = Math.Clamp(content.Opacity, 0, 1);
        double currentX = translate.X;

        // Preserve the presentation values underneath the existing clocks before
        // replacing them. This keeps a second swipe continuous with the first.
        content.Opacity = currentOpacity;
        translate.X = currentX;
        content.BeginAnimation(UIElement.OpacityProperty, null);
        translate.BeginAnimation(TranslateTransform.XProperty, null);

        var durOut = new Duration(TimeSpan.FromMilliseconds(130));
        var durIn = new Duration(TimeSpan.FromMilliseconds(300));
        int fps = VNotch.Services.AnimationConfig.TargetFps;

        var fadeOut = new DoubleAnimation(currentOpacity, 0, durOut) { EasingFunction = _easeQuadIn };
        var slideOut = new DoubleAnimation(currentX, exitX, durOut) { EasingFunction = _easeQuadIn };
        Timeline.SetDesiredFrameRate(fadeOut, fps);
        Timeline.SetDesiredFrameRate(slideOut, fps);

        fadeOut.Completed += (_, _) =>
        {
            if (version != _expandedWidgetSwitchVersion || _disposed) return;

            ApplyExpandedWidgetMode();

            // Seed the invisible entry state before clearing the outgoing clocks.
            content.Opacity = 0;
            translate.X = enterX;
            content.BeginAnimation(UIElement.OpacityProperty, null);
            translate.BeginAnimation(TranslateTransform.XProperty, null);

            var fadeIn = new DoubleAnimation(0, 1, durIn) { EasingFunction = _easeExpOut6 };
            var slideIn = new DoubleAnimation(enterX, 0, durIn) { EasingFunction = _easeExpOut7 };
            Timeline.SetDesiredFrameRate(fadeIn, fps);
            Timeline.SetDesiredFrameRate(slideIn, fps);

            fadeIn.Completed += (_, _) =>
            {
                if (version != _expandedWidgetSwitchVersion || _disposed) return;

                // Commit the targets underneath HoldEnd before removing clocks.
                content.Opacity = 1;
                translate.X = 0;
                content.BeginAnimation(UIElement.OpacityProperty, null);
                translate.BeginAnimation(TranslateTransform.XProperty, null);
            };

            content.BeginAnimation(UIElement.OpacityProperty, fadeIn);
            translate.BeginAnimation(TranslateTransform.XProperty, slideIn);
            // Store the eventual targets as bases while the entry clocks still
            // render their explicit From values.
            content.Opacity = 1;
            translate.X = 0;
        };

        content.BeginAnimation(UIElement.OpacityProperty, fadeOut);
        translate.BeginAnimation(TranslateTransform.XProperty, slideOut);
    }

    #endregion

    #region Clock View (analog clock + month calendar)

    private const double _clockViewWidth = 600;
    private const double _clockViewHeight = 376;

    private static double ClockViewContentWidth => _clockViewWidth - 40.0;
    private static double ClockViewContentHeight => _clockViewHeight - 48.0;

    private const double ClockViewDayRowHeight = 27.0;

    private bool _clockViewCalendarBuilt;
    private DateTime _clockViewRenderedDate = DateTime.MinValue;
    private readonly TextBlock[] _clockViewDayTexts = new TextBlock[42];
    private readonly Border[] _clockViewDayCircles = new Border[42];
    private readonly TextBlock[] _clockViewWeekHeaders = new TextBlock[7];

    private static DayOfWeek FirstDayOfWeek => Loc.GetCulture().DateTimeFormat.FirstDayOfWeek;

    private static readonly SolidColorBrush _clockViewAccent = CreateFrozenBrush(255, 69, 58);
    private static readonly SolidColorBrush _clockViewWeekday = VNotch.Services.UiPalette.PrimaryBrush;

    private static SolidColorBrush CreateFrozenBrush(byte r, byte g, byte b, byte a = 255)
    {
        var brush = new SolidColorBrush(Color.FromArgb(a, r, g, b));
        brush.Freeze();
        return brush;
    }

    public void BuildClockViewCalendar()
    {
        if (_clockViewCalendarBuilt) return;
        if (_refs.ClockViewWeekHeader == null || _refs.ClockViewDayGrid == null) return;

        var font = (FontFamily)_refs.Window.FindResource("MainSystemFont");

        _refs.ClockViewWeekHeader.Children.Clear();
        for (int i = 0; i < 7; i++)
        {
            var head = new TextBlock
            {
                FontFamily = font,
                FontSize = 12.5,
                FontWeight = FontWeights.Bold,
                Foreground = _clockViewWeekday,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };
            ApplySmoothNumberText(head);
            _clockViewWeekHeaders[i] = head;
            _refs.ClockViewWeekHeader.Children.Add(head);
        }
        ApplyClockViewWeekHeaderText();

        _refs.ClockViewDayGrid.Children.Clear();
        for (int i = 0; i < 42; i++)
        {
            var dayText = new VNotch.Controls.NumberFlowText
            {
                FontFamily = font,
                FontSize = 13,
                FontWeight = FontWeights.Bold,
                Foreground = _clockViewWeekday,
                IsNumberFlowEnabled = false,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };
            ApplySmoothNumberText(dayText);

            var circle = new Border
            {
                Width = 22,
                Height = 22,
                CornerRadius = new CornerRadius(11),
                Background = _host.TransparentBrush,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
                Child = dayText
            };

            _clockViewDayTexts[i] = dayText;
            _clockViewDayCircles[i] = circle;

            // Row height above the 22 px circle leaves visible air between the date rows.
            var cell = new Grid { Height = ClockViewDayRowHeight };
            cell.Children.Add(circle);
            _refs.ClockViewDayGrid.Children.Add(cell);
        }

        _clockViewCalendarBuilt = true;
    }

    private static void ApplySmoothNumberText(TextBlock tb)
    {
        TextOptions.SetTextFormattingMode(tb, TextFormattingMode.Ideal);
        TextOptions.SetTextRenderingMode(tb, TextRenderingMode.Grayscale);
        TextOptions.SetTextHintingMode(tb, TextHintingMode.Animated);
        tb.UseLayoutRounding = false;
        tb.SnapsToDevicePixels = false;
    }

    public bool IsCalendarBuilt => _clockViewCalendarBuilt;

    public void UpdateClockViewCalendar(DateTime now)
    {
        BuildClockViewCalendar();
        if (!_clockViewCalendarBuilt) return;

        if (_clockViewRenderedDate.Date == now.Date) return;
        _clockViewRenderedDate = now;

        if (_refs.ClockViewMonthText != null)
        {
            var culture = Loc.GetCulture();
            _refs.ClockViewMonthText.Text = now.ToString("MMMM", culture).ToUpper(culture);
        }

        var firstOfMonth = new DateTime(now.Year, now.Month, 1, 0, 0, 0, now.Kind);
        int dow = (int)firstOfMonth.DayOfWeek;
        int offset = (dow - (int)FirstDayOfWeek + 7) % 7;
        int daysInMonth = DateTime.DaysInMonth(now.Year, now.Month);

        for (int i = 0; i < 42; i++)
        {
            var txt = _clockViewDayTexts[i];
            var circle = _clockViewDayCircles[i];
            int dayNum = i - offset + 1;

            if (dayNum >= 1 && dayNum <= daysInMonth)
            {
                txt.Text = dayNum.ToString(CultureInfo.InvariantCulture);

                if (dayNum == now.Day)
                {
                    circle.Background = _clockViewAccent;
                    txt.Foreground = _host.WhiteBrush;
                    txt.FontWeight = FontWeights.Bold;
                }
                else
                {
                    circle.Background = _host.TransparentBrush;
                    txt.Foreground = _clockViewWeekday;
                    txt.FontWeight = FontWeights.Bold;
                }
            }
            else
            {
                txt.Text = string.Empty;
                circle.Background = _host.TransparentBrush;
            }
        }
    }

    public void RefreshClockView() => UpdateClockViewCalendar(DateTime.Now);

    public void RefreshClockViewLocale()
    {
        if (!_clockViewCalendarBuilt) return;
        ApplyClockViewWeekHeaderText();
        _clockViewRenderedDate = DateTime.MinValue;
        UpdateClockViewCalendar(DateTime.Now);
    }

    private void ApplyClockViewWeekHeaderText()
    {
        if (_clockViewWeekHeaders[0] == null) return;

        var culture = Loc.GetCulture();
        var labels = culture.DateTimeFormat.AbbreviatedDayNames;
        int firstDay = (int)culture.DateTimeFormat.FirstDayOfWeek;
        for (int i = 0; i < 7; i++)
        {
            if (_clockViewWeekHeaders[i] != null)
                _clockViewWeekHeaders[i].Text = labels[(firstDay + i) % 7];
        }

        AlignMonthLabelToFirstColumn();
    }

    private void AlignMonthLabelToFirstColumn()
    {
        if (_refs.ClockViewMonthText == null || _clockViewWeekHeaders[0] == null) return;

        var header = _clockViewWeekHeaders[0];
        const double calendarWidth = 384.0;
        double columnCenter = (calendarWidth / 7.0) / 2.0;

        double headerWidth = MeasureTextWidth(header.Text, header.FontFamily, header.FontSize, header.FontWeight);
        double leftEdge = Math.Max(0, columnCenter - (headerWidth / 2.0));

        _refs.ClockViewMonthText.Margin = new Thickness(leftEdge, 0, 0, 3);
    }

    private double MeasureTextWidth(string text, FontFamily family, double fontSize, FontWeight weight)
    {
        if (string.IsNullOrEmpty(text)) return 0;
        var typeface = new Typeface(family, FontStyles.Normal, weight, FontStretches.Normal);
        double ppd = VisualTreeHelper.GetDpi(_refs.Window).PixelsPerDip;
        var ft = new FormattedText(text, Loc.GetCulture(), FlowDirection.LeftToRight,
            typeface, fontSize, VNotch.Services.UiPalette.PrimaryBrush, ppd);
        return ft.Width;
    }

    public void PrepareClockViewContentSize()
    {
        if (_refs.TimerContent == null) return;
        _refs.TimerContent.HorizontalAlignment = HorizontalAlignment.Center;
        _refs.TimerContent.VerticalAlignment = VerticalAlignment.Top;
        _refs.TimerContent.Width = ClockViewContentWidth;
        _refs.TimerContent.Height = ClockViewContentHeight;
    }

    #endregion

    #region Clock View Sizing

    public void ApplyClockViewWindowSize() => ResizeHostWindowHeight(_clockViewHeight);

    public void RestoreExpandedWindowSize() => ResizeHostWindowHeight(_host.ExpandedHeight, allowShrink: true);

    public void ResizeHostWindowHeight(double notchHeightDip, bool allowShrink = false)
    {
        double dpiScale = VisualTreeHelper.GetDpi(_refs.Window).DpiScaleX;
        if (dpiScale <= 0) dpiScale = 1.0;

        double baseHeightDip = allowShrink ? notchHeightDip : Math.Max(notchHeightDip, _host.MaxExpandedHeight);
        double targetHeightDip = baseHeightDip + 80;
        int targetPixelHeight = (int)Math.Round(targetHeightDip * dpiScale);

        if (!allowShrink && _refs.Window.Height >= targetHeightDip && _host.WindowHeight >= targetPixelHeight)
            return;

        if (allowShrink && Math.Abs(_refs.Window.Height - targetHeightDip) < 0.5 && _host.WindowHeight == targetPixelHeight)
            return;

        _host.WindowHeight = targetPixelHeight;

        if (_host.Hwnd != IntPtr.Zero)
            SetWindowPos(_host.Hwnd, HWND_TOPMOST, _host.FixedX, _host.FixedY, _host.WindowWidth, _host.WindowHeight, SWP_NOACTIVATE);
        else
            _refs.Window.Height = targetHeightDip;
    }

#pragma warning disable S107 // WPF notch resize transition requires source, target, timing, and callback parameters
    public void AnimateClockViewNotchResize(double fromWidth, double fromHeight,
        double toWidth, double toHeight, Duration duration, TimeSpan delay, Action? onCompleted = null, int? generation = null)
    {
        int fps = VNotch.Services.AnimationConfig.TargetFps;
        int activeGen = generation ?? _host.TransitionGeneration;

        var notchBorder = _refs.NotchBorder;

        notchBorder.BeginAnimation(FrameworkElement.WidthProperty, null);
        notchBorder.BeginAnimation(FrameworkElement.HeightProperty, null);
        notchBorder.Width = fromWidth;
        notchBorder.Height = fromHeight;

        TimeSpan totalSpan = duration.HasTimeSpan && duration.TimeSpan > TimeSpan.Zero ? duration.TimeSpan : TimeSpan.FromMilliseconds(440);
        TimeSpan startDelay = delay.Ticks > 0 ? delay : TimeSpan.Zero;

        var widthAnim = CreateDelayedResizeAnimation(fromWidth, toWidth, startDelay, totalSpan, fps);
        var heightAnim = CreateDelayedResizeAnimation(fromHeight, toHeight, startDelay, totalSpan, fps);

        _host.IsAnimating = true;

        heightAnim.Completed += (_, _) =>
        {
            if (activeGen != _host.TransitionGeneration)
                return;

            _host.IsAnimating = false;
            notchBorder.BeginAnimation(FrameworkElement.WidthProperty, null);
            notchBorder.BeginAnimation(FrameworkElement.HeightProperty, null);
            notchBorder.Width = toWidth;
            notchBorder.Height = toHeight;
            onCompleted?.Invoke();
        };

        notchBorder.BeginAnimation(FrameworkElement.WidthProperty, widthAnim);
        notchBorder.BeginAnimation(FrameworkElement.HeightProperty, heightAnim);
    }
#pragma warning restore S107

    private static DoubleAnimationUsingKeyFrames CreateDelayedResizeAnimation(
        double from, double to, TimeSpan startDelay, TimeSpan easeSpan, int fps)
    {
        var anim = new DoubleAnimationUsingKeyFrames
        {
            Duration = new Duration(easeSpan + startDelay),
            FillBehavior = FillBehavior.HoldEnd
        };
        anim.KeyFrames.Add(new LinearDoubleKeyFrame(from, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        if (startDelay > TimeSpan.Zero)
        {
            anim.KeyFrames.Add(new LinearDoubleKeyFrame(from, KeyTime.FromTimeSpan(startDelay)));
        }
        anim.KeyFrames.Add(new EasingDoubleKeyFrame(to, KeyTime.FromTimeSpan(startDelay + easeSpan), _easeExpOut6));
        Timeline.SetDesiredFrameRate(anim, fps);
        return anim;
    }

    #endregion

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _host.IsAnimating = false;
        ++_expandedWidgetSwitchVersion;
        _refs.CalendarWidget.LostMouseCapture -= OnCalendarWidgetLostMouseCapture;
        if (_refs.AiUsageWidgetContent is VNotch.Controls.AiUsageStatWidget usage)
            usage.OpenDetailsRequested -= OnAiUsageOpenDetailsRequested;
        _isWidgetDragging = false;
        if (_refs.CalendarWidget.IsMouseCaptured) _refs.CalendarWidget.ReleaseMouseCapture();
    }
}
