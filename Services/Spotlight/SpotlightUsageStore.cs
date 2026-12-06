using System.IO;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightUsageStore : IAsyncDisposable, IDisposable
{
    private readonly object _flushGate = new();
    private readonly SemaphoreSlim _ioGate = new(1, 1);
    private readonly SpotlightSearchService? _sharedService;
    private readonly string _usagePath;
    private SpotlightEngineHandle? _standaloneEngine;
    private Task _pendingFlush = Task.CompletedTask;
    private long _generation;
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
            if (Volatile.Read(ref _disposeRequested) != 0)
            {
                return;
            }

            try
            {
                _ioGate.Wait();
                try
                {
                    if (!_disposed)
                    {
                        GetActiveEngine()?.UsageCommand(M09Native.UsageOpSetEnabled, value);
                    }
                }
                finally
                {
                    _ioGate.Release();
                }
            }
            catch (ObjectDisposedException)
            {
            }
        }
    }

    public void RecordLaunch(SpotlightSearchItem item, string query = "")
    {
        if (!Enabled || Volatile.Read(ref _disposeRequested) != 0)
        {
            return;
        }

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
            if (!Enabled || _disposed)
            {
                return;
            }

            SpotlightEngineHandle engine = ResolveEngine();
            engine.RecordLaunch(SerializeLaunchPayload(item, query));
            lock (_flushGate)
            {
                _clearedSinceLaunch = false;
                long gen = ++_generation;
                _pendingFlush = FlushQueuedAsync(gen, engine);
            }
        }
        finally
        {
            _ioGate.Release();
        }
    }

    public void ClearHistory()
    {
        if (Volatile.Read(ref _disposeRequested) != 0)
        {
            return;
        }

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
            lock (_flushGate)
            {
                if (_disposed)
                {
                    return;
                }

                _clearedSinceLaunch = true;
                _generation++;
                _pendingFlush = Task.CompletedTask;
            }

            if (File.Exists(_usagePath))
            {
                File.Delete(_usagePath);
            }

            ResolveEngine().UsageCommand(M09Native.UsageOpClearHistory);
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

    private async Task FlushQueuedAsync(long targetGeneration, SpotlightEngineHandle engine)
    {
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
                shouldFlush = !_disposed && !_clearedSinceLaunch && targetGeneration == _generation;
            }

            if (shouldFlush)
            {
                engine.UsageCommand(M09Native.UsageOpFlush);
            }
        }
        catch (Exception ex) when (ex is ObjectDisposedException or InvalidOperationException)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history: {ex.Message}");
        }
        finally
        {
            _ioGate.Release();
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposeRequested, 1) != 0)
        {
            return;
        }

        try
        {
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
        catch (Exception ex) when (ex is ObjectDisposedException or InvalidOperationException)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history: {ex.Message}");
        }

        _ioGate.Dispose();
        Preferences.Dispose();
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposeRequested, 1) != 0)
        {
            return;
        }

        try
        {
            _ioGate.Wait();
            try
            {
                FlushAndCloseEngineInsideIoGate();
            }
            finally
            {
                _ioGate.Release();
            }
        }
        catch (Exception ex) when (ex is ObjectDisposedException or InvalidOperationException)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history: {ex.Message}");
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
            usage = TryReadJson(_usagePath),
        });
        _standaloneEngine = SpotlightEngineHandle.Create(0, config);
        _standaloneEngine.UsageCommand(M09Native.UsageOpSetEnabled, _enabled);
        return _standaloneEngine;
    }

    private static JsonElement? TryReadJson(string path)
    {
        if (string.IsNullOrEmpty(path) || !File.Exists(path))
        {
            return null;
        }

        try
        {
            using var doc = JsonDocument.Parse(File.ReadAllText(path));
            return doc.RootElement.Clone();
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return null;
        }
    }
}
