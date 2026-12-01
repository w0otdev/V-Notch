using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.AiUsage;

internal sealed class AiAccountUsageMonitor : IAsyncDisposable
{
    private static readonly JsonSerializerOptions JsonOptions = CreateJsonOptions();

    private readonly object _gate = new();
    private readonly object _settingsGate = new();
    private readonly SemaphoreSlim _refreshGate = new(1, 1);
    private readonly AiUsageMonitorHandle _handle;
    private readonly IDisposable _subscription;
    private readonly Action<bool>? _refreshRunner;
    private MonitorOptions _options;
    private bool _disposed;

    internal AiAccountUsageMonitor(Action<bool>? refreshRunner = null)
    {
        _refreshRunner = refreshRunner;
        _handle = AiUsageMonitorHandle.Create(M05SessionChannel.Shared.SessionId);
        _subscription = M05SessionChannel.Shared.Subscribe(OnSessionEvent);
    }

    internal static AiAccountUsageMonitor Shared { get; } = new();

    internal AiAccountUsage Codex { get; private set; } = new("Codex", AiUsageState.Disabled);

    internal AiAccountUsage Claude { get; private set; } = new("Claude", AiUsageState.Disabled);

    internal event EventHandler? Updated;

    internal event Action<IReadOnlyList<AiQuotaAlert>>? QuotaLow;

    internal void ApplySettings(NotchSettings settings)
    {
        AiUsageAppearance.Apply(settings);
        bool blocked = settings.EnableLocalOnlyMode || !settings.AllowOnlineAi;
        var next = new MonitorOptions(
            settings.EnableAiUsageMonitoring,
            settings.TrackCodexUsage,
            settings.TrackClaudeUsage,
            blocked,
            settings.CodexUsageExecutable ?? string.Empty);

        lock (_gate)
        {
            if (_disposed || next == _options)
            {
                return;
            }

            _options = next;
            Codex = new("Codex", ResolveInitialState(next.Enabled, next.Codex, next.Blocked));
            Claude = new("Claude", ResolveInitialState(next.Enabled, next.Claude, blocked: false));
        }

        try
        {
            lock (_settingsGate)
            {
                string settingsJson;
                lock (_gate)
                {
                    if (_disposed)
                    {
                        return;
                    }

                    MonitorOptions current = _options;
                    bool enableCodex = current.Enabled && current.Codex && !current.Blocked;
                    bool enableClaude = current.Enabled && current.Claude;
                    settingsJson = JsonSerializer.Serialize(
                        new MonitorSettingsDto(
                            enableCodex,
                            enableClaude,
                            string.IsNullOrWhiteSpace(current.CodexPath) ? null : current.CodexPath),
                        JsonOptions);
                }

                _handle.ApplySettingsJson(settingsJson);
            }
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        Updated?.Invoke(this, EventArgs.Empty);
    }

    internal async Task RefreshAsync(CancellationToken token = default, bool forceCodex = false)
    {
        lock (_gate)
        {
            if (_disposed || !_options.Enabled)
            {
                return;
            }
        }

        if (!await _refreshGate.WaitAsync(0, token).ConfigureAwait(false))
        {
            return;
        }

        string? json = null;
        try
        {
            json = await Task.Run(() =>
            {
                lock (_gate)
                {
                    if (_disposed || !_options.Enabled || token.IsCancellationRequested)
                    {
                        return null;
                    }
                }

                try
                {
                    if (_refreshRunner is not null)
                    {
                        _refreshRunner(forceCodex);
                    }
                    else
                    {
                        _handle.Refresh(forceCodex);
                    }

                    return _handle.SnapshotJson();
                }
                catch (ObjectDisposedException)
                {
                    return null;
                }
            }, token).ConfigureAwait(false);
        }
        finally
        {
            _refreshGate.Release();
        }

        if (json is not null && ApplySnapshotJson(json, emitAlerts: false))
        {
            Updated?.Invoke(this, EventArgs.Empty);
        }
    }

    internal ClaudeBridgeSetupStatus InspectClaudeBridge()
    {
        EnsureNotDisposed();
        string json = _handle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpInspect);
        return JsonSerializer.Deserialize<ClaudeBridgeSetupStatus>(json, JsonOptions);
    }

