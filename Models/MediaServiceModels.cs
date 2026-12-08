namespace VNotch.Services;

internal readonly record struct LyricWord(TimeSpan Start, TimeSpan End, int Offset, int Length);

internal readonly record struct LyricLine(TimeSpan Time, string Text, LyricWord[]? Words = null);

internal sealed record LyricsResult(List<LyricLine> Lines, string Provider);

public enum ProgressState
{
    Idle,
    Loading,
    Playing,
    Paused,
    Seeking,
    Stopped,
    Unknown,
}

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

public struct UiProgressFrame
{
    public TimeSpan Position { get; set; }
    public TimeSpan Duration { get; set; }
    public bool ShowIndeterminate { get; set; }
    public ProgressState State { get; set; }
    public bool DurationJustChanged { get; set; }
}

public enum YouTubeLookupSource
{
    Unknown = 0,
    OEmbed = 1,
    DataApi = 2,
}

public sealed class YouTubeLookupResult
{
    public string? Id { get; init; }
    public string? Author { get; init; }
    public string? Title { get; init; }
    public TimeSpan Duration { get; init; }
    public string? ThumbnailUrl { get; init; }
    public YouTubeLookupSource Source { get; init; } = YouTubeLookupSource.Unknown;
}

public sealed class BluetoothDeviceInfo
{
    public string Id { get; set; } = string.Empty;
    public string Name { get; set; } = string.Empty;
    public BluetoothDeviceType DeviceType { get; set; } = BluetoothDeviceType.Unknown;
}

public enum BluetoothDeviceType
{
    Unknown,
    Headphones,
    Speaker,
    Keyboard,
    Mouse,
    GameController,
    Phone,
}

public sealed class RecoverableAnimationException(string message, Exception innerException)
    : Exception(message, innerException);

public sealed class RecoverableMediaException(string message, Exception innerException)
    : Exception(message, innerException);

public sealed record PrivacyIndicatorState(
    bool MicrophoneInUse,
    bool CameraInUse,
    bool ScreenRecordingActive,
    IReadOnlyList<string> MicrophoneConsumers,
    IReadOnlyList<string> CameraConsumers)
{
    public bool LocationInUse { get; init; }

    public IReadOnlyList<string> LocationConsumers { get; init; } = Array.Empty<string>();

    public static readonly PrivacyIndicatorState Empty = new(
        false,
        false,
        false,
        Array.Empty<string>(),
        Array.Empty<string>());

    public bool AnyInUse => MicrophoneInUse || CameraInUse || ScreenRecordingActive || LocationInUse;

    public bool Equals(PrivacyIndicatorState? other)
    {
        if (other is null)
        {
            return false;
        }

        if (MicrophoneInUse != other.MicrophoneInUse ||
            CameraInUse != other.CameraInUse ||
            ScreenRecordingActive != other.ScreenRecordingActive ||
            LocationInUse != other.LocationInUse)
        {
            return false;
        }

        return SequenceEquals(MicrophoneConsumers, other.MicrophoneConsumers)
            && SequenceEquals(CameraConsumers, other.CameraConsumers)
            && SequenceEquals(LocationConsumers, other.LocationConsumers);
    }

    public override int GetHashCode()
    {
        var hash = HashCode.Combine(MicrophoneInUse, CameraInUse, ScreenRecordingActive, LocationInUse);
        for (int i = 0; i < MicrophoneConsumers.Count; i++)
        {
            hash = HashCode.Combine(hash, StringComparer.OrdinalIgnoreCase.GetHashCode(MicrophoneConsumers[i]));
        }

        for (int i = 0; i < CameraConsumers.Count; i++)
        {
            hash = HashCode.Combine(hash, StringComparer.OrdinalIgnoreCase.GetHashCode(CameraConsumers[i]));
        }

        for (int i = 0; i < LocationConsumers.Count; i++)
        {
            hash = HashCode.Combine(hash, StringComparer.OrdinalIgnoreCase.GetHashCode(LocationConsumers[i]));
        }

        return hash;
    }

    private static bool SequenceEquals(IReadOnlyList<string> a, IReadOnlyList<string> b)
    {
        if (a.Count != b.Count)
        {
            return false;
        }

        for (int i = 0; i < a.Count; i++)
        {
            if (!string.Equals(a[i], b[i], StringComparison.OrdinalIgnoreCase))
            {
                return false;
            }
        }

        return true;
    }
}
