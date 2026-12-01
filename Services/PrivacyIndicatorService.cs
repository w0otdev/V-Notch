using System.Text.Json;
using System.Windows;
using System.Windows.Threading;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin WPF shell adapter over Rust ABI 2.2 <c>PrivacyMonitorHandle</c>.
/// </summary>
public sealed class PrivacyIndicatorService : IDisposable
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true,
    };

    private readonly Dispatcher _dispatcher;
    private readonly M05SessionChannel _session = new();
    private readonly PrivacyMonitorHandle _handle;
    private readonly IDisposable _subscription;
    private readonly object _lifecycleLock = new();
    private PrivacyIndicatorState _currentState = PrivacyIndicatorState.Empty;
    private bool _started;
    private bool _disposed;
    private volatile bool _ignoreNativeEventsForTests;

    public PrivacyIndicatorService(TimeSpan? pollInterval = null)
    {
        _dispatcher = Application.Current?.Dispatcher ?? Dispatcher.CurrentDispatcher;
        uint pollMs = (uint)Math.Clamp((pollInterval ?? TimeSpan.FromSeconds(1)).TotalMilliseconds, 250, 10_000);
        _handle = PrivacyMonitorHandle.Create(_session.SessionId, pollMs);
        _subscription = _session.Subscribe(OnNativeEvent);
    }

    public event EventHandler<PrivacyIndicatorState>? StateChanged;

    public PrivacyIndicatorState CurrentState
    {
        get => Volatile.Read(ref _currentState);
        private set => Volatile.Write(ref _currentState, value);
    }

    internal Task CleanupCompletion => Task.CompletedTask;

    public void Start()
    {
        lock (_lifecycleLock)
        {
            if (_disposed || _started)
            {
                return;
            }

            _started = true;
            CurrentState = PrivacyIndicatorState.Empty;
        }

        _handle.SetEnabled(true);
    }

    public void Stop()
    {
        lock (_lifecycleLock)
        {
            if (!_started)
            {
                return;
            }

            _started = false;
            _ignoreNativeEventsForTests = false;
        }

        if (!_disposed)
        {
            _handle.SetEnabled(false);
        }

        PublishState(PrivacyIndicatorState.Empty);
    }

    internal PrivacyIndicatorState PollSnapshot()
    {
        lock (_lifecycleLock)
        {
            if (_disposed)
            {
                return PrivacyIndicatorState.Empty;
            }
        }

        string json = _handle.SnapshotStateJson();
        PrivacySnapshotDto? dto = JsonSerializer.Deserialize<PrivacySnapshotDto>(json, JsonOptions);
        PrivacyIndicatorState state = ToState(dto);
        PublishState(state);
        return state;
    }

    internal void PublishTestState(PrivacyIndicatorState next)
    {
        _ignoreNativeEventsForTests = true;
        DispatchState(next);
    }

    public void Dispose()
    {
        lock (_lifecycleLock)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _started = false;
            _ignoreNativeEventsForTests = false;
        }

        _subscription.Dispose();
        _handle.Dispose();
        _session.Dispose();
    }

    private void OnNativeEvent(string kind, JsonElement ev)
    {
        if (_ignoreNativeEventsForTests || kind != "privacyChanged")
        {
            return;
        }

        PrivacySnapshotDto? dto = ev.Deserialize<PrivacySnapshotDto>(JsonOptions);
        PrivacyIndicatorState next = ToState(dto);
        DispatchState(next);
    }

    private void DispatchState(PrivacyIndicatorState next)
    {
        lock (_lifecycleLock)
        {
            if (_disposed || !_started)
            {
                return;
            }
        }

        if (_dispatcher.HasShutdownStarted)
        {
            return;
        }

        if (_dispatcher.CheckAccess())
        {
            PublishState(next);
        }
        else
        {
            _dispatcher.BeginInvoke(DispatcherPriority.Normal, () => PublishState(next));
        }
    }

    private void PublishState(PrivacyIndicatorState next)
    {
        lock (_lifecycleLock)
        {
            if (_disposed || (!_started && next.AnyInUse) || next.Equals(CurrentState))
            {
                return;
            }

            CurrentState = next;
        }

        StateChanged?.Invoke(this, next);
    }

    private static PrivacyIndicatorState ToState(PrivacySnapshotDto? dto)
    {
        if (dto is null || !dto.IsEnabled)
        {
            return PrivacyIndicatorState.Empty;
        }

        string[] micApps = dto.MicSignalActive && dto.MicApps is { Count: > 0 }
            ? [.. dto.MicApps]
            : Array.Empty<string>();
        string[] camApps = dto.CameraApps is { Count: > 0 } ? [.. dto.CameraApps] : Array.Empty<string>();
        string[] locApps = dto.LocationApps is { Count: > 0 } ? [.. dto.LocationApps] : Array.Empty<string>();

        return new PrivacyIndicatorState(
            MicrophoneInUse: dto.MicSignalActive,
            CameraInUse: camApps.Length > 0,
            ScreenRecordingActive: dto.ScreenRecordingActive,
            MicrophoneConsumers: micApps,
            CameraConsumers: camApps)
        {
            LocationInUse = dto.LocationInUse,
            LocationConsumers = locApps,
        };
    }

    private sealed class PrivacySnapshotDto
    {
        public bool IsEnabled { get; set; }
        public List<string>? CameraApps { get; set; }
        public List<string>? MicApps { get; set; }
        public List<string>? ScreenApps { get; set; }
        public List<string>? LocationApps { get; set; }
        public bool MicSignalActive { get; set; }
        public bool ScreenRecordingActive { get; set; }
        public bool LocationInUse { get; set; }
    }
}
