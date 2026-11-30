using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading;
using Microsoft.Win32.SafeHandles;
using VNotch.Interop;

namespace VNotch.Controllers;

internal sealed partial class D3DImageFramePresenter
{
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct GpuFrame
    {
        public int X, Y, Width, Height;
        public float Blur;
        public int Refract;
        public fixed float Lens[128];

        public void Set(int register, double value)
        {
            float scalar = (float)value;
            Lens[register * 4] = float.IsFinite(scalar) ? scalar : 0;
        }

        public readonly float Get(int register)
        {
            fixed (float* lens = Lens)
                return lens[register * 4];
        }

        // Second component of a register; only the native D3D11 shader reads it.
        public void SetY(int register, double value)
        {
            float scalar = (float)value;
            Lens[register * 4 + 1] = float.IsFinite(scalar) ? scalar : 0;
        }

        public readonly float GetY(int register)
        {
            fixed (float* lens = Lens)
                return lens[register * 4 + 1];
        }

        public readonly bool LensEquals(in GpuFrame other)
        {
            fixed (float* a = Lens, b = other.Lens)
                return new ReadOnlySpan<byte>(a, 128 * sizeof(float)).SequenceEqual(new ReadOnlySpan<byte>(b, 128 * sizeof(float)));
        }

        public readonly bool FrameEquals(in GpuFrame other) =>
            X == other.X && Y == other.Y && Width == other.Width && Height == other.Height &&
            Blur == other.Blur && (Refract & 1) == (other.Refract & 1) && LensEquals(in other);
    }

    private GlassPresenterSafeHandle? _presenterHandle;
    private nint _surface9Ptr;
    private nint _attachedSurfacePtr;
    private bool _hasGpuBackBuffer;
    private GpuFrame _pendingGpuFrame;
    internal GpuFrame? PresentedGpuFrame { get; private set; }
    private double _appliedCaptureIntervalMs;
    private string _lastCaptureRoute = "waiting";
    private string _renderAdapterName = "waiting";
    private ulong _pendingCaptureCountDelta;

    internal GlassPresenterSafeHandle? PresenterHandle => _presenterHandle;
    internal double LastGpuRenderMs { get; private set; }
    internal double LastGpuWaitMs { get; private set; }
    internal double SubmittedGpuRenderMs { get; private set; }
    internal double SubmittedGpuWaitMs { get; private set; }
    internal long GpuCaptureRequests { get; private set; }
    internal long GpuRenderSkips { get; private set; }
    internal long GpuCompletionRetries { get; private set; }
    internal long GpuWorkerTimeouts { get; private set; }

    // The worker waits outside the surface lock. Stop and UI handoff can wake
    // it through interrupt even while the underlying window stays static.
    internal bool TryWaitForBackdrop(SafeWaitHandle interrupt, int timeoutMs, out bool arrived)
    {
        arrived = false;
        return _presenterHandle is { IsInvalid: false, IsClosed: false } handle
            && handle.TryWaitBackdrop(interrupt, (uint)Math.Max(0, timeoutMs), out arrived);
    }

    internal ulong GpuConsumerRetries
    {
        get
        {
            lock (_surfaceSync)
            {
                if (_presenterHandle is not { IsInvalid: false, IsClosed: false } handle) return 0;
                var diag = handle.GetDiagnostics();
                _pendingCaptureCountDelta += diag.CaptureFramesDelta;
                return diag.ConsumerStalls;
            }
        }
    }

    internal ulong TakeCaptureCount()
    {
        lock (_surfaceSync)
        {
            if (_presenterHandle is not { IsInvalid: false, IsClosed: false } handle) return 0;
            var diag = handle.GetDiagnostics();
            ulong total = _pendingCaptureCountDelta + diag.CaptureFramesDelta;
            _pendingCaptureCountDelta = 0;
            return total;
        }
    }

    internal string CaptureStatus
    {
        get
        {
            lock (_surfaceSync)
            {
                if (_presenterHandle is not { IsInvalid: false, IsClosed: false } handle)
                {
                    return $"renderGpu={_renderAdapterName} route={_lastCaptureRoute} backend=waiting " +
                        "capture=0x00000001 borderless=0x00000001 fence=0x00000001 consumer-stalls=0";
                }

                var diag = handle.GetDiagnostics();
                _pendingCaptureCountDelta += diag.CaptureFramesDelta;
                string backendName = diag.CaptureBackend switch { 1 => "DXGI", 2 => "WGC", _ => "waiting" };
                return $"renderGpu={_renderAdapterName} route={_lastCaptureRoute} backend={backendName} " +
                    $"capture=0x{diag.CaptureHresult:X8} borderless=0x{diag.BorderlessHresult:X8} " +
                    $"fence=0x{diag.FenceHresult:X8} consumer-stalls={diag.ConsumerStalls}";
            }
        }
    }

