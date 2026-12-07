using System.Text.Json;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Models;
using Windows.Media.Control;
using Windows.Storage.Streams;

namespace VNotch.Services;

/// <summary>
/// Thin WPF presentation and WinRT SMTC thumbnail facade over Rust ABI 2.2 <c>MediaEngineSafeHandle</c>.
/// </summary>
public sealed class MediaDetectionService : IMediaDetectionService, IAsyncDisposable
{
    private readonly IMediaArtworkService _artworkService;
    private readonly MediaSessionVolumeService _volumeService = new();
    private readonly object _stateLock = new();
    private readonly HashSet<Task> _activeArtworkTasks = [];
    private MediaEngineSafeHandle? _engine;
    private Task<GlobalSystemMediaTransportControlsSessionManager>? _smtcManagerTask;
    private IDisposable? _subscription;
    private MediaInfo _currentInfo = new();
    private string _pinnedSessionKey = string.Empty;
    private bool _keepPinnedOnTrackChange;
    private bool _enableBrowserUrlInspection = true;
    private string _artworkTrackKey = string.Empty;
    private BitmapSource? _artworkBitmap;
    private CancellationTokenSource? _artworkCts;
    private long _sessionEpoch;
    private bool _receivedLiveEvent;
    private bool _disposed;

    public MediaDetectionService(IMediaArtworkService artworkService)
    {
        _artworkService = artworkService ?? throw new ArgumentNullException(nameof(artworkService));
    }

    public IMediaArtworkService ArtworkService => _artworkService;

    public bool KeepPinnedOnTrackChange
    {
        get => Volatile.Read(ref _keepPinnedOnTrackChange);
        set => Volatile.Write(ref _keepPinnedOnTrackChange, value);
    }

    public bool EnableBrowserUrlInspection
    {
        get => Volatile.Read(ref _enableBrowserUrlInspection);
        set
        {
            lock (_stateLock)
            {
                if (_enableBrowserUrlInspection == value)
                {
                    return;
                }

                _enableBrowserUrlInspection = value;
                if (_engine is { IsClosed: false, IsInvalid: false } active)
                {
                    active.SetBrowserUrlInspection(value);
                }
            }
        }
    }

    public event EventHandler<MediaInfo>? MediaChanged;

    public bool IsSessionPinned(string? sessionKey)
    {
        if (string.IsNullOrEmpty(sessionKey))
        {
            return false;
        }

        lock (_stateLock)
        {
            return string.Equals(_pinnedSessionKey, sessionKey, StringComparison.Ordinal);
        }
    }

    public bool ToggleSessionPin(MediaInfo info)
    {
        ArgumentNullException.ThrowIfNull(info);
        MediaEngineSafeHandle? engine;
        lock (_stateLock)
        {
            engine = _engine;
            if (engine is null || engine.IsClosed || engine.IsInvalid)
            {
                return false;
            }
        }

        string key = info.SessionInstanceKey ?? string.Empty;
        bool pinned = engine.TogglePin(key, KeepPinnedOnTrackChange);
        lock (_stateLock)
        {
            _pinnedSessionKey = pinned ? key : string.Empty;
        }

        return pinned;
    }

    public Task<YouTubeLookupResult?> TryGetYouTubeVideoIdWithInfoAsync(string title, CancellationToken ct = default)
    {
        if (ct.IsCancellationRequested || string.IsNullOrWhiteSpace(title))
        {
            return Task.FromResult<YouTubeLookupResult?>(null);
        }

        string? id = M10Native.ExtractYouTubeVideoId(title);
        if (!string.IsNullOrEmpty(id))
        {
            return Task.FromResult<YouTubeLookupResult?>(new YouTubeLookupResult
            {
                Id = id,
                Title = title,
            });
        }

        lock (_stateLock)
        {
            if (string.Equals(_currentInfo.CurrentTrack, title, StringComparison.Ordinal) &&
                !string.IsNullOrEmpty(_currentInfo.YouTubeVideoId))
            {
                return Task.FromResult<YouTubeLookupResult?>(new YouTubeLookupResult
                {
                    Id = _currentInfo.YouTubeVideoId,
                    Title = title,
                });
            }
        }

        return Task.FromResult<YouTubeLookupResult?>(null);
    }

