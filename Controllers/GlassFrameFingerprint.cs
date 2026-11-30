using System;
using VNotch.Interop;

namespace VNotch.Controllers;

internal static class GlassFrameFingerprint
{
    internal static ulong Compute(IntPtr pixels, int width, int height) =>
        M12Native.ComputeFrameFingerprint(pixels, width, height);
}
