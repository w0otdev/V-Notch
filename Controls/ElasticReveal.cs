using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

// Measure content at full size, then reveal it through one native spring-driven viewport.
public sealed partial class ElasticReveal : Decorator
{
    public static readonly DependencyProperty IsExpandedProperty = DependencyProperty.Register(
        nameof(IsExpanded), typeof(bool), typeof(ElasticReveal),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsMeasure, ExpansionChanged));

    [StructLayout(LayoutKind.Sequential)]
    private struct State
    {
        public double Height, HeightVelocity, Opacity, OpacityVelocity, Selected, SelectedVelocity;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Request
    {
        public double TargetHeight, Seconds;
        public byte Visible, Selected, ReducedMotion, Pad0, Pad1, Pad2, Pad3, Pad4;
    }

    // The shared native spring accepts an arbitrary Y target, used here as viewport height.
    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_animation_step_nav_hover_v2")]
    private static partial int Step(ref State state, in Request request, out byte settled);

    private readonly TranslateTransform _slide = new();
    private readonly ScaleTransform _scale = new(1, 1);
    private UIElement? _content;
    private State _state;
    private double _contentHeight, _targetHeight;
    private bool _measured, _running, _retarget, _instant;
    private AnimationFrameClock _clock;
    private TimeSpan _lastRenderingTime = TimeSpan.MinValue;
    internal double ContentHeight => _contentHeight;
    internal double TargetHeight => _targetHeight;
    internal double PresentedHeight => Math.Max(0, _state.Height);
    internal bool IsAnimating => _running;
    internal event Action? GeometryChanged;

    public bool IsExpanded
    {
        get => (bool)GetValue(IsExpandedProperty);
        set => SetValue(IsExpandedProperty, value);
    }

    public ElasticReveal()
    {
        ClipToBounds = true;
        Loaded += (_, _) =>
        {
            AnimationConfig.ReduceMotionChanged -= OnReduceMotionChanged;
            AnimationConfig.ReduceMotionChanged += OnReduceMotionChanged;
        };
        Unloaded += (_, _) =>
        {
            AnimationConfig.ReduceMotionChanged -= OnReduceMotionChanged;
            Settle();
        };
    }

    internal void SetExpanded(bool expanded, bool animate = true)
    {
        _instant = !animate;
        SetCurrentValue(IsExpandedProperty, expanded);
        if (_instant) Settle();
        _instant = false;
    }

    private static void ExpansionChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        var reveal = (ElasticReveal)sender;
        reveal._retarget = true;
        reveal.UpdateInput();
    }

    private void OnReduceMotionChanged()
    {
        if (Dispatcher.HasShutdownStarted) return;
        if (!Dispatcher.CheckAccess())
        {
            Dispatcher.BeginInvoke(new Action(OnReduceMotionChanged));
            return;
        }
        if (AnimationConfig.ReduceMotion) Settle();
    }

    internal void Settle()
    {
        Snap();
        InvalidateMeasure();
        GeometryChanged?.Invoke();
    }

    private void Snap()
    {
        Stop();
        _targetHeight = IsExpanded ? _contentHeight : 0;
        _state = new State { Height = _targetHeight, Opacity = IsExpanded ? 1 : 0 };
        _retarget = false;
        Apply();
    }

    protected override Size MeasureOverride(Size availableSize)
    {
        if (!ReferenceEquals(_content, Child))
        {
            _content = Child;
            if (_content != null)
            {
                _content.RenderTransformOrigin = new Point(0.5, 0);
                _content.RenderTransform = new TransformGroup { Children = { _scale, _slide } };
                UpdateInput();
            }
        }
        Child?.Measure(new Size(availableSize.Width, double.PositiveInfinity));
        var desired = Child?.DesiredSize ?? default;
        _contentHeight = desired.Height;
        double target = IsExpanded ? _contentHeight : 0;
        bool changed = Math.Abs(target - _targetHeight) > .01;
        _targetHeight = target;
        if (!_measured || _instant || !IsLoaded || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation)
        {
            _measured = true;
            Snap();
        }
        else if (_retarget)
        {
            _retarget = false;
            Start();
        }
        else if (changed && !_running)
        {
            // A nested reveal already animates its own height; follow it without a second spring lag.
            _state.Height = target;
            Apply();
        }
        if (changed) GeometryChanged?.Invoke();
        return new Size(desired.Width, Math.Max(0, _state.Height));
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        Child?.Arrange(new Rect(0, 0, finalSize.Width, _contentHeight));
        return finalSize;
    }

    private void UpdateInput()
    {
        if (Child == null) return;
        Child.IsHitTestVisible = IsExpanded;
        KeyboardNavigation.SetTabNavigation(Child, IsExpanded ? KeyboardNavigationMode.Continue : KeyboardNavigationMode.None);
    }

    private void Start()
    {
        if (_running) return;
        _running = true;
        _clock.Reset(Stopwatch.GetTimestamp());
        _lastRenderingTime = TimeSpan.MinValue;
        CompositionTarget.Rendering += Render;
    }

    private void Render(object? sender, EventArgs args)
    {
        if (args is RenderingEventArgs frame)
        {
            if (frame.RenderingTime == _lastRenderingTime) return;
            _lastRenderingTime = frame.RenderingTime;
        }
        if (!IsVisible || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation) { Settle(); return; }
        if (!_clock.TryAdvance(Stopwatch.GetTimestamp(), AnimationConfig.TargetFps, out double seconds)) return;
        var request = new Request { TargetHeight = _targetHeight, Seconds = seconds, Visible = IsExpanded ? (byte)1 : (byte)0 };
        try
        {
            if (Step(ref _state, in request, out byte settled) != 0) { Settle(); return; }
            Apply();
            InvalidateMeasure();
            if (settled != 0)
            {
                Stop();
                GeometryChanged?.Invoke();
            }
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException)
        {
            Settle();
        }
    }

    private void Apply()
    {
        double progress = Math.Clamp(_state.Opacity, 0, 1);
        _slide.Y = (1 - progress) * 7;
        _scale.ScaleX = _scale.ScaleY = .985 + .015 * progress;
        if (_content != null) _content.Opacity = progress;
    }

    private void Stop()
    {
        if (!_running) return;
        CompositionTarget.Rendering -= Render;
        _running = false;
    }
}
