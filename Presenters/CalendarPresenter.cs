using System;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using VNotch.Modules;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch.Presenters;

public sealed class CalendarPresenter : IDisposable
{
    private readonly CalendarModule _module;
    private readonly IDispatcherService _dispatcher;
    private readonly CalendarViewRefs _refs;

    private bool _calendarInitialized;
    private readonly TextBlock[] _calendarDayNames = new TextBlock[CalendarScrollMath.TotalDays];
    private readonly Border[] _calendarDayBorders = new Border[CalendarScrollMath.TotalDays];
    private readonly TextBlock[] _calendarDayNumbers = new TextBlock[CalendarScrollMath.TotalDays];
    private double _calendarScrollX = 0.0;
    private int _currentCalendarCenterIdx = CalendarScrollMath.TodayIndex;
    private double _calendarScrollAccumulator = 0;
    private DateTime _lastCalendarScrollTimeUtc = DateTime.MinValue;
    private DateTime _lastCalendarUpdate = DateTime.MinValue;
    private bool _isMonthAnimating;
    private string _targetMonthText = string.Empty;
    private string _pendingMonthText = string.Empty;
    private int _lastMonthCenterIdx = CalendarScrollMath.TodayIndex;
    private int _pendingMonthDirection = 1;

    private static readonly CubicEase _easeCubicIn = CreateFrozenCubicEase(EasingMode.EaseIn);
    private static readonly CubicEase _easeCubicOut = CreateFrozenCubicEase(EasingMode.EaseOut);

    private static CubicEase CreateFrozenCubicEase(EasingMode mode)
    {
        var ease = new CubicEase { EasingMode = mode };
        ease.Freeze();
        return ease;
    }

    private bool _disposed;

    public CalendarPresenter(CalendarModule module, IDispatcherService dispatcher, CalendarViewRefs refs)
    {
        _module = module ?? throw new ArgumentNullException(nameof(module));
        _dispatcher = dispatcher ?? throw new ArgumentNullException(nameof(dispatcher));
        _refs = refs ?? throw new ArgumentNullException(nameof(refs));

        _module.CalendarUpdated += OnCalendarUpdated;
    }

    #region Calendar Rendering

    private void InitializeCalendar()
    {
        if (_calendarInitialized) return;

        _refs.WeekDaysPanel.Children.Clear();
        _refs.WeekNumbers.Children.Clear();

        double cellInset = (CalendarScrollMath.CellWidth - CalendarScrollMath.HighlightDiameter) / 2;
        for (int i = 0; i < CalendarScrollMath.TotalDays; i++)
        {
            _calendarDayNames[i] = new TextBlock
            {
                Style = _refs.SmallTextStyle,
                FontSize = 9,
                Width = CalendarScrollMath.CellWidth,
                TextAlignment = TextAlignment.Center,
                FontWeight = FontWeights.Bold
            };
            TextOptions.SetTextFormattingMode(_calendarDayNames[i], TextFormattingMode.Ideal);
            TextOptions.SetTextRenderingMode(_calendarDayNames[i], TextRenderingMode.Grayscale);
            TextOptions.SetTextHintingMode(_calendarDayNames[i], TextHintingMode.Animated);
            _refs.WeekDaysPanel.Children.Add(_calendarDayNames[i]);

            _calendarDayNumbers[i] = new VNotch.Controls.NumberFlowText
            {
                Style = _refs.TitleTextStyle,
                FontSize = 11,
                IsNumberFlowEnabled = false,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };
            TextOptions.SetTextFormattingMode(_calendarDayNumbers[i], TextFormattingMode.Ideal);
            TextOptions.SetTextRenderingMode(_calendarDayNumbers[i], TextRenderingMode.Grayscale);
            TextOptions.SetTextHintingMode(_calendarDayNumbers[i], TextHintingMode.Animated);

            _calendarDayBorders[i] = new Border
            {
                Width = CalendarScrollMath.HighlightDiameter,
                Height = CalendarScrollMath.HighlightDiameter,
                CornerRadius = new CornerRadius(CalendarScrollMath.HighlightDiameter / 2),
                Margin = new Thickness(cellInset, 0, cellInset, 0),
                Child = _calendarDayNumbers[i]
            };
            _refs.WeekNumbers.Children.Add(_calendarDayBorders[i]);
        }

        _currentCalendarCenterIdx = CalendarScrollMath.TodayIndex;
        _calendarScrollX = CalendarScrollMath.GetStripXForIndex(_currentCalendarCenterIdx);
        _refs.CalendarStripTranslate.X = _calendarScrollX;
        _refs.CalendarHighlightTranslate.X = CalendarScrollMath.GetHighlightXForIndex(_currentCalendarCenterIdx);

        _calendarInitialized = true;
    }

