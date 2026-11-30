using System.Diagnostics;
using System.Windows.Threading;
using VNotch.Interop;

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

    internal nint Surface9PtrForTest
    {
        get
        {
            lock (_surfaceSync)
            {
                return _disposed || _failed ? 0 : _surface9Ptr;
            }
        }
    }

    internal bool MarkWebcamFrameReadyForTest(int token)
    {
        bool schedule;
        lock (_surfaceSync)
        {
            if (!_acceptingFrames || token != _sessionGeneration || _disposed)
            {
                return true;
            }

            if (_failed || _surface9Ptr == 0 || _pendingWebcamCapture is not null)
            {
                return false;
            }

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
}
