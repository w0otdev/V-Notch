using System;
using System.Diagnostics;
using System.Threading;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;
using Vortice.Direct3D9;

namespace VNotch.Controllers;

internal sealed partial class D3DImageFramePresenter : IDisposable
{
    private readonly Dispatcher _dispatcher;
    private readonly IntPtr _hwnd;
    private readonly object _surfaceSync = new();
    private readonly ID3DFrameTarget _image;

    private IDirect3D9Ex? _direct3D;
    private IDirect3DDevice9Ex? _device;
    private IDirect3DSurface9? _uploadSurface;
    private IDirect3DSurface9? _renderSurface;
    // Keep D3DImage surface separate from _renderSurface during resize uploads
    // so WPF draws the last complete frame until replacement is ready.
    private IDirect3DSurface9? _attachedSurface;
    private bool _hasWebcamBackBuffer;
    private readonly int _surfaceWidth;
    private readonly int _surfaceHeight;
    private int _frameWidth;
    private int _frameHeight;
    // Track recently presented frame bounds to avoid full envelope dirtying
    // while ensuring shrinking frames properly refresh previously covered areas.
    private int _lastDirtyWidth;
    private int _lastDirtyHeight;
    private bool _pendingFrame;
    internal void SetPendingFrameForTest(bool pending) => Volatile.Write(ref _pendingFrame, pending);
    internal bool HasPendingFrame => Volatile.Read(ref _pendingFrame);
    private bool _presentQueued;
    private int _retryScheduled;
    private readonly DispatcherTimer _retryTimer;
    private readonly Action _presentAction;
    private long _submittedFrames;
    private double _lastQueueMs;
    internal long ImageBusyRetries { get; private set; }
    internal double LastQueueMs => Volatile.Read(ref _lastQueueMs);
    private long _queueTicks;
    private long _lastUploadTicks;
    private long _lastSubmitTicks;
    private double _frameIntervalMs = 1000.0 / 60.0;
    private bool _pendingForcePresent;
    private readonly bool _ultimateGpuMode;

    internal void SetFrameIntervalMs(double intervalMs)
    {
        if (double.IsFinite(intervalMs) && intervalMs > 0.0)
        {
            Volatile.Write(ref _frameIntervalMs, intervalMs);
            // Completion polling is latency, not frame pacing. A fixed 16.7ms
            // retry held high-FPS frames until the next 60Hz timer tick.
            var retryInterval = TimeSpan.FromMilliseconds(Math.Clamp(intervalMs * 0.25, 1, 4));
            void UpdateRetryInterval() { if (!_disposed && _retryTimer.Interval != retryInterval) _retryTimer.Interval = retryInterval; }
            if (_dispatcher.CheckAccess()) UpdateRetryInterval();
            else if (!_dispatcher.HasShutdownStarted) _dispatcher.BeginInvoke(DispatcherPriority.Background, (Action)UpdateRetryInterval);
        }
    }

    internal (long Frames, double MeanQueueMs) TakeStatistics()
    {
        long frames = Interlocked.Exchange(ref _submittedFrames, 0);
        long ticks = Interlocked.Exchange(ref _queueTicks, 0);
        return (frames,
            frames == 0 ? 0 : ticks * 1000.0 / Stopwatch.Frequency / frames);
    }
    private volatile bool _disposed;
    private bool _failed;
    private int _sessionGeneration;
    private bool _acceptingFrames;

    private LiquidGlassController.GpuGeometry _uploadTag;
    private LiquidGlassController.GpuGeometry _presentedTag;

    public ImageSource ImageSource => _image.ImageSource;

    public event Action<LiquidGlassController.GpuGeometry>? FramePresented;
    public event Action<Exception>? Failed;
    public event Action? RefreshRequested;

