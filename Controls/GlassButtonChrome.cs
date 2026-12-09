using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Services;

namespace VNotch.Controls;

// Paint inside the existing bounds so adding the glass edge never moves content.
public class GlassButtonChrome : Border
{
    private static readonly Brush RimLight = Freeze(new LinearGradientBrush(
        new GradientStopCollection
        {
            new(Color.FromArgb(184, 255, 255, 255), 0),
            new(Color.FromArgb(112, 255, 255, 255), 0.18),
            new(Color.FromArgb(40, 255, 255, 255), 0.46),
            new(Color.FromArgb(18, 255, 255, 255), 0.60),
            new(Color.FromArgb(92, 255, 255, 255), 0.86),
            new(Color.FromArgb(136, 255, 255, 255), 1)
        }, new Point(0, 0), new Point(1, 1)));

    private static readonly Brush RimDepth = Freeze(new LinearGradientBrush(
        Color.FromArgb(8, 0, 0, 0), Color.FromArgb(48, 0, 0, 0), 90));
    private static readonly Brush SurfaceSheen = Freeze(new LinearGradientBrush(
        new GradientStopCollection
        {
            new(Color.FromArgb(16, 255, 255, 255), 0),
            new(Colors.Transparent, 0.48),
            new(Color.FromArgb(5, 255, 255, 255), 1)
        }, new Point(0, 0), new Point(0, 1)));

    private Size _geometrySize;
    private CornerRadius _geometryRadius;
    private Geometry? _outline;
    private Geometry? _rim;
    private Geometry? _depth;

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        if (_outline == null || RenderSize != _geometrySize || CornerRadius != _geometryRadius)
        {
            _geometrySize = RenderSize;
            _geometryRadius = CornerRadius;
            _outline = GlassClipBuilder.CreateClip(RenderSize, CornerRadius);
            _rim = GlassClipBuilder.CreateRing(RenderSize, CornerRadius, new Thickness(1));
            _depth = GlassClipBuilder.CreateRing(RenderSize, CornerRadius, new Thickness(2));
        }
        if (_outline == null) return;

        dc.PushOpacity(IsEnabled ? (IsMouseOver || IsKeyboardFocusWithin ? 1 : 0.8) : 0.3);
        dc.DrawGeometry(SurfaceSheen, null, _outline);
        dc.DrawGeometry(RimDepth, null, _depth);
        dc.DrawGeometry(RimLight, null, _rim);
        dc.Pop();
    }

    protected override void OnPropertyChanged(DependencyPropertyChangedEventArgs e)
    {
        base.OnPropertyChanged(e);
        if (e.Property == IsMouseOverProperty || e.Property == IsKeyboardFocusWithinProperty ||
            e.Property == IsEnabledProperty)
            InvalidateVisual();
    }

    private static Brush Freeze(Brush brush)
    {
        brush.Freeze();
        return brush;
    }
}
