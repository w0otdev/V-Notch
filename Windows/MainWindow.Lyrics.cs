using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Presenters;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private readonly LyricsService _lyricsService = new();
    private readonly KaraokeLyricsPresenter _lyricWords = new();
    private (string Track, string Artist, int Duration, string Priority)? _lyricsPrefetchKey;
    private readonly YouTubeSubtitleService _youtubeSubtitleService = new();

    private SpotifyCanvasPresenter? _spotifyCanvasPresenter;
    private SpotifyCanvasController? _spotifyCanvasController;
    private SpotifyCanvasController SpotifyCanvasController
    {
        get
        {
            if (_spotifyCanvasController == null)
            {
                var (video, videoAlt) = CreateSpotifyCanvasPlayers();
                var refs = new SpotifyCanvasViewRefs
                {
                    Background = LyricsCanvasBackground,
                    Viewport = LyricsCanvasViewport,
                    Video = video,
                    VideoAlt = videoAlt,
                    BrightnessOverlay = LyricsCanvasBrightnessOverlay,
                    BlurFallbackBackground = LyricsBlurBackground,
                    BlurFallbackImage = LyricsBlurImage
                };
                _spotifyCanvasPresenter = new SpotifyCanvasPresenter(refs, Dispatcher);
                _spotifyCanvasController = new SpotifyCanvasController(
                    new SpotifyCanvasService(),
                    _spotifyCanvasPresenter,
                    action =>
                    {
                        if (Dispatcher.CheckAccess()) action();
                        else Dispatcher.BeginInvoke(action);
                    });
                _spotifyCanvasController.UpdateSettings(_settings);
                _spotifyCanvasController.UpdatePresentationContext(
                    canFadeIn: _isLyricsActive && _isExpanded && !_isAnimating,
                    blurFallbackEnabled: _settings.EnableBlurEffects && !IsLiquidGlassEnabled,
                    isLyricsActive: _isLyricsActive);
            }
            return _spotifyCanvasController;
        }
    }

    private bool _isSpotifyCanvasMediaOpen => _spotifyCanvasPresenter?.IsMediaOpen ?? false;

    private List<LyricLine>? _currentLyrics;
    private List<LyricLine>? _cachedLyricsTimelineRef;
    private long[] _cachedLyricTimestampsTicks = [];
    private int _currentLyricIndex = -1;
    private string _lyricsTrackKey = "";
    private string _lyricsProvider = "";
    private DateTime _lastSubtitleFetchFailureTime = DateTime.MinValue;
    private int _subtitleFetchFailureCount;
    private Storyboard? _lyricsSearchShimmerStoryboard;
    private bool _isLyricsSearchVisible;
    private int _lyricsSearchTransitionVersion;
    private Brush? _lyricsLayerFadeMask;
    private int _lyricsLineTransitionVersion;
    private TextBlock? _activeLyricText;
    private int _lyricsPlaceholderTransitionVersion;
    private bool _isLyricsPlaceholderActive;
    private int _lyricsFetchGeneration;
    private readonly SubtitleSearchController _subtitleSearchController = new();
    private bool _isLyricsActive;
    private string _lastKnownYouTubeVideoId = "";
    private string _resolvedSubtitleTrackIdentity = "";

    private bool IsSpotifyCanvasSurfaceVisible =>
        _isExpanded &&
        _isLyricsActive &&
        !_isSecondaryView &&
        !_isTimerView &&
        !_isAudioView &&
        ExpandedContent?.Visibility == Visibility.Visible;

    private enum SyncedTextSource { None, SpotifyLyrics, YouTubeSubtitles }
    private SyncedTextSource _syncedTextSource = SyncedTextSource.None;
    private string? _subtitleRequestKey;
    private bool CanFetchSyncedText => _isExpanded && !_cleanedUp &&
        !_isTimerView && !_isAudioView && !_isSecondaryView && !_isCameraView && !_isAiUsageView;

    private void PrefetchSpotifyLyrics(MediaInfo info)
    {
        if (_cleanedUp || CanFetchSyncedText || info.Platform != MediaPlatform.Spotify || !info.IsPlaying ||
            !_settings.EnableSpotifyLyrics || !_settings.EnableOnlineLyrics || _settings.EnableLocalOnlyMode ||
            string.IsNullOrWhiteSpace(info.CurrentTrack) || string.IsNullOrWhiteSpace(info.CurrentArtist) || info.Duration <= TimeSpan.Zero)
            return;
        var key = (Track: info.CurrentTrack, Artist: info.CurrentArtist, Duration: (int)info.Duration.TotalSeconds, Priority: _settings.LyricsProviderPriority);
        if (_lyricsPrefetchKey == key) return;
        _lyricsPrefetchKey = key;
        // Start the selected provider on track changes; expansion shares this exact request/cache.
        _lyricsService.FetchSyncedLyricsAsync(
                key.Track,
                key.Artist,
                key.Duration,
                key.Priority,
                album: info.CurrentAlbum,
                youtubeVideoId: info.YouTubeVideoId)
            .SafeFireAndForget("LYRICS-PREFETCH");
    }

    private async Task FetchLyricsForTrack(MediaInfo info)
    {
        if (!CanFetchSyncedText) return;
        _subtitleSearchController.Invalidate();
        if (!_settings.EnableSpotifyLyrics || !_settings.EnableOnlineLyrics || _settings.EnableLocalOnlyMode)
        {
            ResetSpotifyCanvas();
            HideLyricsWidget();
            return;
        }
        if (info.Duration <= TimeSpan.Zero) return;

        string trackKey = $"{info.CurrentTrack}|{info.CurrentArtist}";

        if (trackKey == _lyricsTrackKey && (_currentLyrics != null && _currentLyrics.Count > 0 || !_isLyricsActive)) return;
        int generation = ++_lyricsFetchGeneration;
        _lyricsTrackKey = trackKey;
        _syncedTextSource = SyncedTextSource.SpotifyLyrics;
        _subtitleRequestKey = null;

        if (info.Platform != MediaPlatform.Spotify)
        {
            ResetSpotifyCanvas();
            HideLyricsWidget();
            return;
        }

        SpotifyCanvasController.UpdateTrack(info);

        if (_isLyricsActive || _isExpanded)
        {
            _currentLyrics = null;
            UpdateLyricsTimerState();
            _currentLyricIndex = -1;
            _lyricsProvider = "";
            ShowLyricsSearchState(isYouTube: false);
        }

        int durationSec = (int)info.Duration.TotalSeconds;

        LyricsResult? presented = null;
        bool IsActiveTrackScope() => generation == _lyricsFetchGeneration && trackKey == _lyricsTrackKey &&
            _settings.EnableSpotifyLyrics && _settings.EnableOnlineLyrics && !_settings.EnableLocalOnlyMode;
        bool IsCurrentRequest() => IsActiveTrackScope() && CanFetchSyncedText;
        void PresentAvailable(LyricsResult result)
        {
            if (!IsCurrentRequest() || ReferenceEquals(presented, result)) return;
            // A queued line preview must never replace a completed word result.
            if (presented != null && HasWordSyncedLines(presented.Lines) && !HasWordSyncedLines(result.Lines)) return;
            if (presented != null && !HasWordSyncedLines(result.Lines) && string.Equals(presented.Provider, result.Provider, StringComparison.Ordinal)) return;
            presented = result;
            ApplySyncedLines(result.Lines, info, provider: result.Provider);
        }

        LyricsResult? lyrics = await _lyricsService.FetchSyncedLyricsAsync(
            info.CurrentTrack,
            info.CurrentArtist,
            durationSec,
            _settings.LyricsProviderPriority,
            onLyricsAvailable: result => Dispatcher.BeginInvoke(new Action(() => PresentAvailable(result))),
            album: info.CurrentAlbum,
            youtubeVideoId: info.YouTubeVideoId);

        if (!IsActiveTrackScope()) return;
        if (!CanFetchSyncedText) { _lyricsTrackKey = ""; return; }

        if (lyrics != null) PresentAvailable(lyrics);
        else if (presented == null) ApplySyncedLines(null, info);
    }

    private static bool HasWordSyncedLines(System.Collections.Generic.IReadOnlyList<LyricLine> lines)
    {
        for (int i = 0; i < lines.Count; i++)
        {
            if (lines[i].Words is { Length: > 0 }) return true;
        }
        return false;
    }


    private void ShowSpotifyCanvasBackgroundIfAvailable()
    {
        _spotifyCanvasController?.SetSurfaceVisibility(IsSpotifyCanvasSurfaceVisible);
    }

    private void SuspendSpotifyCanvasLifecycle()
    {
        _spotifyCanvasController?.SetSurfaceVisibility(false);
    }

    private void ResumeSpotifyCanvasLifecycle()
    {
        _spotifyCanvasController?.SetSurfaceVisibility(IsSpotifyCanvasSurfaceVisible);
    }

    private void DisposeSpotifyCanvasLifecycle()
    {
        _spotifyCanvasController?.Dispose();
        _spotifyCanvasController = null;
        _spotifyCanvasPresenter = null;
        for (int i = LyricsCanvasViewport.Children.Count - 1; i >= 0; i--)
            if (LyricsCanvasViewport.Children[i] is MediaElement)
                LyricsCanvasViewport.Children.RemoveAt(i);
    }

    internal void UpdateSpotifyCanvasPresentationContext()
    {
        if (_spotifyCanvasController == null) return;

        bool canFadeIn = _isLyricsActive &&
                         _isExpanded &&
                         !_isAnimating &&
                         !_isTimerView &&
                         !_isAudioView &&
                         !_isSecondaryView && !_isCameraView && !_isAiUsageView;

        bool blurFallbackEnabled = _settings.EnableBlurEffects && !IsLiquidGlassEnabled;

        _spotifyCanvasController.UpdatePresentationContext(
            canFadeIn: canFadeIn,
            blurFallbackEnabled: blurFallbackEnabled,
            isLyricsActive: _isLyricsActive);
    }

    private void ApplySpotifyCanvasBrightness()
    {
        _spotifyCanvasController?.UpdateSettings(_settings);
        UpdateSpotifyCanvasPresentationContext();
    }


    private void ResetSpotifyCanvas()
    {
        _spotifyCanvasController?.Reset();
    }

    private void UpdateSpotifyCanvasPlaybackState(MediaInfo info)
    {
        _spotifyCanvasController?.UpdatePlaybackState(info.IsPlaying);
    }

    private void FadeInSpotifyCanvasBackgroundIfReady()
    {
        UpdateSpotifyCanvasPresentationContext();
        _spotifyCanvasPresenter?.FadeInBackgroundIfReady();
    }

    private bool CanLoadSubtitles => _settings.EnableYouTubeSubtitles &&
        _settings.AllowOnlineSubtitles && !_settings.EnableLocalOnlyMode;

    private async Task FetchSubtitlesForTrack(MediaInfo info, bool force = false)
    {
        if (!CanFetchSyncedText) return;
        if (!CanLoadSubtitles)
        {
            HideLyricsWidget();
            return;
        }

        string videoId = info.YouTubeVideoId ?? "";
        string rawTrackIdentity = $"{info.CurrentTrack}|{info.CurrentArtist}";
        if (string.IsNullOrEmpty(videoId) &&
            !string.IsNullOrEmpty(info.CurrentTrack) &&
            !force &&
            string.Equals(rawTrackIdentity, _resolvedSubtitleTrackIdentity, StringComparison.Ordinal) &&
            !string.IsNullOrEmpty(_lastKnownYouTubeVideoId))
        {
            videoId = _lastKnownYouTubeVideoId;
            info.YouTubeVideoId = videoId;
        }

        // Preserve resolved "yt:{id}" key and avoid overwriting with unresolved
        // fallback when MediaChanged fires with empty videoId while subtitles are already loaded.
        if (string.IsNullOrEmpty(videoId) && !string.IsNullOrEmpty(info.CurrentTrack)
            && !force && _lyricsTrackKey.StartsWith("yt:", StringComparison.Ordinal)
            && !_lyricsTrackKey.StartsWith("yt-lrc:", StringComparison.Ordinal)
            && _currentLyrics != null && _currentLyrics.Count > 0)
        {
            return;
        }

        string trackKey = !string.IsNullOrEmpty(videoId) ? $"yt:{videoId}" : $"yt-lrc:{info.CurrentTrack}|{info.CurrentArtist}";
        // MediaChanged can repeat without a track change, including after a
        // negative result. Retry only for new metadata or an explicit user retry.
        if (!force && trackKey == _subtitleRequestKey) return;
        _subtitleRequestKey = trackKey;

        if (trackKey != _lyricsTrackKey)
        {
            _subtitleFetchFailureCount = 0;
            _lastSubtitleFetchFailureTime = DateTime.MinValue;
        }
        else if (!force)
        {
            if (_currentLyrics != null && _currentLyrics.Count > 0)
            {
                return;
            }

            if (!_isLyricsActive)
            {
                bool cooldownExpired = (DateTime.UtcNow - _lastSubtitleFetchFailureTime) > TimeSpan.FromSeconds(5);
                if (!cooldownExpired || _subtitleFetchFailureCount >= 4)
                {
                    return;
                }
            }
        }

        _lyricsTrackKey = trackKey;
        _syncedTextSource = SyncedTextSource.YouTubeSubtitles;

        // Reset current lyrics immediately so UpdateLyricsDisplay won't run old subtitles for the new track
        _currentLyrics = null;
        UpdateLyricsTimerState();
        _currentLyricIndex = -1;
        _lyricsProvider = "";

        await _subtitleSearchController.SearchAsync(
            () => ResolveSubtitleVideoIdAsync(info, videoId),
            id => _youtubeSubtitleService.FetchSubtitlesAsync(id, force: force),
            id =>
            {
                _lastKnownYouTubeVideoId = id;
                _resolvedSubtitleTrackIdentity = rawTrackIdentity;
                info.YouTubeVideoId = id;
                if (_currentMediaInfo != null && MediaUpdateQueue.SameTrack(info, _currentMediaInfo))
                    _currentMediaInfo.YouTubeVideoId = id;
                trackKey = $"yt:{id}";
                _lyricsTrackKey = trackKey;
                _subtitleRequestKey = trackKey;
                if (_isLyricsActive || _isExpanded)
                    ShowLyricsSearchState(isYouTube: true);
            },
            subtitles =>
            {
                if (!CanLoadSubtitles || trackKey != _lyricsTrackKey) return;

                if (subtitles == null || subtitles.Count == 0)
                {
                    _lastSubtitleFetchFailureTime = DateTime.UtcNow;
                    _subtitleFetchFailureCount++;
                }
                else
                {
                    _subtitleFetchFailureCount = 0;
                    _lastSubtitleFetchFailureTime = DateTime.MinValue;
                }

                ApplySyncedLines(subtitles, info, provider: "YouTube");
            }, searchKey: trackKey);
    }

    private async Task<string> ResolveSubtitleVideoIdAsync(MediaInfo info, string videoId)
    {
        if (!string.IsNullOrEmpty(videoId)) return videoId;

        if (!string.IsNullOrEmpty(info.CurrentTrack))
        {
            var lookup = await _mediaService.TryGetYouTubeVideoIdWithInfoAsync(
                info.CurrentTrack);
            if (!string.IsNullOrEmpty(lookup?.Id)) return lookup.Id;
        }

        string CurrentVideoId() =>
            _currentMediaInfo is { } current && MediaUpdateQueue.SameTrack(info, current)
                ? current.YouTubeVideoId ?? ""
                : "";

        videoId = CurrentVideoId();
        if (!string.IsNullOrEmpty(videoId)) return videoId;

        // Allow the browser extension to deliver metadata without flashing the
        // search widget when no usable ID arrives during this grace period.
        await Task.Delay(350);
        return CurrentVideoId();
    }

    private void ApplySyncedLines(
        List<LyricLine>? lines,
        MediaInfo info,
        string? provider = null)
    {
        if (lines == null || lines.Count == 0)
        {
            ++_lyricsLineTransitionVersion;
            if (AnimatedLyricsLayer != null) AnimatedLyricsLayer.OpacityMask = null;
            _currentLyrics = null;
            UpdateLyricsTimerState();
            _currentLyricIndex = -1;
            _lyricsProvider = "";
            ResetSpotifyCanvas();
            HideLyricsSearchState(immediate: true);
            if (_isLyricsActive)
                HideLyricsWidget();
            return;
        }

        _currentLyrics = lines;
        _currentLyricIndex = -1;
        _lyricsProvider = provider?.Trim() ?? "";

        var thumb = info.Thumbnail ?? _currentMediaInfo?.Thumbnail;
        if (thumb != null)
        {
            AnimateLyricsBlurImageSwitch(thumb);
        }

        // Always call ShowLyricsWidget — it now handles both the first-time and already-active cases,
        // ensuring CalendarWidget is collapsed and LyricsWidget is visible even after races.
        ShowLyricsWidget();

        bool transitionFromSearch =
            _isLyricsSearchVisible && LyricsSearchPanel.Visibility == Visibility.Visible;
        if (!transitionFromSearch)
        {
            HideLyricsSearchState(immediate: true);
        }

        int idx = FindCurrentLyricIndex();
        if (idx >= 0)
        {
            bool fromPlaceholder = LyricsPlaceholderPanel != null &&
                LyricsPlaceholderPanel.Visibility == Visibility.Visible &&
                LyricsPlaceholderPanel.Opacity > 0.05;

            _currentLyricIndex = idx;
            HideLyricsPlaceholder();
            AnimateLyricLine(_currentLyrics[idx].Text, transitionFromSearch, transitionFromPlaceholder: fromPlaceholder);
        }
        else
        {
            string placeholderTitle = !string.IsNullOrWhiteSpace(info.CurrentTrack) ? info.CurrentTrack : "";
            string placeholderArtist = (!string.IsNullOrWhiteSpace(info.CurrentArtist) &&
                MediaPlatformExtensions.ParsePlatform(info.CurrentArtist) is not (MediaPlatform.YouTube or MediaPlatform.Browser))
                ? info.CurrentArtist
                : "";
            ShowLyricsPlaceholder(
                placeholderTitle,
                placeholderArtist,
                _lyricsProvider,
                transitionFromSearch);
        }
    }

    private void ShowLyricsSearchState(bool isYouTube)
    {
        void ShowState()
        {
            if (_currentMediaInfo?.Thumbnail != null)
            {
                AnimateLyricsBlurImageSwitch(_currentMediaInfo.Thumbnail);
            }

            ShowLyricsWidget();

            string searchText = Loc.Get(isYouTube ? "subtitles.searching" : "lyrics.searching");
            if (_isLyricsSearchVisible && LyricsSearchPanel.Visibility == Visibility.Visible)
            {
                LyricsSearchText.Text = searchText;
                if (_lyricsSearchShimmerStoryboard == null)
                    StartLyricsSearchShimmer();
                return;
            }

            ++_lyricsLineTransitionVersion;
            if (AnimatedLyricsLayer != null) AnimatedLyricsLayer.OpacityMask = null;
            LyricTextA.BeginAnimation(OpacityProperty, null);
            LyricTextB.BeginAnimation(OpacityProperty, null);
            LyricTextA.Opacity = 0;
            LyricTextB.Opacity = 0;
            LyricTextA.Text = "";
            LyricTextB.Text = "";
            _lyricWords.Clear();

            HideLyricsPlaceholder(immediate: true);

            LyricsSearchText.Text = searchText;
            _isLyricsSearchVisible = true;
            UpdateLyricsTimerState();
            int transitionVersion = ++_lyricsSearchTransitionVersion;
            TranslateTransform searchTranslate = GetLyricsSearchTransform();
            LyricsSearchPanel.BeginAnimation(OpacityProperty, null);
            searchTranslate.BeginAnimation(TranslateTransform.YProperty, null);
            LyricsSearchPanel.Visibility = Visibility.Visible;

            if (AnimationConfig.ReduceMotion)
            {
                LyricsSearchPanel.Opacity = 1;
                searchTranslate.Y = 0;
            }
            else
            {
                LyricsSearchPanel.Opacity = 0;
                searchTranslate.Y = 8;

                var dur = new Duration(TimeSpan.FromMilliseconds(240));
                var easeOut = new CubicEase { EasingMode = EasingMode.EaseOut };
                var fadeIn = new DoubleAnimation(0, 1, dur) { EasingFunction = easeOut };
                var slideIn = new DoubleAnimation(8, 0, dur) { EasingFunction = easeOut };
                Timeline.SetDesiredFrameRate(fadeIn, AnimationConfig.TargetFps);
                Timeline.SetDesiredFrameRate(slideIn, AnimationConfig.TargetFps);
                fadeIn.Completed += (s, e) =>
                {
                    if (!_isLyricsSearchVisible || transitionVersion != _lyricsSearchTransitionVersion)
                        return;
                    LyricsSearchPanel.BeginAnimation(OpacityProperty, null);
                    LyricsSearchPanel.Opacity = 1;
                };
                slideIn.Completed += (s, e) =>
                {
                    if (!_isLyricsSearchVisible || transitionVersion != _lyricsSearchTransitionVersion)
                        return;
                    searchTranslate.BeginAnimation(TranslateTransform.YProperty, null);
                    searchTranslate.Y = 0;
                };
                LyricsSearchPanel.BeginAnimation(OpacityProperty, fadeIn);
                searchTranslate.BeginAnimation(TranslateTransform.YProperty, slideIn);
            }

            StartLyricsSearchShimmer();
        }

        if (Dispatcher.CheckAccess())
            ShowState();
        else
            Dispatcher.Invoke(ShowState);
    }

    private void HideLyricsSearchState(bool immediate = false)
    {
        _isLyricsSearchVisible = false;
        UpdateLyricsTimerState();
        int transitionVersion = ++_lyricsSearchTransitionVersion;
        TranslateTransform searchTranslate = GetLyricsSearchTransform();

        void FinishHide()
        {
            if (_isLyricsSearchVisible || transitionVersion != _lyricsSearchTransitionVersion)
                return;

            StopLyricsSearchShimmer();
            if (LyricsSearchPanel != null)
            {
                LyricsSearchPanel.BeginAnimation(OpacityProperty, null);
                searchTranslate?.BeginAnimation(TranslateTransform.YProperty, null);
                LyricsSearchPanel.Opacity = 0;
                if (searchTranslate != null) searchTranslate.Y = 0;
                LyricsSearchPanel.Visibility = Visibility.Collapsed;
            }
        }

        if (AnimationConfig.ReduceMotion || immediate || LyricsSearchPanel == null || LyricsSearchPanel.Visibility != Visibility.Visible)
        {
            FinishHide();
            return;
        }

        var duration = new Duration(TimeSpan.FromMilliseconds(160));
        var ease = new CubicEase { EasingMode = EasingMode.EaseIn };
        var fadeOut = new DoubleAnimation(LyricsSearchPanel.Opacity, 0, duration)
        {
            EasingFunction = ease
        };
        var slideOut = new DoubleAnimation(searchTranslate.Y, -8, duration)
        {
            EasingFunction = ease
        };
        fadeOut.Completed += (s, e) => FinishHide();
        Timeline.SetDesiredFrameRate(fadeOut, AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(slideOut, AnimationConfig.TargetFps);
        LyricsSearchPanel.BeginAnimation(OpacityProperty, fadeOut);
        searchTranslate.BeginAnimation(TranslateTransform.YProperty, slideOut);
    }

    private TranslateTransform GetLyricsSearchTransform()
    {
        if (LyricsSearchPanel.RenderTransform is TranslateTransform transform)
            return transform;

        var fallback = new TranslateTransform();
        LyricsSearchPanel.RenderTransform = fallback;
        return fallback;
    }

    private static readonly SolidColorBrush ReducedMotionLyricsSearchBrush = CreateFrozenBrush(Color.FromArgb(190, 255, 255, 255));
    private static readonly PropertyPath[] LyricsShimmerStopPaths =
    [
        new PropertyPath("(TextBlock.Foreground).(GradientBrush.GradientStops)[0].(GradientStop.Offset)", Array.Empty<object>()),
        new PropertyPath("(TextBlock.Foreground).(GradientBrush.GradientStops)[1].(GradientStop.Offset)", Array.Empty<object>()),
        new PropertyPath("(TextBlock.Foreground).(GradientBrush.GradientStops)[2].(GradientStop.Offset)", Array.Empty<object>())
    ];

    private static SolidColorBrush CreateFrozenBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private void StartLyricsSearchShimmer()
    {
        StopLyricsSearchShimmer();

        if (AnimationConfig.ReduceMotion)
        {
            LyricsSearchText.Foreground = ReducedMotionLyricsSearchBrush;
            return;
        }

        var shimmerBrush = new LinearGradientBrush
        {
            StartPoint = new Point(0, 0.5),
            EndPoint = new Point(1, 0.5),
            MappingMode = BrushMappingMode.RelativeToBoundingBox
        };
        shimmerBrush.GradientStops.Add(new GradientStop(Color.FromArgb(105, 255, 255, 255), -0.45));
        shimmerBrush.GradientStops.Add(new GradientStop(Color.FromArgb(245, 255, 255, 255), -0.20));
        shimmerBrush.GradientStops.Add(new GradientStop(Color.FromArgb(105, 255, 255, 255), 0.05));
        LyricsSearchText.Foreground = shimmerBrush;

        var duration = TimeSpan.FromMilliseconds(1600);
        var storyboard = new Storyboard { RepeatBehavior = RepeatBehavior.Forever };
        Timeline.SetDesiredFrameRate(storyboard, AnimationConfig.TargetFps);

        AddShimmerAnimation(storyboard, 0, -0.45, 1.05, duration);
        AddShimmerAnimation(storyboard, 1, -0.20, 1.30, duration);
        AddShimmerAnimation(storyboard, 2, 0.05, 1.55, duration);

        _lyricsSearchShimmerStoryboard = storyboard;
        storyboard.Begin(this, true);
    }

    private void AddShimmerAnimation(
        Storyboard storyboard,
        int gradientStopIndex,
        double from,
        double to,
        TimeSpan duration)
    {
        var animation = new DoubleAnimation(from, to, duration);
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        Storyboard.SetTarget(animation, LyricsSearchText);
        Storyboard.SetTargetProperty(animation, LyricsShimmerStopPaths[gradientStopIndex]);
        storyboard.Children.Add(animation);
    }

    private void StopLyricsSearchShimmer()
    {
        _lyricsSearchShimmerStoryboard?.Remove(this);
        _lyricsSearchShimmerStoryboard = null;
    }

    private int FindCurrentLyricIndex() => _currentMediaInfo == null ? -1 : FindLyricIndex(GetLyricsPosition());

    private TranslateTransform GetLyricsPlaceholderTransform()
    {
        if (LyricsPlaceholderTranslate != null)
            return LyricsPlaceholderTranslate;

        if (LyricsPlaceholderPanel?.RenderTransform is TranslateTransform transform)
            return transform;

        var fallback = new TranslateTransform();
        if (LyricsPlaceholderPanel != null)
            LyricsPlaceholderPanel.RenderTransform = fallback;
        return fallback;
    }

    private void ShowLyricsPlaceholder(
        string title,
        string artist,
        string provider,
        bool transitionFromSearch = false)
    {
        if (LyricsPlaceholderPanel == null) return;

        // Ensure search panel smoothly fades out when transitioning from search, or collapses immediately otherwise
        HideLyricsSearchState(immediate: !transitionFromSearch);

        bool isAlreadyShowing = _isLyricsPlaceholderActive &&
                                LyricsPlaceholderPanel.Visibility == Visibility.Visible;
        bool isSameTrack = LyricsPlaceholderTitle.Text == title && LyricsPlaceholderArtist.Text == artist;

        if (isAlreadyShowing && isSameTrack)
        {
            _isLyricsPlaceholderActive = true;
            return;
        }

        _isLyricsPlaceholderActive = true;
        int transitionVersion = ++_lyricsPlaceholderTransitionVersion;
        var transform = GetLyricsPlaceholderTransform();

        // 1. If active lyric lines are currently visible (e.g. transitioning into an instrumental gap),
        // gracefully fade and slide them out instead of snapping to 0.
        bool hasActiveLyricA = LyricTextA != null && LyricTextA.Opacity > 0.05;
        bool hasActiveLyricB = LyricTextB != null && LyricTextB.Opacity > 0.05;
        bool hasActiveLyrics = hasActiveLyricA || hasActiveLyricB;

        if (hasActiveLyrics && !AnimationConfig.ReduceMotion)
        {
            int lineVersion = ++_lyricsLineTransitionVersion;
            var lyricEase = new CubicEase { EasingMode = EasingMode.EaseIn };
            var lyricDur = new Duration(TimeSpan.FromMilliseconds(220));

            if (hasActiveLyricA)
            {
                double opacity = LyricTextA!.Opacity;
                double y = LyricTranslateA?.Y ?? 0;
                LyricTextA!.BeginAnimation(OpacityProperty, null);
                LyricTranslateA?.BeginAnimation(TranslateTransform.YProperty, null);
                LyricTextA.Opacity = opacity;
                if (LyricTranslateA != null) LyricTranslateA.Y = y;
                var fadeOutA = new DoubleAnimation(opacity, 0, lyricDur) { EasingFunction = lyricEase };
                var slideOutA = new DoubleAnimation(y, -10, lyricDur) { EasingFunction = lyricEase };
                Timeline.SetDesiredFrameRate(fadeOutA, AnimationConfig.TargetFps);
                Timeline.SetDesiredFrameRate(slideOutA, AnimationConfig.TargetFps);
                fadeOutA.Completed += (s, e) =>
                {
                    if (lineVersion != _lyricsLineTransitionVersion || !_isLyricsPlaceholderActive) return;
                    LyricTextA.BeginAnimation(OpacityProperty, null);
                    LyricTextA.Opacity = 0;
                    LyricTextA.Text = "";
                };
                LyricTextA.BeginAnimation(OpacityProperty, fadeOutA);
                LyricTranslateA?.BeginAnimation(TranslateTransform.YProperty, slideOutA);
            }

            if (hasActiveLyricB)
            {
                double opacity = LyricTextB!.Opacity;
                double y = LyricTranslateB?.Y ?? 0;
                LyricTextB!.BeginAnimation(OpacityProperty, null);
                LyricTranslateB?.BeginAnimation(TranslateTransform.YProperty, null);
                LyricTextB.Opacity = opacity;
                if (LyricTranslateB != null) LyricTranslateB.Y = y;
                var fadeOutB = new DoubleAnimation(opacity, 0, lyricDur) { EasingFunction = lyricEase };
                var slideOutB = new DoubleAnimation(y, -10, lyricDur) { EasingFunction = lyricEase };
                Timeline.SetDesiredFrameRate(fadeOutB, AnimationConfig.TargetFps);
                Timeline.SetDesiredFrameRate(slideOutB, AnimationConfig.TargetFps);
                fadeOutB.Completed += (s, e) =>
                {
                    if (lineVersion != _lyricsLineTransitionVersion || !_isLyricsPlaceholderActive) return;
                    LyricTextB.BeginAnimation(OpacityProperty, null);
                    LyricTextB.Opacity = 0;
                    LyricTextB.Text = "";
                };
                LyricTextB.BeginAnimation(OpacityProperty, fadeOutB);
                LyricTranslateB?.BeginAnimation(TranslateTransform.YProperty, slideOutB);
            }
        }
        else
        {
            if (LyricTextA != null)
            {
                LyricTextA.BeginAnimation(OpacityProperty, null);
                LyricTranslateA?.BeginAnimation(TranslateTransform.YProperty, null);
                LyricTextA.Opacity = 0;
                LyricTextA.Text = "";
            }
            if (LyricTextB != null)
            {
                LyricTextB.BeginAnimation(OpacityProperty, null);
                LyricTranslateB?.BeginAnimation(TranslateTransform.YProperty, null);
                LyricTextB.Opacity = 0;
                LyricTextB.Text = "";
            }
        }

        // 2. Set new content
        ++_lyricsLineTransitionVersion;
        if (AnimatedLyricsLayer != null) AnimatedLyricsLayer.OpacityMask = null;
        LyricsPlaceholderTitle.Text = title;
        LyricsPlaceholderArtist.Text = artist;
        LyricsPlaceholderProvider.Text = string.IsNullOrWhiteSpace(provider)
            ? ""
            : $"Provided by: {provider}";
        LyricsPlaceholderProvider.Visibility = string.IsNullOrWhiteSpace(provider)
            ? Visibility.Collapsed
            : Visibility.Visible;

        LyricsPlaceholderPanel.Visibility = Visibility.Visible;
        LyricsPlaceholderPanel.BeginAnimation(OpacityProperty, null);
        transform.BeginAnimation(TranslateTransform.YProperty, null);

        if (AnimationConfig.ReduceMotion)
        {
            LyricsPlaceholderPanel.Opacity = 1.0;
            transform.Y = 0;
            return;
        }

        // 3. Coordinate appear animation
        double startY = 6;
        if (transitionFromSearch)
        {
            startY = 10;
        }
        else if (hasActiveLyrics)
        {
            startY = 8;
        }
        LyricsPlaceholderPanel.Opacity = 0;
        transform.Y = startY;

        // A null BeginTime disables a WPF animation instead of starting it immediately.
        TimeSpan delay = TimeSpan.Zero;
        if (transitionFromSearch)
        {
            delay = TimeSpan.FromMilliseconds(70);
        }
        else if (hasActiveLyrics)
        {
            delay = TimeSpan.FromMilliseconds(60);
        }

        var duration = new Duration(TimeSpan.FromMilliseconds(320));
        var easeOut = new ExponentialEase { Exponent = 5, EasingMode = EasingMode.EaseOut };

        var fadeIn = new DoubleAnimation(0, 1, duration)
        {
            EasingFunction = easeOut,
            BeginTime = delay
        };
        var slideIn = new DoubleAnimation(startY, 0, duration)
        {
            EasingFunction = easeOut,
            BeginTime = delay
        };

        fadeIn.Completed += (s, e) =>
        {
            if (!_isLyricsPlaceholderActive || transitionVersion != _lyricsPlaceholderTransitionVersion) return;
            LyricsPlaceholderPanel.BeginAnimation(OpacityProperty, null);
            LyricsPlaceholderPanel.Opacity = 1.0;
        };
        slideIn.Completed += (s, e) =>
        {
            if (!_isLyricsPlaceholderActive || transitionVersion != _lyricsPlaceholderTransitionVersion) return;
            transform.BeginAnimation(TranslateTransform.YProperty, null);
            transform.Y = 0;
        };

        Timeline.SetDesiredFrameRate(fadeIn, AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(slideIn, AnimationConfig.TargetFps);

        LyricsPlaceholderPanel.BeginAnimation(OpacityProperty, fadeIn);
        transform.BeginAnimation(TranslateTransform.YProperty, slideIn);
    }

    private void HideLyricsPlaceholder(bool immediate = false)
    {
        if (LyricsPlaceholderPanel == null) return;
        _isLyricsPlaceholderActive = false;
        if (LyricsPlaceholderPanel.Visibility == Visibility.Collapsed && LyricsPlaceholderPanel.Opacity < 0.01) return;

        int transitionVersion = ++_lyricsPlaceholderTransitionVersion;
        var transform = GetLyricsPlaceholderTransform();

        void FinishHide()
        {
            if (_isLyricsPlaceholderActive || transitionVersion != _lyricsPlaceholderTransitionVersion) return;
            LyricsPlaceholderPanel.BeginAnimation(OpacityProperty, null);
            transform.BeginAnimation(TranslateTransform.YProperty, null);
            LyricsPlaceholderPanel.Opacity = 0;
            transform.Y = 0;
            LyricsPlaceholderPanel.Visibility = Visibility.Collapsed;
        }

        if (AnimationConfig.ReduceMotion || immediate)
        {
            FinishHide();
            return;
        }

        var duration = new Duration(TimeSpan.FromMilliseconds(220));
        var easeIn = new CubicEase { EasingMode = EasingMode.EaseIn };

        double currentOpacity = LyricsPlaceholderPanel.Opacity;
        if (currentOpacity <= 0.01)
        {
            FinishHide();
            return;
        }

        var fadeOut = new DoubleAnimation(currentOpacity, 0, duration)
        {
            EasingFunction = easeIn
        };
        var slideOut = new DoubleAnimation(transform.Y, -8, duration)
        {
            EasingFunction = easeIn
        };

        fadeOut.Completed += (s, e) => FinishHide();

        Timeline.SetDesiredFrameRate(fadeOut, AnimationConfig.TargetFps);
        Timeline.SetDesiredFrameRate(slideOut, AnimationConfig.TargetFps);

        LyricsPlaceholderPanel.BeginAnimation(OpacityProperty, fadeOut);
        transform.BeginAnimation(TranslateTransform.YProperty, slideOut);
    }

    private TimeSpan GetLyricsPosition() => GetLyricsPlayback().Position;

    private (TimeSpan Position, bool Playing) GetLyricsPlayback()
    {
        var frame = MediaPlayback.GetCurrentProgressFrame();
        if (frame.Duration > TimeSpan.Zero)
            return (frame.Position, frame.State is ProgressState.Playing or ProgressState.Seeking);
        if (_currentMediaInfo == null) return (TimeSpan.Zero, false);
        var info = _currentMediaInfo;
        TimeSpan position = info.Position;
        if (info.IsPlaying)
            position += TimeSpan.FromSeconds(Math.Clamp((DateTimeOffset.UtcNow - info.LastUpdated.ToUniversalTime()).TotalSeconds, 0, 600));
        if (info.Duration > TimeSpan.Zero && position > info.Duration) position = info.Duration;
        return (position, info.IsPlaying);
    }

    private ReadOnlySpan<long> EnsureLyricTimelineTicks()
    {
        var lines = _currentLyrics;
        if (lines == null || lines.Count == 0)
        {
            _cachedLyricsTimelineRef = null;
            return ReadOnlySpan<long>.Empty;
        }

        if (!ReferenceEquals(_cachedLyricsTimelineRef, lines) || _cachedLyricTimestampsTicks.Length != lines.Count)
        {
            var ticks = new long[lines.Count];
            for (int i = 0; i < lines.Count; i++)
            {
                ticks[i] = lines[i].Time.Ticks;
            }
            _cachedLyricTimestampsTicks = ticks;
            _cachedLyricsTimelineRef = lines;
        }

        return _cachedLyricTimestampsTicks;
    }

    private void UpdateLyricsDisplay()
    {
        if (!_isLyricsActive || _isLyricsSearchVisible || _currentLyrics == null || _currentLyrics.Count == 0)
            return;

        var playback = GetLyricsPlayback();
        TimeSpan position = playback.Position;
        ReadOnlySpan<long> timestamps = EnsureLyricTimelineTicks();
        bool currentHasWords = _currentLyricIndex >= 0 &&
            _currentLyricIndex < _currentLyrics.Count &&
            _currentLyrics[_currentLyricIndex].Words is { Length: > 0 };
        var eval = M10Native.EvalLyricTimeline(timestamps, position.Ticks, playback.Playing, currentHasWords);
        int newIndex = eval.ActiveIndex;

        if (newIndex != _currentLyricIndex && newIndex >= 0)
        {
            bool fromPlaceholder = _currentLyricIndex < 0 ||
                (LyricsPlaceholderPanel != null && LyricsPlaceholderPanel.Visibility == Visibility.Visible && LyricsPlaceholderPanel.Opacity > 0.05);

            if (_currentLyricIndex < 0)
                HideLyricsPlaceholder();

            _currentLyricIndex = newIndex;
            string lineText = _currentLyrics[newIndex].Text;
            AnimateLyricLine(lineText, transitionFromSearch: false, transitionFromPlaceholder: fromPlaceholder);
            if (_currentLyrics[newIndex].Words is { Length: > 0 } && !currentHasWords)
            {
                eval = M10Native.EvalLyricTimeline(timestamps, position.Ticks, playback.Playing, hasWordKaraoke: true);
            }
        }
        else if (newIndex < 0)
        {
            _lyricWords.Clear();
            bool wasLyricActive = _currentLyricIndex >= 0;
            _currentLyricIndex = -1;

            // Show track info during instrumental gaps/intro — always use _currentMediaInfo for accurate data.
            string gapTitle = "";
            string gapArtist = "";

            if (_currentMediaInfo != null)
            {
                gapTitle = _currentMediaInfo.CurrentTrack ?? "";

                // Only show artist if it's a real artist name, not a platform identifier
                if (!string.IsNullOrWhiteSpace(_currentMediaInfo.CurrentArtist) &&
                    MediaPlatformExtensions.ParsePlatform(_currentMediaInfo.CurrentArtist) is not (MediaPlatform.YouTube or MediaPlatform.Browser))
                {
                    gapArtist = _currentMediaInfo.CurrentArtist;
                }
            }

            bool isPlaceholderActive = LyricsPlaceholderPanel != null &&
                LyricsPlaceholderPanel.Visibility == Visibility.Visible &&
                LyricsPlaceholderTitle.Text == gapTitle &&
                LyricsPlaceholderArtist.Text == gapArtist;

            if (wasLyricActive || !isPlaceholderActive)
            {
                ShowLyricsPlaceholder(gapTitle, gapArtist, _lyricsProvider);
            }
        }

        _lyricWords.Update(position, playback.Playing);
        if (_lyricsTimer != null && eval.NextWakeupMs > 0 &&
            Math.Abs(_lyricsTimer.Interval.TotalMilliseconds - eval.NextWakeupMs) >= 4.0)
        {
            _lyricsTimer.Interval = TimeSpan.FromMilliseconds(eval.NextWakeupMs);
        }
    }

    private int FindLyricIndex(TimeSpan position)
    {
        if (_currentLyrics == null || _currentLyrics.Count == 0) return -1;
        return M10Native.EvalLyricTimeline(
            EnsureLyricTimelineTicks(),
            position.Ticks,
            playing: false,
            hasWordKaraoke: false).ActiveIndex;
    }

    private void AnimateLyricLine(
        string newText,
        bool transitionFromSearch = false,
        bool transitionFromPlaceholder = false)
    {
        if (LyricTextA == null || LyricTextB == null) return;

        HideLyricsSearchState(immediate: !transitionFromSearch);
        if (!transitionFromPlaceholder)
        {
            HideLyricsPlaceholder(immediate: true);
        }

        // Apply edge fade mask only during transitions and remove when settled
        // so resting text rows are not dimmed.
        _lyricsLayerFadeMask ??= AnimatedLyricsLayer.OpacityMask ?? CreateLyricsLayerFadeMask();
        int transitionVersion = ++_lyricsLineTransitionVersion;

        // Track the incoming layer explicitly: a fast next line can arrive before
        // its entrance reaches half opacity.
        bool useA = ReferenceEquals(_activeLyricText, LyricTextA);
        TextBlock outgoing = useA ? LyricTextA : LyricTextB;
        TextBlock incoming = useA ? LyricTextB : LyricTextA;
        TranslateTransform outTransform = useA ? LyricTranslateA : LyricTranslateB;
        TranslateTransform inTransform = useA ? LyricTranslateB : LyricTranslateA;
        _activeLyricText = incoming;

        // Capture the displayed values before removing the previous clocks.
        double outgoingOpacity = outgoing.Opacity;
        double outgoingY = outTransform.Y;

        outgoing.BeginAnimation(OpacityProperty, null);
        outTransform.BeginAnimation(TranslateTransform.YProperty, null);
        incoming.BeginAnimation(OpacityProperty, null);
        inTransform.BeginAnimation(TranslateTransform.YProperty, null);

        double startY = (transitionFromSearch || transitionFromPlaceholder) ? 10 : 14;
        bool hasOutgoingText = !string.IsNullOrWhiteSpace(outgoing.Text);
        outgoing.Opacity = hasOutgoingText ? outgoingOpacity : 0;
        outTransform.Y = outgoingY;
        incoming.Opacity = 0;
        incoming.Text = newText;
        var line = _currentLyrics != null && _currentLyricIndex >= 0 && _currentLyricIndex < _currentLyrics.Count
            ? _currentLyrics[_currentLyricIndex] : new LyricLine(TimeSpan.Zero, newText);
        bool hasWordTiming = line.Words is { Length: > 0 } && line.Text == newText;
        if (hasWordTiming) startY = 6;
        _lyricWords.SetLine(incoming, line.Text == newText ? line : new LyricLine(TimeSpan.Zero, newText));
        var playback = GetLyricsPlayback();
        _lyricWords.Update(playback.Position, playback.Playing);
        // WPF arranges the new text before rendering. The entrance delay keeps
        // it invisible during that pass without flushing the entire layout queue.
        // Keep the base position identical to the animation endpoint. The
        // delayed animation supplies startY without changing the resting layout.
        inTransform.Y = 0;

        if (AnimationConfig.ReduceMotion)
        {
            outgoing.Opacity = 0;
            incoming.Opacity = 1;
            outTransform.Y = 0;
            inTransform.Y = 0;
            AnimatedLyricsLayer.OpacityMask = null;
            return;
        }

        AnimatedLyricsLayer.OpacityMask = ShouldApplyLyricsEdgeFadeMask(outgoing, incoming, hasOutgoingText, startY)
            ? _lyricsLayerFadeMask
            : null;

        int fps = VNotch.Services.AnimationConfig.TargetFps;
        var outDur = new Duration(TimeSpan.FromMilliseconds(hasWordTiming ? 180 : 300));
        var inDur = new Duration(TimeSpan.FromMilliseconds(hasWordTiming ? 220 : 450));
        double delayMs = 25;
        if (transitionFromSearch)
        {
            delayMs = 75;
        }
        else if (transitionFromPlaceholder)
        {
            delayMs = 110;
        }
        else if (hasWordTiming)
        {
            delayMs = 0;
        }

        var inDelay = TimeSpan.FromMilliseconds(delayMs);
        var easeOut = _easeExpOut5;
        var easeIn = _easeCubicIn;

        var fadeOut = new DoubleAnimation(outgoingOpacity, 0, outDur) { EasingFunction = easeIn };
        var slideOut = new DoubleAnimation(outgoingY, hasWordTiming ? -6 : -14, outDur) { EasingFunction = easeIn };
        Timeline.SetDesiredFrameRate(fadeOut, fps);
        Timeline.SetDesiredFrameRate(slideOut, fps);

        if (hasOutgoingText)
        {
            outgoing.BeginAnimation(OpacityProperty, fadeOut);
            outTransform.BeginAnimation(TranslateTransform.YProperty, slideOut);
        }

        var fadeIn = new DoubleAnimation(0, 1, inDur)
        {
            EasingFunction = easeOut,
            BeginTime = inDelay,
            FillBehavior = FillBehavior.HoldEnd
        };
        var slideIn = new DoubleAnimation(startY, 0, inDur)
        {
            EasingFunction = easeOut,
            BeginTime = inDelay,
            FillBehavior = FillBehavior.HoldEnd
        };
        fadeIn.Completed += (s, e) =>
        {
            if (transitionVersion != _lyricsLineTransitionVersion) return;

            AnimatedLyricsLayer.OpacityMask = null;
        };
        // Keep the completed clocks at their final values. Detaching them here
        // changes the text's rendering state on the settling frame. The next
        // line transition (or hide) already clears both clocks before reuse.
        Timeline.SetDesiredFrameRate(fadeIn, fps);
        Timeline.SetDesiredFrameRate(slideIn, fps);

        incoming.BeginAnimation(OpacityProperty, fadeIn);
        inTransform.BeginAnimation(TranslateTransform.YProperty, slideIn);
    }

    private static readonly ExponentialEase LyricsFadeOutEaseExp4In = CreateFrozenExponentialEase(4, EasingMode.EaseIn);
    private static readonly ExponentialEase LyricsRevealEaseExp6Out = CreateFrozenExponentialEase(6, EasingMode.EaseOut);

    private bool ShouldApplyLyricsEdgeFadeMask(
        TextBlock outgoing,
        TextBlock incoming,
        bool hasOutgoingText,
        double slideOffset)
    {
        double layerHeight = AnimatedLyricsLayer.ActualHeight;
        double layerWidth = AnimatedLyricsLayer.ActualWidth;
        if (layerHeight <= 0 || layerWidth <= 0)
        {
            return false;
        }

        incoming.Measure(new Size(layerWidth, double.PositiveInfinity));
        double inHeight = Math.Min(incoming.DesiredSize.Height, incoming.MaxHeight);
        double outHeight = hasOutgoingText ? outgoing.ActualHeight : 0;
        double maxTextHeight = Math.Max(inHeight, outHeight);
        double verticalClearance = ((layerHeight - maxTextHeight) * 0.5) - Math.Abs(slideOffset);
        return verticalClearance < 4.0;
    }

    private static LinearGradientBrush CreateLyricsLayerFadeMask()
    {
        var mask = new LinearGradientBrush
        {
            StartPoint = new Point(0, 0),
            EndPoint = new Point(0, 1)
        };
        mask.GradientStops.Add(new GradientStop(Colors.Transparent, 0.0));
        mask.GradientStops.Add(new GradientStop(Colors.Black, 0.08));
        mask.GradientStops.Add(new GradientStop(Colors.Black, 0.92));
        mask.GradientStops.Add(new GradientStop(Colors.Transparent, 1.0));
        mask.Freeze();
        return mask;
    }

    private static ExponentialEase CreateFrozenExponentialEase(double exponent, EasingMode mode)
    {
        var ease = new ExponentialEase { Exponent = exponent, EasingMode = mode };
        ease.Freeze();
        return ease;
    }

    private void ResetLyricsWidgetTransforms()
    {
        if (LyricsWidgetTranslate != null)
        {
            LyricsWidgetTranslate.BeginAnimation(TranslateTransform.YProperty, null);
            LyricsWidgetTranslate.Y = 0;
        }
        if (LyricsWidgetScale != null)
        {
            LyricsWidgetScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            LyricsWidgetScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            LyricsWidgetScale.ScaleX = 1.0;
            LyricsWidgetScale.ScaleY = 1.0;
        }
    }

    private void RunOnLyricsDispatcher(Action action)
    {
        if (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished) return;
        if (Dispatcher.CheckAccess())
        {
            action();
            return;
        }
        try
        {
            Dispatcher.Invoke(action);
        }
        catch (OperationCanceledException) when (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished)
        {
        }
    }

    private void ShowLyricsWidget()
    {
        bool alreadyActive = _isLyricsActive;
        _isLyricsActive = true;
        UpdateLyricsTimerState();
        UpdateSpotifyCanvasPresentationContext();

        RunOnLyricsDispatcher(() =>
        {
            int fps = VNotch.Services.AnimationConfig.TargetFps;
            // Enforce CalendarWidget hidden and LyricsWidget visible to resolve
            // uncommitted visual states during in-flight animations.
            if (CalendarWidget.Visibility != Visibility.Collapsed || CalendarWidget.Opacity > 0.01)
            {
                CalendarWidget.BeginAnimation(OpacityProperty, null);
                if (!alreadyActive)
                {
                    // Animate fade-out when transitioning for the first time
                    var fadeOutCalendar = new DoubleAnimation(CalendarWidget.Opacity, 0, new Duration(TimeSpan.FromMilliseconds(250)))
                    {
                        EasingFunction = LyricsFadeOutEaseExp4In
                    };
                    fadeOutCalendar.Completed += (s, e) =>
                    {
                        if (!_isLyricsActive) return;
                        CalendarWidget.Visibility = Visibility.Collapsed;
                        CalendarWidget.BeginAnimation(OpacityProperty, null);
                    };
                    System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOutCalendar, fps);
                    CalendarWidget.BeginAnimation(OpacityProperty, fadeOutCalendar);
                }
                else
                {
                    // Already active — snap to collapsed immediately so it doesn't show through
                    CalendarWidget.Opacity = 0;
                    CalendarWidget.Visibility = Visibility.Collapsed;
                }
            }

            if (!alreadyActive)
            {
                var fadeOutGreeting = new DoubleAnimation(GreetingSection.Opacity, 0, new Duration(TimeSpan.FromMilliseconds(250)))
                {
                    EasingFunction = LyricsFadeOutEaseExp4In
                };
                fadeOutGreeting.Completed += (s, e) =>
                {
                    if (!_isLyricsActive) return;
                    GreetingSection.Visibility = Visibility.Collapsed;
                    GreetingSection.BeginAnimation(OpacityProperty, null);
                };
                System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOutGreeting, fps);
                GreetingSection.BeginAnimation(OpacityProperty, fadeOutGreeting);
            }

            // Always make LyricsWidget visible
            if (MediaRightColumn != null) MediaRightColumn.Visibility = Visibility.Visible;
            if (LyricsWidget.Visibility != Visibility.Visible || !alreadyActive)
            {
                double startOpacity = LyricsWidget.Visibility == Visibility.Visible ? LyricsWidget.Opacity : 0;
                LyricsWidget.Visibility = Visibility.Visible;

                if (!alreadyActive && !AnimationConfig.ReduceMotion)
                {
                    LyricsWidget.BeginAnimation(OpacityProperty, null);
                    LyricsWidget.Opacity = startOpacity;
                    var dur = new Duration(TimeSpan.FromMilliseconds(420));
                    var fadeIn = new DoubleAnimation(startOpacity, 1, dur) { EasingFunction = LyricsRevealEaseExp6Out };
                    fadeIn.Completed += (s, e) =>
                    {
                        if (!_isLyricsActive) return;
                        LyricsWidget.BeginAnimation(OpacityProperty, null);
                        LyricsWidget.Opacity = 1.0;
                    };
                    System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeIn, fps);
                    LyricsWidget.BeginAnimation(OpacityProperty, fadeIn);

                    if (LyricsWidgetTranslate != null && LyricsWidgetScale != null)
                    {
                        LyricsWidgetTranslate.BeginAnimation(TranslateTransform.YProperty, null);
                        LyricsWidgetScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                        LyricsWidgetScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
                        LyricsWidgetTranslate.Y = 10;
                        LyricsWidgetScale.ScaleX = 0.96;
                        LyricsWidgetScale.ScaleY = 0.96;

                        var slideIn = new DoubleAnimation(10, 0, dur) { EasingFunction = LyricsRevealEaseExp6Out };
                        var scaleIn = new DoubleAnimation(0.96, 1.0, dur) { EasingFunction = LyricsRevealEaseExp6Out };
                        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideIn, fps);
                        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(scaleIn, fps);
                        slideIn.Completed += (s, e) =>
                        {
                            if (!_isLyricsActive) return;
                            ResetLyricsWidgetTransforms();
                        };
                        LyricsWidgetTranslate.BeginAnimation(TranslateTransform.YProperty, slideIn);
                        LyricsWidgetScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleIn);
                        LyricsWidgetScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleIn);
                    }
                }
                else
                {
                    LyricsWidget.BeginAnimation(OpacityProperty, null);
                    LyricsWidget.Opacity = 1.0;
                    ResetLyricsWidgetTransforms();
                }
            }

            UpdateSpotifyCanvasPresentationContext();

            ResumeSpotifyCanvasLifecycle();
            ShowSpotifyCanvasBackgroundIfAvailable();

            FadeInLyricsBlurBackgroundIfActive();
            SyncExpandedMediaWidth(animate: !alreadyActive);
        });
    }

    private void HideLyricsWidget()
    {
        _lyricWords.Clear();
        _subtitleSearchController.Invalidate();
        if (!_isLyricsActive)
        {
            RunOnLyricsDispatcher(() =>
            {
                ++_lyricsLineTransitionVersion;
                if (AnimatedLyricsLayer != null) AnimatedLyricsLayer.OpacityMask = null;
                HideLyricsBlurBackgroundImmediately();
                SyncExpandedMediaWidth(animate: false);
            });
            return;
        }
        _isLyricsActive = false;
        UpdateLyricsTimerState();
        _isLyricsBlurFadeInProgress = false;
        UpdateSpotifyCanvasPresentationContext();
        _currentLyrics = null;
        _currentLyricIndex = -1;
        _lyricsProvider = "";

        RunOnLyricsDispatcher(() =>
        {
            ++_lyricsLineTransitionVersion;
            if (AnimatedLyricsLayer != null) AnimatedLyricsLayer.OpacityMask = null;
            int fps = VNotch.Services.AnimationConfig.TargetFps;
            HideLyricsSearchState(immediate: true);

            var fadeOutLyrics = new DoubleAnimation(LyricsWidget.Opacity, 0, new Duration(TimeSpan.FromMilliseconds(300)))
            {
                EasingFunction = LyricsFadeOutEaseExp4In
            };
            fadeOutLyrics.Completed += (s, e) =>
            {
                if (_isLyricsActive) return;

                LyricsWidget.Visibility = Visibility.Collapsed;
                LyricsWidget.BeginAnimation(OpacityProperty, null);
                LyricsWidget.Opacity = 0;

                if (LyricTextA != null) LyricTextA.Text = "";
                if (LyricTextB != null) LyricTextB.Text = "";
                if (LyricsPlaceholderPanel != null)
                {
                    LyricsPlaceholderPanel.Visibility = Visibility.Collapsed;
                    LyricsPlaceholderPanel.BeginAnimation(OpacityProperty, null);
                    LyricsPlaceholderPanel.Opacity = 0;
                }
                if (LyricsSearchPanel != null)
                {
                    LyricsSearchPanel.Visibility = Visibility.Collapsed;
                    LyricsSearchPanel.BeginAnimation(OpacityProperty, null);
                    LyricsSearchPanel.Opacity = 0;
                }
                UpdateSpotifyCanvasPresentationContext();
            };
            System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOutLyrics, fps);
            LyricsWidget.BeginAnimation(OpacityProperty, fadeOutLyrics);

            // The returning widget must never inherit the lyrics backdrop.
            HideLyricsBlurBackgroundImmediately();
            SyncExpandedMediaWidth(animate: true);

            SuspendSpotifyCanvasLifecycle();

            if (MediaRightColumn != null)
                MediaRightColumn.Visibility = IsNoWidgetMode && !_isLyricsActive ? Visibility.Collapsed : Visibility.Visible;
            CalendarWidget.Visibility = IsNoWidgetMode ? Visibility.Collapsed : Visibility.Visible;
            CalendarWidget.Opacity = 0;
            var fadeInCompanion = new DoubleAnimation(0, 1, new Duration(TimeSpan.FromMilliseconds(350)))
            {
                EasingFunction = LyricsRevealEaseExp6Out,
                BeginTime = TimeSpan.FromMilliseconds(150)
            };
            System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeInCompanion, fps);
            CalendarWidget.BeginAnimation(OpacityProperty, fadeInCompanion);

            if (ShouldShowGreetingSection)
            {
                GreetingSection.Visibility = Visibility.Visible;
                GreetingSection.Opacity = 0;
                GreetingSection.BeginAnimation(OpacityProperty, fadeInCompanion);
            }
            else
            {
                GreetingSection.Visibility = Visibility.Collapsed;
            }
        });
    }

    internal void CheckAndRetryYouTubeSubtitlesOnExpand()
    {
        if (!CanFetchSyncedText) return;
        if (_currentMediaInfo?.Platform == MediaPlatform.Spotify)
        {
            FetchLyricsForTrack(_currentMediaInfo).SafeFireAndForget("LYRICS-EXPAND");
            return;
        }
        if (!CanLoadSubtitles) return;
        if (_currentMediaInfo == null || !IsCurrentTrackYouTube(_currentMediaInfo)) return;
        if (_currentLyrics != null && _currentLyrics.Count > 0) return;

        FetchSubtitlesForTrack(_currentMediaInfo).SafeFireAndForget("SUBTITLES-EXPAND");
    }

    private static bool IsCurrentTrackYouTube(MediaInfo info)
    {
        return !string.IsNullOrEmpty(info.YouTubeVideoId)
            || info.Platform == MediaPlatform.YouTube
            || (info.CurrentArtist != null && info.CurrentArtist.Contains("YouTube", StringComparison.OrdinalIgnoreCase))
            || MediaPlatformExtensions.ParsePlatform(info.CurrentArtist ?? "") == MediaPlatform.YouTube
            || MediaPlatformExtensions.ParsePlatform(info.MediaSource ?? "") is MediaPlatform.YouTube or MediaPlatform.Browser;
    }

    private void ClearLyrics()
    {
        ++_lyricsFetchGeneration;
        _subtitleRequestKey = null;
        _resolvedSubtitleTrackIdentity = "";
        _lastKnownYouTubeVideoId = "";
        _lyricsTrackKey = "";
        _currentLyrics = null;
        UpdateLyricsTimerState();
        _currentLyricIndex = -1;
        _subtitleFetchFailureCount = 0;
        _lastSubtitleFetchFailureTime = DateTime.MinValue;
        _syncedTextSource = SyncedTextSource.None;
        _lyricsService.Reset();
        _lyricsPrefetchKey = null;
        _youtubeSubtitleService.Reset();
        ResetSpotifyCanvas();
        HideLyricsSearchState(immediate: true);
        HideLyricsWidget();

        void ClearLyricsBlurImages()
        {
            if (LyricsBlurImage != null)
            {
                LyricsBlurImage.BeginAnimation(OpacityProperty, null);
                LyricsBlurImage.Source = null;
            }
            if (LyricsBlurImageNext != null)
            {
                LyricsBlurImageNext.BeginAnimation(OpacityProperty, null);
                LyricsBlurImageNext.Opacity = 0.0;
                LyricsBlurImageNext.Source = null;
            }
        }

        if (Dispatcher.CheckAccess())
            ClearLyricsBlurImages();
        else
            Dispatcher.Invoke(ClearLyricsBlurImages);
    }
}
