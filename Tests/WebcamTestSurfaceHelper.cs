using System;
using System.Runtime.InteropServices;
using VNotch.Controllers;
using VNotch.Interop;
using Vortice.Direct3D9;

namespace VNotch.Tests;

internal static class WebcamTestSurfaceHelper
{
    private const int AlphaModeIgnore = 2;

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
                    var req = new M13Native.VnWebcamPlaneCopyRequest
                    {
                        Src = pSrc,
                        Desc = new M13Native.VnWebcamPlaneDesc
                        {
                            Width = width,
                            Height = height,
                            StartIndex = 0,
                            Stride = checked(width * 4),
                            BufferCapacity = (uint)pixels.Length,
                        },
                        SrcCap = (uint)pixels.Length,
                        Format = M13Native.PixelFormatBgra8,
                        AlphaMode = AlphaModeIgnore,
                        Dst = (byte*)locked.DataPointer,
                        DstPitch = locked.Pitch,
                        Reserved = 0,
                    };
                    NativeResult.RequireSuccess(
                        M13Native.ValidateAndCopyPlane(in req),
                        nameof(M13Native.ValidateAndCopyPlane));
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
