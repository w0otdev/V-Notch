using System.Buffers;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Windows.Threading;
using VNotch.Interop;
using Vortice.Direct3D9;
using Windows.Graphics.Imaging;

namespace VNotch.Controllers;

internal sealed partial class D3DImageFramePresenter
{
    private readonly bool _webcam;
    private WebcamCaptureController? _pendingWebcamCapture;

    internal int SessionGeneration => _sessionGeneration;

    internal int SurfaceWidth => _surfaceWidth;

    internal int SurfaceHeight => _surfaceHeight;

    internal event Action<int, int>? WebcamResizeRequested;

    internal event Action<int, int, int>? WebcamFallbackRequested;

    internal bool FitsWebcam(int width, int height, int token) =>
        width == _surfaceWidth && height == _surfaceHeight && token == _sessionGeneration;

    internal void RequestWebcamAcquire(WebcamCaptureController capture, int token)
    {
        ArgumentNullException.ThrowIfNull(capture);
        bool schedule;
        lock (_surfaceSync)
        {
            if (!_acceptingFrames || token != _sessionGeneration || _disposed || _failed)
            {
                return;
            }

            _pendingWebcamCapture = capture;
            _frameWidth = _surfaceWidth;
            _frameHeight = _surfaceHeight;
            _pendingFrame = true;
            _pendingForcePresent = true;
            _lastUploadTicks = Stopwatch.GetTimestamp();
            schedule = !_presentQueued;
            _presentQueued = true;
        }

        RequestRenderingHook();
        if (schedule)
        {
            SchedulePresent();
        }
    }

    internal bool UploadWebcam(SoftwareBitmap bitmap, int token)
    {
        ArgumentNullException.ThrowIfNull(bitmap);
        try
        {
            bool schedule;
            lock (_surfaceSync)
            {
                if (!_acceptingFrames || token != _sessionGeneration || _disposed)
                {
                    return true;
                }

                if (_failed || _surface9Ptr == 0 || bitmap.PixelWidth != _surfaceWidth || bitmap.PixelHeight != _surfaceHeight)
                {
                    return false;
                }

                if (_pendingWebcamCapture is not null)
                {
                    return true;
                }

                CopySoftwareBitmapToRenderSurface(bitmap);
                _hasGpuBackBuffer = true;
                _frameWidth = _surfaceWidth;
                _frameHeight = _surfaceHeight;
                _pendingFrame = true;
                _lastUploadTicks = Stopwatch.GetTimestamp();
                schedule = !_presentQueued;
                _presentQueued = true;
            }

            RequestRenderingHook();
            if (schedule)
            {
                SchedulePresent();
            }

            return true;
        }
        catch (Exception ex)
        {
            ReportFailure(ex);
            return false;
        }
    }

    private bool TakeReadyWebcamSurface()
    {
        if (_pendingWebcamCapture is not { } capture)
        {
            _hasGpuBackBuffer = true;
            return true;
        }

        M13Native.VnWebcamFramePod frame = capture.AcquirePresenterFrame(_presenterHandle!);
        if (frame.Kind == M13Native.FrameKindPending)
        {
            ScheduleRetry();
            return false;
        }

        _pendingWebcamCapture = null;
        if (frame.Kind == M13Native.FrameKindNone)
        {
            _pendingFrame = false;
            return false;
        }

        if (frame.Kind == M13Native.FrameKindFallback)
        {
            return HandleWebcamFallback(frame.Width, frame.Height, frame.LastHresult);
        }

        return HandleReadyWebcamFrame(frame);
    }

    private bool HandleReadyWebcamFrame(in M13Native.VnWebcamFramePod frame)
    {
        if (frame.Width > 0 && frame.Height > 0 && (frame.Width != _surfaceWidth || frame.Height != _surfaceHeight))
        {
            int w = frame.Width;
            int h = frame.Height;
            if (frame.Kind == M13Native.FrameKindGpuReady)
            {
                _hasGpuBackBuffer = true;
                _dispatcher.BeginInvoke(DispatcherPriority.Background, () => WebcamResizeRequested?.Invoke(w, h));
                return true;
            }

            _pendingFrame = false;
            _dispatcher.BeginInvoke(DispatcherPriority.Send, () => WebcamResizeRequested?.Invoke(w, h));
            return false;
        }

        _hasGpuBackBuffer = true;
        return true;
    }

