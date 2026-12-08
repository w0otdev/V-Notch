using System;
using System.Text.Json;
using System.Threading;
using System.Windows;
using System.Windows.Threading;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin WPF event facade over native Rust M05 <see cref="PowerBtMonitorHandle"/> WinRT AEP Bluetooth watcher.
/// </summary>
public sealed class BluetoothMonitorService : IDisposable
{
    internal const int MaxConsecutiveRestarts = 5;

    private readonly object _gate = new();
    private readonly Dispatcher _dispatcher;
    private readonly M05SessionChannel _session;
    private readonly bool _ownsSession;
    private readonly PowerBtMonitorHandle _handle;
    private IDisposable? _subscription;
    private int _generation;
    private bool _running;
    private volatile bool _disposed;

    public event EventHandler<BluetoothDeviceInfo>? DeviceConnected;
    public event EventHandler<BluetoothDeviceInfo>? DeviceDisconnected;

    public BluetoothMonitorService()
        : this(Application.Current?.Dispatcher ?? Dispatcher.CurrentDispatcher)
    {
    }

    public BluetoothMonitorService(Dispatcher dispatcher)
    {
        _dispatcher = dispatcher ?? throw new ArgumentNullException(nameof(dispatcher));
        bool useShared = Application.Current is not null;
        _session = useShared ? M05SessionChannel.Shared : new M05SessionChannel();
        _ownsSession = !useShared;
        _handle = PowerBtMonitorHandle.Create(_session.SessionId);
    }

    public void Start() => StartInternal(M05Native.BtWatcherOpStartOs, requirePump: true);

    internal void StartSyntheticForTest() =>
        StartInternal(M05Native.BtWatcherOpStartSynthetic, requirePump: false);

    private void StartInternal(uint startOp, bool requirePump)
    {
        lock (_gate)
        {
            if (_disposed || _running)
            {
                return;
            }

            _running = true;
            Interlocked.Increment(ref _generation);
            _subscription ??= _session.Subscribe(OnSessionEvent, requireBackgroundPump: requirePump);
            _handle.WatcherCommand(startOp);
        }
    }

    public void Stop()
    {
        IDisposable? sub;
        lock (_gate)
        {
            Interlocked.Increment(ref _generation);
            _running = false;
            sub = _subscription;
            _subscription = null;
            if (!_handle.IsClosed && !_handle.IsInvalid)
            {
                _handle.WatcherCommand(M05Native.BtWatcherOpStop);
            }
        }

        sub?.Dispose();
    }

    internal void CompleteEnumerationForTest()
    {
        lock (_gate)
        {
            if (_disposed || !_running)
            {
                return;
            }

            _handle.WatcherCommand(M05Native.BtWatcherOpCompleteEnum);
        }
    }

    internal bool IsInitialEnumerationCompleteForTest
    {
        get
        {
            lock (_gate)
            {
                return !_disposed && _running && _handle.WatcherCommand(uint.MaxValue) != 0;
            }
        }
    }

    internal void AddDevice(BluetoothDeviceInfo info)
    {
        ArgumentNullException.ThrowIfNull(info);
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            if (!_running)
            {
                StartSyntheticForTest();
            }

            _handle.WatcherCommand(M05Native.BtWatcherOpDeviceAdded, info.Id, info.Name);
        }

        _session.DrainEvents();
    }

    internal void RemoveDevice(string id)
    {
        lock (_gate)
        {
            if (_disposed || !_running)
            {
                return;
            }

            _handle.WatcherCommand(M05Native.BtWatcherOpDeviceRemoved, id);
        }

        _session.DrainEvents();
    }

    internal bool TryNextRestartDelayForTest(out TimeSpan delay)
    {
        lock (_gate)
        {
            if (_disposed)
            {
                delay = TimeSpan.Zero;
                return false;
            }

            long ms = _handle.WatcherCommand(M05Native.BtWatcherOpNextRestartDelay);
            if (ms < 0)
            {
                delay = TimeSpan.Zero;
                return false;
            }

            delay = TimeSpan.FromMilliseconds(ms);
            return true;
        }
    }

    internal static TimeSpan ComputeRestartDelay(int attempt) =>
        TimeSpan.FromMilliseconds(M05Native.ComputeBtRestartDelayMs(attempt));

    public static BluetoothDeviceType DetectDeviceType(string name) =>
        string.IsNullOrEmpty(name)
            ? BluetoothDeviceType.Unknown
            : (BluetoothDeviceType)M05Native.DetectBtDeviceType(name);

    private void OnSessionEvent(string kind, JsonElement ev)
    {
        if (_disposed || !string.Equals(kind, "btDeviceConnection", StringComparison.Ordinal))
        {
            return;
        }

        int expectedGen;
        lock (_gate)
        {
            if (_disposed || !_running)
            {
                return;
            }

            expectedGen = Volatile.Read(ref _generation);
        }

        bool connected = ev.TryGetProperty("connected", out JsonElement c) && c.ValueKind == JsonValueKind.True;
        string id = ev.TryGetProperty("id", out JsonElement i) ? i.GetString() ?? string.Empty : string.Empty;
        string name = ev.TryGetProperty("name", out JsonElement n) ? n.GetString() ?? string.Empty : string.Empty;
        int devType = ev.TryGetProperty("deviceType", out JsonElement t) && t.TryGetInt32(out int parsed)
            ? parsed
            : 0;

        var info = new BluetoothDeviceInfo
        {
            Id = id,
            Name = name,
            DeviceType = Enum.IsDefined(typeof(BluetoothDeviceType), devType)
                ? (BluetoothDeviceType)devType
                : BluetoothDeviceType.Unknown,
        };

        if (_dispatcher.HasShutdownStarted || _dispatcher.HasShutdownFinished)
        {
            return;
        }

        _dispatcher.BeginInvoke(() =>
        {
            if (_disposed || !_running || Volatile.Read(ref _generation) != expectedGen)
            {
                return;
            }

            if (connected)
            {
                DeviceConnected?.Invoke(this, info);
            }
            else
            {
                DeviceDisconnected?.Invoke(this, info);
            }
        });
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        Stop();
        _handle.Dispose();
        if (_ownsSession)
        {
            _session.Dispose();
        }
    }
}
