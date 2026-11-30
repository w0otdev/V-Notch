using System.Runtime.InteropServices;
using System.Windows.Interop;
using System.Windows.Threading;
using VNotch.Interop;

namespace VNotch.Controllers;

/// <summary>
/// Thin C# lifecycle and frame-acquisition facade over Rust <see cref="WebcamCaptureSafeHandle"/>.
/// </summary>
public sealed class WebcamCaptureController : IDisposable
{
    private const int DefaultCpuBufferBytes = 640 * 480 * 4;
    private const int MaxCpuBufferBytes = 7680 * 4320 * 4;
    private const int PollIntervalMs = 15;

    private readonly object _lifecycleLock = new();
    private readonly object _eventDrainLock = new();
    private WebcamCaptureSafeHandle? _captureHandle;
    private ShellEventsSafeHandle? _shellEvents;
    private HwndSource? _hwndSource;
    private Dispatcher? _uiDispatcher;
    private nint _attachedHwnd;
    private ulong _lastFailedGeneration;
    private string? _lastFailedMessage;
    private bool? _testActiveOverride;
    private volatile bool _disposed;

    public WebcamCaptureController()
    {
        _captureHandle = WebcamCaptureSafeHandle.Create();
    }

    public bool IsActive
    {
        get
        {
            if (_testActiveOverride is { } testActive)
            {
                return testActive;
            }

            return GetStateSnapshot().IsActive != 0;
        }
    }

    public bool IsStarting => GetStateSnapshot().IsStarting != 0;

    public bool IsStopping => GetStateSnapshot().IsStopping != 0;

    public bool HasReader => GetStateSnapshot().HasReader != 0;

    public int FadeToken => checked((int)GetStateSnapshot().Generation);

    public bool IsLifecycleActive
    {
        get
        {
            if (_testActiveOverride == true)
            {
                return true;
            }

            var state = GetStateSnapshot();
            return state.IsActive != 0
                || state.IsStarting != 0
                || state.IsStopping != 0
                || state.HasReader != 0;
        }
    }

    public event Action<int>? FrameReady;

    public event Action<int, string>? CaptureFailed;

    internal void SetTestActiveOverride(bool? active) => _testActiveOverride = active;

    internal void AttachWindow(nint hwnd)
    {
        if (hwnd == 0)
        {
            return;
        }

        lock (_lifecycleLock)
        {
            if (_disposed || _attachedHwnd == hwnd)
            {
                return;
            }

            var currentState = _captureHandle is { IsInvalid: false, IsClosed: false }
                ? _captureHandle.GetState()
                : default;
            if (currentState.IsActive != 0 || currentState.IsStarting != 0 || currentState.IsStopping != 0)
            {
                return;
            }

            DetachWindowHookLocked();
            _captureHandle?.Dispose();
            _captureHandle = null;
            _shellEvents?.Dispose();
            _shellEvents = ShellEventsSafeHandle.Create(hwnd);
            _captureHandle = WebcamCaptureSafeHandle.Create((long)_shellEvents.DangerousGetHandle());
            _hwndSource = HwndSource.FromHwnd(hwnd);
            _hwndSource?.AddHook(WndProc);
            _uiDispatcher = _hwndSource?.Dispatcher ?? Dispatcher.FromThread(Thread.CurrentThread);
            _attachedHwnd = hwnd;
        }
    }

