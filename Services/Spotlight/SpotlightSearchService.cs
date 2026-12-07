using System.Globalization;
using System.IO;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Threading.Channels;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightSearchService : ISpotlightSearchBackend, IDisposable
{
    private const string LogTag = "SPOTLIGHT-SEARCH";

    private readonly object _gate = new();
    private readonly SpotlightSessionChannel _channel;
    private readonly bool _ownsChannel;
    private readonly string _prefsPath;
    private readonly string _usagePath;
    private SpotlightEngineHandle? _engine;
    private Task? _warmupTask;
    private bool _disposed;

    public SpotlightSearchService()
        : this(new SpotlightSessionChannel(), ownsChannel: true, usagePath: null)
    {
    }

    internal SpotlightSearchService(SpotlightSessionChannel channel)
        : this(channel, ownsChannel: false, usagePath: null)
    {
    }

    internal SpotlightSearchService(
        SpotlightSessionChannel channel,
        bool ownsChannel,
        string? usagePath)
    {
        _channel = channel ?? throw new ArgumentNullException(nameof(channel));
        _ownsChannel = ownsChannel;
        _usagePath = usagePath ?? Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "V-Notch",
            "spotlight-usage.json");
        _prefsPath = Path.ChangeExtension(_usagePath, ".preferences.json");
    }

    public bool IsWindowsSearchAvailable
    {
        get
        {
            (bool wsearch, bool everything) = EnsureEngine().GetStatus();
            return wsearch || everything;
        }
    }

    internal bool IsDisposed => _disposed;

    internal SpotlightEngineHandle Engine => EnsureEngine();

    public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
        string query,
        int limit,
        [EnumeratorCancellation] CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        await EnsureWarmedUpAsync(cancellationToken).ConfigureAwait(false);
        cancellationToken.ThrowIfCancellationRequested();

        SpotlightEngineHandle engine = EnsureEngine();
        var updates = Channel.CreateUnbounded<SearchUpdate>(
            new UnboundedChannelOptions { SingleReader = true, SingleWriter = false });

        var pendingGen = new StrongBox<ulong>();
        using IDisposable activity = _channel.BeginActivity();
        using IDisposable sub = _channel.Subscribe((kind, ev) =>
            HandleSpotlightEvent(kind, ev, Volatile.Read(ref pendingGen.Value), updates.Writer));

        await Task.Run(() =>
        {
            _ = _channel.SubmitSerialized(() =>
            {
                ulong gen = engine.SubmitQuery(query ?? string.Empty, limit);
                Volatile.Write(ref pendingGen.Value, gen);
                return gen;
            });
            _channel.DrainEvents();
        }, cancellationToken).ConfigureAwait(false);

        try
        {
            await foreach (SearchUpdate update in updates.Reader.ReadAllAsync(cancellationToken).ConfigureAwait(false))
            {
                yield return update;
                if (update.IsComplete)
                {
                    yield break;
                }
            }
        }
        finally
        {
            if (cancellationToken.IsCancellationRequested && !_disposed)
            {
                try
                {
                    engine.CancelQuery();
                }
                catch (ObjectDisposedException)
                {
                }
            }
        }
    }

    public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit)
    {
        if (limit <= 0)
        {
            return [];
        }

        int status = EnsureEngine().TryPrefsCommand(M09Native.PrefsOpGetSnapshot, null, out string json);
        if (status != (int)NativeStatus.Ok || string.IsNullOrEmpty(json))
        {
            return [];
        }

        return ParsePinnedApps(json, limit);
    }

    public void CancelQuery()
    {
        if (_disposed)
        {
            return;
        }

        SpotlightEngineHandle? engine;
        lock (_gate)
        {
            engine = _engine;
        }

        engine?.CancelQuery();
    }

    public void UpdateLocale()
    {
        if (_disposed)
        {
            return;
        }

        SpotlightEngineHandle? engine;
        lock (_gate)
        {
            engine = _engine;
        }

        engine?.UpdatePrefs(BuildLocaleJson());
    }

    public void Dispose()
    {
        SpotlightEngineHandle? engine;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            engine = _engine;
            _engine = null;
        }

        engine?.Dispose();
        if (_ownsChannel)
        {
            _channel.Dispose();
        }
    }

    private SpotlightEngineHandle EnsureEngine()
    {
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_engine != null)
            {
                return _engine;
            }

            try
            {
                _engine = SpotlightEngineHandle.Create(_channel.SessionId, BuildInitialConfigJson(includeFiles: true));
            }
            catch (InvalidOperationException ex)
            {
                RuntimeLog.Warn(LogTag, $"Initial Spotlight state rejected ({ex.Message}); starting with empty state.");
                _engine = SpotlightEngineHandle.Create(_channel.SessionId, BuildInitialConfigJson(includeFiles: false));
            }

            return _engine;
        }
    }

    public void StartWarmupInBackground()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _warmupTask ??= Task.Run(() =>
            {
                try
                {
                    EnsureEngine().Warmup();
                }
                finally
                {
                    ServicePrewarmer.TrimWorkingSetIfRunningApp();
                }
            });
        }
    }

    private Task EnsureWarmedUpAsync(CancellationToken cancellationToken)
    {
        Task warmup;
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            warmup = _warmupTask ??= Task.Run(() => EnsureEngine().Warmup());
        }

        return warmup.WaitAsync(cancellationToken);
    }

    private void HandleSpotlightEvent(
        string kind,
        JsonElement ev,
        ulong expectedGen,
        ChannelWriter<SearchUpdate> writer)
    {
        if (!string.Equals(kind, "spotlightUpdate", StringComparison.Ordinal))
        {
            return;
        }

        if (expectedGen == 0 || !ev.TryGetProperty("generation", out JsonElement genProp) ||
            genProp.GetUInt64() != expectedGen)
        {
            return;
        }

        bool isFinal = ev.TryGetProperty("is_final", out JsonElement finalProp) && finalProp.GetBoolean();
        IReadOnlyList<SpotlightSearchItem> items = ev.TryGetProperty("items", out JsonElement itemsProp)
            ? ParseItems(itemsProp)
            : [];

        SearchCompleteness completeness = isFinal && !IsWindowsSearchAvailable
            ? SearchCompleteness.Unavailable
            : SearchCompleteness.Complete;

        _ = writer.TryWrite(new SearchUpdate(items, isFinal, IsImmediateComplete: true, completeness));
        if (isFinal)
        {
            writer.TryComplete();
        }
    }

    private static IReadOnlyList<SpotlightSearchItem> ParseItems(JsonElement array)
    {
        if (array.ValueKind != JsonValueKind.Array || array.GetArrayLength() == 0)
        {
            return [];
        }

        var list = new List<SpotlightSearchItem>(array.GetArrayLength());
        foreach (JsonElement el in array.EnumerateArray())
        {
            string id = el.GetProperty("id").GetString() ?? string.Empty;
            string kindStr = el.GetProperty("kind").GetString() ?? "File";
            SpotlightResultKind itemKind = Enum.TryParse(kindStr, out SpotlightResultKind parsed)
                ? parsed
                : SpotlightResultKind.File;
            string title = el.GetProperty("title").GetString() ?? string.Empty;
            string subtitle = el.GetProperty("subtitle").GetString() ?? string.Empty;
            string target = el.GetProperty("target").GetString() ?? string.Empty;
            string? iconPath = el.TryGetProperty("icon_path", out JsonElement iconProp) &&
                iconProp.ValueKind == JsonValueKind.String
                ? iconProp.GetString()
                : null;
            double score = el.TryGetProperty("score", out JsonElement scoreProp) ? scoreProp.GetDouble() : 0;
            bool isRecent = el.TryGetProperty("is_recent", out JsonElement recProp) && recProp.GetBoolean();
            bool isPinned = el.TryGetProperty("is_pinned", out JsonElement pinProp) && pinProp.GetBoolean();
            list.Add(new SpotlightSearchItem(id, itemKind, title, subtitle, target, iconPath)
            {
                Score = score,
                IsRecent = isRecent,
                IsPinned = isPinned,
            });
        }

        return list;
    }

    private static IReadOnlyList<SpotlightSearchItem> ParsePinnedApps(string json, int limit)
    {
        using var doc = JsonDocument.Parse(json);
        if (!doc.RootElement.TryGetProperty("Apps", out JsonElement apps) ||
            apps.ValueKind != JsonValueKind.Array)
        {
            return [];
        }

        string appSubtitle = Loc.Get("spotlight.kind.application");
        var list = new List<SpotlightSearchItem>();
        foreach (JsonElement app in apps.EnumerateArray())
        {
            if (list.Count >= limit)
            {
                break;
            }

            if (!app.TryGetProperty("Pinned", out JsonElement pinProp) || !pinProp.GetBoolean())
            {
                continue;
            }

            string target = app.GetProperty("Target").GetString() ?? string.Empty;
            if (string.IsNullOrWhiteSpace(target))
            {
                continue;
            }

            string id = app.GetProperty("Id").GetString() ?? $"app:{target}";
            string title = app.GetProperty("Title").GetString() ?? string.Empty;
            string? iconPath = app.TryGetProperty("IconPath", out JsonElement iconProp) &&
                iconProp.ValueKind == JsonValueKind.String
                ? iconProp.GetString()
                : null;
            list.Add(new SpotlightSearchItem(id, SpotlightResultKind.Application, title, appSubtitle, target, iconPath)
            {
                IsPinned = true,
            });
        }

        return list;
    }

    private string BuildInitialConfigJson(bool includeFiles)
    {
        NumberFormatInfo nf = CultureInfo.CurrentCulture.NumberFormat;
        JsonElement? prefsJson = includeFiles ? TryReadJsonRoot(_prefsPath) : null;
        JsonElement? usageJson = includeFiles ? TryReadJsonRoot(_usagePath) : null;
        return JsonSerializer.Serialize(new
        {
            decimalSeparator = nf.NumberDecimalSeparator,
            negativeSign = nf.NegativeSign,
            prefsPath = _prefsPath,
            usagePath = _usagePath,
            hiddenRoots = CollectHiddenRoots(),
            preferences = prefsJson,
            usage = usageJson,
        });
    }

    private static string BuildLocaleJson()
    {
        NumberFormatInfo nf = CultureInfo.CurrentCulture.NumberFormat;
        return JsonSerializer.Serialize(new
        {
            decimalSeparator = nf.NumberDecimalSeparator,
            negativeSign = nf.NegativeSign,
            hiddenRoots = CollectHiddenRoots(),
        });
    }

    private static JsonElement? TryReadJsonRoot(string path)
    {
        try
        {
            if (!File.Exists(path))
            {
                return null;
            }

            using var doc = JsonDocument.Parse(File.ReadAllText(path));
            return doc.RootElement.Clone();
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            return null;
        }
    }

    private static string[] CollectHiddenRoots()
    {
        string[] candidates =
        [
            Environment.GetFolderPath(Environment.SpecialFolder.Windows),
            Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
            Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86),
            Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
        ];
        return candidates
            .Where(static p => !string.IsNullOrWhiteSpace(p))
            .Select(static p => Path.TrimEndingDirectorySeparator(p))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();
    }
}