    public bool AcceptsMediaUpdate(MediaInfo info) => !Volatile.Read(ref _disposed);

    public void Start()
    {
        MediaEngineSafeHandle createdEngine;
        long epoch;
        lock (_stateLock)
        {
            if (_disposed || _engine is not null)
            {
                return;
            }

            epoch = ++_sessionEpoch;
            _receivedLiveEvent = false;
            createdEngine = MediaEngineSafeHandle.Create(
                M10SessionChannel.Shared.SessionHandle,
                M10SessionChannel.Shared.WakeHwnd,
                _enableBrowserUrlInspection);
            _engine = createdEngine;
            _subscription = M10SessionChannel.Shared.Subscribe(OnSessionEvent);
        }

        createdEngine.Start();
        PublishInitialSnapshot(createdEngine, epoch);
    }

    public void Stop()
    {
        MediaEngineSafeHandle? engine;
        IDisposable? subscription;
        CancellationTokenSource? artworkCts;
        lock (_stateLock)
        {
            _sessionEpoch++;
            engine = _engine;
            _engine = null;
            subscription = _subscription;
            _subscription = null;
            artworkCts = _artworkCts;
            _artworkCts = null;
        }

        artworkCts?.Cancel();
        artworkCts?.Dispose();
        subscription?.Dispose();
        if (engine is not null)
        {
            engine.Stop();
            engine.Dispose();
        }
    }

    public async Task StopAsync()
    {
        Stop();
        await DrainShutdownAsync().ConfigureAwait(false);
    }

    public Task DrainShutdownAsync()
    {
        Task[] pending;
        lock (_stateLock)
        {
            if (_activeArtworkTasks.Count == 0)
            {
                return Task.CompletedTask;
            }

            pending = [.. _activeArtworkTasks];
        }

        return Task.WhenAll(pending);
    }

    public Task PlayPauseAsync() => RunTransportAsync(M10Native.TransportToggle);

    public Task NextTrackAsync() => RunTransportAsync(M10Native.TransportNext);

    public Task PreviousTrackAsync() => RunTransportAsync(M10Native.TransportPrev);

    public Task SeekAsync(TimeSpan position)
    {
        TimeSpan clamped = position < TimeSpan.Zero ? TimeSpan.Zero : position;
        return RunTransportAsync(M10Native.TransportSeek, clamped.Ticks);
    }

    public Task SeekRelativeAsync(double seconds)
    {
        TimeSpan current;
        lock (_stateLock)
        {
            current = _currentInfo.Position;
        }

        return SeekAsync(current + TimeSpan.FromSeconds(seconds));
    }

    public Task SeekToAbsoluteAsync(TimeSpan position) => SeekAsync(position);

    public bool TryGetCurrentSessionVolume(out float volume, out bool isMuted)
    {
        string sourceAppId = GetCurrentSourceAppId();
        return _volumeService.TryGetVolume(sourceAppId, out volume, out isMuted);
    }

    public bool TrySetCurrentSessionVolume(float volume)
    {
        string sourceAppId = GetCurrentSourceAppId();
        return _volumeService.TrySetVolume(sourceAppId, volume);
    }

    public bool TryToggleCurrentSessionMute()
    {
        string sourceAppId = GetCurrentSourceAppId();
        return _volumeService.TryToggleMute(sourceAppId);
    }

    public void InvalidateVolumeSessionCache() => _volumeService.InvalidateVolumeSessionCache();

    public bool TryGetProgressTick(DateTime nowUtc, out UiProgressFrame frame)
    {
        MediaEngineSafeHandle? engine = GetActiveEngine();
        if (engine is null)
        {
            frame = default;
            return false;
        }

        M10Native.VnProgressTickPod pod = engine.ProgressTick(nowUtc.Ticks);
        frame = new UiProgressFrame
        {
            Position = TimeSpan.FromTicks(pod.PositionTicks),
            Duration = TimeSpan.FromTicks(pod.DurationTicks),
            State = (ProgressState)pod.State,
            ShowIndeterminate = pod.ShowIndeterminate != 0,
            DurationJustChanged = pod.DurationJustChanged != 0,
        };
        return true;
    }

