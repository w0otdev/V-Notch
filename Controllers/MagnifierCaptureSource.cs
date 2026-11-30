using System;
using System.Collections.Generic;
using System.Threading;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controllers;

/// <summary>
/// Desktop backdrop source for Liquid Glass. The Magnification API host window, pump thread, scaling
/// callback and frame buffer live in Rust (<c>vnotch-ffi::sys::m12::magcap</c>); this class
/// tracks the shared instance, forwards exclusion windows, and logs native init failures.
/// </summary>
public sealed class MagnifierCaptureSource : IDisposable
{
    private const string LogTag = "LIQUIDGLASS";

    internal static bool TryCompositeDesktop(int x, int y, int width, int height, IntPtr destination,
        ref ulong publication, int waitMs)
    {
        if (destination == IntPtr.Zero || width <= 0 || height <= 0) return false;
        try
        {
            return M12Native.TryCompositeBackdrop(x, y, width, height, destination, ref publication, waitMs);
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException)
        {
            return false;
        }
    }

    private static readonly string[] InitFailureMessages =
    [
        "",
        "MagInitialize failed.",
        "Mag host create failed.",
        "Mag control create failed.",
        "MagSetImageScalingCallback unsupported.",
    ];

    private static readonly object _sharedSync = new();
    private static MagnifierCaptureSource? _sharedInstance;
    private static int _sharedRefCount;
    // Replaced instances that earlier holders may still reference; disposed once no holder remains.
    private static readonly List<MagnifierCaptureSource> _retiredInstances = new();

    public static MagnifierCaptureSource AcquireShared(IntPtr excludeHwnd)
    {
        lock (_sharedSync)
        {
            if (_sharedInstance == null || !_sharedInstance.IsRunning || !_sharedInstance.IsReady)
            {
                RetireOrDisposeSharedInstance();
                _sharedInstance = new MagnifierCaptureSource();
                _sharedInstance.Initialize(excludeHwnd);
            }
            else if (excludeHwnd != IntPtr.Zero)
            {
                _sharedInstance.AddExcludeHwnd(excludeHwnd);
            }
            _sharedRefCount++;
            _sharedInstance.SetCaptureEnabled(true);
            return _sharedInstance;
        }
    }

    // Caller must hold _sharedSync.
    private static void RetireOrDisposeSharedInstance()
    {
        MagnifierCaptureSource? old = _sharedInstance;
        _sharedInstance = null;
        if (old == null) return;

        if (_sharedRefCount == 0)
        {
            DisposeQuietly(old);
            return;
        }

        // Other holders still use this instance: stop its pump thread but keep the native object alive
        // so their CaptureInto calls fail softly instead of throwing.
        old.StopPumpThread();
        if (_retiredInstances.Count >= 4)
        {
            DisposeQuietly(_retiredInstances[0]);
            _retiredInstances.RemoveAt(0);
        }
        _retiredInstances.Add(old);
    }

    // Caller must hold _sharedSync.
    private static void DisposeRetiredInstances()
    {
        foreach (var retired in _retiredInstances)
            DisposeQuietly(retired);
        _retiredInstances.Clear();
    }

    private static void DisposeQuietly(MagnifierCaptureSource source)
    {
        try
        {
            source.Dispose();
        }
        catch (Exception)
        {
            // Ignore errors when disposing a replaced or shut down shared instance.
        }
    }

    public static void ReleaseShared(IntPtr excludeHwnd)
    {
        lock (_sharedSync)
        {
            if (excludeHwnd != IntPtr.Zero && _sharedInstance != null)
            {
                _sharedInstance.RemoveExcludeHwnd(excludeHwnd);
            }
            _sharedRefCount = Math.Max(0, _sharedRefCount - 1);
            if (_sharedRefCount != 0) return;

            DisposeRetiredInstances();
            _sharedInstance?.SetCaptureEnabled(false);
        }
    }

    public static void ShutdownShared()
    {
        lock (_sharedSync)
        {
            if (_sharedInstance != null)
                DisposeQuietly(_sharedInstance);
            DisposeRetiredInstances();
            _sharedInstance = null;
            _sharedRefCount = 0;
        }
    }

    internal static bool IsCompleteFrame(
        int requestedWidth,
        int requestedHeight,
        int receivedWidth,
        int receivedHeight,
        int receivedStride,
        int bufferLength) =>
        M12Native.IsCompleteMagnifierFrame(
            requestedWidth,
            requestedHeight,
            receivedWidth,
            receivedHeight,
            receivedStride,
            bufferLength);

    private MagnifierCaptureSafeHandle? _handle;
    private int _disposed;
    private readonly object _providerLock = new();
    private readonly List<Func<IntPtr>> _dynamicExcludeProviders = new();
    private readonly List<IntPtr> _dynamicExcludeLastHwnds = new();

    public MagnifierCaptureSource() => _handle = MagnifierCaptureSafeHandle.TryCreate();

