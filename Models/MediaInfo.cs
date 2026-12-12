using System.Windows.Media.Imaging;

namespace VNotch.Models;

public class MediaInfo
{
    public bool IsSpotifyRunning { get; set; }
    public bool IsSpotifyPlaying { get; set; }
    public bool IsYouTubeRunning { get; set; }
    public bool IsSoundCloudRunning { get; set; }
    public bool IsInstagramRunning { get; set; }
    public bool IsTwitterRunning { get; set; }
    public bool IsAppleMusicRunning { get; set; }
    public bool IsTwitchRunning { get; set; }
    public bool IsDiscordRunning { get; set; }
    public bool IsNetflixRunning { get; set; }
    public bool IsTidalRunning { get; set; }
    public bool IsDeezerRunning { get; set; }
    public bool IsBandcampRunning { get; set; }
    public bool IsBilibiliRunning { get; set; }
    public bool IsVimeoRunning { get; set; }

    public bool IsAnyMediaPlaying { get; set; }
    public bool IsPlaying { get; set; }
    public bool IsPictureInPicture { get; set; }
    public bool IsPip => IsPictureInPicture;
    public double PlaybackRate { get; set; } = 1.0;

    public string CurrentTrack { get; set; } = "";
    public string CurrentArtist { get; set; } = "";
    public string CurrentAlbum { get; set; } = "";
    public string YouTubeTitle { get; set; } = "";
    private string _mediaSource = "";
    private MediaPlatform _platform = MediaPlatform.Unknown;

    public string MediaSource
    {
        get => _mediaSource;
        set
        {
            if (_mediaSource == value) return;
            _mediaSource = value ?? "";
            _platform = MediaPlatformExtensions.ParsePlatform(_mediaSource);
        }
    }
    public string SourceAppId { get; set; } = "";
    public bool IsBrowserSession { get; set; }
    public string SessionInstanceKey { get; set; } = "";
    public string? YouTubeVideoId { get; set; }
    public BitmapSource? Thumbnail { get; set; }
    public bool HasThumbnail => Thumbnail != null;

    public TimeSpan Position { get; set; } = TimeSpan.Zero;
    public TimeSpan Duration { get; set; } = TimeSpan.Zero;
    public DateTimeOffset LastUpdated { get; set; } = DateTimeOffset.Now;
    public bool IsIndeterminate { get; set; }
    // Browser timelines can briefly have no duration while the next track loads.
    public bool IsTimelinePending { get; set; }
    public bool IsSeekEnabled { get; set; }
    public bool IsThrottled { get; set; }
    public bool IsThumbnailOnlyUpdate { get; set; }
    // Playback/session identity is current while complete display credits load.
    public bool IsMetadataPending { get; set; }

    private static readonly TimeSpan MaxReasonableDuration = TimeSpan.FromDays(30);

    public bool IsTimelineIndeterminate =>
        IsIndeterminate || Duration <= TimeSpan.Zero || Duration > MaxReasonableDuration;
    public double Progress => HasTimeline ? Position.TotalSeconds / Duration.TotalSeconds : 0;
    public bool HasTimeline => !IsTimelineIndeterminate;
    public bool CanSeekTimeline => HasTimeline && IsSeekEnabled;

    public MediaPlatform Platform => _platform;

    public bool IsVideoSource => IsPictureInPicture || Platform is MediaPlatform.YouTube or MediaPlatform.Browser
        or MediaPlatform.Instagram or MediaPlatform.Twitter
        or MediaPlatform.Twitch or MediaPlatform.Discord or MediaPlatform.Netflix or MediaPlatform.Bilibili or MediaPlatform.Vimeo;

    public MediaInfo Clone() => (MediaInfo)MemberwiseClone();

    public string GetSignature() => $"{CurrentTrack}|{CurrentArtist}|{MediaSource}" + (IsMetadataPending ? "|pending" : "");
}
