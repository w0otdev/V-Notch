using System.Windows;
using System.Windows.Media;
using VNotch.Interop;

namespace VNotch.Services;

internal static class GlassClipBuilder
{
    // The shell, hover glow and material host request the same silhouette in
    // one layout pass. Share the frozen resource without retaining old frames.
    [ThreadStatic] private static StreamGeometry? _lastClip;
    [ThreadStatic] private static Size _lastClipSize;
    [ThreadStatic] private static CornerRadius _lastClipRadius;
    [ThreadStatic] private static double _lastClipPower;
    [ThreadStatic] private static StreamGeometry? _lastRing;
    [ThreadStatic] private static Size _lastRingSize;
    [ThreadStatic] private static CornerRadius _lastRingRadius;
    [ThreadStatic] private static Thickness _lastRingThickness;
    [ThreadStatic] private static double _lastRingPower;
    private const int CornerSegments = 64;

    public static unsafe StreamGeometry? CreateClip(Size size, CornerRadius radius, double powerFactor = 2)
    {
        double w = size.Width;
        double h = size.Height;
        if (!double.IsFinite(w) || !double.IsFinite(h) || w <= 0 || h <= 0) return null;
        double power = double.IsFinite(powerFactor) ? Math.Max(1.05, powerFactor) : 2;
        if (_lastClip != null && size == _lastClipSize && radius == _lastClipRadius && Math.Abs(power - _lastClipPower) < 1e-6)
            return _lastClip;

        bool useSquircle = Math.Abs(power - 2) >= 0.01;
        Span<double> powCos = useSquircle ? stackalloc double[CornerSegments] : Span<double>.Empty;
        Span<double> powSin = useSquircle ? stackalloc double[CornerSegments] : Span<double>.Empty;
        if (useSquircle)
        {
            fixed (double* cosPtr = powCos, sinPtr = powSin)
            {
                M12Native.ComputeSquircleLut(power, CornerSegments, cosPtr, sinPtr);
            }
        }

        var geometry = new StreamGeometry();
        using (var context = geometry.Open())
        {
            WriteContour(context, w, h, 0, 0, radius, power, powCos, powSin);
        }
        geometry.Freeze();
        _lastClipSize = size;
        _lastClipRadius = radius;
        _lastClipPower = power;
        _lastClip = geometry;
        return geometry;
    }

    public static unsafe StreamGeometry? CreateRing(Size size, CornerRadius radius, Thickness thickness, double powerFactor = 2)
    {
        double w = size.Width;
        double h = size.Height;
        if (!double.IsFinite(w) || !double.IsFinite(h) || w <= 0 || h <= 0) return null;
        double power = double.IsFinite(powerFactor) ? Math.Max(1.05, powerFactor) : 2;
        if (_lastRing != null && size == _lastRingSize && radius == _lastRingRadius &&
            thickness == _lastRingThickness && Math.Abs(power - _lastRingPower) < 1e-6)
            return _lastRing;

        double innerWidth = w - thickness.Left - thickness.Right;
        double innerHeight = h - thickness.Top - thickness.Bottom;
        if (innerWidth <= 0 || innerHeight <= 0)
            return CreateClip(size, radius, power);

        double limit = Math.Min(w, h) / 2;
        static double Inset(double r, double maxR, double x, double y) => Math.Max(0, Math.Min(r, maxR) - (x + y) / 2);
        var innerRadius = new CornerRadius(
            Inset(radius.TopLeft, limit, thickness.Left, thickness.Top),
            Inset(radius.TopRight, limit, thickness.Right, thickness.Top),
            Inset(radius.BottomRight, limit, thickness.Right, thickness.Bottom),
            Inset(radius.BottomLeft, limit, thickness.Left, thickness.Bottom));

        bool useSquircle = Math.Abs(power - 2) >= 0.01;
        Span<double> powCos = useSquircle ? stackalloc double[CornerSegments] : Span<double>.Empty;
        Span<double> powSin = useSquircle ? stackalloc double[CornerSegments] : Span<double>.Empty;
        if (useSquircle)
        {
            fixed (double* cosPtr = powCos, sinPtr = powSin)
            {
                M12Native.ComputeSquircleLut(power, CornerSegments, cosPtr, sinPtr);
            }
        }

        var geometry = new StreamGeometry { FillRule = FillRule.EvenOdd };
        using (var context = geometry.Open())
        {
            WriteContour(context, w, h, 0, 0, radius, power, powCos, powSin);
            WriteContour(context, innerWidth, innerHeight, thickness.Left, thickness.Top, innerRadius, power, powCos, powSin);
        }
        geometry.Freeze();
        _lastRingSize = size;
        _lastRingRadius = radius;
        _lastRingThickness = thickness;
        _lastRingPower = power;
        _lastRing = geometry;
        return geometry;
    }

