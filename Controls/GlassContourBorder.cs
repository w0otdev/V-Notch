using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Services;

namespace VNotch.Controls;

// Border's layout and brush API, with the same contour as the glass shader and
// material clip. Circular Border rendering otherwise leaves a second arc inside
// squircle corners, especially in the dark readability overlay.
public sealed class GlassContourBorder : Border
{
    public static readonly DependencyProperty PowerFactorProperty = DependencyProperty.RegisterAttached(
        nameof(PowerFactor), typeof(double), typeof(GlassContourBorder),
        new FrameworkPropertyMetadata(3d, FrameworkPropertyMetadataOptions.Inherits |
            FrameworkPropertyMetadataOptions.AffectsRender));

    public double PowerFactor
    {
        get => (double)GetValue(PowerFactorProperty);
        set => SetValue(PowerFactorProperty, value);
    }

    private Size _geometrySize;
    private CornerRadius _geometryRadius;
    private Thickness _geometryThickness;
    private double _geometryPower = double.NaN;
    private Geometry? _outline;
    private Geometry? _rim;

    // Border builds its own rounded outlines during arrange. Our renderer
    // already builds both contours and an empty layer has no child to place.
    protected override Size ArrangeOverride(Size finalSize) =>
        Child == null ? finalSize : base.ArrangeOverride(finalSize);

    protected override void OnRender(DrawingContext dc)
    {
        UpdateGeometry();
        if (_outline == null) return;
        if (Background != null) dc.DrawGeometry(Background, null, _outline);
        if (BorderBrush != null && _rim != null) dc.DrawGeometry(BorderBrush, null, _rim);
    }

    private void UpdateGeometry()
    {
        var size = RenderSize;
        var radius = CornerRadius;
        var thickness = BorderThickness;
        double power = double.IsFinite(PowerFactor) ? Math.Max(1.05, PowerFactor) : 2;
        if (_outline != null && size == _geometrySize && radius == _geometryRadius &&
            thickness == _geometryThickness && power == _geometryPower) return;

        _geometrySize = size;
        _geometryRadius = radius;
        _geometryThickness = thickness;
        _geometryPower = power;
        _outline = GlassClipBuilder.CreateClip(size, radius, power);
        _rim = null;
        if (_outline == null || thickness == new Thickness(0)) return;
        _rim = GlassClipBuilder.CreateRing(size, radius, thickness, power) ?? _outline;
    }
}
