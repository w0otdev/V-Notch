using System.IO;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightUsageStore : IAsyncDisposable, IDisposable
{
    private readonly object _flushGate = new();
    private readonly SpotlightSearchService? _sharedService;
    private readonly string _usagePath;
    private SpotlightEngineHandle? _standaloneEngine;
    private Task _pendingFlush = Task.CompletedTask;
    private bool _clearedSinceLaunch;
    private bool _enabled = true;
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
            if (!_disposed)
            {
                SpotlightEngineHandle? engine = GetActiveEngine();
                engine?.UsageCommand(M09Native.UsageOpSetEnabled, value);
            }
        }
    }

    public void RecordLaunch(SpotlightSearchItem item, string query = "")
    {
        if (!Enabled || _disposed)
        {
            return;
        }

        _clearedSinceLaunch = false;
        SpotlightEngineHandle engine = ResolveEngine();
        string payload = JsonSerializer.Serialize(new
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
        engine.RecordLaunch(payload);
        lock (_flushGate)
        {
            _clearedSinceLaunch = false;
            Task prev = _pendingFlush;
            _pendingFlush = Task.Run(() => ScheduleFlushAsync(prev, engine));
        }
    }

    public void ClearHistory()
    {
        if (_disposed)
        {
            return;
        }

        Task pending;
        lock (_flushGate)
        {
            pending = _pendingFlush;
        }

        pending.GetAwaiter().GetResult();
        if (File.Exists(_usagePath))
        {
            File.Delete(_usagePath);
        }

        lock (_flushGate)
        {
            _clearedSinceLaunch = true;
        }

        ResolveEngine().UsageCommand(M09Native.UsageOpClearHistory);
    }

    internal async Task WaitForPendingSavesAsync()
    {
        if (_disposed)
        {
            return;
        }

        Task pending;
        bool cleared;
        lock (_flushGate)
        {
            pending = _pendingFlush;
        }

        await pending.ConfigureAwait(false);
        lock (_flushGate)
        {
            cleared = _clearedSinceLaunch;
        }

        if (!cleared)
        {
            GetActiveEngine()?.UsageCommand(M09Native.UsageOpFlush);
        }

        await Preferences.FlushAsync().ConfigureAwait(false);
    }

    private async Task ScheduleFlushAsync(Task previous, SpotlightEngineHandle engine)
    {
        try
        {
            await previous.ConfigureAwait(false);
        }
        catch
        {
        }

        FlushQuietly(engine);
    }

    public ValueTask DisposeAsync()
    {
        Dispose();
        return ValueTask.CompletedTask;
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        try
        {
            Task pending;
            bool cleared;
            lock (_flushGate)
            {
                pending = _pendingFlush;
            }

            pending.GetAwaiter().GetResult();
            lock (_flushGate)
            {
                cleared = _clearedSinceLaunch;
            }

            if (!cleared)
            {
                SpotlightEngineHandle? engine = _sharedService is { IsDisposed: false }
                    ? _sharedService.Engine
                    : _standaloneEngine;
                engine?.UsageCommand(M09Native.UsageOpFlush);
            }
        }
        catch (Exception ex) when (ex is ObjectDisposedException or InvalidOperationException)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history: {ex.Message}");
        }

        _standaloneEngine?.Dispose();
        _standaloneEngine = null;
        Preferences.Dispose();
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

    private void FlushQuietly(SpotlightEngineHandle engine)
    {
        try
        {
            bool cleared;
            lock (_flushGate)
            {
                cleared = _clearedSinceLaunch;
            }

            if (!_disposed && !cleared)
            {
                engine.UsageCommand(M09Native.UsageOpFlush);
            }
        }
        catch (ObjectDisposedException)
        {
        }
        catch (InvalidOperationException ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-USAGE", $"Could not flush launch history: {ex.Message}");
        }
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
