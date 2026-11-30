using System;
using VNotch.Interop;

namespace VNotch.Services;

internal static class GlassDisplayCadence
{
    internal static int? GetRefreshRate(IntPtr hwnd) =>
        M12Native.GetDisplayRefreshRate(hwnd);
}
