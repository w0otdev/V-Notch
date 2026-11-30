using System.Windows.Interop;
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
    private WebcamCaptureSafeHandle? _captureHandle;
    private ShellEventsSafeHandle? _shellEvents;
    private HwndSource? _hwndSource;
    private nint _attachedHwnd;
    private ulong _lastFailedGeneration;
    private string? _lastFailedMessage;
    private bool? _testActiveOverride;
    private bool _disposed;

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
            _attachedHwnd = hwnd;
        }
    }

    public int NextFadeToken()
    {
        var handle = RequireLiveHandle();
        return checked((int)handle.NextGeneration());
    }

    public async Task<string?> StartAsync(string? deviceId, Func<bool> isContextValid)
    {
        ArgumentNullException.ThrowIfNull(isContextValid);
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

        _lastFailedGeneration = 0;
        _lastFailedMessage = null;

        ulong generation = await Task.Run(() =>
        {
            var handle = RequireLiveHandle();
            return handle.Start(deviceId);
        }).ConfigureAwait(false);

        return await WaitForOpenCompletionAsync(generation, isContextValid).ConfigureAwait(false);
    }

    public void DetachForSafeStop()
    {
        _testActiveOverride = null;
        var handle = GetLiveHandleOrNull();
        _ = handle?.Stop(M13Native.StopModeImmediate);
    }

    public bool TryBeginGracefulStop(out int fadeToken)
    {
        _testActiveOverride = null;
        fadeToken = 0;
        var handle = GetLiveHandleOrNull();
        if (handle is null)
        {
            return false;
        }

        var before = handle.GetState();
        if (before.IsStopping != 0)
        {
            fadeToken = checked((int)before.Generation);
            return false;
        }

        fadeToken = checked((int)handle.Stop(M13Native.StopModeGraceful));
        return true;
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
        var handle = GetLiveHandleOrNull();
        if (handle is null || presenter.IsInvalid || presenter.IsClosed)
        {
            return;
        }

        _ = handle.AcquireFrame((long)presenter.DangerousGetHandle());
    }

    internal M13Native.VnWebcamFramePod AcquirePresenterFrame(GlassPresenterSafeHandle presenter)
    {
        ArgumentNullException.ThrowIfNull(presenter);
        var handle = RequireLiveHandle();
        return handle.AcquireFrame((long)presenter.DangerousGetHandle());
    }

    internal bool TryAcquireCpuFrame(ref byte[] buffer, out M13Native.VnWebcamFramePod frame)
    {
        frame = default;
        var handle = GetLiveHandleOrNull();
        if (handle is null)
        {
            return false;
        }

        if (buffer.Length == 0)
        {
            buffer = GC.AllocateUninitializedArray<byte>(DefaultCpuBufferBytes, pinned: false);
        }

        while (true)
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
    }

    internal void PollEventsForLocalSession()
    {
        var handle = GetLiveHandleOrNull();
        if (handle is null || _shellEvents is not null)
        {
            return;
        }

        var events = handle.PollEvents();
        DispatchLocalEvents(events, invokeCallbacks: true);
    }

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
            _attachedHwnd = 0;
        }

        capture?.Dispose();
        shellEvents?.Dispose();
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
        DrainPendingEvents(invokeCallbacks: false);
        if (_lastFailedGeneration == generation && !string.IsNullOrEmpty(_lastFailedMessage))
        {
            return _lastFailedMessage;
        }

        if (state.Generation == generation && state.IsActive == 0 && state.HasReader == 0)
        {
            return "Cannot detect camera device";
        }

        return null;
    }

    private void DrainPendingEvents(bool invokeCallbacks)
    {
        if (_shellEvents is { IsInvalid: false, IsClosed: false } shellEvents)
        {
            var items = shellEvents.PollEvents();
            DispatchShellEvents(items, invokeCallbacks);
            return;
        }

        var handle = GetLiveHandleOrNull();
        if (handle is not null)
        {
            DispatchLocalEvents(handle.PollEvents(), invokeCallbacks);
        }
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == ShellEventsSafeHandle.WakeMessage && !_disposed)
        {
            DrainPendingEvents(invokeCallbacks: true);
        }

        return IntPtr.Zero;
    }

    private void DispatchShellEvents(
        IReadOnlyList<ShellEventsSafeHandle.ShellEventDto> items,
        bool invokeCallbacks)
    {
        ulong latestReadyGen = 0;
        bool hasFrameReady = false;
        for (int i = 0; i < items.Count; i++)
        {
            var evt = items[i];
            if (string.Equals(evt.Kind, "webcamFrameReady", StringComparison.Ordinal) && evt.Generation is { } readyGen)
            {
                latestReadyGen = readyGen;
                hasFrameReady = true;
            }
            else if (string.Equals(evt.Kind, "webcamFailed", StringComparison.Ordinal) && evt.Generation is { } failGen)
            {
                RecordAndDispatchFailure(failGen, evt.Message ?? "Camera capture failed", invokeCallbacks);
            }
        }

        if (invokeCallbacks && hasFrameReady)
        {
            FrameReady?.Invoke(checked((int)latestReadyGen));
        }
    }

    private void DispatchLocalEvents(
        IReadOnlyList<WebcamCaptureSafeHandle.WebcamSessionEventDto> items,
        bool invokeCallbacks)
    {
        ulong latestReadyGen = 0;
        bool hasFrameReady = false;
        for (int i = 0; i < items.Count; i++)
        {
            var evt = items[i];
            if (string.Equals(evt.Kind, "frameReady", StringComparison.Ordinal) && evt.Generation is { } readyGen)
            {
                latestReadyGen = readyGen;
                hasFrameReady = true;
            }
            else if (string.Equals(evt.Kind, "failed", StringComparison.Ordinal) && evt.Generation is { } failGen)
            {
                RecordAndDispatchFailure(failGen, evt.Message ?? "Camera capture failed", invokeCallbacks);
            }
        }

        if (invokeCallbacks && hasFrameReady)
        {
            FrameReady?.Invoke(checked((int)latestReadyGen));
        }
    }

    private void RecordAndDispatchFailure(ulong generation, string message, bool invokeCallbacks)
    {
        _lastFailedGeneration = generation;
        _lastFailedMessage = message;
        if (invokeCallbacks)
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
        var handle = GetLiveHandleOrNull();
        return handle is null ? default : handle.GetState();
    }

    private WebcamCaptureSafeHandle? GetLiveHandleOrNull()
    {
        lock (_lifecycleLock)
        {
            if (_disposed || _captureHandle is null or { IsInvalid: true } or { IsClosed: true })
            {
                return null;
            }

            return _captureHandle;
        }
    }

    private WebcamCaptureSafeHandle RequireLiveHandle()
    {
        lock (_lifecycleLock)
        {
            ObjectDisposedException.ThrowIf(_disposed || _captureHandle is null, this);
            return _captureHandle;
        }
    }
}
