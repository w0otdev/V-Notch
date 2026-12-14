using System;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public partial class ElasticSlider : Slider
{
    private const double TrackEdgePad = 10.0;

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderOverscrollRequest
    {
        public double OverflowPx;
        public double UsableWidth;
        public byte ReducedMotion;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderOverscrollOut
    {
        public double ScaleX;
        public double ScaleY;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderMetricsRequest
    {
        public double Value;
        public double MinVal;
        public double MaxVal;
        public double TickFreq;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderMetricsOut
    {
        public double Fraction;
        public double EffectiveStep;
        public double SnappedValue;
        public int TickCount;
        private int _pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderLayoutRequest
    {
        public double Value;
        public double MinVal;
        public double MaxVal;
        public double Width;
        public double TrackEdgePad;
        public double IndicatorWidth;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderLayoutOut
    {
        public double TargetLeft;
        public double FillWidth;
    }

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_animation_compute_elastic_slider_overscroll_v2")]
    private static partial int NativeComputeElasticSliderOverscrollV2(
        in VnElasticSliderOverscrollRequest req,
        out VnElasticSliderOverscrollOut outScale);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_elastic_slider_compute_metrics_v2")]
    private static partial int NativeComputeElasticSliderMetricsV2(
        in VnElasticSliderMetricsRequest req,
        out VnElasticSliderMetricsOut outMetrics);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_elastic_slider_compute_indicator_layout_v2")]
    private static partial int NativeComputeElasticSliderIndicatorLayoutV2(
        in VnElasticSliderLayoutRequest req,
        out VnElasticSliderLayoutOut outLayout);

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderEvalRequest
    {
        public double MouseX;
        public double Width;
        public double TrackEdgePad;
        public double MinVal;
        public double MaxVal;
        public double TickFreq;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderEvalOut
    {
        public double DragOverflow;
        public double ClampedFraction;
        public double SnappedValue;
        public int OverscrollDir;
        private int _pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_elastic_slider_eval_mouse_v2")]
    private static partial int NativeEvalElasticSliderMouseV2(
        in VnElasticSliderEvalRequest req,
        out VnElasticSliderEvalOut outEval);

    public static readonly DependencyProperty LabelProperty =
        DependencyProperty.Register(nameof(Label), typeof(string), typeof(ElasticSlider),
            new PropertyMetadata(string.Empty, OnLabelChanged));

    public static readonly DependencyProperty DescriptionProperty =
        DependencyProperty.Register(nameof(Description), typeof(string), typeof(ElasticSlider),
            new PropertyMetadata(string.Empty, OnDescriptionChanged));

    public static readonly DependencyProperty UnitProperty =
        DependencyProperty.Register(nameof(Unit), typeof(string), typeof(ElasticSlider),
            new PropertyMetadata(string.Empty, OnUnitChanged));

    public static readonly DependencyProperty ValueFormatProperty =
        DependencyProperty.Register(nameof(ValueFormat), typeof(string), typeof(ElasticSlider),
            new PropertyMetadata(string.Empty, OnUnitChanged));

    public static readonly DependencyProperty FillToIndicatorProperty =
        DependencyProperty.Register(nameof(FillToIndicator), typeof(bool), typeof(ElasticSlider),
            new PropertyMetadata(false));

    public static readonly DependencyProperty IndicatorMinimumValueProperty =
        DependencyProperty.Register(nameof(IndicatorMinimumValue), typeof(double), typeof(ElasticSlider),
            new PropertyMetadata(double.NegativeInfinity, (d, _) => ((ElasticSlider)d).UpdateIndicatorVisibility()));

    public double IndicatorMinimumValue
    {
        get => (double)GetValue(IndicatorMinimumValueProperty);
        set => SetValue(IndicatorMinimumValueProperty, value);
    }

    public bool FillToIndicator
    {
        get => (bool)GetValue(FillToIndicatorProperty);
        set => SetValue(FillToIndicatorProperty, value);
    }

    public string ValueFormat
    {
        get => (string)GetValue(ValueFormatProperty);
        set => SetValue(ValueFormatProperty, value);
    }

    public string Label
    {
        get => (string)GetValue(LabelProperty);
        set => SetValue(LabelProperty, value);
    }

    public string Description
    {
        get => (string)GetValue(DescriptionProperty);
        set => SetValue(DescriptionProperty, value);
    }

    public string Unit
    {
        get => (string)GetValue(UnitProperty);
        set => SetValue(UnitProperty, value);
    }

    private static void OnLabelChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is ElasticSlider s)
        {
            AutomationProperties.SetName(s, s.Label);
            s.UpdateLabelText();
        }
    }

    private static void OnDescriptionChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is ElasticSlider s)
        {
            AutomationProperties.SetHelpText(s, s.Description);
            s.UpdateDescriptionText();
        }
    }

    private static void OnUnitChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is ElasticSlider s) s.UpdateValueText();
    }

    private static readonly SolidColorBrush MajorTickBrush = CreateFrozenBrush(52);
    private static readonly SolidColorBrush MinorTickBrush = CreateFrozenBrush(24);
    private static readonly SolidColorBrush ActiveMajorTickBrush = CreateFrozenBrush(115);
    private static readonly SolidColorBrush ActiveMinorTickBrush = CreateFrozenBrush(60);
    private static readonly CubicEase SmoothOutEase = CreateFrozenCubicEase();

    private static SolidColorBrush CreateFrozenBrush(byte alpha)
    {
        var brush = new SolidColorBrush(Color.FromArgb(alpha, 255, 255, 255));
        brush.Freeze();
        return brush;
    }

    private static CubicEase CreateFrozenCubicEase()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        ease.Freeze();
        return ease;
    }

    private Border? _rootBorder;
    private Border? _fillBorder;
    private Border? _hoverOverlay;
    private Canvas? _tickCanvas;
    private Rectangle? _indicator;
    private TextBlock? _labelText;
    private TextBlock? _descText;
    private TextBlock? _valueText;
    private ScaleTransform? _rootScale;
    private ScaleTransform? _indicatorScale;
    private bool _indicatorVisible = true;
    private bool _isDragging;
    private double _dragOverflow;
    private double _lastAnimatedValue = double.NaN;
    private double EffectiveTrackEdgePad => Math.Max(TrackEdgePad, (_indicator?.Width ?? 0) / 2);

    public override void OnApplyTemplate()
    {
        base.OnApplyTemplate();

        if (_rootBorder != null)
        {
            _rootBorder.SizeChanged -= OnRootBorderSizeChanged;
            _rootBorder.MouseEnter -= OnRootBorderMouseEnter;
            _rootBorder.MouseLeave -= OnRootBorderMouseLeave;
        }

        _rootBorder = Template?.FindName("PART_Root", this) as Border;
        _fillBorder = Template?.FindName("PART_Fill", this) as Border;
        _hoverOverlay = Template?.FindName("PART_HoverOverlay", this) as Border;
        _tickCanvas = Template?.FindName("PART_Ticks", this) as Canvas;
        _indicator = Template?.FindName("PART_Indicator", this) as Rectangle;
        _labelText = Template?.FindName("PART_Label", this) as TextBlock;
        _descText = Template?.FindName("PART_Description", this) as TextBlock;
        _valueText = Template?.FindName("PART_Value", this) as TextBlock;

        if (_rootBorder != null)
        {
            _rootScale = new ScaleTransform(1, 1);
            _rootBorder.RenderTransform = _rootScale;
            if (!_isDragging) _rootBorder.RenderTransformOrigin = new Point(0.5, 0.5);
            _rootBorder.SizeChanged += OnRootBorderSizeChanged;
            _rootBorder.MouseEnter += OnRootBorderMouseEnter;
            _rootBorder.MouseLeave += OnRootBorderMouseLeave;
        }

        if (_indicator != null)
        {
            _indicatorScale = new ScaleTransform(1, 1);
            _indicator.RenderTransform = _indicatorScale;
            _indicator.RenderTransformOrigin = new Point(0.5, 0.5);
        }

        SetFillImmediate();
        UpdateLabelText();
        UpdateDescriptionText();
        UpdateValueText();
        DrawTicks();
        UpdateIndicatorPosition(immediate: true);
        UpdateIndicatorVisibility(immediate: true);
    }

    private void UpdateIndicatorVisibility(bool immediate = false)
    {
        if (_indicator == null || _indicatorScale == null) return;
        bool visible = Value >= IndicatorMinimumValue;
        if (!immediate && visible == _indicatorVisible) return;
        _indicatorVisible = visible;
        if (immediate)
        {
            _indicator.BeginAnimation(OpacityProperty, null);
            _indicator.Opacity = visible ? 1 : 0;
            _indicatorScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            _indicatorScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            _indicatorScale.ScaleX = _indicatorScale.ScaleY = visible ? 1 : .6;
            return;
        }

        AnimateElementOpacity(_indicator, visible ? 1 : 0, 160);
        UpdateInteractiveStateVisuals();
    }

    private void OnRootBorderSizeChanged(object sender, SizeChangedEventArgs e)
    {
        SetFillImmediate();
        DrawTicks();
        UpdateIndicatorPosition(immediate: true);
    }

    private void OnRootBorderMouseEnter(object sender, MouseEventArgs e)
    {
        UpdateInteractiveStateVisuals();
    }

    private void OnRootBorderMouseLeave(object sender, MouseEventArgs e)
    {
        UpdateInteractiveStateVisuals();
    }

    private void UpdateInteractiveStateVisuals()
    {
        bool enabled = IsEnabled;
        bool hovered = enabled && (_rootBorder?.IsMouseOver == true || IsMouseOver);
        bool dragging = enabled && _isDragging;
        double targetOverlayOpacity = dragging ? 1.0 : (hovered ? 0.65 : 0.0);
        AnimateElementOpacity(_hoverOverlay, targetOverlayOpacity, hovered || dragging ? 160 : 220);

        double indScaleX = !_indicatorVisible ? .6 : dragging ? 1.18 : (hovered ? 1.08 : 1.0);
        double indScaleY = !_indicatorVisible ? .6 : dragging ? 1.16 : (hovered ? 1.08 : 1.0);
        AnimateScaleTransform(_indicatorScale, indScaleX, indScaleY, 160);
    }

    protected override void OnPropertyChanged(DependencyPropertyChangedEventArgs e)
    {
        base.OnPropertyChanged(e);
        if (e.Property != IsEnabledProperty || IsEnabled) return;

        bool wasDragging = _isDragging;
        _isDragging = false;
        if (IsMouseCaptured) ReleaseMouseCapture();
        if (wasDragging && Math.Abs(_dragOverflow) > 0.5)
            AnimateRubberBandRelease();
        _dragOverflow = 0;
        UpdateInteractiveStateVisuals();
    }

    private static void AnimateElementOpacity(UIElement? element, double targetOpacity, int durationMs)
    {
        if (element == null) return;
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            element.BeginAnimation(OpacityProperty, null);
            element.Opacity = targetOpacity;
            return;
        }

        var anim = new DoubleAnimation(targetOpacity, TimeSpan.FromMilliseconds(durationMs))
        {
            EasingFunction = SmoothOutEase
        };
        Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
        element.BeginAnimation(OpacityProperty, anim, HandoffBehavior.SnapshotAndReplace);
    }

    private static void AnimateScaleTransform(ScaleTransform? transform, double targetX, double targetY, int durationMs)
    {
        if (transform == null) return;
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            transform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            transform.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            transform.ScaleX = targetX;
            transform.ScaleY = targetY;
            return;
        }

        var dur = TimeSpan.FromMilliseconds(durationMs);
        var ax = new DoubleAnimation(targetX, dur) { EasingFunction = SmoothOutEase };
        var ay = new DoubleAnimation(targetY, dur) { EasingFunction = SmoothOutEase };
        Timeline.SetDesiredFrameRate(ax, AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(ay, AnimationConfig.TargetFps);
        transform.BeginAnimation(ScaleTransform.ScaleXProperty, ax, HandoffBehavior.SnapshotAndReplace);
        transform.BeginAnimation(ScaleTransform.ScaleYProperty, ay, HandoffBehavior.SnapshotAndReplace);
    }

    protected override void OnValueChanged(double oldValue, double newValue)
    {
        base.OnValueChanged(oldValue, newValue);

        if (Maximum > Minimum && !_isDragging)
        {
            double snapped = SnapValue(newValue);
            if (Math.Abs(snapped - newValue) > 0.001)
            {
                Value = snapped;
                return;
            }
        }

        UpdateValueText();
        UpdateTickBrushes();
        UpdateIndicatorVisibility();
        bool hasPrevious = !double.IsNaN(_lastAnimatedValue) && Math.Abs(oldValue - newValue) > 0.001;
        UpdateIndicatorPosition(immediate: !hasPrevious);

        if (hasPrevious)
            AnimateFillSmooth();
        else
            SetFillImmediate();

        _lastAnimatedValue = newValue;
    }

    protected override void OnMinimumChanged(double oldMinimum, double newMinimum)
    {
        base.OnMinimumChanged(oldMinimum, newMinimum);
        SetFillImmediate();
        DrawTicks();
        UpdateIndicatorPosition(immediate: true);
    }

    protected override void OnMaximumChanged(double oldMaximum, double newMaximum)
    {
        base.OnMaximumChanged(oldMaximum, newMaximum);
        SetFillImmediate();
        DrawTicks();
        UpdateIndicatorPosition(immediate: true);
    }

    private bool TryComputeMetrics(double value, out VnElasticSliderMetricsOut metrics)
    {
        var req = new VnElasticSliderMetricsRequest
        {
            Value = value,
            MinVal = Minimum,
            MaxVal = Maximum,
            TickFreq = TickFrequency
        };
        return NativeComputeElasticSliderMetricsV2(in req, out metrics) == 0;
    }

    private double GetNormalizedFraction() =>
        TryComputeMetrics(Value, out var metrics) ? metrics.Fraction : 0.0;

    private void DrawTicks()
    {
        if (_tickCanvas == null || _rootBorder == null) return;
        _tickCanvas.Children.Clear();

        double width = _rootBorder.ActualWidth;
        double height = _rootBorder.ActualHeight;
        if (width <= 0 || height <= 0) return;
        if (Maximum <= Minimum) return;

        double usableWidth = width - EffectiveTrackEdgePad * 2.0;
        if (usableWidth <= 0) return;

        if (!TryComputeMetrics(Value, out var metrics))
            return;
        double currentFraction = metrics.Fraction;
        int maxTicksByWidth = Math.Clamp((int)(usableWidth / 8.0), 10, 40);
        int totalTicks = Math.Min(metrics.TickCount, maxTicksByWidth);
        if (totalTicks <= 0) return;

        for (int i = 0; i <= totalTicks; i++)
        {
            double fraction = (double)i / totalTicks;
            double x = EffectiveTrackEdgePad + fraction * usableWidth;

            bool isMajor = (i % 5 == 0);
            bool isActive = fraction <= currentFraction + 0.001;

            double tickHeight = isMajor ? 14 : 8;
            double tickWidth = isMajor ? 1.8 : 1.1;

            var tick = new Rectangle
            {
                Width = tickWidth,
                Height = tickHeight,
                RadiusX = tickWidth / 2,
                RadiusY = tickWidth / 2,
                Fill = isMajor
                    ? (isActive ? ActiveMajorTickBrush : MajorTickBrush)
                    : (isActive ? ActiveMinorTickBrush : MinorTickBrush),
                Tag = fraction,
                SnapsToDevicePixels = true
            };

            Canvas.SetLeft(tick, x - tickWidth / 2);
            Canvas.SetTop(tick, (height - tickHeight) / 2);
            _tickCanvas.Children.Add(tick);
        }
    }

    private void UpdateTickBrushes()
    {
        if (_tickCanvas == null || _tickCanvas.Children.Count == 0) return;
        double currentFraction = GetNormalizedFraction();
        int count = _tickCanvas.Children.Count;
        for (int i = 0; i < count; i++)
        {
            if (_tickCanvas.Children[i] is not Rectangle tick || tick.Tag is not double fraction)
                continue;
            bool isMajor = (i % 5 == 0);
            bool isActive = fraction <= currentFraction + 0.001;
            var brush = isMajor
                ? (isActive ? ActiveMajorTickBrush : MajorTickBrush)
                : (isActive ? ActiveMinorTickBrush : MinorTickBrush);
            if (!ReferenceEquals(tick.Fill, brush))
                tick.Fill = brush;
        }
    }

    private bool TryComputeIndicatorLayout(double width, double indicatorWidth, out VnElasticSliderLayoutOut layout)
    {
        var req = new VnElasticSliderLayoutRequest
        {
            Value = Value,
            MinVal = Minimum,
            MaxVal = Maximum,
            Width = width,
            TrackEdgePad = EffectiveTrackEdgePad,
            IndicatorWidth = indicatorWidth
        };
        return NativeComputeElasticSliderIndicatorLayoutV2(in req, out layout) == 0;
    }

    private void UpdateIndicatorPosition(bool immediate = false)
    {
        if (_indicator == null || _rootBorder == null) return;

        double width = _rootBorder.ActualWidth;
        double height = _rootBorder.ActualHeight;
        if (width <= 0 || height <= 0) return;
        if (Maximum <= Minimum) return;

        double usableWidth = width - EffectiveTrackEdgePad * 2.0;
        if (usableWidth <= 0) return;

        if (!TryComputeIndicatorLayout(width, _indicator.Width, out var layout))
            return;
        double targetLeft = layout.TargetLeft;
        double currentLeft = Canvas.GetLeft(_indicator);

        Canvas.SetTop(_indicator, (height - _indicator.Height) / 2);

        if (immediate || _isDragging || double.IsNaN(currentLeft) || double.IsInfinity(currentLeft) || AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            _indicator.BeginAnimation(Canvas.LeftProperty, null);
            Canvas.SetLeft(_indicator, targetLeft);
            return;
        }

        const int durMs = 170;
        var anim = new DoubleAnimation(targetLeft, TimeSpan.FromMilliseconds(durMs))
        {
            EasingFunction = SmoothOutEase,
            FillBehavior = FillBehavior.Stop
        };
        Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
        _indicator.BeginAnimation(Canvas.LeftProperty, anim, HandoffBehavior.SnapshotAndReplace);
        Canvas.SetLeft(_indicator, targetLeft);
    }

    private double ComputeTargetFillWidth(double width) =>
        TryComputeIndicatorLayout(width, _indicator?.Width ?? 0.0, out var layout)
            ? FillToIndicator
                ? Math.Clamp(layout.TargetLeft + (_indicator?.Width ?? 0) / 2, 0, width)
                : layout.FillWidth
            : 0.0;

    private void SetFillImmediate()
    {
        if (_fillBorder == null || _rootBorder == null) return;
        if (Maximum <= Minimum) return;

        double width = _rootBorder.ActualWidth;
        if (width <= 0)
        {
            Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Loaded, () =>
            {
                if (_fillBorder == null || _rootBorder == null || Maximum <= Minimum) return;
                double w = _rootBorder.ActualWidth;
                if (w > 0)
                {
                    _fillBorder.BeginAnimation(WidthProperty, null);
                    _fillBorder.Width = ComputeTargetFillWidth(w);
                    _lastAnimatedValue = Value;
                    UpdateTickBrushes();
                    UpdateIndicatorPosition(immediate: true);
                }
            });
            return;
        }

        _fillBorder.BeginAnimation(WidthProperty, null);
        _fillBorder.Width = ComputeTargetFillWidth(width);
        _lastAnimatedValue = Value;
    }

    private void AnimateFillSmooth()
    {
        if (_fillBorder == null || _rootBorder == null) return;
        if (Maximum <= Minimum) return;

        double width = _rootBorder.ActualWidth;
        if (width <= 0) return;

        double targetWidth = ComputeTargetFillWidth(width);
        double currentWidth = !double.IsNaN(_fillBorder.Width) && _fillBorder.ActualWidth <= 0
            ? _fillBorder.Width
            : _fillBorder.ActualWidth;

        if (_isDragging || double.IsNaN(currentWidth) || double.IsInfinity(currentWidth) || AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            _fillBorder.BeginAnimation(WidthProperty, null);
            _fillBorder.Width = targetWidth;
            return;
        }

        const int durMs = 170;
        var anim = new DoubleAnimation(targetWidth, TimeSpan.FromMilliseconds(durMs))
        {
            EasingFunction = SmoothOutEase,
            FillBehavior = FillBehavior.Stop
        };
        Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
        _fillBorder.BeginAnimation(WidthProperty, anim, HandoffBehavior.SnapshotAndReplace);
        _fillBorder.Width = targetWidth;
    }

    private void UpdateLabelText()
    {
        if (_labelText == null) return;
        _labelText.Text = Label;
    }

    private void UpdateDescriptionText()
    {
        if (_descText == null) return;
        _descText.Text = Description;
        _descText.Visibility = string.IsNullOrEmpty(Description)
            ? Visibility.Collapsed
            : Visibility.Visible;
    }

    private void UpdateValueText()
    {
        if (_valueText == null) return;
        string unit = Unit;
        int val = (int)Value;
        if (val == 0 && unit == " fps")
            _valueText.Text = Loc.Get("settings.fps.auto");
        else
            _valueText.Text = (string.IsNullOrEmpty(ValueFormat) ? val.ToString() : Value.ToString(ValueFormat)) + unit;
    }

    protected override void OnPreviewMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        if (!IsEnabled) return;
        base.OnPreviewMouseLeftButtonDown(e);

        if (_rootBorder != null)
        {
            var pos = e.GetPosition(_rootBorder);
            if (pos.Y < -4 || pos.Y > _rootBorder.ActualHeight + 4)
                return;
        }

        _isDragging = true;
        _dragOverflow = 0;
        CaptureMouse();
        Focus();
        UpdateInteractiveStateVisuals();

        SetValueFromMouse(e);
        e.Handled = true;
    }

    protected override void OnPreviewMouseMove(MouseEventArgs e)
    {
        if (!IsEnabled) return;
        base.OnPreviewMouseMove(e);
        if (!_isDragging) return;
        SetValueFromMouse(e);
    }

    protected override void OnPreviewMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        base.OnPreviewMouseLeftButtonUp(e);
        if (!_isDragging) return;

        _isDragging = false;
        ReleaseMouseCapture();
        UpdateInteractiveStateVisuals();

        if (Math.Abs(_dragOverflow) > 0.5)
            AnimateRubberBandRelease();
    }

    protected override void OnLostMouseCapture(MouseEventArgs e)
    {
        base.OnLostMouseCapture(e);
        if (!_isDragging) return;

        _isDragging = false;
        UpdateInteractiveStateVisuals();
        if (Math.Abs(_dragOverflow) > 0.5)
            AnimateRubberBandRelease();
    }

    private static (double ScaleX, double ScaleY) ComputeOverscrollScale(double overflowPx, double usableWidth)
    {
        bool reduced = AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation;
        var req = new VnElasticSliderOverscrollRequest
        {
            OverflowPx = overflowPx,
            UsableWidth = usableWidth,
            ReducedMotion = reduced ? (byte)1 : (byte)0
        };
        return NativeComputeElasticSliderOverscrollV2(in req, out var scale) == 0
            ? (scale.ScaleX, scale.ScaleY)
            : (1.0, 1.0);
    }

    private unsafe void SetValueFromMouse(MouseEventArgs e)
    {
        if (_rootBorder == null) return;

        var pos = e.GetPosition(_rootBorder);
        double width = _rootBorder.ActualWidth;
        if (width <= 0) return;

        double usableWidth = width - EffectiveTrackEdgePad * 2.0;
        if (usableWidth <= 0) return;

        var req = new VnElasticSliderEvalRequest
        {
            MouseX = pos.X,
            Width = width,
            TrackEdgePad = EffectiveTrackEdgePad,
            MinVal = Minimum,
            MaxVal = Maximum,
            TickFreq = TickFrequency
        };
        if (NativeEvalElasticSliderMouseV2(in req, out var eval) != 0)
        {
            return;
        }
        double dragOverflow = eval.DragOverflow;
        double clampedFraction = eval.ClampedFraction;
        double snappedValue = eval.SnappedValue;
        int overscrollDir = eval.OverscrollDir;

        if (overscrollDir < 0)
        {
            _dragOverflow = dragOverflow;
            var (sx, sy) = ComputeOverscrollScale(_dragOverflow, usableWidth);
            AnimateScaleImmediate(sx, sy, stretchFromLeft: false);
        }
        else if (overscrollDir > 0)
        {
            _dragOverflow = dragOverflow;
            var (sx, sy) = ComputeOverscrollScale(_dragOverflow, usableWidth);
            AnimateScaleImmediate(sx, sy, stretchFromLeft: true);
        }
        else
        {
            _dragOverflow = 0;
            if (_rootScale != null)
            {
                _rootScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                _rootScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
                _rootScale.ScaleX = 1.0;
                _rootScale.ScaleY = 1.0;
            }
            if (_rootBorder != null && !_isDragging)
                _rootBorder.RenderTransformOrigin = new Point(0.5, 0.5);
        }

        Value = Math.Max(Minimum, Math.Min(Maximum, snappedValue));
    }

    private double GetEffectiveTickStep() =>
        TryComputeMetrics(Value, out var metrics) ? metrics.EffectiveStep : 1.0;

    private double SnapValue(double value) =>
        TryComputeMetrics(value, out var metrics) ? metrics.SnappedValue : value;

    private void AnimateScaleImmediate(double scaleX, double scaleY, bool stretchFromLeft)
    {
        if (_rootScale == null || _rootBorder == null) return;
        _rootBorder.RenderTransformOrigin = stretchFromLeft
            ? new Point(0, 0.5)
            : new Point(1, 0.5);

        _rootScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        _rootScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        _rootScale.ScaleX = scaleX;
        _rootScale.ScaleY = scaleY;
    }

    private void AnimateRubberBandRelease()
    {
        if (_rootScale == null || _rootBorder == null) return;
        var dur = TimeSpan.FromMilliseconds(260);
        var ax = new DoubleAnimation(1.0, dur) { EasingFunction = AnimationPrimitives._easeThumbSpring };
        var ay = new DoubleAnimation(1.0, dur) { EasingFunction = AnimationPrimitives._easeThumbSpring };
        Timeline.SetDesiredFrameRate(ax, AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(ay, AnimationConfig.TargetFps);
        ax.Completed += (_, _) =>
        {
            if (!_isDragging) _rootBorder.RenderTransformOrigin = new Point(0.5, 0.5);
        };
        _rootScale.BeginAnimation(ScaleTransform.ScaleXProperty, ax);
        _rootScale.BeginAnimation(ScaleTransform.ScaleYProperty, ay);
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        if (!IsEnabled) return;
        double step = IsSnapToTickEnabled ? GetEffectiveTickStep() : Math.Max(GetEffectiveTickStep(), SmallChange);

        bool handled = false;
        switch (e.Key)
        {
            case Key.Left:
                Value = Math.Clamp(Value + (FlowDirection == FlowDirection.RightToLeft ? step : -step), Minimum, Maximum);
                handled = true;
                break;
            case Key.Down:
                Value = Math.Max(Minimum, Value - step);
                handled = true;
                break;
            case Key.Right:
                Value = Math.Clamp(Value + (FlowDirection == FlowDirection.RightToLeft ? -step : step), Minimum, Maximum);
                handled = true;
                break;
            case Key.Up:
                Value = Math.Min(Maximum, Value + step);
                handled = true;
                break;
            case Key.PageDown:
                Value = Math.Max(Minimum, Value - step * 5);
                handled = true;
                break;
            case Key.PageUp:
                Value = Math.Min(Maximum, Value + step * 5);
                handled = true;
                break;
            case Key.Home:
                Value = Minimum;
                handled = true;
                break;
            case Key.End:
                Value = Maximum;
                handled = true;
                break;
        }

        if (handled)
        {
            e.Handled = true;
            return;
        }
        base.OnPreviewKeyDown(e);
    }
}
