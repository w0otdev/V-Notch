using System.IO;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Threading.Channels;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public sealed class SettingsService : ISettingsService, IAsyncDisposable, IDisposable
{
    private const int MaxImportPayloadBytes = 2 * 1024 * 1024;

    private sealed record SaveWorkItem(
        NotchSettings Settings,
        bool KeepExistingBackup,
        TaskCompletionSource Completion);

    private sealed record LoadResponseDto(NotchSettings Settings, List<string> Warnings);
    private sealed record SavePayloadDto(
        [property: JsonPropertyName("settings")] NotchSettings Settings,
        [property: JsonPropertyName("keepExistingBackup")] bool KeepExistingBackup);
    private sealed record ExportPayloadDto(
        [property: JsonPropertyName("settings")] NotchSettings Settings,
        [property: JsonPropertyName("appVersion")] string AppVersion,
        [property: JsonPropertyName("exportedAtIso")] string ExportedAtIso,
        [property: JsonPropertyName("filePath")] string? FilePath = null);
    private sealed record ExportResponseDto(string VnsJson);
    private sealed record ImportPayloadDto(
        [property: JsonPropertyName("rawJson")] string RawJson,
        [property: JsonPropertyName("current")] NotchSettings? Current,
        [property: JsonPropertyName("filePath")] string? FilePath = null);
    private sealed record ImportResponseDto(NotchSettings Settings, bool RequiresRestart, bool MissingFile = false);

    private readonly string _settingsPath;
    private readonly string _appFolder;
    private readonly Action<string> _apiKeySaveWarning;
    private readonly SettingsStoreSafeHandle _store;
    private readonly Lock _saveGate = new();
    private readonly Channel<SaveWorkItem> _saveChannel = Channel.CreateBounded<SaveWorkItem>(
        new BoundedChannelOptions(32) { SingleReader = true, SingleWriter = false, FullMode = BoundedChannelFullMode.Wait });
    private int _pendingAdmissions;
    private Task? _saveWorkerTask;
    private volatile bool _disposed;

    public SettingsService()
    {
        _appFolder = AppPaths.RoamingAppDataRoot;
        _settingsPath = Path.Combine(_appFolder, "settings.json");
        _apiKeySaveWarning = ShowApiKeySaveWarning;
        _store = SettingsStoreSafeHandle.Create(_settingsPath);
    }

    // Test seam: production callers always use the APPDATA location and WPF notice.
    internal SettingsService(string settingsPath, Action<string>? apiKeySaveWarning = null)
    {
        _settingsPath = settingsPath ?? throw new ArgumentNullException(nameof(settingsPath));
        _appFolder = Path.GetDirectoryName(_settingsPath)
            ?? throw new ArgumentException("The settings path must include a directory.", nameof(settingsPath));
        _apiKeySaveWarning = apiKeySaveWarning ?? ShowApiKeySaveWarning;
        _store = SettingsStoreSafeHandle.Create(_settingsPath);
    }

    internal string AppFolder => _appFolder;

    internal static string CreateMutexName(string settingsPath) =>
        SettingsStoreSafeHandle.CreateMutexName(settingsPath);

    public NotchSettings Load()
    {
        ThrowIfDisposed();
        SyncProtectHook();
        string responseJson = _store.ExecuteCommand(SettingsStoreSafeHandle.OpLoad);
        LoadResponseDto resp = JsonSerializer.Deserialize<LoadResponseDto>(
            responseJson,
            SettingsStoreSafeHandle.FfiJsonOptions)
            ?? new LoadResponseDto(new NotchSettings { SettingsVersion = SettingsMigrator.CurrentVersion }, []);
        if (resp.Warnings.Count > 0)
        {
            foreach (string warning in resp.Warnings)
            {
                RuntimeLog.Warn(nameof(SettingsService), warning);
            }
            DispatchSaveWarning(Loc.Get("error.apiKeyEncrypt"));
        }

        return resp.Settings;
    }

    public void Save(NotchSettings settings) => Save(settings, keepExistingBackup: true);

    public Task SaveAsync(NotchSettings settings) => SaveAsync(settings, keepExistingBackup: true);

    public Task SaveAsync(NotchSettings settings, bool keepExistingBackup)
    {
        ArgumentNullException.ThrowIfNull(settings);
        lock (_saveGate)
        {
            ThrowIfDisposed();
            var completion = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var item = new SaveWorkItem(settings.Clone(), keepExistingBackup, completion);
            _saveWorkerTask ??= Task.Run(ProcessSaveQueueAsync);
            _pendingAdmissions++;
            return EnqueueSaveAsync(item);
        }
    }

    private async Task EnqueueSaveAsync(SaveWorkItem item)
    {
        try
        {
            await _saveChannel.Writer.WriteAsync(item).ConfigureAwait(false);
        }
        finally
        {
            lock (_saveGate)
            {
                _pendingAdmissions--;
                if (_disposed && _pendingAdmissions == 0) _saveChannel.Writer.TryComplete();
            }
        }

        await item.Completion.Task.ConfigureAwait(false);
    }

    private async Task ProcessSaveQueueAsync()
    {
        while (await _saveChannel.Reader.WaitToReadAsync().ConfigureAwait(false))
        {
            while (_saveChannel.Reader.TryRead(out SaveWorkItem? item))
            {
                try
                {
                    ExecuteSave(SettingsStoreSafeHandle.OpSaveSync, item.Settings, item.KeepExistingBackup, allowDuringDispose: true);
                    item.Completion.TrySetResult();
                }
                catch (Exception ex)
                {
                    item.Completion.TrySetException(ex);
                }
            }
        }
    }

    private void Save(NotchSettings settings, bool keepExistingBackup)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ExecuteSave(SettingsStoreSafeHandle.OpSaveSync, settings.Clone(), keepExistingBackup, allowDuringDispose: false);
    }

    private void ExecuteSave(uint op, NotchSettings settings, bool keepExistingBackup, bool allowDuringDispose)
    {
        ArgumentNullException.ThrowIfNull(settings);
        if (!allowDuringDispose)
        {
            ThrowIfDisposed();
        }
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(settings);
        SyncProtectHook();
        byte[] payloadUtf8 = JsonSerializer.SerializeToUtf8Bytes(
            new SavePayloadDto(settings, keepExistingBackup),
            SettingsStoreSafeHandle.FfiJsonOptions);
        int rc = _store.TryExecuteCommand(op, payloadUtf8, out _);
        if (rc == (int)NativeStatus.Ok)
        {
            return;
        }

        if (rc == (int)NativeStatus.Unauthorized)
        {
            DispatchSaveWarning(Loc.Get("error.apiKeyEncrypt"));
            throw new CryptographicException("DPAPI encryption failed — settings were not saved.");
        }

        if (rc == (int)NativeStatus.InvalidArgument)
        {
            throw new ArgumentException("Invalid settings path or payload.");
        }

        if (rc == (int)NativeStatus.TimedOut)
        {
            throw new TimeoutException("Timed out waiting for the settings lock.");
        }

        throw new IOException($"Settings save failed with native status {rc}.");
    }

    public async ValueTask DisposeAsync()
    {
        Task? drain = BeginDispose();
        if (drain is null)
        {
            return;
        }

        try
        {
            await drain.ConfigureAwait(false);
        }
        finally
        {
            _store.Dispose();
            GC.SuppressFinalize(this);
        }
    }

    public void Dispose()
    {
        Task? drain = BeginDispose();
        if (drain is null)
        {
            return;
        }

        bool drainCompleted = drain.IsCompleted;
        if (!drainCompleted)
        {
            try
            {
                drainCompleted = drain.Wait(TimeSpan.FromSeconds(5));
                if (!drainCompleted)
                {
                    RuntimeLog.Warn("SETTINGS", "Timed out waiting for queued settings saves during dispose.");
                }
            }
            catch (AggregateException ex)
            {
                RuntimeLog.Error("SETTINGS", ex.GetBaseException(), "Queued settings save failed during dispose");
                drainCompleted = true;
            }
        }
        if (drainCompleted)
        {
            if (drain.IsFaulted && drain.Exception is { } fault)
            {
                RuntimeLog.Error("SETTINGS", fault.GetBaseException(), "Queued settings save failed during dispose");
            }

            _store.Dispose();
        }
        else
        {
            _ = drain.ContinueWith(
                completed =>
                {
                    if (completed.IsFaulted && completed.Exception is { } fault)
                    {
                        RuntimeLog.Error("SETTINGS", fault.GetBaseException(), "Queued settings save failed after dispose");
                    }

                    _store.Dispose();
                },
                CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously,
                TaskScheduler.Default);
        }
        GC.SuppressFinalize(this);
    }

    private Task? BeginDispose()
    {
        lock (_saveGate)
        {
            if (_disposed)
            {
                return null;
            }

            _disposed = true;
            if (_pendingAdmissions == 0) _saveChannel.Writer.TryComplete();
            return _saveWorkerTask ?? Task.CompletedTask;
        }
    }

    public void ExportSettingsToFile(string filePath, NotchSettings settings)
    {
        if (string.IsNullOrWhiteSpace(filePath))
        {
            throw new ArgumentException("File path cannot be empty", nameof(filePath));
        }

        ArgumentNullException.ThrowIfNull(settings);
        ThrowIfDisposed();
        NotchSettings snapshot = settings.Clone();
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(snapshot);
        byte[] payload = JsonSerializer.SerializeToUtf8Bytes(
            new ExportPayloadDto(snapshot, AppVersion.Current, DateTime.UtcNow.ToString("o"), filePath),
            SettingsStoreSafeHandle.FfiJsonOptions);
        int status = _store.TryExecuteCommand(SettingsStoreSafeHandle.OpExportString, payload, out _);
        if (status != 0) throw new IOException($"Settings export failed with native status {status}.");
    }

    public string ExportSettingsToString(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ThrowIfDisposed();
        NotchSettings snapshot = settings.Clone();
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(snapshot);
        byte[] payloadUtf8 = JsonSerializer.SerializeToUtf8Bytes(
            new ExportPayloadDto(snapshot, AppVersion.Current, DateTime.UtcNow.ToString("o")),
            SettingsStoreSafeHandle.FfiJsonOptions);
        int rc = _store.TryExecuteCommand(SettingsStoreSafeHandle.OpExportString, payloadUtf8, out string respJson);
        NativeResult.RequireSuccess(rc, nameof(SettingsStoreSafeHandle.OpExportString));
        ExportResponseDto resp = JsonSerializer.Deserialize<ExportResponseDto>(
            respJson,
            SettingsStoreSafeHandle.FfiJsonOptions)
            ?? throw new InvalidOperationException("Export returned empty response.");
        return resp.VnsJson;
    }

    public (NotchSettings Settings, bool RequiresRestart) ImportSettingsFromFile(
        string filePath,
        NotchSettings? currentSettings = null)
    {
        if (string.IsNullOrWhiteSpace(filePath))
        {
            throw new ArgumentException("File path cannot be empty", nameof(filePath));
        }

        NotchSettings? currentSnapshot = currentSettings?.Clone();
        if (currentSnapshot != null) SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(currentSnapshot);
        byte[] payload = JsonSerializer.SerializeToUtf8Bytes(new ImportPayloadDto("", currentSnapshot, filePath), SettingsStoreSafeHandle.FfiJsonOptions);
        int rc = SettingsStoreSafeHandle.TryExecuteStatelessCommand(SettingsStoreSafeHandle.OpImportString, payload, out string response);
        return ReadImportResponse(rc, response, filePath);
    }

    public static (NotchSettings Settings, bool RequiresRestart) ImportSettingsFromString(
        string rawJson,
        NotchSettings? currentSettings = null)
    {
        if (string.IsNullOrWhiteSpace(rawJson))
        {
            throw new JsonException("Settings file content is empty");
        }

        if (rawJson.Length > MaxImportPayloadBytes)
        {
            throw new InvalidOperationException("Settings payload exceeds maximum allowed size (2 MB).");
        }

        NotchSettings? currentSnapshot = currentSettings?.Clone();
        if (currentSnapshot != null)
        {
            SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(currentSnapshot);
        }

        byte[] payloadUtf8 = JsonSerializer.SerializeToUtf8Bytes(
            new ImportPayloadDto(rawJson, currentSnapshot),
            SettingsStoreSafeHandle.FfiJsonOptions);
        int rc = SettingsStoreSafeHandle.TryExecuteStatelessCommand(
            SettingsStoreSafeHandle.OpImportString,
            payloadUtf8,
            out string respJson);
        return ReadImportResponse(rc, respJson);
    }

    private static (NotchSettings Settings, bool RequiresRestart) ReadImportResponse(int rc, string respJson, string? path = null)
    {
        if (rc == (int)NativeStatus.LimitExceeded)
        {
            throw new InvalidOperationException("Settings payload exceeds maximum allowed size (2 MB).");
        }

        if (rc == (int)NativeStatus.InvalidArgument)
        {
            throw new JsonException("Failed to parse settings JSON.");
        }

        if (rc == (int)NativeStatus.Unauthorized)
        {
            throw new CryptographicException("Failed to protect imported credentials.");
        }

        NativeResult.RequireSuccess(rc, nameof(SettingsStoreSafeHandle.OpImportString));
        ImportResponseDto resp = JsonSerializer.Deserialize<ImportResponseDto>(
            respJson,
            SettingsStoreSafeHandle.FfiJsonOptions)
            ?? throw new JsonException("Settings import returned null response.");
        if (resp.MissingFile) throw new FileNotFoundException("Settings file not found", path);
        return (resp.Settings, resp.RequiresRestart);
    }

    public static bool CheckRequiresRestart(NotchSettings imported, NotchSettings? current)
    {
        if (current == null)
        {
            return false;
        }

        return SettingsStoreSafeHandle.CheckRequiresRestart(
            imported.GpuPreference,
            imported.ProcessPriority,
            current.GpuPreference,
            current.ProcessPriority);
    }

    internal static bool IsGeneratedSettingsBackup(string path) =>
        SettingsStoreSafeHandle.IsGeneratedBackupName(path);

    private void ThrowIfDisposed() =>
        ObjectDisposedException.ThrowIf(_disposed, this);

    private void SyncProtectHook() =>
        _store.SetProtectHook(DataProtection.HasCustomProtectHook ? DataProtection.ProtectBytes : null);

    private void DispatchSaveWarning(string message)
    {
        if (_apiKeySaveWarning != ShowApiKeySaveWarning)
        {
            _apiKeySaveWarning(message);
            return;
        }

        if (System.Windows.Application.Current?.Dispatcher is { HasShutdownStarted: false } dispatcher)
        {
            dispatcher.BeginInvoke(
                System.Windows.Threading.DispatcherPriority.ApplicationIdle,
                () => _apiKeySaveWarning(message));
        }
    }

    private static void ShowApiKeySaveWarning(string message) =>
        System.Windows.MessageBox.Show(
            message,
            Loc.Get("error.settingsNotSavedTitle"),
            System.Windows.MessageBoxButton.OK,
            System.Windows.MessageBoxImage.Warning);
}