    public bool IsReady => _handle is { IsInvalid: false, IsClosed: false } h && h.GetState().Ready;

    private bool IsRunning => _handle is { IsInvalid: false, IsClosed: false } h && h.GetState().Running;

    public void AddExcludeHwnd(IntPtr hwnd)
    {
        if (hwnd == IntPtr.Zero) return;
        _handle?.AddExclude(hwnd);
    }

    public void RemoveExcludeHwnd(IntPtr hwnd)
    {
        if (hwnd == IntPtr.Zero) return;
        lock (_providerLock)
        {
            for (int i = 0; i < _dynamicExcludeLastHwnds.Count; i++)
            {
                if (_dynamicExcludeLastHwnds[i] == hwnd)
                    _dynamicExcludeLastHwnds[i] = IntPtr.Zero;
            }
        }
        _handle?.RemoveExclude(hwnd);
    }

    public void RegisterExcludeHwndProvider(Func<IntPtr>? provider)
    {
        if (provider == null) return;
        lock (_providerLock)
        {
            if (!_dynamicExcludeProviders.Contains(provider))
            {
                _dynamicExcludeProviders.Add(provider);
                _dynamicExcludeLastHwnds.Add(IntPtr.Zero);
            }
        }
    }

    public void UnregisterExcludeHwndProvider(Func<IntPtr>? provider)
    {
        if (provider == null) return;
        lock (_providerLock)
        {
            int idx = _dynamicExcludeProviders.IndexOf(provider);
            if (idx >= 0)
            {
                _dynamicExcludeProviders.RemoveAt(idx);
                _dynamicExcludeLastHwnds.RemoveAt(idx);
            }
        }
    }

    // Providers are polled on each capture or probe; windows they report join the native exclusion list.
    private void PollDynamicExcludeProviders()
    {
        var handle = _handle;
        if (handle is null || handle.IsInvalid || handle.IsClosed) return;
        lock (_providerLock)
        {
            for (int i = 0; i < _dynamicExcludeProviders.Count; i++)
            {
                IntPtr hwnd;
                try { hwnd = _dynamicExcludeProviders[i](); }
                catch { continue; }
                if (hwnd != IntPtr.Zero && hwnd != _dynamicExcludeLastHwnds[i])
                {
                    _dynamicExcludeLastHwnds[i] = hwnd;
                    handle.AddExclude(hwnd);
                }
            }
        }
    }

    private void SetCaptureEnabled(bool enabled) => _handle?.SetCaptureEnabled(enabled);

    public bool Initialize(IntPtr excludeHwnd)
    {
        if (_handle is not { IsInvalid: false, IsClosed: false } handle) return false;
        bool ready = handle.Initialize(excludeHwnd, out int stage);
        if (!ready && stage > 0 && stage < InitFailureMessages.Length)
            RuntimeLog.Log(LogTag, InitFailureMessages[stage]);
        return ready;
    }

    public bool CaptureInto(int x, int y, int w, int h, IntPtr destBits, out int actualX, out int actualY)
    {
        actualX = x;
        actualY = y;
        if (_handle is not { IsInvalid: false, IsClosed: false } handle || destBits == IntPtr.Zero || w <= 0 || h <= 0)
            return false;
        PollDynamicExcludeProviders();
        return handle.CaptureInto(x, y, w, h, destBits);
    }

    public bool CaptureInto(int x, int y, int w, int h, IntPtr destBits) =>
        CaptureInto(x, y, w, h, destBits, out _, out _);

    // Recovery probes must not wait for a callback or interrupt the working backend.
    internal bool HasUsableFrame(int x, int y, int width, int height)
    {
        if (_handle is not { IsInvalid: false, IsClosed: false } handle || width <= 0 || height <= 0)
            return false;
        PollDynamicExcludeProviders();
        return handle.HasUsableFrame(x, y, width, height);
    }

    internal string GetDebugStatus(int x, int y, int width, int height) =>
        _handle is { IsInvalid: false, IsClosed: false } handle
            ? handle.GetDebugStatus(x, y, width, height)
            : "native source unavailable";

    /// <summary>Installs a completed frame without starting the pump thread (BGRA pixels, <paramref name="frameAgeMs"/> old).</summary>
    internal void InstallFrameForTest(bool ready, bool running, int width, int height, byte[] pixels, long frameAgeMs) =>
        _handle?.InstallTestFrame(ready, running, width, height, pixels, frameAgeMs);

    // Signals the pump thread to exit and waits briefly.
    private void StopPumpThread() => _ = _handle?.Stop();

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        var handle = Interlocked.Exchange(ref _handle, null);
        if (handle is null) return;
        handle.Dispose();
        if (!handle.LastDestroyReleased)
        {
            // The pump thread may still call into the callback. The native object is kept alive rather than crash.
            RuntimeLog.Log(LogTag, "Magnifier pump stop exceeded 500ms; native cleanup continues after the pump exits.");
        }
    }
}
