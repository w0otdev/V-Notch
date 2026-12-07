using System;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch.Presenters;

public sealed class CountdownPresenter : IDisposable
{
    private static readonly Geometry _playGeometry = CreateFrozenGeometry(
        "M133,440a35.37,35.37,0,0,1-17.5-4.67c-12-6.8-17.46-20-17.46-41.73V118.4c0-21.74,5.48-34.93,17.46-41.73a35.13,35.13,0,0,1,35.77.45L399.68,225.11a38.19,38.19,0,0,1,0,61.78L151.23,435a35.77,35.77,0,0,1-18.27,5Z");
    private static readonly Geometry _pauseGeometry = CreateFrozenGeometry(
        "M224,320a16,16,0,0,1-32,0V192a16,16,0,0,1,32,0Zm96,0a16,16,0,0,1-32,0V192a16,16,0,0,1,32,0Z");

    private static readonly Brush _startIdleBrush = CreateFrozenBrush(Color.FromRgb(0xFF, 0xA0, 0x33));
    private static readonly Brush _startRunningBrush = CreateFrozenBrush(Color.FromArgb(0xFF, 0xE3, 0x56, 0x49));
    private static readonly Color _startIdleTopColor = Color.FromRgb(0xFF, 0xA0, 0x33);
    private static readonly Color _startIdleBottomColor = Color.FromRgb(0xFF, 0x7A, 0x00);
    private static readonly Color _startRunningTopColor = Color.FromRgb(0xF0, 0x62, 0x55);
    private static readonly Color _startRunningBottomColor = Color.FromRgb(0xD4, 0x45, 0x38);

    private static readonly Color _borderIdleColor = Color.FromArgb(0x22, 0xFF, 0xFF, 0xFF);
    private static readonly Color _borderFlashColor = Color.FromArgb(0x70, 0xFF, 0x8C, 0x00);
    private static readonly Color _digitsRestColor = Color.FromRgb(0xFF, 0xFF, 0xFF);
    private static readonly Color _digitsFlashColor = Color.FromRgb(0xFF, 0xC9, 0x85);

    private static readonly Duration _dur200 = new(TimeSpan.FromMilliseconds(200));
    private static readonly IEasingFunction _easeQuadOut = CreateFrozenQuadOut();
    private static QuadraticEase CreateFrozenQuadOut() { var e = new QuadraticEase { EasingMode = EasingMode.EaseOut }; e.Freeze(); return e; }

    private const int RepeatInitialDelayMs = 400;
    private const int RepeatFastIntervalMs = 80;
    private const int RepeatAccelerateAfter = 4;

    private readonly CountdownViewRefs _refs;

    private UiScheduledTimer? _repeatTimer;
    private Action? _repeatAction;
    private int _repeatCount;
    private bool? _lastStartVisualRunning;
    private int _plusHighlightVersion;
    private int _minusHighlightVersion;
    private bool _disposed;

    public CountdownPresenter(CountdownViewRefs refs, Dispatcher dispatcher)
    {
        _refs = refs ?? throw new ArgumentNullException(nameof(refs));
        ArgumentNullException.ThrowIfNull(dispatcher);
    }

    public void SetStartVisual(bool running)
    {
        if (_disposed) return;

        bool changed = _lastStartVisualRunning.HasValue && _lastStartVisualRunning.Value != running;
        _lastStartVisualRunning = running;

        _refs.StartIcon.Data = running ? _pauseGeometry : _playGeometry;
        if (changed && !AnimationConfig.ReduceMotion)
        {
            var iconScale = _refs.StartIcon.RenderTransform as ScaleTransform ?? new ScaleTransform(1, 1);
            _refs.StartIcon.RenderTransform = iconScale;
            _refs.StartIcon.RenderTransformOrigin = new Point(0.5, 0.5);
            var popX = MakeAnim(0.76, 1.0, new Duration(TimeSpan.FromMilliseconds(180)), _easeSoftSpring);
            var popY = MakeAnim(0.76, 1.0, new Duration(TimeSpan.FromMilliseconds(180)), _easeSoftSpring);
            iconScale.BeginAnimation(ScaleTransform.ScaleXProperty, popX);
            iconScale.BeginAnimation(ScaleTransform.ScaleYProperty, popY);
        }

        if (_refs.StartButton.Background is GradientBrush gradient && gradient.GradientStops.Count >= 2)
        {
            if (gradient.IsFrozen)
            {
                gradient = (GradientBrush)gradient.Clone();
                _refs.StartButton.Background = gradient;
            }

            Color topTarget = running ? _startRunningTopColor : _startIdleTopColor;
            Color bottomTarget = running ? _startRunningBottomColor : _startIdleBottomColor;
            if (AnimationConfig.ReduceMotion)
            {
                gradient.GradientStops[0].BeginAnimation(GradientStop.ColorProperty, null);
                gradient.GradientStops[1].BeginAnimation(GradientStop.ColorProperty, null);
                gradient.GradientStops[0].Color = topTarget;
                gradient.GradientStops[1].Color = bottomTarget;
            }
            else
            {
                var topAnim = new ColorAnimation(topTarget, _dur200) { EasingFunction = _easeQuadOut };
                var bottomAnim = new ColorAnimation(bottomTarget, _dur200) { EasingFunction = _easeQuadOut };
                Timeline.SetDesiredFrameRate(topAnim, AnimationConfig.TargetFps);
                Timeline.SetDesiredFrameRate(bottomAnim, AnimationConfig.TargetFps);
                gradient.GradientStops[0].BeginAnimation(GradientStop.ColorProperty, topAnim);
                gradient.GradientStops[1].BeginAnimation(GradientStop.ColorProperty, bottomAnim);
            }
        }
        else
        {
            _refs.StartButton.Background = running ? _startRunningBrush : _startIdleBrush;
        }

        _refs.StepperCapsule.IsHitTestVisible = !running;
        var stepperFade = MakeAnim(running ? 0.4 : 1.0, _dur200, _easeQuadOut);
        _refs.StepperCapsule.BeginAnimation(UIElement.OpacityProperty, stepperFade);
    }

