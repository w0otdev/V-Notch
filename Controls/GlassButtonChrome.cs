using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Services;

namespace VNotch.Controls;

// Action buttons opt in; the rim blends with their fill without changing layout.
public class GlassButtonChrome : Border
{
    public static readonly DependencyProperty IsGlassEnabledProperty = DependencyProperty.RegisterAttached(
        nameof(IsGlassEnabled), typeof(bool), typeof(GlassButtonChrome),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.Inherits |
            FrameworkPropertyMetadataOptions.AffectsRender));

    public static bool GetIsGlassEnabled(DependencyObject element) => (bool)element.GetValue(IsGlassEnabledProperty);
    public static void SetIsGlassEnabled(DependencyObject element, bool value) => element.SetValue(IsGlassEnabledProperty, value);

    public bool IsGlassEnabled
    {
        get => GetIsGlassEnabled(this);
        set => SetIsGlassEnabled(this, value);
    }

    public static readonly DependencyProperty RimOpacityProperty = DependencyProperty.Register(
        nameof(RimOpacity), typeof(double), typeof(GlassButtonChrome),
        new FrameworkPropertyMetadata(1d, FrameworkPropertyMetadataOptions.AffectsRender),
        value => value is double opacity && double.IsFinite(opacity) && opacity >= 0 && opacity <= 1);

    public double RimOpacity
    {
        get => (double)GetValue(RimOpacityProperty);
        set => SetValue(RimOpacityProperty, value);
    }

    private static readonly Brush RimLight = Freeze(new LinearGradientBrush(
        new GradientStopCollection
        {
            new(Color.FromArgb(128, 255, 255, 255), 0),
            new(Color.FromArgb(88, 255, 255, 255), 0.18),
            new(Color.FromArgb(32, 255, 255, 255), 0.55),
            new(Color.FromArgb(72, 255, 255, 255), 1)
        }, new Point(0, 0), new Point(1, 1)));

    private Size _geometrySize;
    private CornerRadius _geometryRadius;
    private Geometry? _outline;
    private Geometry? _rim;

    protected override void OnRender(DrawingContext dc)
    {
        if (!IsGlassEnabled)
        {
            base.OnRender(dc);
            return;
        }
        if (_outline == null || RenderSize != _geometrySize || CornerRadius != _geometryRadius)
        {
            _geometrySize = RenderSize;
            _geometryRadius = CornerRadius;
            _outline = GlassClipBuilder.CreateClip(RenderSize, CornerRadius);
            _rim = GlassClipBuilder.CreateRing(RenderSize, CornerRadius, new Thickness(1.25));
        }
        if (_outline == null) return;

        // Translucent light over the fill keeps the edge in the button's own hue.
        dc.DrawGeometry(Background, null, _outline);
        // Accent fills need more edge light; dark and translucent surfaces stay quiet.
        double fillIntensity = Background is SolidColorBrush fill
            ? Math.Max(fill.Color.R, Math.Max(fill.Color.G, fill.Color.B)) / 255.0 *
                (fill.Color.A / 255.0) * fill.Opacity
            : 0;
        dc.PushOpacity((0.35 + 0.65 * fillIntensity) * RimOpacity);
        dc.DrawGeometry(RimLight, null, _rim);
        dc.Pop();
    }

    private static Brush Freeze(Brush brush)
    {
        brush.Freeze();
        return brush;
    }
}