    public void NotifySeek(TimeSpan targetPosition, DateTime nowUtc)
    {
        MediaEngineSafeHandle? engine = GetActiveEngine();
        engine?.SeekNotify(targetPosition.Ticks, nowUtc.Ticks);
    }

    public bool TryActivateCurrentMediaWindow()
    {
        MediaEngineSafeHandle? engine = GetActiveEngine();
        return engine is not null && engine.BrowserTabAction(M10Native.BrowserTabActivate);
    }

    public void Dispose()
    {
        if (Volatile.Read(ref _disposed))
        {
            return;
        }

        Volatile.Write(ref _disposed, true);
        Stop();
        _volumeService.Dispose();
    }

    public async ValueTask DisposeAsync()
    {
        if (Volatile.Read(ref _disposed))
        {
            return;
        }

        Volatile.Write(ref _disposed, true);
        await StopAsync().ConfigureAwait(false);
        _volumeService.Dispose();
    }

    private MediaEngineSafeHandle? GetActiveEngine()
    {
        lock (_stateLock)
        {
            return _engine is { IsClosed: false, IsInvalid: false } ? _engine : null;
        }
    }

    private string GetCurrentSourceAppId()
    {
        lock (_stateLock)
        {
            return _currentInfo.SourceAppId;
        }
    }

    private Task RunTransportAsync(int action, long posTicks = 0)
    {
        MediaEngineSafeHandle? engine = GetActiveEngine();
        if (engine is null)
        {
            return Task.CompletedTask;
        }

        return Task.Run(() =>
        {
            if (!engine.IsClosed && !engine.IsInvalid)
            {
                _ = engine.Transport(action, posTicks);
            }
        });
    }