    public D3DImageFramePresenter(
        Dispatcher dispatcher,
        IntPtr windowHandle,
        int surfaceWidth,
        int surfaceHeight,
        ID3DFrameTarget? frameTarget = null,
        bool ultimateGpuMode = false,
        bool webcam = false)
    {
        _image = frameTarget ?? new D3DFrameTarget();
        _dispatcher = dispatcher ?? throw new ArgumentNullException(nameof(dispatcher));
        if (!_dispatcher.CheckAccess())
            throw new InvalidOperationException("The D3DImage presenter must be created on its UI dispatcher.");
        if (windowHandle == IntPtr.Zero)
            throw new ArgumentException("A valid window handle is required.", nameof(windowHandle));
        if (surfaceWidth <= 0)
            throw new ArgumentOutOfRangeException(nameof(surfaceWidth));
        if (surfaceHeight <= 0)
            throw new ArgumentOutOfRangeException(nameof(surfaceHeight));

        _hwnd = windowHandle;
        _surfaceWidth = surfaceWidth;
        _surfaceHeight = surfaceHeight;
        _ultimateGpuMode = ultimateGpuMode;
        _webcam = webcam;
        _presentAction = PresentPendingFrame;
        // CompositionTarget.Rendering already retries at the display cadence.
        // This fallback yields to input and allows one frame interval between attempts.
        _retryTimer = new DispatcherTimer(DispatcherPriority.Background, _dispatcher)
        {
            Interval = TimeSpan.FromSeconds(1.0 / 60)
        };
        _retryTimer.Tick += OnRetryTick;

        try
        {
            CreateDevice();
        }
        catch
        {
            _retryTimer.Stop();
            _retryTimer.Tick -= OnRetryTick;
            _direct3D?.Dispose();
            _direct3D = null;
            throw;
        }

        _image.IsFrontBufferAvailableChanged += OnFrontBufferAvailableChanged;
        // State-driven: CompositionTarget.Rendering is hooked only while a frame is pending
        // (see RequestRenderingHook), so an idle presenter adds zero per-vsync UI ticks.
    }

    private void CreateDevice()
    {
        if (!_webcam)
        {
            CreateDesktopPresenterLocked();
            return;
        }

        // WPF D3DImage accepts IDirect3DSurface9 back buffers, even on current Windows.
        _direct3D = D3D9.Direct3DCreate9Ex();
        var present = new PresentParameters
        {
            BackBufferWidth = 1,
            BackBufferHeight = 1,
            BackBufferFormat = Format.Unknown,
            BackBufferCount = 1,
            MultiSampleType = MultisampleType.None,
            SwapEffect = SwapEffect.Discard,
            DeviceWindowHandle = _hwnd,
            Windowed = true,
            EnableAutoDepthStencil = false,
            PresentationInterval = PresentInterval.Immediate
        };

        uint preferredAdapter = _ultimateGpuMode ? SelectBestHardwareAdapter(_direct3D) : 0u;
        const CreateFlags deviceFlags =
            CreateFlags.Multithreaded |
            CreateFlags.FpuPreserve |
            CreateFlags.HardwareVertexProcessing;

        if (preferredAdapter != 0u)
        {
            try
            {
                _device = _direct3D.CreateDeviceEx(
                    preferredAdapter,
                    DeviceType.Hardware,
                    _hwnd,
                    deviceFlags,
                    present);
            }
            catch
            {
                _device = null;
            }
        }

        if (_device == null)
        {
            _device = _direct3D.CreateDeviceEx(
                0,
                DeviceType.Hardware,
                _hwnd,
                deviceFlags,
                present);
        }
    }

    // 0 = unhooked, 1 = hook requested or active. Handler add/remove runs on the dispatcher only.
    private int _renderingHookState;

    private void RequestRenderingHook()
    {
        if (_disposed || _failed || Interlocked.CompareExchange(ref _renderingHookState, 1, 0) != 0)
            return;
        if (_dispatcher.CheckAccess())
        {
            HookRendering();
            return;
        }
        try { _dispatcher.BeginInvoke(DispatcherPriority.Send, (Action)HookRendering); }
        catch (Exception) { Volatile.Write(ref _renderingHookState, 0); } // dispatcher shut down
    }

