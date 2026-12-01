using System.IO;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

internal readonly record struct PerformancePresetDescriptor(
    int Id,
    string TitleLocKey,
    string DescriptionLocKey);

internal static class PerformancePresetCatalog
{
    public const string BackupFileName = "performance-user-backup.vns";
    internal const int SelectionBackup = -2;
    internal const int SelectionCustom = -1;
    internal const int PresetEco = 0;
    internal const int PresetEveryday = 1;
    internal const int PresetBalanced = 2;
    internal const int PresetHighEnd = 3;
    internal const int PresetCount = 4;

    public static readonly IReadOnlyList<PerformancePresetDescriptor> All =
    [
        new(PresetEco, "settings.performance.preset.eco", "settings.performance.preset.eco.desc"),
        new(PresetEveryday, "settings.performance.preset.everyday", "settings.performance.preset.everyday.desc"),
        new(PresetBalanced, "settings.performance.preset.balanced", "settings.performance.preset.balanced.desc"),
        new(PresetHighEnd, "settings.performance.preset.high", "settings.performance.preset.high.desc"),
    ];

    public static bool IsValidPresetId(int presetId) =>
        presetId >= 0 && presetId < PresetCount;

    public static int QueryRecommendedHardwareTier() =>
        PerfMonitorSafeHandle.RecommendHardwareTier(out int tier) == (int)NativeStatus.Ok && IsValidPresetId(tier)
            ? tier
            : SelectionCustom;
}

internal sealed class PerformancePresetSession : IDisposable
{
    private sealed record PresetSelectPayload(
        [property: JsonPropertyName("currentSnapshot")] NotchSettings CurrentSnapshot,
        [property: JsonPropertyName("appVersion")] string AppVersion);
    private sealed record PresetSessionStateDto(
        int ActiveSelection,
        bool HasUserBackup,
        long BackupSavedAtUnixMs,
        bool Prepared,
        bool CapturedBackup,
        NotchSettings? Snapshot);

    private readonly SettingsStoreSafeHandle _store;
    private string? _backupFilePathOverride;
    private string? _syncedOverridePath;
    private bool _diskBackupChecked;
    private volatile bool _disposed;

    internal bool IsDisposed => _disposed || _store.IsClosed || _store.IsInvalid;

    internal PerformancePresetSession()
    {
        _store = SettingsStoreSafeHandle.Create(Path.Combine(AppPaths.RoamingAppDataRoot, "settings.json"));
    }

    public string? BackupFilePathOverride
    {
        get => _backupFilePathOverride;
        set
        {
            _backupFilePathOverride = value;
            _diskBackupChecked = false;
            _syncedOverridePath = null;
        }
    }

    public bool HasUserBackup { get; private set; }

    public DateTimeOffset BackupSavedAt { get; private set; }

    public int RecommendedPresetId { get; set; } = PerformancePresetCatalog.SelectionCustom;

    public void EnsureDiskBackupLoaded(ISettingsApplicationService appService, NotchSettings currentSettings)
    {
        ArgumentNullException.ThrowIfNull(appService);
        ArgumentNullException.ThrowIfNull(currentSettings);
        if (IsDisposed || _diskBackupChecked || HasUserBackup)
        {
            return;
        }

        SyncBackupPathOverride(appService);

        _diskBackupChecked = true;
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(currentSettings);
        string payload = JsonSerializer.Serialize(currentSettings, SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpEnsureDiskBackupLoaded, 0, payload);
        UpdateSessionState(respJson);
    }

    public void NotifyExternalSettingsChanged(NotchSettings snapshot)
    {
        ArgumentNullException.ThrowIfNull(snapshot);
        if (IsDisposed)
        {
            return;
        }

        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(snapshot);
        string payload = JsonSerializer.Serialize(snapshot, SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpNotifyExternalChanged, 0, payload);
        UpdateSessionState(respJson);
    }

    public int ResolveActiveSelection(NotchSettings snapshot)
    {
        ArgumentNullException.ThrowIfNull(snapshot);
        if (IsDisposed)
        {
            return PerformancePresetCatalog.SelectionCustom;
        }

        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(snapshot);
        string payload = JsonSerializer.Serialize(snapshot, SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpGetStatus, 0, payload);
        PresetSessionStateDto state = UpdateSessionState(respJson);
        return state.ActiveSelection;
    }

