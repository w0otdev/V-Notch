using System.Text.Json;
using VNotch.Interop;
using VNotch.Services;
using VNotch.ViewModels;

namespace VNotch.Controllers;

public sealed class CountdownCompletedEventArgs(long runId) : EventArgs
{
    public long RunId { get; } = runId;
}

public sealed class CountdownController : IDisposable
{
    private const string LogTag = "COUNTDOWN-CONTROLLER";

    private readonly TimerViewModel _viewModel;
    private readonly Action<Action> _runOnUi;
    private readonly M05SessionChannel _channel;
    private readonly CountdownHandle _handle;
    private readonly IDisposable _subscription;

    private long _runSeq;
    private int _tickPending;
    private bool _hasFiredCompletedForRun;
    private bool _disposed;

    public CountdownController(TimerViewModel viewModel, Action<Action> runOnUi)
    {
        ArgumentNullException.ThrowIfNull(viewModel);
        ArgumentNullException.ThrowIfNull(runOnUi);
        _viewModel = viewModel;
        _runOnUi = runOnUi;
        _channel = new M05SessionChannel();
        _handle = CountdownHandle.Create(_channel.SessionId);
        if (_viewModel.Duration != TimeSpan.FromMinutes(25))
        {
            M05Native.VnCountdownSnapshotPod snap = _handle.Command(
                M05Native.CountdownOpSetCustomTicks,
                _viewModel.Duration.Ticks);
            SyncSnapshot(snap);
        }

        _subscription = _channel.Subscribe(OnSessionEvent);
    }

    public event EventHandler<CountdownCompletedEventArgs>? Completed;

    public event EventHandler? Tick;

    public bool IsRunning => _viewModel.IsRunning;

    public TimeSpan Duration => _viewModel.Duration;

    public TimeSpan Remaining => _viewModel.Remaining;

    public TimerViewModel ViewModel => _viewModel;

    public void Start()
    {
        if (_disposed)
        {
            return;
        }

        Interlocked.Increment(ref _runSeq);
        Volatile.Write(ref _tickPending, 0);
        _hasFiredCompletedForRun = false;
        M05Native.VnCountdownSnapshotPod snap = _handle.Command(M05Native.CountdownOpStart);
        SyncSnapshot(snap);
        RuntimeLog.Log(LogTag, $"Countdown run #{snap.ActiveRunId} started ({_viewModel.Duration})");
    }

    public void Pause()
    {
        if (_disposed || !_viewModel.IsRunning)
        {
            return;
        }

        Interlocked.Increment(ref _runSeq);
        M05Native.VnCountdownSnapshotPod snap = _handle.Command(M05Native.CountdownOpPause);
        SyncSnapshot(snap);
        RuntimeLog.Log(LogTag, $"Countdown run #{snap.ActiveRunId} paused (Remaining: {_viewModel.Remaining})");
        if (snap.CompletedEdge != 0 && !_hasFiredCompletedForRun)
        {
            _hasFiredCompletedForRun = true;
            TriggerCompleted(snap.ActiveRunId);
        }
    }

    public void Resume()
    {
        if (_disposed || _viewModel.IsRunning || _viewModel.Remaining <= TimeSpan.Zero)
        {
            return;
        }

        Interlocked.Increment(ref _runSeq);
        Volatile.Write(ref _tickPending, 0);
        M05Native.VnCountdownSnapshotPod snap = _handle.Command(M05Native.CountdownOpResume);
        SyncSnapshot(snap);
        RuntimeLog.Log(LogTag, $"Countdown run #{snap.ActiveRunId} resumed");
    }

    public void Reset()
    {
        if (_disposed)
        {
            return;
        }

        Interlocked.Increment(ref _runSeq);
        Volatile.Write(ref _tickPending, 0);
        _hasFiredCompletedForRun = false;
        M05Native.VnCountdownSnapshotPod snap = _handle.Command(M05Native.CountdownOpReset);
        SyncSnapshot(snap);
        RuntimeLog.Log(LogTag, $"Countdown reset (Duration: {_viewModel.Duration})");
    }

    public bool AdjustDuration(int direction)
    {
        if (_disposed || _viewModel.IsRunning)
        {
            return false;
        }

        long previousTicks = _viewModel.Duration.Ticks;
        M05Native.VnCountdownSnapshotPod snap = _handle.Command(
            M05Native.CountdownOpAdjustDuration,
            direction);
        SyncSnapshot(snap);
        return snap.DurationTicks != previousTicks;
    }

    public bool SetCustomDuration(TimeSpan duration)
    {
        if (_disposed)
        {
            return false;
        }

        Interlocked.Increment(ref _runSeq);
        Volatile.Write(ref _tickPending, 0);
        _hasFiredCompletedForRun = false;
        M05Native.VnCountdownSnapshotPod snap = _handle.Command(
            M05Native.CountdownOpSetCustomTicks,
            duration.Ticks);
        SyncSnapshot(snap);
        return true;
    }

    public bool Advance(long? nowTicks = null)
    {
        if (_disposed || !_viewModel.IsRunning)
        {
            return false;
        }

        M05Native.VnCountdownSnapshotPod snap = _handle.Command(
            M05Native.CountdownOpTick,
            nowTicks ?? 0);
        SyncSnapshot(snap);
        Tick?.Invoke(this, EventArgs.Empty);
        if (snap.CompletedEdge != 0 && !_hasFiredCompletedForRun)
        {
            _hasFiredCompletedForRun = true;
            TriggerCompleted(snap.ActiveRunId);
            return true;
        }

        return false;
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        Interlocked.Increment(ref _runSeq);
        _subscription.Dispose();
        _channel.Dispose();
        _handle.Dispose();
    }

    private void OnSessionEvent(string kind, JsonElement _)
    {
        if (kind != "countdownTick" || _disposed || !_viewModel.IsRunning)
        {
            return;
        }

        long scheduledSeq = Volatile.Read(ref _runSeq);
        if (Interlocked.CompareExchange(ref _tickPending, 1, 0) != 0)
        {
            return;
        }

        _runOnUi(() =>
        {
            try
            {
                if (!_disposed && Volatile.Read(ref _runSeq) == scheduledSeq)
                {
                    Advance();
                }
            }
            finally
            {
                Volatile.Write(ref _tickPending, 0);
            }
        });
    }

    private void SyncSnapshot(in M05Native.VnCountdownSnapshotPod snap) =>
        _viewModel.ApplySnapshot(
            TimeSpan.FromTicks(snap.DurationTicks),
            TimeSpan.FromTicks(snap.RemainingTicks),
            snap.IsRunning != 0);

    private void TriggerCompleted(long runId)
    {
        RuntimeLog.Log(LogTag, $"Countdown run #{runId} completed!");
        Completed?.Invoke(this, new CountdownCompletedEventArgs(runId));
    }
}
