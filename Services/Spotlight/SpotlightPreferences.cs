using System.IO;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightPreferences : IDisposable
{
    public const int MaxPinnedApps = 10;

    private readonly SpotlightSearchService? _sharedService;
    private readonly string? _standalonePath;
    private SpotlightEngineHandle? _standaloneEngine;
    private bool _disposed;

    internal SpotlightPreferences(string path)
    {
        _standalonePath = path;
    }

    internal SpotlightPreferences(SpotlightSearchService searchService)
    {
        _sharedService = searchService ?? throw new ArgumentNullException(nameof(searchService));
    }

    public bool IsPinned(string target)
    {
        if (string.IsNullOrEmpty(target))
        {
            return false;
        }

        using var doc = GetSnapshotDocument();
        if (!doc.RootElement.TryGetProperty("Apps", out JsonElement apps))
        {
            return false;
        }

        foreach (JsonElement app in apps.EnumerateArray())
        {
            if (app.TryGetProperty("Pinned", out JsonElement pin) && pin.GetBoolean() &&
                app.TryGetProperty("Target", out JsonElement tgt) &&
                string.Equals(tgt.GetString(), target, StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }

        return false;
    }

    public string GetAlias(string target)
    {
        if (string.IsNullOrEmpty(target))
        {
            return string.Empty;
        }

        using var doc = GetSnapshotDocument();
        if (!doc.RootElement.TryGetProperty("Apps", out JsonElement apps))
        {
            return string.Empty;
        }

        foreach (JsonElement app in apps.EnumerateArray())
        {
            if (app.TryGetProperty("Target", out JsonElement tgt) &&
                string.Equals(tgt.GetString(), target, StringComparison.OrdinalIgnoreCase))
            {
                return app.TryGetProperty("Alias", out JsonElement alias)
                    ? alias.GetString() ?? string.Empty
                    : string.Empty;
            }
        }

        return string.Empty;
    }

    public bool SetApp(SpotlightSearchItem item, bool pinned, string alias)
    {
        if (item.Kind != SpotlightResultKind.Application)
        {
            return false;
        }

        string payload = JsonSerializer.Serialize(new
        {
            item = SerializeItem(item),
            pinned,
            alias = alias ?? string.Empty,
        });
        SpotlightEngineHandle engine = ResolveEngine();
        int status = engine.TryPrefsCommand(M09Native.PrefsOpSetApp, payload, out string respJson);
        if (status != (int)NativeStatus.Ok)
        {
            return false;
        }

        if (pinned && !ContainsPinnedTarget(respJson, item.Target))
        {
            return false;
        }

        FlushCore(engine);
        return true;
    }

    public string[] GetExcludedFolders()
    {
        using var doc = GetSnapshotDocument();
        if (!doc.RootElement.TryGetProperty("ExcludedFolders", out JsonElement folders) ||
            folders.ValueKind != JsonValueKind.Array)
        {
            return [];
        }

        var result = new string[folders.GetArrayLength()];
        int idx = 0;
        foreach (JsonElement folder in folders.EnumerateArray())
        {
            result[idx++] = folder.GetString() ?? string.Empty;
        }

        return result;
    }

    public void SetExcludedFolders(IEnumerable<string> folders)
    {
        string payload = JsonSerializer.Serialize(new { folders = folders.ToArray() });
        SpotlightEngineHandle engine = ResolveEngine();
        int status = engine.TryPrefsCommand(M09Native.PrefsOpSetExcludedFolders, payload, out _);
        ThrowOnInvalidFolder(status, nameof(SetExcludedFolders));
        FlushCore(engine);
    }

    public void AddExcludedFolder(string folder)
    {
        if (string.IsNullOrWhiteSpace(folder))
        {
            return;
        }

        string payload = JsonSerializer.Serialize(new { folder });
        SpotlightEngineHandle engine = ResolveEngine();
        int status = engine.TryPrefsCommand(M09Native.PrefsOpAddExcludedFolder, payload, out _);
        ThrowOnInvalidFolder(status, nameof(AddExcludedFolder));
        FlushCore(engine);
    }

    public bool RemoveExcludedFolder(string folder)
    {
        if (string.IsNullOrWhiteSpace(folder))
        {
            return false;
        }

        string[] before = GetExcludedFolders();
        string payload = JsonSerializer.Serialize(new { folder });
        SpotlightEngineHandle engine = ResolveEngine();
        int status = engine.TryPrefsCommand(M09Native.PrefsOpRemoveExcludedFolder, payload, out string resp);
        ThrowOnInvalidFolder(status, nameof(RemoveExcludedFolder));
        using var doc = JsonDocument.Parse(resp);
        int afterCount = doc.RootElement.TryGetProperty("ExcludedFolders", out JsonElement arr)
            ? arr.GetArrayLength()
            : before.Length;
        bool removed = afterCount < before.Length;
        if (removed)
        {
            FlushCore(engine);
        }

        return removed;
    }

    internal Task FlushAsync()
    {
        if (_disposed)
        {
            return Task.CompletedTask;
        }

        SpotlightEngineHandle? engine = _sharedService is { IsDisposed: false }
            ? _sharedService.Engine
            : _standaloneEngine;
        if (engine != null)
        {
            FlushCore(engine);
        }

        return Task.CompletedTask;
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _standaloneEngine?.Dispose();
        _standaloneEngine = null;
    }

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

        JsonElement? existing = TryReadJson(_standalonePath);
        string config = JsonSerializer.Serialize(new
        {
            prefsPath = _standalonePath,
            preferences = existing,
        });
        _standaloneEngine = SpotlightEngineHandle.Create(0, config);
        return _standaloneEngine;
    }

    private JsonDocument GetSnapshotDocument()
    {
        int status = ResolveEngine().TryPrefsCommand(M09Native.PrefsOpGetSnapshot, null, out string json);
        NativeResult.RequireSuccess(status, nameof(M09Native.PrefsOpGetSnapshot));
        return JsonDocument.Parse(json);
    }

    private static void FlushCore(SpotlightEngineHandle engine)
    {
        int status = engine.TryPrefsCommand(M09Native.PrefsOpFlush, null, out _);
        if (status != (int)NativeStatus.Ok)
        {
            throw new IOException($"Could not save spotlight preferences ({(NativeStatus)status}).");
        }
    }

    private static void ThrowOnInvalidFolder(int status, string op)
    {
        if (status == (int)NativeStatus.InvalidArgument)
        {
            throw new ArgumentException("Invalid excluded folder path.");
        }

        NativeResult.RequireSuccess(status, op);
    }

    private static bool ContainsPinnedTarget(string respJson, string target)
    {
        using var doc = JsonDocument.Parse(respJson);
        if (!doc.RootElement.TryGetProperty("Apps", out JsonElement apps))
        {
            return false;
        }

        foreach (JsonElement app in apps.EnumerateArray())
        {
            if (app.TryGetProperty("Pinned", out JsonElement p) && p.GetBoolean() &&
                app.TryGetProperty("Target", out JsonElement t) &&
                string.Equals(t.GetString(), target, StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }

        return false;
    }

    private static JsonElement? TryReadJson(string? path)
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

    private static object SerializeItem(SpotlightSearchItem item) => new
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
    };
}