    private void OnCalendarUpdated(object? sender, CalendarUpdateEventArgs e)
    {
        if (_dispatcher.CheckAccess())
        {
            HandleCalendarUpdated(e.Now);
        }
        else
        {
            _dispatcher.BeginInvoke(() => HandleCalendarUpdated(e.Now));
        }
    }

    private void HandleCalendarUpdated(DateTime now)
    {
        if (!_calendarInitialized) InitializeCalendar();

        int scrollOffset = _currentCalendarCenterIdx - CalendarScrollMath.TodayIndex;
        if (now.Date == _lastCalendarUpdate.Date && scrollOffset == 0)
        {
            _lastCalendarUpdate = now;
            _refs.OnCalendarTick(now);
            return;
        }

        _lastCalendarUpdate = now;
        UpdateCalendarFromOffset(now);
        _refs.OnCalendarTick(now);
    }

    private void UpdateCalendarFromOffset(DateTime now)
    {
        var culture = Loc.GetCulture();

        for (int idx = 0; idx < CalendarScrollMath.TotalDays; idx++)
        {
            var date = now.AddDays(idx - CalendarScrollMath.TodayIndex);

            _calendarDayNames[idx].Text = date.ToString("ddd", culture);
            _calendarDayNumbers[idx].Text = date.Day.ToString(culture);
        }

        if (_refs.DayText != null)
        {
            _refs.DayText.Text = now.Day.ToString(culture);
        }

        UpdateCalendarHighlight(animate: false, pulse: false);
        _refs.EventText.Text = Loc.Get("greeting.enjoyDay");
    }

    private void ApplyCalendarCenterVisualState(int centerIdx)
    {
        var culture = Loc.GetCulture();
        var highlightedDate = _lastCalendarUpdate.AddDays(centerIdx - CalendarScrollMath.TodayIndex);
        string newMonth = highlightedDate.ToString("MMM", culture);

        string currentTargetMonth = _isMonthAnimating ? _targetMonthText : _refs.MonthText.Text;
        int monthDirection = centerIdx >= _lastMonthCenterIdx ? 1 : -1;
        _lastMonthCenterIdx = centerIdx;
        if (currentTargetMonth != newMonth)
        {
            AnimateMonthTextChange(newMonth, monthDirection);
        }

        if (_refs.DayText != null)
        {
            _refs.DayText.Text = _lastCalendarUpdate.Day.ToString(culture);
        }

        for (int i = 0; i < CalendarScrollMath.TotalDays; i++)
        {
            _calendarDayNumbers[i].Foreground = (i == centerIdx) ? _refs.BrushBlack : _refs.BrushWhite;
            _calendarDayBorders[i].Background = _refs.BrushTransparent;
        }
    }

