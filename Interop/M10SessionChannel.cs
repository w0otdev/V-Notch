using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// Shared process-wide event queue pump for M10 media, lyrics, subtitle, and Spotify Canvas notifications.
/// </summary>
internal sealed class M10SessionChannel : IDisposable
{
    private const int HeadlessPollIntervalMs = 20;

    internal static readonly M10SessionChannel Shared = new();

    private readonly object _sync = new();
    private readonly object _drainGate = new();
    private readonly object _deliverGate = new();
    private readonly MediaEventsSafeHandle _session;
    private readonly List<Action<string, JsonElement>> _subscribers = [];
    private PeriodicTimer? _pollTimer;
    private CancellationTokenSource? _pollCts;
    private nint _wakeHwnd;
    private bool _disposed;

    private M10SessionChannel()
    {
        _session = MediaEventsSafeHandle.Create();
    }

    internal long SessionHandle
    {
        get
        {
            lock (_sync)
            {
                ObjectDisposedException.ThrowIf(_disposed, this);
                return (long)_session.DangerousGetHandle();
            }
        }
    }

    internal nint WakeHwnd
    {
        get
        {
            lock (_sync)
            {
                return _wakeHwnd;
            }
        }
    }

    internal void AttachWakeHwnd(nint hwnd)
    {
        PeriodicTimer? stopTimer = null;
        CancellationTokenSource? stopCts = null;
        bool shouldDrain = false;

        lock (_sync)
        {
            if (_disposed)
            {
                return;
            }

            _wakeHwnd = hwnd;
            _session.SetWakeHwnd(hwnd);

            if (hwnd != 0)
            {
                stopTimer = _pollTimer;
                stopCts = _pollCts;
                _pollTimer = null;
                _pollCts = null;
                shouldDrain = _subscribers.Count > 0;
            }
            else if (_subscribers.Count > 0)
            {
                EnsurePumpStartedLocked();
            }
        }

        stopCts?.Cancel();
        stopTimer?.Dispose();
        stopCts?.Dispose();

        if (shouldDrain)
        {
            DrainEvents();
        }
    }

    internal IDisposable Subscribe(Action<string, JsonElement> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        lock (_sync)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _subscribers.Add(handler);
            if (_wakeHwnd == 0)
            {
                EnsurePumpStartedLocked();
            }
        }

        return new Subscription(this, handler);
    }

    internal ulong SubmitJob(Func<ulong> submit, Action<ulong> registerPending)
    {
        ArgumentNullException.ThrowIfNull(submit);
        ArgumentNullException.ThrowIfNull(registerPending);

        lock (_drainGate)
        {
            ulong jobId = submit();
            if (jobId != 0)
            {
                registerPending(jobId);
            }

            return jobId;
        }
    }

    internal void DrainEvents()
    {
        lock (_deliverGate)
        {
            List<(string Kind, JsonElement Root)> events;
            Action<string, JsonElement>[] snapshot;

            lock (_drainGate)
            {
                lock (_sync)
                {
                    if (_disposed || _session.IsClosed || _session.IsInvalid || _subscribers.Count == 0)
                    {
                        return;
                    }

                    snapshot = [.. _subscribers];
                }

                events = _session.DrainEvents();
            }

            if (events.Count == 0)
            {
                return;
            }

            foreach ((string kind, JsonElement root) in events)
            {
                foreach (Action<string, JsonElement> subscriber in snapshot)
                {
                    subscriber(kind, root);
                }
            }
        }
    }

    public void Dispose()
    {
        PeriodicTimer? timer;
        CancellationTokenSource? cts;
        lock (_sync)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _subscribers.Clear();
            timer = _pollTimer;
            cts = _pollCts;
            _pollTimer = null;
            _pollCts = null;
            if (_wakeHwnd != 0)
            {
                _session.SetWakeHwnd(0);
                _wakeHwnd = 0;
            }
        }

        cts?.Cancel();
        timer?.Dispose();
        cts?.Dispose();
        _session.Dispose();
    }

    private void EnsurePumpStartedLocked()
    {
        if (_pollTimer is not null)
        {
            return;
        }

        _pollCts = new CancellationTokenSource();
        _pollTimer = new PeriodicTimer(TimeSpan.FromMilliseconds(HeadlessPollIntervalMs));
        _ = RunPumpAsync(_pollTimer, _pollCts.Token);
    }

    private void StopPumpIfEmptyLocked()
    {
        if (_subscribers.Count > 0 || _pollTimer is null)
        {
            return;
        }

        CancellationTokenSource? cts = _pollCts;
        PeriodicTimer timer = _pollTimer;
        _pollCts = null;
        _pollTimer = null;
        cts?.Cancel();
        timer.Dispose();
        cts?.Dispose();
    }

    private async Task RunPumpAsync(PeriodicTimer timer, CancellationToken ct)
    {
        try
        {
            while (await timer.WaitForNextTickAsync(ct).ConfigureAwait(false))
            {
                DrainEvents();
            }
        }
        catch (OperationCanceledException)
        {
        }
        catch (ObjectDisposedException)
        {
        }
    }

    private void Unsubscribe(Action<string, JsonElement> handler)
    {
        lock (_sync)
        {
            _subscribers.Remove(handler);
            StopPumpIfEmptyLocked();
        }
    }

    private sealed class Subscription(M10SessionChannel owner, Action<string, JsonElement> handler) : IDisposable
    {
        private int _disposed;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) == 0)
            {
                owner.Unsubscribe(handler);
            }
        }
    }
}
