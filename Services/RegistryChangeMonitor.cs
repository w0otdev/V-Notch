using System.Runtime.InteropServices;
using Microsoft.Win32;

namespace VNotch.Services;

// The native thread-pool wait rearms registry notifications before waking the worker.
internal sealed partial class RegistryChangeMonitor : IDisposable
{
    private readonly RegistryKey _hive;
    private readonly string _path;
    private readonly Func<long>? _tickCount;
    private readonly Action? _onChanged;
    private readonly AutoResetEvent _changed = new(false);
    private readonly RegisteredWaitHandle? _wait;
    private readonly object _sync = new();
    [ThreadStatic]
    private static RegistryChangeMonitor? s_currentCallbackMonitor;
    private bool _disposed;
    private int _inFlightCallbacks;
    private long _nextRetry;
    private WatchHandle? _handle;
    private sealed class WatchHandle() : Microsoft.Win32.SafeHandles.SafeHandleZeroOrMinusOneIsInvalid(true)
    {
        protected override bool ReleaseHandle() => vn_registry_watch_close(handle.ToInt64()) == 0;
    }

    [LibraryImport("VNotch.Native.dll", StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_registry_watch_create(Microsoft.Win32.SafeHandles.SafeRegistryHandle hive, string path, int length,
        Microsoft.Win32.SafeHandles.SafeWaitHandle signal, out WatchHandle handle);
    [LibraryImport("VNotch.Native.dll")]
    private static partial int vn_registry_watch_consume(WatchHandle handle, out byte changed);
    [LibraryImport("VNotch.Native.dll")]
    private static partial int vn_registry_watch_close(long handle);

    internal RegistryChangeMonitor(RegistryKey hive, string path, Func<long>? tickCount = null, Action? onChanged = null)
    {
        _hive = hive; _path = path; _tickCount = tickCount; _onChanged = onChanged;
        if (onChanged != null)
            _wait = ThreadPool.RegisterWaitForSingleObject(_changed, static (state, _) => ((RegistryChangeMonitor)state!).OnWaitSignaled(),
                this, Timeout.Infinite, false);
    }

    private void OnWaitSignaled()
    {
        Action? callback;
        lock (_sync)
        {
            if (_disposed || _onChanged == null) return;
            callback = _onChanged;
            _inFlightCallbacks++;
        }

        var previous = s_currentCallbackMonitor;
        s_currentCallbackMonitor = this;
        try
        {
            callback();
        }
        finally
        {
            s_currentCallbackMonitor = previous;
            lock (_sync)
            {
                if (--_inFlightCallbacks == 0 && _disposed)
                    Monitor.PulseAll(_sync);
            }
        }
    }

    internal bool ConsumeChange()
    {
        lock (_sync) return !_disposed && ConsumeChangeLocked();
    }

    private bool ConsumeChangeLocked()
    {
        long now = _tickCount?.Invoke() ?? Environment.TickCount64;
        if (_handle == null && now < _nextRetry) return false;
        if (_handle == null)
            vn_registry_watch_create(_hive.Handle, _path, _path.Length, _changed.SafeWaitHandle, out _handle);
        if (!_handle.IsInvalid && vn_registry_watch_consume(_handle, out byte changed) == 0) return changed != 0;
        _handle.Dispose();
        _handle = null;
        _nextRetry = now + 30_000;
        return true;
    }

    public void Dispose()
    {
        WatchHandle? handle;
        lock (_sync)
        {
            if (_disposed) return;
            _disposed = true;
            handle = _handle;
            _handle = null;
        }
        handle?.Dispose();
        if (_wait != null)
        {
            using var unregistered = new ManualResetEvent(false);
            if (_wait.Unregister(unregistered))
                unregistered.WaitOne();
        }
        if (s_currentCallbackMonitor != this)
        {
            lock (_sync)
            {
                while (_inFlightCallbacks > 0)
                    Monitor.Wait(_sync);
            }
        }
        _changed.Dispose();
    }
}