    public void StartRepeat(Action stepAction)
    {
        if (_disposed) return;

        _repeatAction = stepAction;
        _repeatCount = 0;

        _repeatTimer?.Stop();
        _repeatTimer?.Dispose();
        _repeatTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(RepeatInitialDelayMs)
        };
        _repeatTimer.Tick += (s, e) =>
        {
            _repeatCount++;
            if (_repeatCount >= RepeatAccelerateAfter && _repeatTimer.Interval.TotalMilliseconds > RepeatFastIntervalMs)
            {
                _repeatTimer.Interval = TimeSpan.FromMilliseconds(RepeatFastIntervalMs);
            }
            _repeatAction?.Invoke();
        };
        _repeatTimer.Start();
    }

    public void StopRepeat()
    {
        _repeatTimer?.Stop();
        _repeatTimer?.Dispose();
        _repeatTimer = null;
        _repeatAction = null;
        _repeatCount = 0;
    }

    public void AnimateDigitFlash()
    {
        if (_disposed || AnimationConfig.ReduceMotion) return;

        var toAmber = new ColorAnimation(_digitsRestColor, _digitsFlashColor, new Duration(TimeSpan.FromMilliseconds(70)))
        {
            BeginTime = TimeSpan.FromMilliseconds(50),
            EasingFunction = _easeQuadOut
        };
        var toRest = new ColorAnimation(_digitsFlashColor, _digitsRestColor, new Duration(TimeSpan.FromMilliseconds(180)))
        {
            EasingFunction = _easeQuadOut
        };
        Timeline.SetDesiredFrameRate(toAmber, AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(toRest, AnimationConfig.TargetFps);
        toAmber.Completed += (_, _) => _refs.DigitsBrush.BeginAnimation(SolidColorBrush.ColorProperty, toRest);
        _refs.DigitsBrush.BeginAnimation(SolidColorBrush.ColorProperty, toAmber);
    }

    public void AnimatePanelBorder(Color target, int durationMs)
    {
        if (_disposed) return;

        var anim = new ColorAnimation(target, new Duration(TimeSpan.FromMilliseconds(durationMs)))
        {
            EasingFunction = _easeQuadOut
        };
        _refs.PanelBorderBrush.BeginAnimation(SolidColorBrush.ColorProperty, anim);
    }

    public void AnimatePanelBorderFlash()
    {
        if (_disposed || AnimationConfig.ReduceMotion) return;

        var flash = new ColorAnimation(_borderIdleColor, _borderFlashColor, new Duration(TimeSpan.FromMilliseconds(70)))
        {
            EasingFunction = _easeQuadOut
        };
        flash.Completed += (_, _) => AnimatePanelBorder(_borderIdleColor, 200);
        _refs.PanelBorderBrush.BeginAnimation(SolidColorBrush.ColorProperty, flash);
    }

    private int NextHighlightVersion(UIElement highlight)
    {
        if (ReferenceEquals(highlight, _refs.PlusHighlight)) return ++_plusHighlightVersion;
        if (ReferenceEquals(highlight, _refs.MinusHighlight)) return ++_minusHighlightVersion;
        return 0;
    }

    private bool IsHighlightVersionCurrent(UIElement highlight, int version)
    {
        if (ReferenceEquals(highlight, _refs.PlusHighlight)) return _plusHighlightVersion == version;
        if (ReferenceEquals(highlight, _refs.MinusHighlight)) return _minusHighlightVersion == version;
        return true;
    }

    private bool IsStepButtonHovered(UIElement highlight)
    {
        if (ReferenceEquals(highlight, _refs.PlusHighlight)) return _refs.PlusButton.IsMouseOver;
        if (ReferenceEquals(highlight, _refs.MinusHighlight)) return _refs.MinusButton.IsMouseOver;
        return highlight.IsMouseOver;
    }

    public void AnimateStepHighlightOpacity(UIElement highlight, double to, int durationMs)
    {
        if (_disposed) return;
        NextHighlightVersion(highlight);
        var anim = MakeAnim(to, new Duration(TimeSpan.FromMilliseconds(durationMs)), _easeQuadOut);
        highlight.BeginAnimation(UIElement.OpacityProperty, anim);
    }

    public void FlashStepHighlight(UIElement highlight)
    {
        if (_disposed || AnimationConfig.ReduceMotion) return;
        int version = NextHighlightVersion(highlight);
        var flash = MakeAnim(0.20, new Duration(TimeSpan.FromMilliseconds(80)), _easeQuadOut);
        flash.Completed += (_, _) =>
        {
            if (_disposed || !IsHighlightVersionCurrent(highlight, version)) return;
            AnimateStepHighlightOpacity(highlight, IsStepButtonHovered(highlight) ? 0.08 : 0.0, 260);
        };
        highlight.BeginAnimation(UIElement.OpacityProperty, flash);
    }

    private static Geometry CreateFrozenGeometry(string data)
    {
        var geometry = Geometry.Parse(data);
        geometry.Freeze();
        return geometry;
    }

    private static SolidColorBrush CreateFrozenBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        StopRepeat();
    }
}
