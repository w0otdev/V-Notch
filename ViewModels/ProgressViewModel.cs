using System;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using CommunityToolkit.Mvvm.ComponentModel;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch.ViewModels;

public partial class ProgressViewModel : ObservableObject
{
    private readonly IMediaDetectionService _mediaService;
    private DateTime _lastMediaUpdate = DateTime.UtcNow;
    private TimeSpan _lastKnownPosition;
    private TimeSpan _lastKnownDuration;
    private DateTime _seekDebounceUntil = DateTime.MinValue;
    private string _lastSignature = "";
    private long _formattedPositionSecond = long.MinValue;
    private long _formattedDurationSecond = long.MinValue;
    private string _formattedPosition = "";
    private string _formattedDuration = "";
    private byte _isWebOrYouTube;

    [ObservableProperty]
    private double _position;

    [ObservableProperty]
    private string _currentTimeText = "0:00";

    [ObservableProperty]
    private string _remainingTimeText = "0:00";

    [ObservableProperty]
    private bool _isPlaying;

    [ObservableProperty]
    private bool _hasTimeline;

    [ObservableProperty]
    private bool _isIndeterminate;

    [ObservableProperty]
    private bool _isSeekEnabled;

    [ObservableProperty]
    private MediaInfo? _currentMediaInfo;

    public Func<bool>? IsExpandedCheck { get; set; }

    public ProgressViewModel(IMediaDetectionService mediaService) => _mediaService = mediaService;

    public void Update(MediaInfo info)
    {
        CurrentMediaInfo = info;
        _isWebOrYouTube = MediaProgressHelpers.IsLikelyBrowserProgressSource(info) ? (byte)1 : (byte)0;
        bool show = info.IsAnyMediaPlaying && (info.HasTimeline || info.IsTimelineIndeterminate);
        if (!show)
        {
            IsPlaying = false;
            IsIndeterminate = false;
            IsSeekEnabled = false;
            HasTimeline = true;
            _lastKnownDuration = _lastKnownPosition = TimeSpan.Zero;
            Position = 0;
            if (IsExpandedCheck?.Invoke() == true) Render();
            else CurrentTimeText = RemainingTimeText = "0:00";
            return;
        }

        if (info.IsTimelineIndeterminate)
        {
            _seekDebounceUntil = DateTime.MinValue;
            _lastKnownDuration = _lastKnownPosition = TimeSpan.Zero;
            HasTimeline = false;
            IsIndeterminate = true;
            IsSeekEnabled = false;
            IsPlaying = info.IsPlaying;
            if (IsExpandedCheck?.Invoke() == true) Render();
            return;
        }

        bool timelineModeChanged = IsIndeterminate;
        IsIndeterminate = false;
        HasTimeline = true;
        IsSeekEnabled = info.CanSeekTimeline;
        if (timelineModeChanged) _seekDebounceUntil = DateTime.MinValue;
        string signature = $"{info.SourceAppId}|{info.MediaSource}|{info.CurrentTrack}|{info.CurrentArtist}";
        var nowUtc = DateTime.UtcNow;
        if (signature != _lastSignature)
        {
            _lastSignature = signature;
            _seekDebounceUntil = DateTime.MinValue;
            _lastKnownDuration = info.Duration;
            _lastKnownPosition = info.Position;
            _lastMediaUpdate = nowUtc;
        }

        if (nowUtc < _seekDebounceUntil)
        {
            IsPlaying = info.IsPlaying;
            _lastKnownDuration = info.Duration;
            if (IsExpandedCheck?.Invoke() == true) Render();
            return;
        }

        _lastKnownDuration = info.Duration;
        _lastKnownPosition = info.Position;
        _lastMediaUpdate = info.LastUpdated.UtcDateTime;
        IsPlaying = info.IsPlaying;
        if (IsExpandedCheck?.Invoke() == true) Render();
    }

    public void Render()
    {
        if (CurrentMediaInfo == null) return;
        if (IsIndeterminate)
        {
            CurrentTimeText = "";
            RemainingTimeText = CurrentMediaInfo.IsTimelinePending ? "--:--" : "LIVE";
            Position = 0;
            return;
        }
        if (_lastKnownDuration <= TimeSpan.Zero)
        {
            CurrentTimeText = RemainingTimeText = "--:--";
            Position = 0;
            return;
        }

        long elapsedTicks = (DateTime.UtcNow - _lastMediaUpdate).Ticks;
        var req = new VnProgressInterpolateRequest
        {
            LastPositionTicks = _lastKnownPosition.Ticks,
            DurationTicks = _lastKnownDuration.Ticks,
            ElapsedTicks = elapsedTicks,
            PlaybackRate = CurrentMediaInfo.PlaybackRate,
            IsPlaying = IsPlaying ? (byte)1 : (byte)0,
            IsThrottled = CurrentMediaInfo.IsThrottled ? (byte)1 : (byte)0,
            IsWebOrYoutube = _isWebOrYouTube
        };
        vn_progress_interpolate_ticks_v2(in req, out var progress);

        var display = TimeSpan.FromTicks(progress.DisplayTicks);
        Position = progress.Ratio;
        CurrentTimeText = FormatCachedTime(display, ref _formattedPositionSecond, ref _formattedPosition);
        RemainingTimeText = FormatCachedTime(_lastKnownDuration, ref _formattedDurationSecond, ref _formattedDuration);
    }

    public async Task SeekToPosition(TimeSpan position)
    {
        if (CurrentMediaInfo?.CanSeekTimeline != true || _lastKnownDuration <= TimeSpan.Zero) return;
        _lastKnownPosition = position;
        var nowUtc = DateTime.UtcNow;
        _lastMediaUpdate = nowUtc;
        _seekDebounceUntil = nowUtc.AddSeconds(2.5);
        if (IsExpandedCheck?.Invoke() == true) Render();
        try { await _mediaService.SeekAsync(position); }
        catch (Exception ex) { RuntimeLog.Error("VM-SEEK", ex.ToString()); }
    }

    private static string FormatCachedTime(TimeSpan time, ref long cachedSecond, ref string cachedText)
    {
        long second = time.Ticks / TimeSpan.TicksPerSecond;
        if (second != cachedSecond)
        {
            cachedText = FormatTime(time);
            cachedSecond = second;
        }
        return cachedText;
    }

    private static string FormatTime(TimeSpan time) => M10Native.FormatProgressTime(time);

    [StructLayout(LayoutKind.Sequential)]
    private struct VnProgressInterpolateRequest
    {
        public long LastPositionTicks;
        public long DurationTicks;
        public long ElapsedTicks;
        public double PlaybackRate;
        public byte IsPlaying;
        public byte IsThrottled;
        public byte IsWebOrYoutube;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnProgressInterpolateOut
    {
        public long DisplayTicks;
        public double Ratio;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_progress_interpolate_ticks_v2(
        in VnProgressInterpolateRequest req,
        out VnProgressInterpolateOut outProgress);
}
