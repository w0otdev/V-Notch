namespace VNotch.Services;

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