    private static void WriteContour(
        StreamGeometryContext context,
        double w,
        double h,
        double ox,
        double oy,
        CornerRadius radius,
        double power,
        ReadOnlySpan<double> powCos,
        ReadOnlySpan<double> powSin)
    {
        // Keep the notch silhouette inside its bounds during animated resizing.
        double maxRadius = Math.Min(w, h) / 2;
        double topLeft = ClampRadius(radius.TopLeft, maxRadius);
        double topRight = ClampRadius(radius.TopRight, maxRadius);
        double bottomRight = ClampRadius(radius.BottomRight, maxRadius);
        double bottomLeft = ClampRadius(radius.BottomLeft, maxRadius);

        context.BeginFigure(new Point(ox + topLeft, oy), true, true);
        context.LineTo(new Point(ox + w - topRight, oy), false, false);
        AddCorner(context, new Point(ox + w, oy + topRight), new Point(ox + w - topRight, oy + topRight), 0, topRight, power, powCos, powSin);
        context.LineTo(new Point(ox + w, oy + h - bottomRight), false, false);
        AddCorner(context, new Point(ox + w - bottomRight, oy + h), new Point(ox + w - bottomRight, oy + h - bottomRight), 1, bottomRight, power, powCos, powSin);
        context.LineTo(new Point(ox + bottomLeft, oy + h), false, false);
        AddCorner(context, new Point(ox, oy + h - bottomLeft), new Point(ox + bottomLeft, oy + h - bottomLeft), 2, bottomLeft, power, powCos, powSin);
        context.LineTo(new Point(ox, oy + topLeft), false, false);
        AddCorner(context, new Point(ox + topLeft, oy), new Point(ox + topLeft, oy + topLeft), 3, topLeft, power, powCos, powSin);
    }

    private static double ClampRadius(double radius, double maxRadius) =>
        double.IsNaN(radius) ? 0 : Math.Clamp(radius, 0, maxRadius);

    private static void AddCorner(
        StreamGeometryContext context,
        Point end,
        Point center,
        int quadrant,
        double radius,
        double power,
        ReadOnlySpan<double> powCos,
        ReadOnlySpan<double> powSin)
    {
        if (radius > 0 && Math.Abs(power - 2) < 0.01)
            context.ArcTo(end, new Size(radius, radius), 0, false, SweepDirection.Clockwise, false, false);
        else if (radius > 0)
        {
            // Match the shader's |x/r|^n + |y/r|^n = 1 boundary using the Rust-computed unit quadrant curve.
            for (int i = 1; i < CornerSegments; i++)
            {
                double c = powCos[i];
                double s = powSin[i];
                double dx, dy;
                switch (quadrant)
                {
                    case 0: // Top-Right: startAngle = -PI/2 -> cos(t - PI/2) = sin(t), sin(t - PI/2) = -cos(t)
                        dx = s; dy = -c; break;
                    case 1: // Bottom-Right: startAngle = 0 -> cos(t), sin(t)
                        dx = c; dy = s; break;
                    case 2: // Bottom-Left: startAngle = PI/2 -> cos(t + PI/2) = -sin(t), sin(t + PI/2) = cos(t)
                        dx = -s; dy = c; break;
                    default: // Top-Left: startAngle = PI -> cos(t + PI) = -cos(t), sin(t + PI) = -sin(t)
                        dx = -c; dy = -s; break;
                }
                context.LineTo(new Point(center.X + radius * dx, center.Y + radius * dy), false, false);
            }
            context.LineTo(end, false, false);
        }
        else
            context.LineTo(end, false, false);
    }
}