    private void PublishInitialSnapshot(MediaEngineSafeHandle engine, long epoch)
    {
        string json;
        try
        {
            if (engine.IsClosed || engine.IsInvalid)
            {
                return;
            }

            json = engine.GetSnapshotJson();
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        if (string.IsNullOrWhiteSpace(json))
        {
            return;
        }

        using JsonDocument doc = JsonDocument.Parse(json);
        PublishSnapshotElement(doc.RootElement, isInitialSnapshot: true, expectedEpoch: epoch);
    }

    private void OnSessionEvent(string kind, JsonElement root)
    {
        if (!string.Equals(kind, "snapshotChanged", StringComparison.Ordinal))
        {
            return;
        }

        if (root.TryGetProperty("snapshot", out JsonElement snap) && snap.ValueKind == JsonValueKind.Object)
        {
            PublishSnapshotElement(snap, isInitialSnapshot: false, expectedEpoch: null);
        }
    }

    private void PublishSnapshotElement(JsonElement snap, bool isInitialSnapshot, long? expectedEpoch)
    {
        MediaInfo info = MapSnapshot(snap);
        bool isPinned = snap.TryGetProperty("isPinned", out JsonElement pinProp) && pinProp.GetBoolean();
        string trackKey = BuildArtworkTrackKey(info);

        if (!TryCommitSnapshot(info, isPinned, trackKey, isInitialSnapshot, expectedEpoch, out CancellationTokenSource? oldCts, out CancellationTokenSource? newCts))
        {
            return;
        }

        oldCts?.Cancel();
        oldCts?.Dispose();
        MediaChanged?.Invoke(this, info.Clone());

        if (newCts is not null)
        {
            TrackArtworkLoad(trackKey, info.SourceAppId, info.MediaSource, newCts.Token);
        }
    }

    private bool TryCommitSnapshot(
        MediaInfo info,
        bool isPinned,
        string trackKey,
        bool isInitialSnapshot,
        long? expectedEpoch,
        out CancellationTokenSource? oldCts,
        out CancellationTokenSource? newCts)
    {
        oldCts = null;
        newCts = null;
        lock (_stateLock)
        {
            if (_disposed || (expectedEpoch.HasValue && expectedEpoch.Value != _sessionEpoch) || (isInitialSnapshot && _receivedLiveEvent))
            {
                return false;
            }

            _receivedLiveEvent |= !isInitialSnapshot;
            _pinnedSessionKey = isPinned ? info.SessionInstanceKey : string.Empty;

            if (!string.Equals(_artworkTrackKey, trackKey, StringComparison.Ordinal))
            {
                _artworkTrackKey = trackKey;
                _artworkBitmap = null;
                oldCts = _artworkCts;
                _artworkCts = info.IsAnyMediaPlaying && !string.IsNullOrEmpty(trackKey)
                    ? (newCts = new CancellationTokenSource())
                    : null;
            }

            info.Thumbnail = _artworkBitmap;
            _currentInfo = info;
            return true;
        }
    }

    private void TrackArtworkLoad(string trackKey, string sourceAppId, string mediaSource, CancellationToken ct)
    {
        Task? loadTask = null;
        loadTask = LoadSmtcThumbnailAsync(trackKey, sourceAppId, mediaSource, ct, () => loadTask);
        if (loadTask.IsCompleted)
        {
            return;
        }

        lock (_stateLock)
        {
            if (!loadTask.IsCompleted)
            {
                _activeArtworkTasks.Add(loadTask);
            }
        }
    }

    private async Task LoadSmtcThumbnailAsync(
        string trackKey,
        string sourceAppId,
        string mediaSource,
        CancellationToken ct,
        Func<Task?> selfTask)
    {
        try
        {
            BitmapSource? bitmap = await FetchSmtcBitmapAsync(sourceAppId, mediaSource, ct).ConfigureAwait(false);
            if (bitmap is null || ct.IsCancellationRequested)
            {
                return;
            }

            MediaInfo? update = null;
            lock (_stateLock)
            {
                if (_disposed || !string.Equals(_artworkTrackKey, trackKey, StringComparison.Ordinal))
                {
                    return;
                }

                _artworkBitmap = bitmap;
                _currentInfo.Thumbnail = bitmap;
                update = _currentInfo.Clone();
                update.IsThumbnailOnlyUpdate = true;
            }

            MediaChanged?.Invoke(this, update);
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            RuntimeLog.Log("MEDIA-ARTWORK", ex.Message);
        }
        finally
        {
            Task? completed = selfTask();
            if (completed is not null)
            {
                lock (_stateLock)
                {
                    _activeArtworkTasks.Remove(completed);
                }
            }
        }
    }

    private Task<GlobalSystemMediaTransportControlsSessionManager> GetSmtcSessionManagerAsync()
    {
        lock (_stateLock)
        {
            if (_smtcManagerTask is null || _smtcManagerTask.IsFaulted || _smtcManagerTask.IsCanceled)
            {
                _smtcManagerTask = GlobalSystemMediaTransportControlsSessionManager.RequestAsync().AsTask();
            }

            return _smtcManagerTask;
        }
    }

    private async Task<BitmapSource?> FetchSmtcBitmapAsync(string sourceAppId, string mediaSource, CancellationToken ct)
    {
        GlobalSystemMediaTransportControlsSessionManager mgr =
            await GetSmtcSessionManagerAsync().WaitAsync(ct).ConfigureAwait(false);
        ct.ThrowIfCancellationRequested();

        GlobalSystemMediaTransportControlsSession? session = mgr.GetSessions()
            .FirstOrDefault(s => string.Equals(s.SourceAppUserModelId, sourceAppId, StringComparison.OrdinalIgnoreCase))
            ?? mgr.GetCurrentSession();
        if (session is null)
        {
            return null;
        }

        GlobalSystemMediaTransportControlsSessionMediaProperties? props =
            await session.TryGetMediaPropertiesAsync().AsTask(ct).ConfigureAwait(false);
        if (props?.Thumbnail is null || ct.IsCancellationRequested)
        {
            return null;
        }

        using IRandomAccessStreamWithContentType stream =
            await props.Thumbnail.OpenReadAsync().AsTask(ct).ConfigureAwait(false);
        BitmapImage? decoded = await _artworkService.ConvertToWpfBitmapAsync(stream, ct).ConfigureAwait(false);
        if (decoded is null)
        {
            return null;
        }

        BitmapSource? cropped = _artworkService.CropToSquare(decoded, mediaSource);
        if (cropped is not null)
        {
            _ = DynamicIslandColorExtractor.GetDynamicIslandPalette(cropped);
            _ = DynamicIslandColorExtractor.GetBrightnessDimOverlay(cropped);
        }

        return cropped;
    }

    private static string BuildArtworkTrackKey(MediaInfo info) =>
        string.IsNullOrEmpty(info.CurrentTrack)
            ? string.Empty
            : $"{info.SourceAppId}|{info.CurrentTrack}|{info.CurrentArtist}";

    private static MediaInfo MapSnapshot(JsonElement snap)
    {
        string track = ReadString(snap, "track");
        string source = ReadString(snap, "mediaSource");
        string ytId = ReadString(snap, "youtubeVideoId");
        bool isPlaying = ReadBool(snap, "isPlaying");

        var info = new MediaInfo
        {
            SessionInstanceKey = ReadString(snap, "sessionKey"),
            SourceAppId = ReadString(snap, "sourceAppId"),
            MediaSource = source,
            CurrentTrack = track,
            CurrentArtist = ReadString(snap, "artist"),
            CurrentAlbum = ReadString(snap, "album"),
            YouTubeVideoId = string.IsNullOrEmpty(ytId) ? null : ytId,
            PlaybackRate = ReadDouble(snap, "playbackRate", fallback: 1.0),
            IsPlaying = isPlaying,
            IsAnyMediaPlaying = isPlaying || track.Length > 0,
            IsSeekEnabled = ReadBool(snap, "isSeekEnabled"),
            IsPictureInPicture = ReadBool(snap, "isPictureInPicture"),
            IsIndeterminate = ReadBool(snap, "isIndeterminate"),
            IsTimelinePending = ReadBool(snap, "isTimelinePending"),
            IsMetadataPending = ReadBool(snap, "isMetadataPending"),
            Duration = TimeSpan.FromTicks(ReadInt64(snap, "durationTicks")),
            Position = TimeSpan.FromTicks(ReadInt64(snap, "positionTicks")),
            LastUpdated = DateTimeOffset.UtcNow,
        };
        ApplyPlatformFlags(info);
        if (info.Platform == MediaPlatform.Spotify && info.Duration <= TimeSpan.Zero)
        {
            info.IsTimelinePending = true;
        }
        return info;
    }

    private static void ApplyPlatformFlags(MediaInfo info)
    {
        switch (info.Platform)
        {
            case MediaPlatform.Spotify:
                info.IsSpotifyRunning = true;
                info.IsSpotifyPlaying = info.IsPlaying;
                break;
            case MediaPlatform.YouTube: info.IsYouTubeRunning = true; break;
            case MediaPlatform.SoundCloud: info.IsSoundCloudRunning = true; break;
            case MediaPlatform.AppleMusic: info.IsAppleMusicRunning = true; break;
            case MediaPlatform.Instagram: info.IsInstagramRunning = true; break;
            case MediaPlatform.Twitter: info.IsTwitterRunning = true; break;
            case MediaPlatform.Twitch: info.IsTwitchRunning = true; break;
            case MediaPlatform.Discord: info.IsDiscordRunning = true; break;
            case MediaPlatform.Netflix: info.IsNetflixRunning = true; break;
            case MediaPlatform.Tidal: info.IsTidalRunning = true; break;
            case MediaPlatform.Deezer: info.IsDeezerRunning = true; break;
            case MediaPlatform.Bandcamp: info.IsBandcampRunning = true; break;
            case MediaPlatform.Bilibili: info.IsBilibiliRunning = true; break;
            case MediaPlatform.Vimeo: info.IsVimeoRunning = true; break;
        }
    }

    private static string ReadString(JsonElement obj, string name) =>
        obj.TryGetProperty(name, out JsonElement prop) && prop.ValueKind == JsonValueKind.String
            ? prop.GetString() ?? string.Empty
            : string.Empty;

    private static bool ReadBool(JsonElement obj, string name) =>
        obj.TryGetProperty(name, out JsonElement prop) &&
        (prop.ValueKind == JsonValueKind.True || (prop.ValueKind == JsonValueKind.False ? false : false));

    private static long ReadInt64(JsonElement obj, string name) =>
        obj.TryGetProperty(name, out JsonElement prop) && prop.TryGetInt64(out long val) ? val : 0;

    private static double ReadDouble(JsonElement obj, string name, double fallback) =>
        obj.TryGetProperty(name, out JsonElement prop) &&
        prop.TryGetDouble(out double val) &&
        double.IsFinite(val) &&
        val > 0
            ? val
            : fallback;
}