    private void AnimateMonthTextChange(string newMonth, int direction = 1)
    {
        if (_disposed) return;
        _targetMonthText = newMonth;
        if (_isMonthAnimating)
        {
            _pendingMonthText = newMonth;
            _pendingMonthDirection = direction;
            return;
        }

        _isMonthAnimating = true;
        _pendingMonthText = string.Empty;
        double exitY = direction >= 0 ? -8.0 : 8.0;
        double enterY = direction >= 0 ? 8.0 : -8.0;

        var fadeOut = new DoubleAnimation
        {
            From = 1.0,
            To = 0.0,
            Duration = new Duration(TimeSpan.FromMilliseconds(140)),
            EasingFunction = _easeCubicIn
        };

        var scaleDown = new DoubleAnimation
        {
            From = 1.0,
            To = 0.85,
            Duration = new Duration(TimeSpan.FromMilliseconds(140)),
            EasingFunction = _easeCubicIn
        };

        var slideOut = new DoubleAnimation
        {
            From = 0,
            To = exitY,
            Duration = new Duration(TimeSpan.FromMilliseconds(140)),
            EasingFunction = _easeCubicIn
        };

        fadeOut.Completed += (s, e) =>
        {
            if (_disposed) return;
            _refs.MonthText.Text = newMonth;

            var fadeIn = new DoubleAnimation
            {
                From = 0.0,
                To = 1.0,
                Duration = new Duration(TimeSpan.FromMilliseconds(140)),
                EasingFunction = _easeCubicOut
            };

            var scaleUp = new DoubleAnimation
            {
                From = 0.85,
                To = 1.0,
                Duration = new Duration(TimeSpan.FromMilliseconds(140)),
                EasingFunction = _easeCubicOut
            };

            var slideIn = new DoubleAnimation
            {
                From = enterY,
                To = 0,
                Duration = new Duration(TimeSpan.FromMilliseconds(140)),
                EasingFunction = _easeCubicOut
            };

            fadeIn.Completed += (s2, e2) =>
            {
                if (_disposed) return;
                _isMonthAnimating = false;

                if (!string.IsNullOrEmpty(_pendingMonthText) && _pendingMonthText != _refs.MonthText.Text)
                {
                    AnimateMonthTextChange(_pendingMonthText, _pendingMonthDirection);
                }
            };

            Timeline.SetDesiredFrameRate(fadeIn, VNotch.Services.AnimationConfig.TargetFps);
            Timeline.SetDesiredFrameRate(scaleUp, VNotch.Services.AnimationConfig.TargetFps);
            Timeline.SetDesiredFrameRate(slideIn, VNotch.Services.AnimationConfig.TargetFps);

            _refs.MonthText.BeginAnimation(UIElement.OpacityProperty, fadeIn);
            _refs.MonthTextScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleUp);
            _refs.MonthTextScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleUp);
            _refs.MonthTextTranslate.BeginAnimation(TranslateTransform.YProperty, slideIn);
        };

        Timeline.SetDesiredFrameRate(fadeOut, VNotch.Services.AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(scaleDown, VNotch.Services.AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(slideOut, VNotch.Services.AnimationConfig.TargetFps);

        _refs.MonthText.BeginAnimation(UIElement.OpacityProperty, fadeOut);
        _refs.MonthTextScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleDown);
        _refs.MonthTextScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleDown);
        _refs.MonthTextTranslate.BeginAnimation(TranslateTransform.YProperty, slideOut);
    }

    private void AnimateCalendarHighlightToIndex(int centerIdx, Duration duration, IEasingFunction easing, bool pulse)
    {
        double targetHighlightX = CalendarScrollMath.GetHighlightXForIndex(centerIdx);
        double currentHighlightX = (double)_refs.CalendarHighlightTranslate.GetValue(TranslateTransform.XProperty);

        _refs.CalendarHighlightScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        _refs.CalendarHighlightScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        _refs.CalendarHighlightTranslate.BeginAnimation(TranslateTransform.YProperty, null);

        var moveAnim = new DoubleAnimation
        {
            From = currentHighlightX,
            To = targetHighlightX,
            Duration = duration,
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(moveAnim, VNotch.Services.AnimationConfig.TargetFps);
        _refs.CalendarHighlightTranslate.BeginAnimation(TranslateTransform.XProperty, moveAnim, HandoffBehavior.SnapshotAndReplace);

        if (!pulse)
        {
            _refs.CalendarHighlightScale.ScaleX = 1.0;
            _refs.CalendarHighlightScale.ScaleY = 1.0;
            _refs.CalendarHighlightTranslate.Y = 0.0;
            return;
        }

        var squashX = new DoubleAnimationUsingKeyFrames { Duration = duration };
        squashX.KeyFrames.Add(new EasingDoubleKeyFrame(1.0, KeyTime.FromPercent(0.0)));
        squashX.KeyFrames.Add(new EasingDoubleKeyFrame(1.085, KeyTime.FromPercent(0.28), _easeSineInOut));
        squashX.KeyFrames.Add(new EasingDoubleKeyFrame(0.975, KeyTime.FromPercent(0.62), _easeSineInOut));
        squashX.KeyFrames.Add(new EasingDoubleKeyFrame(1.0, KeyTime.FromPercent(1.0), _easeSineInOut));
        Timeline.SetDesiredFrameRate(squashX, VNotch.Services.AnimationConfig.TargetFps);

        var squashY = new DoubleAnimationUsingKeyFrames { Duration = duration };
        squashY.KeyFrames.Add(new EasingDoubleKeyFrame(1.0, KeyTime.FromPercent(0.0)));
        squashY.KeyFrames.Add(new EasingDoubleKeyFrame(0.93, KeyTime.FromPercent(0.28), _easeSineInOut));
        squashY.KeyFrames.Add(new EasingDoubleKeyFrame(1.02, KeyTime.FromPercent(0.62), _easeSineInOut));
        squashY.KeyFrames.Add(new EasingDoubleKeyFrame(1.0, KeyTime.FromPercent(1.0), _easeSineInOut));
        Timeline.SetDesiredFrameRate(squashY, VNotch.Services.AnimationConfig.TargetFps);

        _refs.CalendarHighlightTranslate.Y = 0.0;
        _refs.CalendarHighlightScale.BeginAnimation(ScaleTransform.ScaleXProperty, squashX, HandoffBehavior.SnapshotAndReplace);
        _refs.CalendarHighlightScale.BeginAnimation(ScaleTransform.ScaleYProperty, squashY, HandoffBehavior.SnapshotAndReplace);
    }

    private void UpdateCalendarHighlight(bool animate = true, bool pulse = false)
    {
        if (!_calendarInitialized) return;

        double currentX = (double)_refs.CalendarStripTranslate.GetValue(TranslateTransform.XProperty);
        int centerIdx = CalendarScrollMath.GetCenterIndexFromStripX(currentX);
        ApplyCalendarCenterVisualState(centerIdx);

        if (animate)
        {
            AnimateCalendarHighlightToIndex(centerIdx, new Duration(TimeSpan.FromMilliseconds(340)), _easeQuadInOut, pulse);
        }
        else
        {
            _refs.CalendarHighlightTranslate.BeginAnimation(TranslateTransform.XProperty, null);
            _refs.CalendarHighlightTranslate.X = CalendarScrollMath.GetHighlightXForIndex(centerIdx);
            _refs.CalendarHighlightScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            _refs.CalendarHighlightScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            _refs.CalendarHighlightScale.ScaleX = 1.0;
            _refs.CalendarHighlightScale.ScaleY = 1.0;
        }
    }

    public void UpdateCalendarInfo()
    {
        HandleCalendarUpdated(DateTime.Now);
    }

    public void RefreshLocale()
    {
        if (_calendarInitialized)
        {
            UpdateCalendarFromOffset(_lastCalendarUpdate == DateTime.MinValue ? DateTime.Now : _lastCalendarUpdate);
        }
    }

    #endregion

    #region Calendar Hover & Scroll

    public void HandleMouseEnter()
    {
        AnimateCalendarWidgetHover(isHovered: true);
        AnimateCalendarContextFocus(isFocused: true);
    }

    public void HandleMouseLeave()
    {
        AnimateCalendarWidgetHover(isHovered: false);
        AnimateCalendarContextFocus(isFocused: false);
    }

    private void AnimateCalendarWidgetHover(bool isHovered)
    {
        if (string.Equals(_refs.SettingsProvider().ExpandedWidget, "aiusage", StringComparison.OrdinalIgnoreCase))
        {
            ResetWidgetHoverMotion();
            return;
        }
        double targetScale = isHovered ? 1.035 : 1.0;
        double targetLiftY = isHovered ? -3.0 : 0.0;

        var duration = new Duration(TimeSpan.FromMilliseconds(isHovered ? 350 : 250));
        var easing = (IEasingFunction)(isHovered ? _easeExpOut6 : _easeCubicOut);
        int fps = VNotch.Services.AnimationConfig.TargetFps;

        var scaleXAnim = new DoubleAnimation { To = targetScale, Duration = duration, EasingFunction = easing };
        var scaleYAnim = new DoubleAnimation { To = targetScale, Duration = duration, EasingFunction = easing };
        var liftAnim = new DoubleAnimation { To = targetLiftY, Duration = duration, EasingFunction = easing };

        Timeline.SetDesiredFrameRate(scaleXAnim, fps);
        Timeline.SetDesiredFrameRate(scaleYAnim, fps);
        Timeline.SetDesiredFrameRate(liftAnim, fps);

        _refs.CalendarWidgetScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleXAnim, HandoffBehavior.SnapshotAndReplace);
        _refs.CalendarWidgetScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleYAnim, HandoffBehavior.SnapshotAndReplace);
        _refs.CalendarWidgetTranslate.BeginAnimation(TranslateTransform.YProperty, liftAnim, HandoffBehavior.SnapshotAndReplace);
    }

    private void AnimateCalendarContextFocus(bool isFocused)
    {
        var duration = new Duration(TimeSpan.FromMilliseconds(isFocused ? 450 : 360));
        var easing = (IEasingFunction)_easeSineInOut;

        AnimateOpacity(_refs.BatterySection, isFocused ? 0.62 : 1.0, duration, easing);
        if (_refs.NetworkStatusButton != null)
        {
            AnimateOpacity(_refs.NetworkStatusButton, isFocused ? 0.62 : 1.0, duration, easing);
        }
        AnimateOpacity(_refs.SettingsButton, isFocused ? 0.62 : 1.0, duration, easing);
        if (_refs.DisplayStatusButton != null)
            AnimateOpacity(_refs.DisplayStatusButton, isFocused ? 0.62 : 1.0, duration, easing);
        // Subtle opacity dim preserves focus hierarchy without attaching an offscreen BlurEffect to text.
        AnimateOpacity(_refs.GreetingSection, isFocused ? 0.85 : 1.0, duration, easing);
    }

    private static void AnimateOpacity(UIElement element, double to, Duration duration, IEasingFunction easing)
    {
        var anim = new DoubleAnimation
        {
            From = (double)element.GetValue(UIElement.OpacityProperty),
            To = to,
            Duration = duration,
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(anim, VNotch.Services.AnimationConfig.TargetFps);
        element.BeginAnimation(UIElement.OpacityProperty, anim, HandoffBehavior.SnapshotAndReplace);
    }

    public void ResetHoverFocusVisualState()
    {
        ResetWidgetHoverMotion();

        ResetCalendarContextElement(_refs.BatterySection, null);
        if (_refs.NetworkStatusButton != null)
        {
            ResetCalendarContextElement(_refs.NetworkStatusButton, null);
        }
        ResetCalendarContextElement(_refs.SettingsButton, null);
        if (_refs.DisplayStatusButton != null)
            ResetCalendarContextElement(_refs.DisplayStatusButton, null);
        ResetCalendarContextElement(_refs.GreetingSection, null);
    }

    private void ResetWidgetHoverMotion()
    {
        _refs.CalendarWidgetScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        _refs.CalendarWidgetScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        _refs.CalendarWidgetTranslate.BeginAnimation(TranslateTransform.YProperty, null);
        _refs.CalendarWidgetScale.ScaleX = 1.0;
        _refs.CalendarWidgetScale.ScaleY = 1.0;
        _refs.CalendarWidgetTranslate.Y = 0.0;

    }

    private static void ResetCalendarContextElement(UIElement element, BlurEffect? effect)
    {
        element.BeginAnimation(UIElement.OpacityProperty, null);
        element.Opacity = 1.0;
        if (effect != null)
        {
            effect.BeginAnimation(BlurEffect.RadiusProperty, null);
            effect.Radius = 0.0;
        }
    }

    public void HandleMouseWheel(MouseWheelEventArgs e)
    {
        if (_refs.IsNonCalendarWidgetMode()) return;
        if (!_calendarInitialized) return;

        if ((DateTime.UtcNow - _lastCalendarScrollTimeUtc).TotalMilliseconds < 70)
        {
            _calendarScrollAccumulator = Math.Clamp(_calendarScrollAccumulator + e.Delta, -360, 360);
            e.Handled = true;
            return;
        }

        var step = CalendarScrollMath.ComputeScrollStep(_calendarScrollAccumulator, e.Delta, _currentCalendarCenterIdx);
        _calendarScrollAccumulator = step.ResultAccumulator;

        if (!step.HasStep)
        {
            e.Handled = true;
            return;
        }

        _lastCalendarScrollTimeUtc = DateTime.UtcNow;

        if (!step.IndexChanged)
        {
            e.Handled = true;
            return;
        }

        _currentCalendarCenterIdx = step.NewCenterIdx;
        double newX = CalendarScrollMath.GetStripXForIndex(_currentCalendarCenterIdx);
        _calendarScrollX = newX;

        double currentX = (double)_refs.CalendarStripTranslate.GetValue(TranslateTransform.XProperty);
        int movedCells = step.MovedCells;
        double durationMs = Math.Clamp(180 + (movedCells * 60), 180, 360);
        var duration = new Duration(TimeSpan.FromMilliseconds(durationMs));
        var easing = (IEasingFunction)_easeExpOut6;

        var scrollAnim = new DoubleAnimation
        {
            From = currentX,
            To = newX,
            Duration = duration,
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(scrollAnim, VNotch.Services.AnimationConfig.TargetFps);
        _refs.CalendarStripTranslate.BeginAnimation(TranslateTransform.XProperty, scrollAnim, HandoffBehavior.SnapshotAndReplace);

        ApplyCalendarCenterVisualState(_currentCalendarCenterIdx);
        AnimateCalendarHighlightToIndex(_currentCalendarCenterIdx, duration, easing, pulse: true);

        e.Handled = true;
    }

    public void ResetCalendarScroll()
    {
        if (!_calendarInitialized) return;

        _currentCalendarCenterIdx = CalendarScrollMath.TodayIndex;
        double targetX = CalendarScrollMath.GetStripXForIndex(_currentCalendarCenterIdx);

        if (Math.Abs(_calendarScrollX - targetX) < 0.1) return;

        _calendarScrollX = targetX;
        _calendarScrollAccumulator = 0;

        double currentX = (double)_refs.CalendarStripTranslate.GetValue(TranslateTransform.XProperty);
        var duration = new Duration(TimeSpan.FromMilliseconds(300));
        var easing = (IEasingFunction)_easeExpOut6;

        var scrollAnim = new DoubleAnimation
        {
            From = currentX,
            To = targetX,
            Duration = duration,
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(scrollAnim, VNotch.Services.AnimationConfig.TargetFps);
        _refs.CalendarStripTranslate.BeginAnimation(TranslateTransform.XProperty, scrollAnim, HandoffBehavior.SnapshotAndReplace);

        ApplyCalendarCenterVisualState(_currentCalendarCenterIdx);
        AnimateCalendarHighlightToIndex(_currentCalendarCenterIdx, duration, easing, pulse: false);
    }

    #endregion

    public void Dispose()
    {
        if (_disposed) return;
        _module.CalendarUpdated -= OnCalendarUpdated;
        _disposed = true;
    }
}
