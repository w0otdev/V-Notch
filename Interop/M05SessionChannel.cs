using System.Text.Json;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// Per-session M05 event queue bridge over <c>vn_m05_poll_events</c> and <c>vn_m05_set_wake_hwnd</c>.
/// </summary>
internal sealed class M05SessionChannel : IDisposable
{
    internal const int WakeMessage = 0x8101;
    private const int HeadlessPollIntervalMs = 20;
    private const uint DefaultMaxBatch = 256;

    private static long _nextSessionId;

    private readonly object _gate = new();
    private readonly List<Action<string, JsonElement>> _handlers = [];
    private Action<string, JsonElement>[] _handlerSnapshot = [];
    private CancellationTokenSource? _pumpCts;
    private Task? _pumpTask;
    private nint _wakeHwnd;
    private bool _backgroundPumpEnabled = true;
    private bool _disposed;

    internal M05SessionChannel()
    {
        SessionId = Interlocked.Increment(ref _nextSessionId);
    }

    internal static M05SessionChannel Shared { get; } = new();

    internal long SessionId { get; }

    internal IDisposable Subscribe(Action<string, JsonElement> handler, bool requireBackgroundPump = true)
    {
        ArgumentNullException.ThrowIfNull(handler);
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _handlers.Add(handler);
            _handlerSnapshot = [.. _handlers];
            _backgroundPumpEnabled = requireBackgroundPump;
            if (requireBackgroundPump && _wakeHwnd == 0)
            {
                EnsurePumpLocked();
            }
        }

        return new Subscription(this, handler);
    }

    internal void SetBackgroundPumpEnabled(bool enabled)
    {
        CancellationTokenSource? stopCts = null;
        lock (_gate)
        {
            if (_disposed || _backgroundPumpEnabled == enabled)
            {
                return;
            }

            _backgroundPumpEnabled = enabled;
            if (enabled)
            {
                if (_wakeHwnd == 0 && _handlers.Count > 0)
                {
                    EnsurePumpLocked();
                }
            }
            else
            {
                stopCts = _pumpCts;
                _pumpCts = null;
                _pumpTask = null;
            }
        }

        stopCts?.Cancel();
    }

    internal void AttachWakeHwnd(nint hwnd)
    {
        CancellationTokenSource? stopCts = null;
        bool shouldDrain = false;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _wakeHwnd = hwnd;
            if (hwnd != 0)
            {
                stopCts = _pumpCts;
                _pumpCts = null;
                _pumpTask = null;
                shouldDrain = _handlers.Count > 0;
            }
            else if (_backgroundPumpEnabled && _handlers.Count > 0)
            {
                EnsurePumpLocked();
            }

            M05Native.SetSessionWakeHwnd(SessionId, hwnd);
        }

        stopCts?.Cancel();
        if (shouldDrain)
        {
            DrainEvents();
        }
    }

    internal void DrainEvents()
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

        using JsonDocument? doc = M05Native.PollSessionEventsDoc(SessionId, DefaultMaxBatch);
        if (doc is null || doc.RootElement.ValueKind != JsonValueKind.Array)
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
                    RuntimeLog.Error("M05-CHANNEL", ex, $"Subscriber failed handling M05 event '{kind}'");
                }
            }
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
            cts = _pumpCts;
            _pumpCts = null;
            _pumpTask = null;
            if (_wakeHwnd != 0)
            {
                M05Native.SetSessionWakeHwnd(SessionId, 0);
                _wakeHwnd = 0;
            }
        }

        cts?.Cancel();
    }

    private void Unsubscribe(Action<string, JsonElement> handler)
    {
        CancellationTokenSource? stopCts = null;
        lock (_gate)
        {
            _handlers.Remove(handler);
            _handlerSnapshot = _handlers.Count == 0 ? [] : [.. _handlers];
            if (_handlers.Count == 0)
            {
                stopCts = _pumpCts;
                _pumpCts = null;
                _pumpTask = null;
            }
        }

        stopCts?.Cancel();
    }

    private void EnsurePumpLocked()
    {
        if (_pumpCts != null)
        {
            return;
        }

        var cts = new CancellationTokenSource();
        _pumpCts = cts;
        _pumpTask = Task.Run(() => PumpLoopAsync(cts));
    }

    private async Task PumpLoopAsync(CancellationTokenSource cts)
    {
        CancellationToken token = cts.Token;
        try
        {
            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(HeadlessPollIntervalMs));
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                DrainEvents();
            }
        }
        catch (OperationCanceledException)
        {
            // Normal shutdown when disposed or wake HWND attaches.
        }
        finally
        {
            cts.Dispose();
        }
    }

    private sealed class Subscription(M05SessionChannel owner, Action<string, JsonElement> handler) : IDisposable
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
