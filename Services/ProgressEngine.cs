namespace VNotch.Services;

/// <summary>
/// Minimal presentation-only progress state used when <c>MediaPlaybackView</c> runs against test fakes;
/// live playback progress is computed inside Rust <c>MediaEngineSafeHandle</c>.
/// </summary>
public sealed class ProgressEngine
{
    private static readonly TimeSpan MaxReasonableDuration = TimeSpan.FromDays(30);

    private readonly object _lock = new();
    private ProgressState _state = ProgressState.Idle;
    private TimeSpan _basePosition = TimeSpan.Zero;
    private TimeSpan _duration = TimeSpan.Zero;
    private DateTime _anchorUtc = DateTime.UtcNow;
    private double _playbackRate = 1.0;
    private bool _isPlaying;
    private bool _isIndeterminate;
    private bool _durationJustChanged;
    private long _lastSequence = -1;

    public bool RequiresPositionUpdates
    {
        get
        {
            lock (_lock)
            {
                return !_isIndeterminate && _state is ProgressState.Playing or ProgressState.Seeking;
            }
        }
    }

    public void OnMediaSnapshot(ProgressSnapshot snapshot)
    {
        lock (_lock)
        {
            if (snapshot.SequenceNumber > 0 && snapshot.SequenceNumber <= _lastSequence)
            {
                return;
            }

            if (snapshot.SequenceNumber > 0)
            {
                _lastSequence = snapshot.SequenceNumber;
            }

            TimeSpan prevDuration = _duration;
            bool finite = snapshot.Duration > TimeSpan.Zero && snapshot.Duration <= MaxReasonableDuration;
            _duration = finite ? snapshot.Duration : TimeSpan.Zero;
            _isIndeterminate = snapshot.IsIndeterminate || !finite;
            _durationJustChanged = prevDuration != _duration;
            _isPlaying = snapshot.IsPlaying;
            _playbackRate = snapshot.PlaybackRate > 0 ? snapshot.PlaybackRate : 1.0;
            _anchorUtc = snapshot.Timestamp == default ? DateTime.UtcNow : snapshot.Timestamp;
            _basePosition = ClampPosition(snapshot.Position, _duration);
            _state = snapshot.IsPlaying ? ProgressState.Playing : ProgressState.Paused;
        }
    }

    public UiProgressFrame GetUiFrame()
    {
        lock (_lock)
        {
            TimeSpan position = _basePosition;
            if (_state is ProgressState.Playing or ProgressState.Seeking && _isPlaying && !_isIndeterminate)
            {
                TimeSpan elapsed = DateTime.UtcNow - _anchorUtc;
                if (elapsed > TimeSpan.Zero)
                {
                    position = ClampPosition(_basePosition + TimeSpan.FromTicks((long)(elapsed.Ticks * _playbackRate)), _duration);
                }
            }

            bool durChanged = _durationJustChanged;
            _durationJustChanged = false;
            return new UiProgressFrame
            {
                Position = position,
                Duration = _duration,
                ShowIndeterminate = _isIndeterminate,
                State = _state,
                DurationJustChanged = durChanged,
            };
        }
    }

    public void NotifyUserSeek(TimeSpan targetPosition, bool? isPlaying = null)
    {
        lock (_lock)
        {
            _basePosition = ClampPosition(targetPosition, _duration);
            _anchorUtc = DateTime.UtcNow;
            if (isPlaying.HasValue)
            {
                _isPlaying = isPlaying.Value;
            }

            _state = _isPlaying ? ProgressState.Seeking : ProgressState.Paused;
        }
    }

    public void NotifyUserPlayPause(bool isPlaying)
    {
        lock (_lock)
        {
            _isPlaying = isPlaying;
            _anchorUtc = DateTime.UtcNow;
            _state = isPlaying ? ProgressState.Playing : ProgressState.Paused;
        }
    }

    public void NotifyPreviousTrackRequested()
    {
        lock (_lock)
        {
            _basePosition = TimeSpan.Zero;
            _anchorUtc = DateTime.UtcNow;
        }
    }

    public void Reset()
    {
        lock (_lock)
        {
            _state = ProgressState.Idle;
            _basePosition = TimeSpan.Zero;
            _duration = TimeSpan.Zero;
            _anchorUtc = DateTime.UtcNow;
            _playbackRate = 1.0;
            _isPlaying = false;
            _isIndeterminate = false;
            _durationJustChanged = false;
            _lastSequence = -1;
        }
    }

    private static TimeSpan ClampPosition(TimeSpan pos, TimeSpan duration)
    {
        if (pos < TimeSpan.Zero) return TimeSpan.Zero;
        if (duration > TimeSpan.Zero && pos > duration) return duration;
        return pos;
    }
}
