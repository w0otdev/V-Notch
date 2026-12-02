using System;
using System.Runtime.InteropServices;
using VNotch.Controllers;
using VNotch.Interop;
using Vortice.Direct3D9;

namespace VNotch.Tests;

internal static class WebcamTestSurfaceHelper
{
    internal static unsafe bool UploadBgra8(
        D3DImageFramePresenter presenter,
        byte[] pixels,
        int width,
        int height,
        int token)
    {
        ArgumentNullException.ThrowIfNull(presenter);
        ArgumentNullException.ThrowIfNull(pixels);
        if (width != presenter.SurfaceWidth || height != presenter.SurfaceHeight)
        {
            return false;
        }

        nint surfacePtr = presenter.Surface9PtrForTest;
        if (surfacePtr == 0)
        {
            return false;
        }

        WriteBgra8ToSurface(surfacePtr, pixels, width, height);
        return presenter.MarkWebcamFrameReadyForTest(token);
    }

    private static unsafe void WriteBgra8ToSurface(nint surfacePtr, byte[] pixels, int width, int height)
    {
        IDirect3DSurface9? surface = null;
        Marshal.AddRef(surfacePtr);
        try
        {
            surface = new IDirect3DSurface9(surfacePtr);
            var locked = surface.LockRect(LockFlags.None);
            try
            {
                fixed (byte* pSrc = pixels)
                {
                    int rowBytes = checked(width * 4);
                    byte* dst = (byte*)locked.DataPointer;
                    for (int y = 0; y < height; y++)
                    {
                        Buffer.MemoryCopy(
                            pSrc + (y * rowBytes),
                            dst + (y * locked.Pitch),
                            locked.Pitch,
                            rowBytes);
                    }
                }
            }
            finally
            {
                surface.UnlockRect();
            }
        }
        finally
        {
            if (surface is not null)
            {
                surface.Dispose();
            }
            else
            {
                _ = Marshal.Release(surfacePtr);
            }
        }
    }
}
