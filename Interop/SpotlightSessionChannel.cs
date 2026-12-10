using System.Text.Json;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// Event dispatcher over <see cref="SpotlightEventSessionHandle"/> with activity-gated background polling.
/// </summary>
internal sealed class SpotlightSessionChannel : IDisposable
{
    private const int PollIntervalMs = 8;
    private const uint DefaultMaxBatch = 256;

    private readonly object _dispatchGate = new();
    private readonly object _gate = new();
    private readonly List<Action<string, JsonElement>> _handlers = [];
    private Action<string, JsonElement>[] _handlerSnapshot = [];
    private readonly SpotlightEventSessionHandle _session;
    private CancellationTokenSource? _pumpCts;
    private int _activeWorkCount;
    private bool _disposed;

    internal SpotlightSessionChannel(nint targetHwnd = 0)
    {
        _session = SpotlightEventSessionHandle.Create(targetHwnd);
    }

    internal long SessionId
    {
        get
        {
            lock (_gate)
            {
                return _disposed ? 0 : _session.SessionId;
            }
        }
    }

    internal IDisposable Subscribe(Action<string, JsonElement> handler)
    {
        ArgumentNullException.ThrowIfNull(handler);
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _handlers.Add(handler);
            _handlerSnapshot = [.. _handlers];
        }

        return new Subscription(this, handler);
    }

    internal IDisposable BeginActivity()
    {
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _activeWorkCount++;
            EnsurePumpLocked();
        }

        return new ActivityLease(this);
    }

    internal T SubmitSerialized<T>(Func<T> submit)
    {
        ArgumentNullException.ThrowIfNull(submit);
        // Hold the dispatch gate across submit + ID publication so PollEventsJson cannot drop early events.
        lock (_dispatchGate)
        {
            return submit();
        }
    }

    internal void DrainEvents()
    {
        lock (_dispatchGate)
        {
            Action<string, JsonElement>[] snapshot;
            JsonDocument? doc;
            lock (_gate)
            {
                if (_disposed || _handlerSnapshot.Length == 0)
                {
                    return;
                }

                snapshot = _handlerSnapshot;
                doc = _session.PollEventsDoc(DefaultMaxBatch);
            }

            using (doc)
            {
                if (doc is not null)
                {
                    DispatchDoc(doc, snapshot);
                }
            }
        }
    }

    internal void DispatchSerializedEvents(string json)
    {
        lock (_dispatchGate)
        {
            Action<string, JsonElement>[] snapshot;
            lock (_gate)
            {
                if (_disposed || _handlerSnapshot.Length == 0)
                {
                    return;
                }

                snapshot = _handlerSnapshot;
            }

            DispatchEvents(json, snapshot);
        }
    }

    public void Dispose()
    {
        CancellationTokenSource? cts;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _handlers.Clear();
            _handlerSnapshot = [];
            _activeWorkCount = 0;
            cts = _pumpCts;
            _pumpCts = null;
        }

        cts?.Cancel();
        _session.Dispose();
    }

    private static void DispatchEvents(string json, Action<string, JsonElement>[] snapshot)
    {
        if (string.IsNullOrEmpty(json) || json == "[]")
        {
            return;
        }

        using var doc = JsonDocument.Parse(json);
        DispatchDoc(doc, snapshot);
    }

    private static void DispatchDoc(JsonDocument doc, Action<string, JsonElement>[] snapshot)
    {
        if (doc.RootElement.ValueKind != JsonValueKind.Array)
        {
            return;
        }

        foreach (JsonElement ev in doc.RootElement.EnumerateArray())
        {
            if (!ev.TryGetProperty("kind", out JsonElement kindProp) ||
                kindProp.ValueKind != JsonValueKind.String)
            {
                continue;
            }

            string kind = kindProp.GetString() ?? string.Empty;
            foreach (Action<string, JsonElement> handler in snapshot)
            {
                try
                {
                    handler(kind, ev);
                }
                catch (Exception ex)
                {
                    RuntimeLog.Error("SPOTLIGHT-CHANNEL", ex, $"Subscriber failed handling Spotlight event '{kind}'");
                }
            }
        }
    }

    private void EndActivity()
    {
        CancellationTokenSource? stopCts = null;
        lock (_gate)
        {
            if (_disposed || _activeWorkCount <= 0)
            {
                return;
            }

            _activeWorkCount--;
            if (_activeWorkCount == 0)
            {
                stopCts = _pumpCts;
                _pumpCts = null;
            }
        }

        stopCts?.Cancel();
    }

    private void Unsubscribe(Action<string, JsonElement> handler)
    {
        lock (_gate)
        {
            _handlers.Remove(handler);
            _handlerSnapshot = _handlers.Count == 0 ? [] : [.. _handlers];
        }
    }

    private void EnsurePumpLocked()
    {
        if (_pumpCts != null || _activeWorkCount == 0)
        {
            return;
        }

        var cts = new CancellationTokenSource();
        _pumpCts = cts;
        _ = Task.Run(() => PumpLoopAsync(cts));
    }

    private async Task PumpLoopAsync(CancellationTokenSource cts)
    {
        CancellationToken token = cts.Token;
        try
        {
            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(PollIntervalMs));
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                DrainEvents();
            }
        }
        catch (OperationCanceledException)
        {
            // Expected when active operations finish or channel disposes.
        }
        finally
        {
            cts.Dispose();
        }
    }

    private sealed class Subscription(SpotlightSessionChannel owner, Action<string, JsonElement> handler) : IDisposable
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

    private sealed class ActivityLease(SpotlightSessionChannel owner) : IDisposable
    {
        private int _disposed;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) == 0)
            {
                owner.EndActivity();
            }
        }
    }
}
