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
        [property: JsonPropertyName("exportedAtIso")] string ExportedAtIso);
    private sealed record ExportResponseDto(string VnsJson);
    private sealed record ImportPayloadDto(
        [property: JsonPropertyName("rawJson")] string RawJson,
        [property: JsonPropertyName("current")] NotchSettings? Current);
    private sealed record ImportResponseDto(NotchSettings Settings, bool RequiresRestart);
    private sealed record NormalizeResponseDto(NotchSettings Settings, bool Changed);

    private readonly string _settingsPath;
    private readonly string _appFolder;
    private readonly Action<string> _apiKeySaveWarning;
    private readonly SettingsStoreSafeHandle _store;
    private readonly Lock _saveGate = new();
    private readonly Channel<SaveWorkItem> _saveChannel = Channel.CreateUnbounded<SaveWorkItem>(
        new UnboundedChannelOptions { SingleReader = true, SingleWriter = false });
    private Task? _saveWorkerTask;
    private volatile bool _disposed;

    public SettingsService()
    {
        _appFolder = AppPaths.RoamingAppDataRoot;
        Directory.CreateDirectory(_appFolder);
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
        Directory.CreateDirectory(_appFolder);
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
            DispatchSaveWarning(Loc.Get("error.apiKeyEncrypt"));
        }

        WindowTitleScanner.UpdateInspectionAllowed(resp.Settings.EnableBrowserUrlInspection);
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
            var tcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            _saveWorkerTask ??= Task.Run(ProcessSaveQueueAsync);
            if (!_saveChannel.Writer.TryWrite(new SaveWorkItem(settings.Clone(), keepExistingBackup, tcs)))
            {
                throw new ObjectDisposedException(nameof(SettingsService));
            }

            return tcs.Task;
        }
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

    private void Save(NotchSettings settings, bool keepExistingBackup) =>
        ExecuteSave(SettingsStoreSafeHandle.OpSaveSync, settings, keepExistingBackup, allowDuringDispose: false);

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
            WindowTitleScanner.UpdateInspectionAllowed(settings.EnableBrowserUrlInspection);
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

        await drain.ConfigureAwait(false);
        _store.Dispose();
        GC.SuppressFinalize(this);
    }

    public void Dispose()
    {
        Task? drain = BeginDispose();
        if (drain is null)
        {
            return;
        }

        drain.GetAwaiter().GetResult();
        _store.Dispose();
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
            _saveChannel.Writer.TryComplete();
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
        string json = ExportSettingsToString(settings);
        string? dir = Path.GetDirectoryName(filePath);
        if (!string.IsNullOrEmpty(dir))
        {
            Directory.CreateDirectory(dir);
        }

        File.WriteAllText(filePath, json);
    }

    public string ExportSettingsToString(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ThrowIfDisposed();
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(settings);
        byte[] payloadUtf8 = JsonSerializer.SerializeToUtf8Bytes(
            new ExportPayloadDto(settings, AppVersion.Current, DateTime.UtcNow.ToString("o")),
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

        if (!File.Exists(filePath))
        {
            throw new FileNotFoundException("Settings file not found", filePath);
        }

        using var input = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (input.Length > MaxImportPayloadBytes)
        {
            throw new InvalidOperationException("Settings payload exceeds maximum allowed size (2 MB).");
        }

        using var reader = new StreamReader(input);
        char[] buffer = new char[MaxImportPayloadBytes + 1];
        int length = 0;
        int read;
        while (length < buffer.Length && (read = reader.Read(buffer, length, buffer.Length - length)) > 0)
        {
            length += read;
        }

        return ImportSettingsFromString(new string(buffer, 0, length), currentSettings);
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

        if (currentSettings != null)
        {
            SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(currentSettings);
        }

        byte[] payloadUtf8 = JsonSerializer.SerializeToUtf8Bytes(
            new ImportPayloadDto(rawJson, currentSettings),
            SettingsStoreSafeHandle.FfiJsonOptions);
        int rc = SettingsStoreSafeHandle.TryExecuteStatelessCommand(
            SettingsStoreSafeHandle.OpImportString,
            payloadUtf8,
            out string respJson);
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

    private static bool NormalizeSettings(NotchSettings settings)
    {
        NotchSettings before = settings.Clone();
        SettingsStoreSafeHandle.SanitizeNonFiniteOptionals(settings);
        byte[] payloadUtf8 = JsonSerializer.SerializeToUtf8Bytes(settings, SettingsStoreSafeHandle.FfiJsonOptions);
        int rc = SettingsStoreSafeHandle.TryExecuteStatelessCommand(
            SettingsStoreSafeHandle.OpNormalize,
            payloadUtf8,
            out string respJson);
        NativeResult.RequireSuccess(rc, nameof(SettingsStoreSafeHandle.OpNormalize));
        NormalizeResponseDto resp = JsonSerializer.Deserialize<NormalizeResponseDto>(
            respJson,
            SettingsStoreSafeHandle.FfiJsonOptions)
            ?? throw new InvalidOperationException("Normalize returned null response.");
        ApplyNormalizedFields(settings, resp.Settings);
        return resp.Changed || !before.ValueEquals(settings);
    }

    private static void ApplyNormalizedFields(NotchSettings target, NotchSettings source)
    {
        target.Width = source.Width;
        target.Height = source.Height;
        target.CornerRadius = source.CornerRadius;
        target.DynamicIslandWidth = source.DynamicIslandWidth;
        target.DynamicIslandHeight = source.DynamicIslandHeight;
        target.NotificationDuration = source.NotificationDuration;
        target.AnimationFps = source.AnimationFps;
        target.SpotifyCanvasBrightness = source.SpotifyCanvasBrightness;
        target.Opacity = source.Opacity;
        target.AnimationSpeed = source.AnimationSpeed;
        target.HoverExpandDelay = source.HoverExpandDelay;
        target.HoverCollapseDelay = source.HoverCollapseDelay;
        target.HoverZoneMargin = source.HoverZoneMargin;
        target.IdleAutoHideDelay = source.IdleAutoHideDelay;
        target.MediaBlurBrightnessBoost = source.MediaBlurBrightnessBoost;
        target.MediaBlurDarkOverlay = source.MediaBlurDarkOverlay;
        target.CompactExpandMultiplier = source.CompactExpandMultiplier;
        target.MediumExpandMultiplier = source.MediumExpandMultiplier;
        target.LargeExpandMultiplier = source.LargeExpandMultiplier;
        target.SpotlightAiWordsPerSecond = source.SpotlightAiWordsPerSecond;
        target.GpuPreference = source.GpuPreference;
        target.ProcessPriority = source.ProcessPriority;
        target.Language = source.Language;
        target.ManualCity = source.ManualCity;
        target.DebugWindowX = source.DebugWindowX;
        target.DebugWindowY = source.DebugWindowY;
        target.LiquidGlass = source.LiquidGlass;
        target.LiquidGlassCustom = source.LiquidGlassCustom;
    }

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
