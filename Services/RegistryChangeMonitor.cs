using Microsoft.Win32;
using VNotch.Interop;

namespace VNotch.Services;

internal sealed class RegistryChangeMonitor : IDisposable
{
    private const long RetryCooldownMs = 30_000;
    private const int FastPollIntervalMs = 15;
    private const int IdlePollIntervalMs = 150;
    private const long FastPollBurstMs = 500;

    private readonly RegistryKey _hive;
    private readonly string _path;
    private readonly Func<long>? _tickCount;
    private readonly Action? _onChanged;
    private readonly object _sync = new();
    private readonly ManualResetEventSlim? _stopEvent;
    private readonly Thread? _pollThread;

    [ThreadStatic]
    private static RegistryChangeMonitor? s_currentCallbackMonitor;

    private ShellEventsSafeHandle? _events;
    private RegistryWatchSafeHandle? _handle;
    private bool _disposed;
    private int _inFlightCallbacks;
    private long _nextRetry;
    private long _fastPollUntilTick;

    internal RegistryChangeMonitor(
        RegistryKey hive,
        string path,
        Func<long>? tickCount = null,
        Action? onChanged = null)
    {
        _hive = hive;
        _path = path;
        _tickCount = tickCount;
        _onChanged = onChanged;
        if (onChanged != null)
        {
            _events = ShellEventsSafeHandle.Create(IntPtr.Zero);
            _stopEvent = new ManualResetEventSlim(false);
            _pollThread = new Thread(PollEventsLoop)
            {
                IsBackground = true,
                Name = "VNotch registry watch poll"
            };
            _pollThread.Start();
        }
    }

    internal bool ConsumeChange()
    {
        lock (_sync)
        {
            return !_disposed && ConsumeChangeLocked();
        }
    }

    public void Dispose()
    {
        RegistryWatchSafeHandle? handle;
        ShellEventsSafeHandle? events = null;
        lock (_sync)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            handle = _handle;
            _handle = null;
            if (_pollThread == null)
            {
                events = _events;
                _events = null;
            }
        }

        _stopEvent?.Set();
        handle?.Dispose();

        if (_pollThread != null && s_currentCallbackMonitor != this)
        {
            _pollThread.Join();
        }

        if (s_currentCallbackMonitor != this)
        {
            lock (_sync)
            {
                while (_inFlightCallbacks > 0)
                {
                    Monitor.Wait(_sync);
                }
            }
        }

        if (_pollThread == null)
        {
            events?.Dispose();
            _stopEvent?.Dispose();
        }
    }

    private bool ConsumeChangeLocked()
    {
        long now = _tickCount?.Invoke() ?? Environment.TickCount64;
        if (_handle == null && now < _nextRetry)
        {
            return false;
        }

        if (_handle == null && !TryCreateWatchLocked())
        {
            _nextRetry = now + RetryCooldownMs;
            return true;
        }

        try
        {
            if (_handle is { IsInvalid: false, IsClosed: false })
            {
                Volatile.Write(ref _fastPollUntilTick, Environment.TickCount64 + FastPollBurstMs);
                return _handle.ConsumeChanged();
            }
        }
        catch (Exception)
        {
            // Fall through to cooldown backoff below.
        }

        _handle?.Dispose();
        _handle = null;
        _nextRetry = now + RetryCooldownMs;
        return true;
    }

    private bool TryCreateWatchLocked()
    {
        if (!TryMapHiveId(_hive, out uint hiveId))
        {
            return false;
        }

        long session = _events is { IsInvalid: false, IsClosed: false }
            ? (long)_events.DangerousGetHandle()
            : 0;
        try
        {
            _handle = RegistryWatchSafeHandle.Create(hiveId, _path, session, watchTag: 1);
            return true;
        }
        catch (Exception)
        {
            _handle = null;
            return false;
        }
    }

    private void PollEventsLoop()
    {
        try
        {
            while (_stopEvent != null && !_stopEvent.IsSet)
            {
                if (TryReadRegistryChangeEvent())
                {
                    Volatile.Write(ref _fastPollUntilTick, Environment.TickCount64 + FastPollBurstMs);
                    InvokeChangeCallback();
                }

                int waitMs = Environment.TickCount64 < Volatile.Read(ref _fastPollUntilTick)
                    ? FastPollIntervalMs
                    : IdlePollIntervalMs;
                if (_stopEvent.Wait(waitMs))
                {
                    break;
                }
            }
        }
        finally
        {
            ShellEventsSafeHandle? events;
            lock (_sync)
            {
                events = _events;
                _events = null;
            }

            events?.Dispose();
            _stopEvent?.Dispose();
        }
    }

    private bool TryReadRegistryChangeEvent()
    {
        ShellEventsSafeHandle? events;
        lock (_sync)
        {
            if (_disposed || _events is null or { IsInvalid: true } or { IsClosed: true })
            {
                return false;
            }

            events = _events;
        }

        try
        {
            var items = events.PollEvents();
            for (int i = 0; i < items.Count; i++)
            {
                if (string.Equals(items[i].Kind, "registryChanged", StringComparison.Ordinal))
                {
                    return true;
                }
            }
        }
        catch (ObjectDisposedException)
        {
            return false;
        }

        return false;
    }

    private void InvokeChangeCallback()
    {
        Action? callback;
        lock (_sync)
        {
            if (_disposed || _onChanged == null)
            {
                return;
            }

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
                {
                    Monitor.PulseAll(_sync);
                }
            }
        }
    }

    private static bool TryMapHiveId(RegistryKey hive, out uint hiveId)
    {
        if (ReferenceEquals(hive, Registry.CurrentUser))
        {
            hiveId = 0;
            return true;
        }

        if (ReferenceEquals(hive, Registry.LocalMachine))
        {
            hiveId = 1;
            return true;
        }

        if (ReferenceEquals(hive, Registry.ClassesRoot))
        {
            hiveId = 2;
            return true;
        }

        if (ReferenceEquals(hive, Registry.Users))
        {
            hiveId = 3;
            return true;
        }

        hiveId = 0;
        return false;
    }
}