    internal ClaudeBridgeSetup InstallClaudeBridge()
    {
        EnsureNotDisposed();
        string json = _handle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpInstall);
        return JsonSerializer.Deserialize<ClaudeBridgeSetup>(json, JsonOptions);
    }

    internal void RemoveClaudeBridge()
    {
        EnsureNotDisposed();
        _ = _handle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpRemove);
    }

    public ValueTask DisposeAsync()
    {
        lock (_gate)
        {
            if (_disposed)
            {
                return ValueTask.CompletedTask;
            }

            _disposed = true;
        }

        _subscription.Dispose();
        _handle.Dispose();
        return ValueTask.CompletedTask;
    }

    private void EnsureNotDisposed()
    {
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
        }
    }

    private void OnSessionEvent(string kind, JsonElement ev)
    {
        if (kind != "aiUsageUpdated")
        {
            return;
        }

        bool changed = ApplySnapshotElement(ev, emitAlerts: true, out IReadOnlyList<AiQuotaAlert>? alerts);
        if (alerts is { Count: > 0 })
        {
            QuotaLow?.Invoke(alerts);
        }

        if (changed)
        {
            Updated?.Invoke(this, EventArgs.Empty);
        }
    }

    private bool ApplySnapshotJson(string json, bool emitAlerts)
    {
        using var doc = JsonDocument.Parse(json);
        return ApplySnapshotElement(doc.RootElement, emitAlerts, out _);
    }

    private bool ApplySnapshotElement(
        JsonElement root,
        bool emitAlerts,
        out IReadOnlyList<AiQuotaAlert>? alerts)
    {
        alerts = null;
        CombinedSnapshotDto? dto = root.Deserialize<CombinedSnapshotDto>(JsonOptions);
        if (dto is null)
        {
            return false;
        }

        lock (_gate)
        {
            if (_disposed)
            {
                return false;
            }

            MonitorOptions opts = _options;
            if (!opts.Enabled)
            {
                Codex = new("Codex", AiUsageState.Disabled);
                Claude = new("Claude", AiUsageState.Disabled);
                return true;
            }

            Codex = !opts.Codex
                ? new("Codex", AiUsageState.Disabled)
                : opts.Blocked
                    ? new("Codex", AiUsageState.PrivacyBlocked)
                    : ToModel(dto.Codex, "Codex");

            Claude = !opts.Claude
                ? new("Claude", AiUsageState.Disabled)
                : ToModel(dto.Claude, "Claude");

            if (emitAlerts && dto.Alerts is { Count: > 0 })
            {
                var mapped = new List<AiQuotaAlert>(dto.Alerts.Count);
                foreach (AlertDto item in dto.Alerts)
                {
                    if (item.Window is not null)
                    {
                        mapped.Add(new AiQuotaAlert(
                            item.Provider ?? string.Empty,
                            ToWindow(item.Window),
                            item.ThresholdPercent));
                    }
                }

                alerts = mapped;
            }
        }

        return true;
    }

    private static AiUsageState ResolveInitialState(bool enabled, bool tracked, bool blocked) =>
        !enabled || !tracked ? AiUsageState.Disabled :
        blocked ? AiUsageState.PrivacyBlocked : AiUsageState.Loading;

    private static AiAccountUsage ToModel(UsageDto? dto, string fallbackProvider)
    {
        if (dto is null)
        {
            return new(fallbackProvider, AiUsageState.Loading);
        }

        DateTimeOffset? updatedAt = dto.UpdatedAtUnixSec is { } uSec
            ? DateTimeOffset.FromUnixTimeSeconds(uSec)
            : null;
        AiQuotaWindow[] windows = dto.Windows is { Count: > 0 }
            ? dto.Windows.Select(ToWindow).ToArray()
            : [];
        return new(dto.Provider ?? fallbackProvider, dto.State, updatedAt, windows, dto.Plan, dto.AccountLabel);
    }

    private static AiQuotaWindow ToWindow(WindowDto dto)
    {
        DateTimeOffset? resetsAt = dto.ResetsAtUnixSec is { } rSec
            ? DateTimeOffset.FromUnixTimeSeconds(rSec)
            : null;
        return new(dto.LabelKey ?? string.Empty, dto.UsedPercent, dto.DurationMinutes, resetsAt, dto.Bucket);
    }

    private static JsonSerializerOptions CreateJsonOptions()
    {
        var opts = new JsonSerializerOptions(JsonSerializerDefaults.Web)
        {
            PropertyNameCaseInsensitive = true
        };
        opts.Converters.Add(new JsonStringEnumConverter(JsonNamingPolicy.CamelCase));
        return opts;
    }

    private readonly record struct MonitorOptions(bool Enabled, bool Codex, bool Claude, bool Blocked, string CodexPath);

    private sealed record MonitorSettingsDto(bool EnableCodex, bool EnableClaude, string? CodexExeOverride);

    private sealed record CombinedSnapshotDto(UsageDto? Codex, UsageDto? Claude, List<AlertDto>? Alerts);

    private sealed record UsageDto(
        string? Provider,
        AiUsageState State,
        long? UpdatedAtUnixSec,
        List<WindowDto>? Windows,
        string? Plan,
        string? AccountLabel);

    private sealed record WindowDto(
        string? LabelKey,
        double UsedPercent,
        int? DurationMinutes,
        long? ResetsAtUnixSec,
        string? Bucket);

    private sealed record AlertDto(string? Provider, WindowDto? Window, int ThresholdPercent);
}