    private void HookRendering()
    {
        CompositionTarget.Rendering -= OnRendering;
        if (_disposed || _failed)
        {
            Volatile.Write(ref _renderingHookState, 0);
            return;
        }
        CompositionTarget.Rendering += OnRendering;
    }

    private void DropRenderingHook()
    {
        Volatile.Write(ref _renderingHookState, 0);
        CompositionTarget.Rendering -= OnRendering;
    }

    private void UnhookRendering()
    {
        DropRenderingHook();
        // A frame uploaded between the pending check and the unhook must not wait for the next upload.
        if (!_disposed && !_failed && Volatile.Read(ref _pendingFrame))
            RequestRenderingHook();
    }

    internal static uint SelectBestHardwareAdapter(IDirect3D9Ex direct3D)
    {
        try
        {
            uint count = (uint)direct3D.AdapterCount;
            if (count <= 1) return 0u;

            uint bestAdapter = 0u;
            long bestScore = long.MinValue;
            for (uint i = 0; i < count; i++)
            {
                try
                {
                    AdapterIdentifier id = direct3D.GetAdapterIdentifier(i);
                    string desc = id.Description ?? string.Empty;
                    uint vendorId = (uint)id.VendorId;
                    if (M12Native.TryScoreD3D9Adapter(desc, vendorId, out long score) &&
                        score > bestScore)
                    {
                        bestScore = score;
                        bestAdapter = i;
                    }
                }
                catch
                {
                    // Ignore adapters whose identifiers cannot be queried.
                }
            }
            return bestAdapter;
        }
        catch
        {
            return 0u;
        }
    }

    private void EnsureResources()
    {
        if (!_webcam && Volatile.Read(ref _presenterHandle) is { IsInvalid: false, IsClosed: false } && _surface9Ptr != 0)
            return;
        if (_webcam && Volatile.Read(ref _uploadSurface) != null && Volatile.Read(ref _renderSurface) != null)
            return;

        if (_dispatcher.CheckAccess())
        {
            CreateResources();
            return;
        }

        _dispatcher.Invoke(
            CreateResources,
            DispatcherPriority.Send);
    }

    private void CreateResources()
    {
        if (_disposed || (_webcam && _device == null))
            throw new ObjectDisposedException(nameof(D3DImageFramePresenter));

        if (!_webcam) { CreateGpuResources(); return; }

        if (Volatile.Read(ref _uploadSurface) != null && Volatile.Read(ref _renderSurface) != null)
            return;

        IDirect3DSurface9? nextUpload = null;
        IDirect3DSurface9? nextRender = null;
        try
        {
            // Swap the detached webcam target under the WPF image lock.
            nextUpload = CreateWebcamTarget();
            nextRender = CreateWebcamTarget();
        }
        catch
        {
            nextUpload?.Dispose();
            nextRender?.Dispose();
            throw;
        }

        lock (_surfaceSync)
        {
            _uploadSurface?.Dispose();
            if (_renderSurface != null && !ReferenceEquals(_renderSurface, _attachedSurface))
                _renderSurface.Dispose();
            _uploadSurface = nextUpload;
            _renderSurface = nextRender;

            _frameWidth = 0;
            _frameHeight = 0;
            // The initialized target still needs one full transfer into WPF's
            // copy on first attach, regardless of the capture region's size.
            _lastDirtyWidth = _surfaceWidth;
            _lastDirtyHeight = _surfaceHeight;
            _pendingFrame = false;
            _presentQueued = false;

            // Attach target only after initial population; it remains the D3DImage
            // back buffer across all subsequent resizes throughout presenter lifetime.
        }
    }

