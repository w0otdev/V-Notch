using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Services;

namespace VNotch.Controls;

// Action templates opt in to the pill silhouette and soft overhead lighting.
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

    public static CornerRadius PillCornerRadius { get; } = new(9999);

    private static readonly Brush SurfaceLight = Freeze(new LinearGradientBrush(
        new GradientStopCollection
        {
            new(Color.FromArgb(12, 255, 255, 255), 0),
            new(Color.FromArgb(4, 255, 255, 255), 0.45),
            new(Color.FromArgb(8, 0, 0, 0), 1)
        }, new Point(0, 0), new Point(0, 1)));

    private static readonly Brush RimLight = Freeze(new LinearGradientBrush(
        new GradientStopCollection
        {
            new(Color.FromArgb(40, 255, 255, 255), 0),
            new(Color.FromArgb(18, 255, 255, 255), 0.35),
            new(Color.FromArgb(6, 255, 255, 255), 0.7),
            new(Color.FromArgb(2, 255, 255, 255), 1)
        }, new Point(0, 0), new Point(0, 1)));

    private Size _geometrySize;
    private Geometry? _outline;
    private Geometry? _rim;

    protected override void OnRender(DrawingContext dc)
    {
        if (!IsGlassEnabled)
        {
            base.OnRender(dc);
            return;
        }
        if (_outline == null || RenderSize != _geometrySize)
        {
            _geometrySize = RenderSize;
            _outline = GlassClipBuilder.CreateClip(RenderSize, PillCornerRadius);
            _rim = GlassClipBuilder.CreateRing(RenderSize, PillCornerRadius, new Thickness(1));
        }
        if (_outline == null) return;

        // Translucency preserves selection indicators drawn behind the surface.
        dc.DrawGeometry(UiPalette.ButtonSurfaceBrush, null, _outline);
        dc.DrawGeometry(Background, null, _outline);
        dc.DrawGeometry(SurfaceLight, null, _outline);
        dc.PushOpacity(RimOpacity);
        dc.DrawGeometry(RimLight, null, _rim);
        dc.Pop();
    }

    private static Brush Freeze(Brush brush)
    {
        brush.Freeze();
        return brush;
    }
}
