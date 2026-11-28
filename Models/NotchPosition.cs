using System.Drawing;
using VNotch.Interop;

namespace VNotch.Models;

// The anchor is the top center of the notch, relative to the selected monitor.
public sealed record NotchPosition(double XFraction, double YFraction)
{
    internal static NotchPosition FromAnchor(Rectangle screen, Point anchor)
    {
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_notch_position_from_anchor_v2(anchor.X, screen.Left, screen.Width, out double xFrac),
            nameof(PlatformShellNative.vn_notch_position_from_anchor_v2));
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_notch_position_from_anchor_v2(anchor.Y, screen.Top, screen.Height, out double yFrac),
            nameof(PlatformShellNative.vn_notch_position_from_anchor_v2));
        return new NotchPosition(xFrac, yFrac);
    }

    internal unsafe Point Resolve(Rectangle screen, int notchWidth, int notchHeight)
    {
        var req = new PlatformShellNative.VnNotchPositionRequest
        {
            XFrac = XFraction,
            YFrac = YFraction,
            ScrX = screen.Left,
            ScrY = screen.Top,
            ScrW = screen.Width,
            ScrH = screen.Height,
            NotchW = notchWidth,
            NotchH = notchHeight
        };
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_notch_position_resolve(&req, out int x, out int y),
            nameof(PlatformShellNative.vn_notch_position_resolve));
        return new Point(x, y);
    }
}
