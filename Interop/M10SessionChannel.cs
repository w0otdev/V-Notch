using System.Text.Json;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// Shared process-wide event queue pump for M10 media, lyrics, subtitle, and Spotify Canvas notifications.
/// </summary>
internal sealed class M10SessionChannel : IDisposable
{
    private const int HeadlessPollIntervalMs = 20;
    internal static readonly TimeSpan JobTimeout = TimeSpan.FromSeconds(30);

    internal static readonly M10SessionChannel Shared = new();

    private readonly object _sync = new();
    private readonly object _drainGate = new();
    private readonly object _deliverGate = new();
    private readonly MediaEventsSafeHandle _session;
    private readonly List<Action<string, JsonElement>> _subscribers = [];
    private Action<string, JsonElement>[] _subscriberSnapshot = [];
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
                stopCts = _pollCts;
                _pollCts = null;
                shouldDrain = _subscribers.Count > 0;
            }
            else if (_subscribers.Count > 0)
            {
                EnsurePumpStartedLocked();
            }
        }

        stopCts?.Cancel();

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
            _subscriberSnapshot = [.. _subscribers];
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
            IReadOnlyList<(string Kind, JsonElement Root)> events;
            Action<string, JsonElement>[] snapshot;

            lock (_drainGate)
            {
                lock (_sync)
                {
                    if (_disposed || _session.IsClosed || _session.IsInvalid || _subscriberSnapshot.Length == 0)
                    {
                        return;
                    }

                    snapshot = _subscriberSnapshot;
                }

                events = _session.DrainEvents();
            }

            if (events.Count == 0)
            {
                return;
            }

            for (int i = 0; i < events.Count; i++)
            {
                var (kind, root) = events[i];
                foreach (Action<string, JsonElement> subscriber in snapshot)
                {
                    try
                    {
                        subscriber(kind, root);
                    }
                    catch (Exception ex)
                    {
                        RuntimeLog.Error("M10-CHANNEL", ex, $"Subscriber failed handling M10 event '{kind}'");
                    }
                }
            }
        }
    }

    public void Dispose()
    {
        CancellationTokenSource? cts;
        lock (_sync)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _subscribers.Clear();
            _subscriberSnapshot = [];
            cts = _pollCts;
            _pollCts = null;
            if (_wakeHwnd != 0)
            {
                _session.SetWakeHwnd(0);
                _wakeHwnd = 0;
            }
        }

        cts?.Cancel();
        _session.Dispose();
    }

    private void EnsurePumpStartedLocked()
    {
        if (_pollCts is not null)
        {
            return;
        }

        var cts = new CancellationTokenSource();
        var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(HeadlessPollIntervalMs));
        _pollCts = cts;
        _ = RunPumpAsync(timer, cts);
    }

    private CancellationTokenSource? DetachPumpIfEmptyLocked()
    {
        if (_subscribers.Count > 0 || _pollCts is null)
        {
            return null;
        }

        CancellationTokenSource cts = _pollCts;
        _pollCts = null;
        return cts;
    }

    private async Task RunPumpAsync(PeriodicTimer timer, CancellationTokenSource cts)
    {
        CancellationToken ct = cts.Token;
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
        finally
        {
            timer.Dispose();
            cts.Dispose();
        }
    }

    private void Unsubscribe(Action<string, JsonElement> handler)
    {
        CancellationTokenSource? stopCts;
        lock (_sync)
        {
            _subscribers.Remove(handler);
            _subscriberSnapshot = _subscribers.Count == 0 ? [] : [.. _subscribers];
            stopCts = DetachPumpIfEmptyLocked();
        }

        stopCts?.Cancel();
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