    private bool HandleWebcamFallback(int width, int height, int hresult)
    {
        _pendingFrame = false;
        _dispatcher.BeginInvoke(DispatcherPriority.Send, () => WebcamFallbackRequested?.Invoke(width, height, hresult));
        return false;
    }

    private void ResetWebcamPendingState() => _pendingWebcamCapture = null;

    private unsafe void CopySoftwareBitmapToRenderSurface(SoftwareBitmap bitmap)
    {
        SoftwareBitmap? converted = null;
        SoftwareBitmap active = PrepareSupportedBitmap(bitmap, ref converted);
        try
        {
            var (format, stride, byteCount) = DescribeBitmapLayout(active);
            byte[] rented = ArrayPool<byte>.Shared.Rent(byteCount);
            try
            {
                active.CopyToBuffer(rented.AsBuffer(0, byteCount));
                WritePixelsToSurface(rented, byteCount, format, (int)active.BitmapAlphaMode, stride);
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
        finally
        {
            converted?.Dispose();
        }
    }

    private unsafe void WritePixelsToSurface(byte[] src, int byteCount, uint format, int alphaMode, int stride)
    {
        IDirect3DSurface9? surface = null;
        Marshal.AddRef(_surface9Ptr);
        try
        {
            surface = new IDirect3DSurface9(_surface9Ptr);
            var locked = surface.LockRect(LockFlags.None);
            try
            {
                fixed (byte* pSrc = src)
                {
                    var req = new M13Native.VnWebcamPlaneCopyRequest
                    {
                        Src = pSrc,
                        Desc = new M13Native.VnWebcamPlaneDesc
                        {
                            Width = _surfaceWidth,
                            Height = _surfaceHeight,
                            StartIndex = 0,
                            Stride = stride,
                            BufferCapacity = (uint)byteCount,
                        },
                        SrcCap = (uint)byteCount,
                        Format = format,
                        AlphaMode = alphaMode,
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
                _ = Marshal.Release(_surface9Ptr);
            }
        }
    }

    private static SoftwareBitmap PrepareSupportedBitmap(SoftwareBitmap bitmap, ref SoftwareBitmap? converted)
    {
        if (IsDirectCopyFormat(bitmap.BitmapPixelFormat, bitmap.PixelWidth, bitmap.PixelHeight))
        {
            return bitmap;
        }

        converted = SoftwareBitmap.Convert(bitmap, BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied);
        return converted;
    }

    private static bool IsDirectCopyFormat(BitmapPixelFormat format, int width, int height) =>
        format switch
        {
            BitmapPixelFormat.Bgra8 => true,
            BitmapPixelFormat.Rgba8 => true,
            BitmapPixelFormat.Gray8 => true,
            BitmapPixelFormat.Nv12 => (width & 1) == 0 && (height & 1) == 0,
            BitmapPixelFormat.Yuy2 => (width & 1) == 0,
            _ => false,
        };

    private static (uint Format, int Stride, int ByteCount) DescribeBitmapLayout(SoftwareBitmap bitmap)
    {
        int w = bitmap.PixelWidth;
        int h = bitmap.PixelHeight;
        int pixels = checked(w * h);
        return bitmap.BitmapPixelFormat switch
        {
            BitmapPixelFormat.Bgra8 => (M13Native.PixelFormatBgra8, checked(w * 4), checked(pixels * 4)),
            BitmapPixelFormat.Rgba8 => (M13Native.PixelFormatRgba8, checked(w * 4), checked(pixels * 4)),
            BitmapPixelFormat.Gray8 => (M13Native.PixelFormatGray8, w, pixels),
            BitmapPixelFormat.Nv12 => (M13Native.PixelFormatNv12, w, checked(pixels + pixels / 2)),
            BitmapPixelFormat.Yuy2 => (M13Native.PixelFormatYuy2, checked(w * 2), checked(pixels * 2)),
            _ => throw new NotSupportedException($"Unsupported bitmap format: {bitmap.BitmapPixelFormat}"),
        };
    }
}
