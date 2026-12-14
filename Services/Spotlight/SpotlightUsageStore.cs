using System.IO;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightUsageStore : IAsyncDisposable, IDisposable
{
    private readonly object _flushGate = new();
    private readonly object _disposeGate = new();
    private readonly SemaphoreSlim _ioGate = new(1, 1);
    private readonly SpotlightSearchService? _sharedService;
    private readonly string _usagePath;
    private SpotlightEngineHandle? _standaloneEngine;
    private Task _pendingFlush = Task.CompletedTask;
    private Task? _disposeTask;
    private long _generation;
    private long _clearEpoch;
    private bool _clearedSinceLaunch;
    private volatile bool _enabled = true;
    private int _disposeRequested;
    private bool _disposed;

    public SpotlightUsageStore()
        : this(Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "V-Notch",
            "spotlight-usage.json"))
    {
    }

    internal SpotlightUsageStore(SpotlightSearchService searchService)
    {
        _sharedService = searchService ?? throw new ArgumentNullException(nameof(searchService));
        _usagePath = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "V-Notch",
            "spotlight-usage.json");
        Preferences = new SpotlightPreferences(searchService);
    }

    internal SpotlightUsageStore(string path)
    {
        _usagePath = path ?? throw new ArgumentNullException(nameof(path));
        Preferences = new SpotlightPreferences(Path.ChangeExtension(path, ".preferences.json"));
    }

    public SpotlightPreferences Preferences { get; }

    public bool Enabled
    {
        get => _enabled;
        set
        {
            _enabled = value;
            EnqueueIoWork(() => GetActiveEngine()?.UsageCommand(M09Native.UsageOpSetEnabled, value));
        }
    }

    public void RecordLaunch(SpotlightSearchItem item, string query = "")
    {
        if (!Enabled || Volatile.Read(ref _disposeRequested) != 0)
        {
            return;
        }

        string payload = SerializeLaunchPayload(item, query);
        lock (_flushGate)
        {
            if (_disposed || Volatile.Read(ref _disposeRequested) != 0)
            {
                return;
            }

            _clearedSinceLaunch = false;
            long gen = ++_generation;
            long clearEpoch = _clearEpoch;
            _pendingFlush = ChainWorkAsync(_pendingFlush, () =>
            {
                bool shouldRecord;
                lock (_flushGate)
                {
                    shouldRecord = !_disposed && !_clearedSinceLaunch && clearEpoch == _clearEpoch;
                }

                if (!shouldRecord)
                {
                    return;
                }

                SpotlightEngineHandle engine = ResolveEngine();
                engine.RecordLaunch(payload);
                bool shouldFlush;
                lock (_flushGate)
                {
                    shouldFlush = !_disposed && !_clearedSinceLaunch && gen == _generation;
                }

                if (shouldFlush)
                {
                    engine.UsageCommand(M09Native.UsageOpFlush);
                }
            });
        }
    }

    public void ClearHistory()
    {
        Task pending;
        lock (_flushGate)
        {
            if (_disposed || Volatile.Read(ref _disposeRequested) != 0)
            {
                return;
            }

            _clearedSinceLaunch = true;
            _generation++;
            _clearEpoch++;
            pending = _pendingFlush;
        }

        pending.GetAwaiter().GetResult();
        try
        {
            _ioGate.Wait();
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        try
        {
            if (!_disposed && Volatile.Read(ref _disposeRequested) == 0)
            {
                ResolveEngine().UsageCommand(M09Native.UsageOpClearHistory);
            }
        }
        finally
        {
            _ioGate.Release();
        }
    }

    internal async Task WaitForPendingSavesAsync()
    {
        if (Volatile.Read(ref _disposeRequested) != 0)
        {
            return;
        }

        Task pending;
        lock (_flushGate)
        {
            pending = _pendingFlush;
        }

        await pending.ConfigureAwait(false);
        try
        {
            await _ioGate.WaitAsync().ConfigureAwait(false);
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        try
        {
            bool shouldFlush;
            lock (_flushGate)
            {
                shouldFlush = !_disposed && !_clearedSinceLaunch;
            }

            if (shouldFlush)
            {
                GetActiveEngine()?.UsageCommand(M09Native.UsageOpFlush);
            }
        }
        finally
        {
            _ioGate.Release();
        }

        await Preferences.FlushAsync().ConfigureAwait(false);
    }

    private static string SerializeLaunchPayload(SpotlightSearchItem item, string query) =>
        JsonSerializer.Serialize(new
        {
            item = new
            {
                id = item.Id,
                kind = item.Kind.ToString(),
                title = item.Title,
                subtitle = item.Subtitle,
                target = item.Target,
                icon_path = item.IconPath,
                score = item.Score,
                is_recent = item.IsRecent,
                is_pinned = item.IsPinned,
            },
            query = query ?? string.Empty,
        });

    private void EnqueueIoWork(Action work)
    {
        lock (_flushGate)
        {
            if (_disposed || Volatile.Read(ref _disposeRequested) != 0)
            {
                return;
            }

            _pendingFlush = ChainWorkAsync(_pendingFlush, work);
        }
    }

    private async Task ChainWorkAsync(Task previous, Action work)
    {
        try
        {
            await previous.ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Prior launch history operation failed: {ex.GetType().Name}");
        }

        try
        {
            await _ioGate.WaitAsync().ConfigureAwait(false);
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        try
        {
            if (_disposed)
            {
                return;
            }

            await Task.Run(work).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Launch history operation failed: {ex.GetType().Name}");
        }
        finally
        {
            _ioGate.Release();
        }
    }

    public ValueTask DisposeAsync()
    {
        Interlocked.Exchange(ref _disposeRequested, 1);
        lock (_disposeGate)
        {
            return new ValueTask(_disposeTask ??= DisposeCoreAsync());
        }
    }

    public void Dispose()
    {
        Interlocked.Exchange(ref _disposeRequested, 1);
        Task disposeTask;
        lock (_disposeGate)
        {
            disposeTask = _disposeTask ??= Task.Run(DisposeCoreAsync);
        }

        try
        {
            if (!disposeTask.Wait(TimeSpan.FromSeconds(5)))
            {
                RuntimeLog.Warn("SPOTLIGHT-USAGE", "Timed out waiting for spotlight usage store disposal.");
            }
        }
        catch (AggregateException ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history ({ex.GetBaseException().GetType().Name}).");
        }
    }

    private async Task DisposeCoreAsync()
    {
        Task pending;
        lock (_flushGate)
        {
            pending = _pendingFlush;
        }

        try
        {
            await pending.ConfigureAwait(false);
            await _ioGate.WaitAsync().ConfigureAwait(false);
            try
            {
                FlushAndCloseEngineInsideIoGate();
            }
            finally
            {
                _ioGate.Release();
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history: {ex.GetType().Name}");
        }

        _ioGate.Dispose();
        Preferences.Dispose();
    }

    private void FlushAndCloseEngineInsideIoGate()
    {
        bool shouldFlush;
        lock (_flushGate)
        {
            _disposed = true;
            _generation++;
            shouldFlush = !_clearedSinceLaunch;
        }

        if (shouldFlush)
        {
            GetActiveEngine()?.UsageCommand(M09Native.UsageOpFlush);
        }

        _standaloneEngine?.Dispose();
        _standaloneEngine = null;
    }

    private SpotlightEngineHandle? GetActiveEngine() =>
        _sharedService is { IsDisposed: false } ? _sharedService.Engine : _standaloneEngine;

    private SpotlightEngineHandle ResolveEngine()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_sharedService != null)
        {
            return _sharedService.Engine;
        }

        if (_standaloneEngine != null)
        {
            return _standaloneEngine;
        }

        string config = JsonSerializer.Serialize(new
        {
            usagePath = _usagePath,
        });
        _standaloneEngine = SpotlightEngineHandle.Create(0, config);
        _standaloneEngine.UsageCommand(M09Native.UsageOpSetEnabled, _enabled);
        return _standaloneEngine;
    }

}
