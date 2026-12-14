using System.IO;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

/// <summary>Owns committed and preview snapshots for one settings editing session via Rust <c>SettingsStoreSafeHandle</c>.</summary>
internal sealed class SettingsEditSession : IDisposable
{
    private sealed record CommitInvisiblePayload([property: JsonPropertyName("enabled")] bool Enabled);
    private sealed record EditPreviewResponse(bool Changed, NotchSettings Applied);

    private readonly SettingsEditSessionSafeHandle _session;
    private string _baselineJson;
    private string _appliedJson;

    internal SettingsEditSession(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        string json = SerializeFfi(settings);
        _session = SettingsEditSessionSafeHandle.Create(json);
        _baselineJson = json;
        _appliedJson = json;
    }

    internal NotchSettings Baseline => DeserializeFfi(_baselineJson);

    internal NotchSettings Applied => DeserializeFfi(_appliedJson);

    internal bool Preview(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        string respJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpPreview, SerializeFfi(settings));
        EditPreviewResponse? resp = JsonSerializer.Deserialize<EditPreviewResponse>(
            respJson,
            SettingsStoreSafeHandle.FfiJsonOptions);
        if (resp is null || !resp.Changed)
        {
            return false;
        }

        _appliedJson = SerializeFfi(resp.Applied);
        return true;
    }

    internal void Commit(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        _baselineJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpCommit, SerializeFfi(settings));
    }

    internal void Reset(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        _baselineJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpReset, SerializeFfi(settings));
        _appliedJson = _baselineJson;
    }

    internal NotchSettings Revert()
    {
        _appliedJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpRevert);
        return DeserializeFfi(_appliedJson);
    }

    internal NotchSettings CommitInvisibleMode(bool enabled)
    {
        string payload = JsonSerializer.Serialize(new CommitInvisiblePayload(enabled), SettingsStoreSafeHandle.FfiJsonOptions);
        _baselineJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpCommitInvisibleMode, payload);
        return DeserializeFfi(_baselineJson);
    }

    internal void CommitCanvasPreference(NotchSettings settings)
    {
        var baseline = Baseline;
        baseline.EnableSpotifyCanvas = settings.EnableSpotifyCanvas;
        baseline.AllowOnlineCanvas = settings.AllowOnlineCanvas;
        baseline.SpotifyCanvasConsentVersion = settings.SpotifyCanvasConsentVersion;
        Commit(baseline);
    }

    internal NotchSettings CommitCpp26NoticeSeen()
    {
        _baselineJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpCommitCpp26NoticeSeen);
        _appliedJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpGetApplied);
        return DeserializeFfi(_baselineJson);
    }

    internal void EnsureCustomGlass(LiquidGlassConfig config)
    {
        ArgumentNullException.ThrowIfNull(config);
        string payload = JsonSerializer.Serialize(config, SettingsStoreSafeHandle.FfiJsonOptions);
        _appliedJson = _session.ExecuteCommand(SettingsEditSessionSafeHandle.OpEnsureCustomGlass, payload);
    }

    public void Dispose() => _session.Dispose();

    private static string SerializeFfi(NotchSettings settings)
    {
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(settings);
        return JsonSerializer.Serialize(settings, SettingsStoreSafeHandle.FfiJsonOptions);
    }

    private static NotchSettings DeserializeFfi(string json) =>
        JsonSerializer.Deserialize<NotchSettings>(json, SettingsStoreSafeHandle.FfiJsonOptions)
        ?? new NotchSettings();
}
