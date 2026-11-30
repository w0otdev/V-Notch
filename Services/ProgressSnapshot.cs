namespace VNotch.Services;

public struct ProgressSnapshot
{
    public TimeSpan Position { get; set; }
    public TimeSpan Duration { get; set; }
    public bool IsPlaying { get; set; }
    public bool IsYouTube { get; set; }
    public double PlaybackRate { get; set; }
    public bool IsSeekEnabled { get; set; }
    public bool IsIndeterminate { get; set; }
    public DateTime Timestamp { get; set; }
    public long SequenceNumber { get; set; }
}