    public bool TryPreparePresetSelection(
        int presetId,
        ISettingsApplicationService appService,
        NotchSettings currentSnapshot,
        out NotchSettings nextSnapshot,
        out bool capturedBackupNow)
    {
        ArgumentNullException.ThrowIfNull(appService);
        ArgumentNullException.ThrowIfNull(currentSnapshot);
        nextSnapshot = currentSnapshot;
        capturedBackupNow = false;
        if (IsDisposed || !PerformancePresetCatalog.IsValidPresetId(presetId))
        {
            return false;
        }

        SyncBackupPathOverride(appService);
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(currentSnapshot);
        string payload = JsonSerializer.Serialize(
            new PresetSelectPayload(currentSnapshot, AppVersion.Current),
            SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpPrepareSelect, presetId, payload);
        PresetSessionStateDto state = UpdateSessionState(respJson);
        if (!state.Prepared || state.Snapshot == null)
        {
            return false;
        }

        nextSnapshot = state.Snapshot;
        capturedBackupNow = state.CapturedBackup;
        return true;
    }

    public void CommitPresetApplied(NotchSettings appliedSettings)
    {
        ArgumentNullException.ThrowIfNull(appliedSettings);
        if (IsDisposed)
        {
            return;
        }

        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(appliedSettings);
        string payload = JsonSerializer.Serialize(appliedSettings, SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpCommitPresetApplied, 0, payload);
        UpdateSessionState(respJson);
    }

    public bool TryPrepareRollback(
        ISettingsApplicationService appService,
        NotchSettings currentSnapshot,
        out NotchSettings rollbackSnapshot)
    {
        ArgumentNullException.ThrowIfNull(appService);
        ArgumentNullException.ThrowIfNull(currentSnapshot);
        rollbackSnapshot = currentSnapshot;
        if (IsDisposed)
        {
            return false;
        }

        SyncBackupPathOverride(appService);
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(currentSnapshot);
        string payload = JsonSerializer.Serialize(currentSnapshot, SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpPrepareRollback, 0, payload);
        PresetSessionStateDto state = UpdateSessionState(respJson);
        if (!state.Prepared || state.Snapshot == null)
        {
            return false;
        }

        rollbackSnapshot = state.Snapshot;
        return true;
    }

    public void CommitRollbackApplied(NotchSettings restoredSettings)
    {
        ArgumentNullException.ThrowIfNull(restoredSettings);
        if (IsDisposed)
        {
            return;
        }

        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(restoredSettings);
        string payload = JsonSerializer.Serialize(restoredSettings, SettingsStoreSafeHandle.FfiJsonOptions);
        string respJson = _store.ExecutePresetCommand(SettingsStoreSafeHandle.PresetOpCommitRollbackApplied, 0, payload);
        UpdateSessionState(respJson);
    }

    public void Dispose()
    {
        _disposed = true;
        _store.Dispose();
    }

    private void SyncBackupPathOverride(ISettingsApplicationService appService)
    {
        string? targetPath = !string.IsNullOrWhiteSpace(_backupFilePathOverride)
            ? _backupFilePathOverride
            : appService is SettingsApplicationService { PresetBackupDirectory: { Length: > 0 } dir }
                ? Path.Combine(dir, PerformancePresetCatalog.BackupFileName)
                : null;
        if (string.Equals(_syncedOverridePath, targetPath, StringComparison.Ordinal))
        {
            return;
        }

        _syncedOverridePath = targetPath;
        _store.ExecutePresetCommand(
            SettingsStoreSafeHandle.PresetOpSetBackupPathOverride,
            0,
            targetPath ?? string.Empty);
    }

    private PresetSessionStateDto UpdateSessionState(string respJson)
    {
        PresetSessionStateDto state = JsonSerializer.Deserialize<PresetSessionStateDto>(
            respJson,
            SettingsStoreSafeHandle.FfiJsonOptions)
            ?? throw new InvalidOperationException("Preset session returned null response.");
        HasUserBackup = state.HasUserBackup;
        BackupSavedAt = state.BackupSavedAtUnixMs > 0
            ? DateTimeOffset.FromUnixTimeMilliseconds(state.BackupSavedAtUnixMs).ToLocalTime()
            : default;
        return state;
    }
}
