using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Services;

namespace VNotch.Controls;

// The shell's coincident layers can draw and hit-test the same frozen outline.
// WPF Border otherwise builds inner and outer paths per layer at each resize.
internal sealed class NotchLayerBorder : Border
{
    private StreamGeometry? _outline;

    protected override Size ArrangeOverride(Size finalSize)
    {
        var radius = CornerRadius;
        _outline = null;
        if (BorderThickness == default && Padding == default &&
            radius.TopLeft == 0 && radius.TopRight == 0 &&
            radius.BottomLeft == radius.BottomRight && radius.BottomLeft > 0 &&
            radius.BottomLeft <= Math.Min(finalSize.Width, finalSize.Height) / 2)
        {
            _outline = GlassClipBuilder.CreateClip(finalSize, radius);
        }

        // Uniform corners, oversized radii and inset children follow WPF's
        // native radius fitting and layout rules.
        if (_outline == null) return base.ArrangeOverride(finalSize);
        Child?.Arrange(new Rect(finalSize));
        return finalSize;
    }

    protected override void OnRender(DrawingContext dc)
    {
        if (_outline == null)
            base.OnRender(dc);
        else if (Background != null)
            dc.DrawGeometry(Background, null, _outline);
    }
}
