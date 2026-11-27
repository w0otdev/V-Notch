using System.Runtime.InteropServices;
using VNotch.Interop;

namespace VNotch.Controls;

public enum ThinkingOrbState { Working, Composing, Solving, Searching, Shaping, Listening }

/// <summary>Thin interop facade for projected 3D orb dot frames.</summary>
internal static partial class ThinkingOrbGeometry
{
    [StructLayout(LayoutKind.Sequential)]
    internal readonly record struct Dot(double X, double Y, double Z, double Radius, double Ink, double Alpha);

    internal const int Capacity = 208;

    [StructLayout(LayoutKind.Sequential)]
    private struct VnOrbFrameRequest
    {
        internal uint State;
        internal uint Pad0;
        internal double Size;
        internal double Seconds;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_write_frame(
        in VnOrbFrameRequest req,
        Span<Dot> outDots,
        int dotCap,
        out int outCount);

    internal static int WriteFrame(Dot[] dots, ThinkingOrbState state, double size, double seconds)
    {
        uint kind = state switch
        {
            ThinkingOrbState.Working => 0,
            ThinkingOrbState.Composing => 1,
            ThinkingOrbState.Solving => 2,
            ThinkingOrbState.Searching => 3,
            ThinkingOrbState.Shaping => 4,
            ThinkingOrbState.Listening => 5,
            _ => throw new ArgumentOutOfRangeException(nameof(state))
        };
        return WriteNativeFrame(dots, kind, size, seconds);
    }

    internal static int WriteNativeFrame(Dot[] dots, uint kind, double size, double seconds)
    {
        ArgumentNullException.ThrowIfNull(dots);
        var req = new VnOrbFrameRequest { State = kind, Size = size, Seconds = seconds };
        NativeResult.RequireSuccess(
            vn_orb_write_frame(in req, dots, dots.Length, out int count),
            nameof(vn_orb_write_frame));
        return count;
    }
}