    public int NextFadeToken()
    {
        if (!TryRentRequiredCaptureHandle(out var handle, out bool added))
        {
            throw new ObjectDisposedException(nameof(WebcamCaptureController));
        }

        try
        {
            return checked((int)handle.NextGeneration());
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    public async Task<string?> StartAsync(string? deviceId, Func<bool> isContextValid)
    {
        ArgumentNullException.ThrowIfNull(isContextValid);
        ObjectDisposedException.ThrowIf(_disposed, this);
        _testActiveOverride = null;

        while (IsStopping)
        {
            if (_disposed || !isContextValid())
            {
                return null;
            }

            await Task.Delay(PollIntervalMs).ConfigureAwait(false);
        }

        if (_disposed || !isContextValid())
        {
            return null;
        }

        lock (_eventDrainLock)
        {
            _lastFailedGeneration = 0;
            _lastFailedMessage = null;
        }

        try
        {
            ulong generation = await Task.Run(() => StartCaptureCore(deviceId)).ConfigureAwait(false);
            return await WaitForOpenCompletionAsync(generation, isContextValid).ConfigureAwait(false);
        }
        catch (ObjectDisposedException) when (_disposed)
        {
            return null;
        }
    }

    public void DetachForSafeStop()
    {
        _testActiveOverride = null;
        if (!TryRentCaptureHandle(out var handle, out bool added))
        {
            return;
        }

        try
        {
            _ = handle.Stop(M13Native.StopModeImmediate);
        }
        catch (ObjectDisposedException) when (_disposed)
        {
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    public bool TryBeginGracefulStop(out int fadeToken)
    {
        _testActiveOverride = null;
        fadeToken = 0;
        if (!TryRentCaptureHandle(out var handle, out bool added))
        {
            return false;
        }

        try
        {
            var before = handle.GetState();
            if (before.IsStopping != 0)
            {
                fadeToken = checked((int)before.Generation);
                return false;
            }

            fadeToken = checked((int)handle.Stop(M13Native.StopModeGraceful));
            return true;
        }
        catch (ObjectDisposedException) when (_disposed)
        {
            return false;
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    public async Task WaitGracefulStopAsync(int fadeToken)
    {
        while (!_disposed)
        {
            var state = GetStateSnapshot();
            if (state.IsStopping == 0 || checked((int)state.Generation) != fadeToken)
            {
                return;
            }

            await Task.Delay(PollIntervalMs).ConfigureAwait(false);
        }
    }

    internal void BindPresenter(GlassPresenterSafeHandle presenter)
    {
        ArgumentNullException.ThrowIfNull(presenter);
        if (!TryRentCaptureHandle(out var handle, out bool added))
        {
            return;
        }

        try
        {
            if (presenter.IsInvalid || presenter.IsClosed)
            {
                return;
            }

            _ = handle.AcquireFrame((long)presenter.DangerousGetHandle());
        }
        catch (ObjectDisposedException) when (_disposed || presenter.IsClosed)
        {
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    internal M13Native.VnWebcamFramePod AcquirePresenterFrame(GlassPresenterSafeHandle presenter)
    {
        ArgumentNullException.ThrowIfNull(presenter);
        if (!TryRentCaptureHandle(out var handle, out bool added))
        {
            return default;
        }

        try
        {
            if (presenter.IsInvalid || presenter.IsClosed)
            {
                return default;
            }

            return handle.AcquireFrame((long)presenter.DangerousGetHandle());
        }
        catch (ObjectDisposedException) when (_disposed || presenter.IsClosed)
        {
            return default;
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    internal bool TryAcquireCpuFrame(ref byte[] buffer, out M13Native.VnWebcamFramePod frame)
    {
        frame = default;
        if (!TryRentCaptureHandle(out var handle, out bool added))
        {
            return false;
        }

        try
        {
            if (buffer.Length == 0)
            {
                buffer = GC.AllocateUninitializedArray<byte>(DefaultCpuBufferBytes, pinned: false);
            }

            while (!_disposed)
            {
                int status = handle.TryAcquireCpuFrame(buffer, out frame);
                if (status == (int)NativeStatus.Ok)
                {
                    return frame.Kind is M13Native.FrameKindCpuReady or M13Native.FrameKindGpuReady;
                }

                if (status != (int)NativeStatus.BufferTooSmall || buffer.Length >= MaxCpuBufferBytes)
                {
                    return false;
                }

                int nextCapacity = (int)Math.Min(MaxCpuBufferBytes, Math.Max((long)DefaultCpuBufferBytes, (long)buffer.Length * 2));
                buffer = GC.AllocateUninitializedArray<byte>(nextCapacity, pinned: false);
            }

            return false;
        }
        catch (ObjectDisposedException) when (_disposed)
        {
            return false;
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    internal void PollEventsForLocalSession() =>
        DrainPendingEvents(invokeCaptureFailed: true, skipWhenShellEventsAttached: true);

    public void Dispose()
    {
        WebcamCaptureSafeHandle? capture;
        ShellEventsSafeHandle? shellEvents;
        lock (_lifecycleLock)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _testActiveOverride = null;
            DetachWindowHookLocked();
            capture = _captureHandle;
            _captureHandle = null;
            shellEvents = _shellEvents;
            _shellEvents = null;
            _uiDispatcher = null;
            _attachedHwnd = 0;
        }

        capture?.Dispose();
        shellEvents?.Dispose();
    }

    private ulong StartCaptureCore(string? deviceId)
    {
        if (!TryRentRequiredCaptureHandle(out var handle, out bool added))
        {
            throw new ObjectDisposedException(nameof(WebcamCaptureController));
        }

        try
        {
            return handle.Start(deviceId);
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    private async Task<string?> WaitForOpenCompletionAsync(ulong generation, Func<bool> isContextValid)
    {
        while (!_disposed)
        {
            if (!isContextValid())
            {
                DetachForSafeStop();
                return null;
            }

            var state = GetStateSnapshot();
            if (state.IsStarting == 0 || state.Generation != generation)
            {
                return ResolveOpenOutcome(generation, state);
            }

            await Task.Delay(PollIntervalMs).ConfigureAwait(false);
        }

        return null;
    }

    private string? ResolveOpenOutcome(ulong generation, M13Native.VnWebcamStatePod state)
    {
        DrainBatch batch = DrainEventsLocked(
            invokeCaptureFailed: false,
            skipWhenShellEventsAttached: false,
            failureGeneration: generation);
        if (batch.ReadyGen is { } readyGen)
        {
            DispatchFrameReady(readyGen, batch.UiDispatcher);
        }

        if (batch.MatchedFailure is { Length: > 0 } matchedFailure)
        {
            return matchedFailure;
        }

        if (state.Generation == generation && state.IsActive == 0 && state.HasReader == 0)
        {
            return "Cannot detect camera device";
        }

        return null;
    }

    private void DrainPendingEvents(bool invokeCaptureFailed, bool skipWhenShellEventsAttached)
    {
        DrainBatch batch = DrainEventsLocked(invokeCaptureFailed, skipWhenShellEventsAttached, failureGeneration: 0);
        if (batch.Failures is { } failures)
        {
            for (int i = 0; i < failures.Count; i++)
            {
                var (gen, message) = failures[i];
                DispatchCaptureFailed(gen, message, batch.UiDispatcher);
            }
        }

        if (batch.ReadyGen is { } readyGen)
        {
            DispatchFrameReady(readyGen, batch.UiDispatcher);
        }
    }

    private DrainBatch DrainEventsLocked(
        bool invokeCaptureFailed,
        bool skipWhenShellEventsAttached,
        ulong failureGeneration)
    {
        lock (_eventDrainLock)
        {
            using var rented = RentDrainHandles();
            if (_disposed)
            {
                return default;
            }

            DrainBatch collected = PollHandles(rented, invokeCaptureFailed, skipWhenShellEventsAttached);
            string? matchedFailure = failureGeneration != 0 && _lastFailedGeneration == failureGeneration
                ? _lastFailedMessage
                : null;
            return collected with { UiDispatcher = rented.UiDispatcher, MatchedFailure = matchedFailure };
        }
    }

    private DrainBatch PollHandles(
        RentedHandles rented,
        bool collectFailures,
        bool skipWhenShellEventsAttached)
    {
        try
        {
            if (rented.ShellEvents is { IsInvalid: false, IsClosed: false } shellEvents)
            {
                if (skipWhenShellEventsAttached)
                {
                    return default;
                }

                return CollectShellEvents(shellEvents.PollEvents(), collectFailures);
            }

            if (rented.Capture is { IsInvalid: false, IsClosed: false } capture)
            {
                return CollectLocalEvents(capture.PollEvents(), collectFailures);
            }
        }
        catch (ObjectDisposedException) when (_disposed)
        {
        }

        return default;
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == ShellEventsSafeHandle.WakeMessage && !_disposed)
        {
            DrainPendingEvents(invokeCaptureFailed: true, skipWhenShellEventsAttached: false);
        }

        return IntPtr.Zero;
    }

    private DrainBatch CollectShellEvents(
        IReadOnlyList<ShellEventsSafeHandle.ShellEventDto> items,
        bool collectFailures)
    {
        ulong? readyGen = null;
        List<(ulong Gen, string Message)>? failures = null;
        for (int i = 0; i < items.Count; i++)
        {
            var evt = items[i];
            if (string.Equals(evt.Kind, "webcamFrameReady", StringComparison.Ordinal) && evt.Generation is { } gen)
            {
                readyGen = gen;
            }
            else if (string.Equals(evt.Kind, "webcamFailed", StringComparison.Ordinal) && evt.Generation is { } failGen)
            {
                string message = evt.Message ?? "Camera capture failed";
                RecordFailureLocked(failGen, message);
                if (collectFailures)
                {
                    (failures ??= new()).Add((failGen, message));
                }
            }
        }

        return new DrainBatch(readyGen, failures, null, null);
    }

    private DrainBatch CollectLocalEvents(
        IReadOnlyList<WebcamCaptureSafeHandle.WebcamSessionEventDto> items,
        bool collectFailures)
    {
        ulong? readyGen = null;
        List<(ulong Gen, string Message)>? failures = null;
        for (int i = 0; i < items.Count; i++)
        {
            var evt = items[i];
            if (string.Equals(evt.Kind, "frameReady", StringComparison.Ordinal) && evt.Generation is { } gen)
            {
                readyGen = gen;
            }
            else if (string.Equals(evt.Kind, "failed", StringComparison.Ordinal) && evt.Generation is { } failGen)
            {
                string message = evt.Message ?? "Camera capture failed";
                RecordFailureLocked(failGen, message);
                if (collectFailures)
                {
                    (failures ??= new()).Add((failGen, message));
                }
            }
        }

        return new DrainBatch(readyGen, failures, null, null);
    }

    private void RecordFailureLocked(ulong generation, string message)
    {
        _lastFailedGeneration = generation;
        _lastFailedMessage = message;
    }

    private void DispatchFrameReady(ulong generation, Dispatcher? uiDispatcher)
    {
        if (_disposed)
        {
            return;
        }

        if (uiDispatcher is { HasShutdownStarted: false } && !uiDispatcher.CheckAccess())
        {
            uiDispatcher.BeginInvoke(() => RaiseFrameReadyIfAlive(generation));
            return;
        }

        RaiseFrameReadyIfAlive(generation);
    }

    private void RaiseFrameReadyIfAlive(ulong generation)
    {
        if (!_disposed)
        {
            FrameReady?.Invoke(checked((int)generation));
        }
    }

    private void DispatchCaptureFailed(ulong generation, string message, Dispatcher? uiDispatcher)
    {
        if (_disposed)
        {
            return;
        }

        if (uiDispatcher is { HasShutdownStarted: false } && !uiDispatcher.CheckAccess())
        {
            uiDispatcher.BeginInvoke(() => RaiseCaptureFailedIfAlive(generation, message));
            return;
        }

        RaiseCaptureFailedIfAlive(generation, message);
    }

    private void RaiseCaptureFailedIfAlive(ulong generation, string message)
    {
        if (!_disposed)
        {
            CaptureFailed?.Invoke(checked((int)generation), message);
        }
    }

    private void DetachWindowHookLocked()
    {
        if (_hwndSource is { IsDisposed: false } source)
        {
            source.RemoveHook(WndProc);
        }

        _hwndSource = null;
    }

    private M13Native.VnWebcamStatePod GetStateSnapshot()
    {
        if (!TryRentCaptureHandle(out var handle, out bool added))
        {
            return default;
        }

        try
        {
            return handle.GetState();
        }
        catch (ObjectDisposedException) when (_disposed)
        {
            return default;
        }
        finally
        {
            ReleaseHandle(handle, added);
        }
    }

    private bool TryRentRequiredCaptureHandle(out WebcamCaptureSafeHandle handle, out bool added)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        return TryRentCaptureHandle(out handle!, out added);
    }

    private bool TryRentCaptureHandle(out WebcamCaptureSafeHandle handle, out bool added)
    {
        lock (_lifecycleLock)
        {
            if (_disposed || !TryAddRefHandle(_captureHandle, out var rented))
            {
                handle = null!;
                added = false;
                return false;
            }

            handle = rented!;
            added = true;
            return true;
        }
    }

    private RentedHandles RentDrainHandles()
    {
        lock (_lifecycleLock)
        {
            if (_disposed)
            {
                return default;
            }

            bool captureAdded = TryAddRefHandle(_captureHandle, out var capture);
            bool shellAdded = TryAddRefHandle(_shellEvents, out var shellEvents);
            return new RentedHandles(capture, captureAdded, shellEvents, shellAdded, _uiDispatcher);
        }
    }

    private static bool TryAddRefHandle<T>(T? candidate, out T? rented)
        where T : SafeHandle
    {
        if (candidate is null || candidate.IsInvalid || candidate.IsClosed)
        {
            rented = null;
            return false;
        }

        bool added = false;
        try
        {
            candidate.DangerousAddRef(ref added);
            rented = candidate;
            return added;
        }
        catch (ObjectDisposedException)
        {
            ReleaseHandle(candidate, added);
            rented = null;
            return false;
        }
    }

    private static void ReleaseHandle(SafeHandle? handle, bool added)
    {
        if (added && handle is not null)
        {
            handle.DangerousRelease();
        }
    }

    private readonly record struct DrainBatch(
        ulong? ReadyGen,
        List<(ulong Gen, string Message)>? Failures,
        Dispatcher? UiDispatcher,
        string? MatchedFailure);

    private readonly record struct RentedHandles(
        WebcamCaptureSafeHandle? Capture,
        bool CaptureAdded,
        ShellEventsSafeHandle? ShellEvents,
        bool ShellAdded,
        Dispatcher? UiDispatcher) : IDisposable
    {
        public void Dispose()
        {
            ReleaseHandle(Capture, CaptureAdded);
            ReleaseHandle(ShellEvents, ShellAdded);
        }
    }
}
