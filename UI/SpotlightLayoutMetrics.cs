using System.Windows;
using VNotch.Interop;

namespace VNotch.Services.Spotlight;

internal static class SpotlightLayoutMetrics
{
    internal static double ResolveMeasureWidth(double actualWidth, double configuredWidth) =>
        M09Native.ResolveMeasureWidth(actualWidth, configuredWidth);

    internal static Size CalculateEntranceSize(
        double measureWidth,
        double desiredHeight,
        double actualHeight,
        Thickness margin)
    {
        (double width, double height) = M09Native.CalculateEntranceSize(
            measureWidth,
            desiredHeight,
            actualHeight,
            margin.Left,
            margin.Top,
            margin.Right,
            margin.Bottom);
        return new Size(width, height);
    }
}