    private void CreateGpuResources()
    {
        lock (_surfaceSync)
        {
            if (_presenterHandle is { IsInvalid: false, IsClosed: false } && _surface9Ptr != 0)
            {
                _lastDirtyWidth = _surfaceWidth;
                _lastDirtyHeight = _surfaceHeight;
                return;
            }

            CreateDesktopPresenterLocked();
        }
    }

    private void CreateDesktopPresenterLocked()
    {
        var handle = GlassPresenterSafeHandle.Create(
            _hwnd,
            _surfaceWidth,
            _surfaceHeight,
            _ultimateGpuMode,
            isWebcam: false,
            out nint surface9Ptr,
            out string adapterName);
        _presenterHandle = handle;
        _surface9Ptr = surface9Ptr;
        _attachedSurfacePtr = 0;
        _renderAdapterName = adapterName;
        _lastDirtyWidth = _surfaceWidth;
        _lastDirtyHeight = _surfaceHeight;
    }

    internal bool CaptureGpuFrame(in GpuFrame frame, LiquidGlassController.GpuGeometry tag, int generation, out bool submitted,
        IntPtr pixels = default, int stride = 0, int length = 0, bool exactWindows = false)
    {
        submitted = false;
        if (_disposed || _failed) return false;
        try
        {
            EnsureResources();
            bool schedule;
            lock (_surfaceSync)
            {
                if (_disposed || !_acceptingFrames || generation != _sessionGeneration ||
                    _presenterHandle is not { IsInvalid: false, IsClosed: false } handle)
                {
                    return true;
                }

                // Preserve the pending pixels and their geometry until WPF consumes them.
                if (_pendingFrame) return true;
                double intervalMs = Volatile.Read(ref _frameIntervalMs);
                if (intervalMs != _appliedCaptureIntervalMs)
                {
                    handle.SetInterval(intervalMs);
                    _appliedCaptureIntervalMs = intervalMs;
                }

                long renderStarted = Stopwatch.GetTimestamp();
                GpuCaptureRequests++;
                _lastCaptureRoute = exactWindows ? "windows" : pixels == IntPtr.Zero ? "desktop" : "pixels";
                ref readonly M12Native.VnGpuFrame nativeFrame =
                    ref Unsafe.As<GpuFrame, M12Native.VnGpuFrame>(ref Unsafe.AsRef(in frame));
                int hr = exactWindows
                    ? handle.RenderWindows(in nativeFrame)
                    : pixels == IntPtr.Zero
                        ? handle.RenderDesktop(in nativeFrame)
                        : handle.RenderPixels(in nativeFrame, pixels, length, stride);
                long renderEnded = Stopwatch.GetTimestamp();
                LastGpuRenderMs = (renderEnded - renderStarted) * 1000.0 / Stopwatch.Frequency;
                switch (GlassGpuResultPolicy.Classify(exactWindows, hr))
                {
                    case GlassGpuRenderOutcome.UseBackdropFallback: return false;
                    case GlassGpuRenderOutcome.KeepPrevious: GpuRenderSkips++; return true;
                    case GlassGpuRenderOutcome.Fail: Marshal.ThrowExceptionForHR(hr); break;
                }

                // Wait briefly on the capture worker, so the first UI dispatch
                // normally receives a completed texture. Never wait on the UI.
                int waitResult = handle.WaitReady(4);
                Marshal.ThrowExceptionForHR(waitResult);
                if (waitResult != 0) GpuWorkerTimeouts++;
                LastGpuWaitMs = (Stopwatch.GetTimestamp() - renderEnded) * 1000.0 / Stopwatch.Frequency;
                _frameWidth = frame.Width;
                _frameHeight = frame.Height;
                _uploadTag = tag;
                _pendingGpuFrame = frame;
                _lastUploadTicks = renderStarted;
                _pendingFrame = true;
                _pendingForcePresent = true;
                submitted = true;
                schedule = !_presentQueued;
                _presentQueued = true;
            }
            RequestRenderingHook();
            if (schedule) SchedulePresent();
            return true;
        }
        catch (Exception ex) { ReportFailure(ex); return false; }
    }

    // Called only while D3DImage is writable. Native code copies the completed
    // frame into this persistent back buffer and fences its shared source.
    private bool TakeReadyGpuSurface()
    {
        int hr = _presenterHandle!.PresentReady();
        Marshal.ThrowExceptionForHR(hr);
        if (hr != 0) { GpuCompletionRetries++; ScheduleRetry(); return false; }
        _hasGpuBackBuffer = true;
        return true;
    }
}
