using VNotch.Models;

namespace VNotch.Services;

// Retain metadata and artwork separately: artwork-only events must not displace
// playback state. Only one dispatcher callback is outstanding per consumer.
internal sealed class MediaUpdateQueue(Action<Action> schedule, Action<MediaInfo> apply) : IDisposable
{
    private readonly object _gate = new();
    private MediaInfo? _metadata;
    private MediaInfo? _artwork;
    private bool _scheduled;
    private bool _disposed;

    public void Enqueue(MediaInfo info)
    {
        lock (_gate)
        {
            if (_disposed) return;
            if (info.IsThumbnailOnlyUpdate) _artwork = info;
            else
            {
                _metadata = info;
                if (_artwork != null && (!SameTrack(_artwork, info) || info.Thumbnail != null))
                    _artwork = null;
            }
            if (_scheduled) return;
            _scheduled = true;
        }
        Schedule();
    }

    internal static bool SameTrack(MediaInfo left, MediaInfo right)
    {
        if (!string.Equals(left.CurrentTrack, right.CurrentTrack, StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        if (!string.IsNullOrEmpty(left.SessionInstanceKey) &&
            !string.IsNullOrEmpty(right.SessionInstanceKey) &&
            !string.Equals(left.SessionInstanceKey, right.SessionInstanceKey, StringComparison.Ordinal))
        {
            return false;
        }

        return ArtistsMatch(left.CurrentArtist, right.CurrentArtist) &&
               SourcesMatch(left.MediaSource, right.MediaSource);
    }

    private static bool ArtistsMatch(string? leftArtist, string? rightArtist) =>
        string.Equals(leftArtist, rightArtist, StringComparison.OrdinalIgnoreCase) ||
        IsCommaPrefixArtist(leftArtist, rightArtist) ||
        IsCommaPrefixArtist(rightArtist, leftArtist) ||
        IsGenericSourceOrArtist(leftArtist) ||
        IsGenericSourceOrArtist(rightArtist);

    private static bool IsCommaPrefixArtist(string? full, string? prefix) =>
        !string.IsNullOrEmpty(full) &&
        !string.IsNullOrEmpty(prefix) &&
        full.Length > prefix.Length + 2 &&
        full.StartsWith(prefix, StringComparison.OrdinalIgnoreCase) &&
        full[prefix.Length] == ',' &&
        full[prefix.Length + 1] == ' ';

    private static bool IsGenericSourceOrArtist(string? value) =>
        string.IsNullOrEmpty(value) ||
        string.Equals(value, "Browser", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(value, "YouTube", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(value, "SoundCloud", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(value, "Unknown Artist", StringComparison.OrdinalIgnoreCase);

    private static bool SourcesMatch(string? leftSource, string? rightSource) =>
        string.Equals(leftSource, rightSource, StringComparison.OrdinalIgnoreCase) ||
        string.IsNullOrEmpty(leftSource) ||
        string.IsNullOrEmpty(rightSource) ||
        string.Equals(leftSource, "Browser", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(rightSource, "Browser", StringComparison.OrdinalIgnoreCase);

    private void Schedule()
    {
        try { schedule(Drain); }
        catch
        {
            Dispose();
            throw;
        }
    }

    private void Drain()
    {
        MediaInfo? metadata;
        MediaInfo? artwork;
        lock (_gate)
        {
            if (_disposed) return;
            metadata = _metadata;
            artwork = _artwork;
            _metadata = _artwork = null;
        }
        try
        {
            if (metadata != null) apply(metadata);
            if (artwork != null && (metadata == null || SameTrack(metadata, artwork))) apply(artwork);
        }
        finally
        {
            bool again;
            lock (_gate)
            {
                again = !_disposed && (_metadata != null || _artwork != null);
                if (!again) _scheduled = false;
            }
            if (again) Schedule();
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            _disposed = true;
            _metadata = _artwork = null;
        }
    }
}
