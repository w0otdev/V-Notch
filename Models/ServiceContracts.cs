using VNotch.Models;

namespace VNotch.Services;

public interface IBatteryService
{
    BatteryInfo GetBatteryInfo();

    Task<BatteryInfo> GetBatteryInfoAsync(string deviceId) => Task.FromResult(GetBatteryInfo());
}

public interface IDispatcherService
{
    void BeginInvoke(Action action);

    void BeginInvokeBackground(Action action) => BeginInvoke(action);

    void Invoke(Action action);

    bool CheckAccess();
}

public interface IMediaDetectionService : IDisposable
{
    IMediaArtworkService ArtworkService { get; }

    bool KeepPinnedOnTrackChange { get; set; }

    bool EnableBrowserUrlInspection
    {
        get => true;
        set { }
    }

    void ConfigureYouTubeArtwork(bool enabled, string apiKey);

    bool IsSessionPinned(string? sessionKey);

    bool ToggleSessionPin(MediaInfo info);

    Task<YouTubeLookupResult?> TryGetYouTubeVideoIdWithInfoAsync(string title, CancellationToken ct = default);

    event EventHandler<MediaInfo>? MediaChanged;

    bool AcceptsMediaUpdate(MediaInfo info) => true;

    void Start();

    void Stop();

    Task StopAsync()
    {
        Stop();
        return Task.CompletedTask;
    }

    Task PlayPauseAsync();

    Task NextTrackAsync();

    Task PreviousTrackAsync();

    Task SeekAsync(TimeSpan position);

    Task SeekRelativeAsync(double seconds);

    Task SeekToAbsoluteAsync(TimeSpan position);

    bool TryGetCurrentSessionVolume(out float volume, out bool isMuted);

    bool TrySetCurrentSessionVolume(float volume);

    bool TryToggleCurrentSessionMute();

    void InvalidateVolumeSessionCache();

    bool TryGetProgressTick(DateTime nowUtc, out UiProgressFrame frame)
    {
        frame = default;
        return false;
    }

    void NotifySeek(TimeSpan targetPosition, DateTime nowUtc)
    {
    }

    bool TryActivateCurrentMediaWindow() => false;
}

public interface ISettingsApplicationService
{
    NotchSettings Load();

    Task ApplyAsync(NotchSettings settings, CancellationToken ct = default);

    Task<(NotchSettings Settings, bool RequiresRestart)> ImportAsync(string filePath, NotchSettings? currentSettings = null, CancellationToken ct = default);

    void Export(string filePath, NotchSettings settings);

    bool IsAutoStartEnabled();
}

public interface ISettingsService
{
    NotchSettings Load();

    void Save(NotchSettings settings);

    Task SaveAsync(NotchSettings settings);

    void ExportSettingsToFile(string filePath, NotchSettings settings);

    (NotchSettings Settings, bool RequiresRestart) ImportSettingsFromFile(string filePath, NotchSettings? currentSettings = null);
}

public interface IStartupManager
{
    bool IsAutoStartEnabled();

    void SetAutoStart(bool enable);
}

public interface IVolumeService : IDisposable
{
    bool IsAvailable { get; }

    bool RefreshDefaultDevice();

    float GetVolume();

    bool SetVolume(float volume);

    bool GetMute();

    void SetMute(bool mute);

    void ToggleMute();
}

public interface IWeatherService
{
    Task<WeatherInfo?> GetCurrentWeatherAsync(string? manualCity = null, CancellationToken cancellationToken = default);
}
