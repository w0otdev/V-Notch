using VNotch.Models;

namespace VNotch.Services;

public interface IMediaDetectionService : IDisposable
{
    IMediaArtworkService ArtworkService { get; }

    bool KeepPinnedOnTrackChange { get; set; }

    bool EnableBrowserUrlInspection
    {
        get => true;
        set { }
    }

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
