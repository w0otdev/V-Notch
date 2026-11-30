using System;
using VNotch.Interop;

namespace VNotch.Controllers;

internal static class GlassBoxBlur
{
    internal static unsafe void Horizontal(IntPtr src, byte[] dst, int w, int radius, int y0, int y1)
    {
        fixed (byte* destination = dst)
        {
            M12Native.BoxBlurHorizontal((byte*)src, destination, w, radius, y0, y1);
        }
    }

    internal static unsafe void Horizontal(byte[] src, byte[] dst, int w, int radius, int y0, int y1)
    {
        fixed (byte* source = src, destination = dst)
        {
            M12Native.BoxBlurHorizontal(source, destination, w, radius, y0, y1);
        }
    }

    internal static unsafe void Vertical(byte[] src, byte[] dst, int w, int h, int radius, int x0, int x1)
    {
        fixed (byte* source = src, destination = dst)
        {
            M12Native.BoxBlurVertical(source, destination, w, h, radius, x0, x1);
        }
    }
}