    private void SchedulePresent()
    {
        try
        {
            // Capture must not preempt the animation/layout work that positions
            // its lens. Consume the newest pending frame at render priority.
            _dispatcher.BeginInvoke(DispatcherPriority.Render, _presentAction);
        }
        catch (Exception ex)
        {
            ReportFailure(ex);
        }
    }

    private static readonly Duration ZeroLockDuration = new(TimeSpan.Zero);
    private static readonly Duration OneMsLockDuration = new(TimeSpan.FromMilliseconds(1));

    internal void PresentPendingFrame()
    {
        if (_disposed || _failed)
            return;

        try
        {
            // Never stall the UI while the worker copies a desktop texture.
            if (!Monitor.TryEnter(_surfaceSync))
            {
                ScheduleRetry();
                return;
            }

            bool presented = false;
            try
            {
                _presentQueued = false;
                if (!CanPresentPendingFrame(out int frameWidth, out int frameHeight))
                    return;

                presented = TryLockAndPresentSurface(frameWidth, frameHeight);
                if (presented)
                    RecordSubmittedFrameLatency();
            }
            finally
            {
                Monitor.Exit(_surfaceSync);
            }

            if (presented)
                FramePresented?.Invoke(_presentedTag);
        }
        catch (Exception ex)
        {
            ReportFailure(ex);
        }
    }

    private bool CanPresentPendingFrame(out int frameWidth, out int frameHeight)
    {
        frameWidth = _frameWidth;
        frameHeight = _frameHeight;
        if (!_acceptingFrames || !_pendingFrame || !_image.IsFrontBufferAvailable)
            return false;
        if (frameWidth <= 0 || frameHeight <= 0)
            return false;
        return _webcam
            ? _device != null && _renderSurface != null && _uploadSurface != null
            : _presenterHandle is { IsInvalid: false, IsClosed: false } && _surface9Ptr != 0;
    }

    private bool TryLockAndPresentSurface(int frameWidth, int frameHeight)
    {
        // WPF D3DImage.LockImpl increments its lock count even on timeout.
        // Every non-throwing TryLock needs Unlock; false only forbids writes.
        // Bound GPU handoff to 1 ms; keep webcam presentation nonblocking.
        bool imageWritable = _image.TryLock(_webcam ? ZeroLockDuration : OneMsLockDuration);
        try
        {
            if (!imageWritable)
            {
                ImageBusyRetries++;
                ScheduleRetry();
                return false;
            }
            if (!_webcam && !TakeReadyGpuSurface())
                return false;

            if (_webcam)
            {
                if (!TakeReadyWebcamSurface()) return false;
                (_renderSurface, _uploadSurface) = (_uploadSurface, _renderSurface);
                _hasWebcamBackBuffer = true;
                if (!ReferenceEquals(_attachedSurface, _renderSurface))
                {
                    _image.SetBackBuffer(
                        D3DResourceType.IDirect3DSurface9,
                        _renderSurface!.NativePointer,
                        enableSoftwareFallback: true);
                    _attachedSurface = _renderSurface;
                }
            }
            else if (_attachedSurfacePtr != _surface9Ptr && _surface9Ptr != 0)
            {
                _image.SetBackBuffer(
                    D3DResourceType.IDirect3DSurface9,
                    _surface9Ptr,
                    enableSoftwareFallback: true);
                _attachedSurfacePtr = _surface9Ptr;
            }

            int dirtyWidth = Math.Max(frameWidth, _lastDirtyWidth);
            int dirtyHeight = Math.Max(frameHeight, _lastDirtyHeight);
            _image.AddDirtyRect(new Int32Rect(0, 0, dirtyWidth, dirtyHeight));
            _lastDirtyWidth = frameWidth;
            _lastDirtyHeight = frameHeight;

            _pendingFrame = false;
            _pendingForcePresent = false;
            _presentedTag = _uploadTag;
            // Keep the lens snapshot paired with the pixels WPF just received.
            // The live UI lens may already describe a later animation frame.
            if (!_webcam) PresentedGpuFrame = _pendingGpuFrame;
            SubmittedGpuRenderMs = LastGpuRenderMs;
            SubmittedGpuWaitMs = LastGpuWaitMs;
            return true;
        }
        finally
        {
            _image.Unlock();
        }
    }

