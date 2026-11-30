using System;
using VNotch.Interop;

namespace VNotch.Controllers;

internal static class GlassBoxBlur
{
    private const int HorizontalDirection = 0;
    private const int VerticalDirection = 1;

    internal static unsafe void Horizontal(IntPtr src, byte[] dst, int w, int h, int radius)
    {
        fixed (byte* destination = dst)
        {
            M12Native.BoxBlur((byte*)src, destination, w, h, radius, HorizontalDirection);
        }
    }

    internal static unsafe void Horizontal(byte[] src, byte[] dst, int w, int h, int radius)
    {
        fixed (byte* source = src, destination = dst)
        {
            M12Native.BoxBlur(source, destination, w, h, radius, HorizontalDirection);
        }
    }

    internal static unsafe void Vertical(byte[] src, byte[] dst, int w, int h, int radius)
    {
        fixed (byte* source = src, destination = dst)
        {
            M12Native.BoxBlur(source, destination, w, h, radius, VerticalDirection);
        }
    }
}