    private void RecordSubmittedFrameLatency()
    {
        // Unlock publishes the dirty surface to WPF. Include its
        // handoff cost in the submission latency shown by diagnostics.
        long submitNow = Stopwatch.GetTimestamp();
        Volatile.Write(ref _lastSubmitTicks, submitNow);
        Interlocked.Add(ref _queueTicks, submitNow - _lastUploadTicks);
        Interlocked.Increment(ref _submittedFrames);
        Volatile.Write(ref _lastQueueMs, (submitNow - _lastUploadTicks) * 1000.0 / Stopwatch.Frequency);
    }

    private void ScheduleRetry()
    {
        if (_disposed || _failed || Interlocked.CompareExchange(ref _retryScheduled, 1, 0) != 0)
            return;

        // All callers run on the dispatcher. Reuse one timer instead of creating
        // Task/continuation/closure objects during every buffer-contention retry.
        _retryTimer.Start();
    }

    internal void PrepareResources() => EnsureResources();

    internal void BeginSession(int generation)
    {
        SuspendPresentation();

        lock (_surfaceSync)
        {
            _sessionGeneration = generation;
            _acceptingFrames = true;
            Interlocked.Exchange(ref _queueTicks, 0);
            Interlocked.Exchange(ref _submittedFrames, 0);
        }
    }

    internal void SuspendPresentation()
    {
        _retryTimer.Stop();
        Interlocked.Exchange(ref _retryScheduled, 0);
        if (_dispatcher.CheckAccess())
            DropRenderingHook();
        else
            _dispatcher.BeginInvoke(DispatcherPriority.Send, (Action)DropRenderingHook);

        lock (_surfaceSync)
        {
            _acceptingFrames = false;
            PresentedGpuFrame = null;
            if (_presenterHandle is { IsInvalid: false, IsClosed: false } presenter)
                presenter.Reset();
            DisposeWebcamGpu();
            _pendingFrame = false;
            _pendingForcePresent = false;
            _presentQueued = false;
            Volatile.Write(ref _lastSubmitTicks, 0);
            // Keep allocations, but require a fresh capture before displaying
            // anything from the next Spotlight session.
            _frameWidth = _frameHeight = 0;
        }
    }

    private void OnRetryTick(object? sender, EventArgs e)
    {
        _retryTimer.Stop();
        Interlocked.Exchange(ref _retryScheduled, 0);
        if (_disposed || _failed) return;
        lock (_surfaceSync)
        {
            if (_webcam ? _attachedSurface == null : _attachedSurfacePtr == 0) AttachBackBuffer();
        }
        if (_pendingFrame) PresentPendingFrame();
    }

    private void OnRendering(object? sender, EventArgs e)
    {
        // Consume at composition boundary so capture presenter does not stall
        // when queued dispatcher callbacks run while WPF owns the buffer.
        if (_disposed || _failed || !Volatile.Read(ref _pendingFrame))
        {
            UnhookRendering();
            return;
        }

        long nowTicks = Stopwatch.GetTimestamp();
        long lastSubmit = Volatile.Read(ref _lastSubmitTicks);
        double intervalMs = Volatile.Read(ref _frameIntervalMs);
        if (!M12Native.ShouldSubmitFrame(nowTicks, lastSubmit, Stopwatch.Frequency, intervalMs, _pendingForcePresent))
        {
            return;
        }

        PresentPendingFrame();
    }

    private void OnFrontBufferAvailableChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (_disposed || _failed)
            return;

        if (!_image.IsFrontBufferAvailable)
        {
            lock (_surfaceSync)
            {
                TryDetachBackBufferLocked();
            }
            return;
        }

        try
        {
            bool shouldSchedule = false;
            lock (_surfaceSync)
            {
                if (_webcam)
                {
                    if (_device != null && !IsDeviceHealthy(_device))
                    {
                        RecreateDeviceAndResourcesLocked();
                    }
                }
                else if (_presenterHandle is { IsInvalid: false, IsClosed: false } presenter && !presenter.CheckDevice(_hwnd))
                {
                    RecreateDesktopPresenterLocked(presenter);
                }

                AttachBackBuffer();
                if (_pendingFrame && !_presentQueued)
                {
                    _presentQueued = true;
                    shouldSchedule = true;
                }
            }
            if (shouldSchedule)
                SchedulePresent();
            RefreshRequested?.Invoke();
        }
        catch (Exception ex)
        {
            ReportFailure(ex);
        }
    }

    private void RecreateDesktopPresenterLocked(GlassPresenterSafeHandle presenter)
    {
        // Deterministic COM detachment: WPF must Release() its AddRef on render_target9
        // before Rust drops the old D3D9Presenter and creates the replacement.
        try
        {
            DetachBackBuffer();
        }
        catch (Exception)
        {
            // Ignore lock/detachment errors if target cannot lock during device loss recovery.
        }

        _attachedSurfacePtr = 0;
        _hasGpuBackBuffer = false;
        _appliedCaptureIntervalMs = 0;
        _frameWidth = 0;
        _frameHeight = 0;
        _pendingFrame = false;
        _pendingForcePresent = false;
        _presentQueued = false;
        _pendingCaptureCountDelta = 0;

        presenter.Recreate(_hwnd, out nint surface9Ptr, out string adapterName);
        _surface9Ptr = surface9Ptr;
        _renderAdapterName = adapterName;
        _lastDirtyWidth = _surfaceWidth;
        _lastDirtyHeight = _surfaceHeight;
    }

    private bool IsDeviceHealthy(IDirect3DDevice9Ex device)
    {
        try
        {
            device.CheckDeviceState(_hwnd);
            return true;
        }
        catch (SharpGen.Runtime.SharpGenException)
        {
            return false;
        }
    }

    private void RecreateDeviceAndResourcesLocked()
    {
        bool hadResources = _uploadSurface != null || _renderSurface != null;

        TryDetachBackBufferLocked();

        _uploadSurface?.Dispose();
        if (_renderSurface != null && !ReferenceEquals(_renderSurface, _attachedSurface))
            _renderSurface.Dispose();
        _attachedSurface?.Dispose();
        DisposeWebcamGpu();
        _uploadSurface = null;
        _renderSurface = null;
        _attachedSurface = null;
        _hasWebcamBackBuffer = false;
        _frameWidth = 0;
        _frameHeight = 0;
        _pendingFrame = false;
        _pendingForcePresent = false;
        _presentQueued = false;

        _device?.Dispose();
        _device = null;
        _direct3D?.Dispose();
        _direct3D = null;

        CreateDevice();
        if (hadResources)
        {
            CreateResources();
        }
    }

    private void TryDetachBackBufferLocked()
    {
        _attachedSurface = null;
        _attachedSurfacePtr = 0;
        bool locked = false;
        try
        {
            bool writable = _image.TryLock(new Duration(TimeSpan.FromMilliseconds(5)));
            locked = true;
            if (writable)
            {
                _image.SetBackBuffer(D3DResourceType.IDirect3DSurface9, IntPtr.Zero);
            }
        }
        catch (Exception)
        {
            // Ignore lock/backbuffer detachment errors while the front buffer is unavailable.
        }
        finally
        {
            if (locked)
            {
                try { _image.Unlock(); }
                catch (Exception ex) { RuntimeLog.Debug("D3D-PRESENTER", $"Unlock ignored while detaching backbuffer: {ex.Message}"); }
            }
        }
    }

    internal void AttachBackBuffer()
    {
        // A retry can run before D3D11 completes the first frame. Do not attach
        // the freshly allocated D3D9 target until its GPU copy has initialized it.
        if (_webcam ? !_hasWebcamBackBuffer : !_hasGpuBackBuffer) return;
        nint surfacePtr = _webcam ? (_attachedSurface ?? _renderSurface)?.NativePointer ?? 0 : _surface9Ptr;
        if (surfacePtr == 0 || !_image.IsFrontBufferAvailable)
            return;

        // Balance the WPF lock count on timeout here as well as during presentation.
        bool imageWritable = _image.TryLock(new Duration(TimeSpan.FromMilliseconds(5)));
        try
        {
            if (!imageWritable)
            {
                _attachedSurface = null;
                _attachedSurfacePtr = 0;
                ScheduleRetry();
                return;
            }
            _image.SetBackBuffer(
                D3DResourceType.IDirect3DSurface9,
                surfacePtr,
                enableSoftwareFallback: true);
            // WPF discards its copy of the surface across a front-buffer loss,
            if (_webcam) _attachedSurface = _attachedSurface ?? _renderSurface;
            else _attachedSurfacePtr = surfacePtr;
            _lastDirtyWidth = _surfaceWidth;
            _lastDirtyHeight = _surfaceHeight;
        }
        finally
        {
            _image.Unlock();
        }
    }

    private void DetachBackBuffer()
    {
        _image.Lock();
        try
        {
            _image.SetBackBuffer(D3DResourceType.IDirect3DSurface9, IntPtr.Zero);
        }
        finally
        {
            _image.Unlock();
        }
    }

    private void ReportFailure(Exception ex)
    {
        if (_failed || _disposed)
            return;

        _failed = true;
        if (_dispatcher.CheckAccess())
            Failed?.Invoke(ex);
        else
            _dispatcher.BeginInvoke(DispatcherPriority.Send, () => Failed?.Invoke(ex));
    }

    public void Dispose()
    {
        if (_disposed)
            return;

        if (_dispatcher.CheckAccess())
        {
            DisposeOnDispatcher();
            return;
        }

        try
        {
            _dispatcher.Invoke(DisposeOnDispatcher, DispatcherPriority.Send);
        }
        catch
        {
            // The dispatcher can already be shutting down. Native resources are
            // still released by their finalizers in that terminal path.
            _disposed = true;
        }
    }

    private void DisposeOnDispatcher()
    {
        if (_disposed)
            return;

        _disposed = true;
        _retryTimer.Stop();
        _retryTimer.Tick -= OnRetryTick;
        DropRenderingHook();
        _image.IsFrontBufferAvailableChanged -= OnFrontBufferAvailableChanged;

        lock (_surfaceSync)
        {
            _acceptingFrames = false;
            try
            {
                DetachBackBuffer();
            }
            catch (Exception)
            {
                // Surface detachment errors during shutdown/device disposal are harmless and ignored.
            }
            _uploadSurface?.Dispose();
            if (_renderSurface != null && !ReferenceEquals(_renderSurface, _attachedSurface))
                _renderSurface.Dispose();
            _attachedSurface?.Dispose();
            DisposeWebcamGpu();
            _presenterHandle?.Dispose();
            _presenterHandle = null;
            _surface9Ptr = 0;
            _attachedSurfacePtr = 0;
            _device?.Dispose();
            _direct3D?.Dispose();
            _uploadSurface = null;
            _renderSurface = null;
            _attachedSurface = null;
            _hasGpuBackBuffer = false;
            _hasWebcamBackBuffer = false;
            _frameWidth = 0;
            _frameHeight = 0;
            _device = null;
            _direct3D = null;
            _pendingFrame = false;
            _presentQueued = false;
        }
    }
}

