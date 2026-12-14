using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin async facade over Rust ABI 2.2 <c>LyricsSessionSafeHandle</c> and <c>M10SessionChannel</c>.
/// </summary>
internal sealed class LyricsService : IDisposable
{
    private const uint DefaultCacheCapacity = 64;

    private readonly object _handleLock = new();
    private readonly IDisposable _subscription;
    private readonly M10JobTracker<LyricsResult, Action<LyricsResult>?> _jobs = new();
    private LyricsSessionSafeHandle _handle;
    private bool _disposed;

    public LyricsService(int cacheCapacity = (int)DefaultCacheCapacity)
    {
        uint cap = cacheCapacity > 0 ? (uint)cacheCapacity : DefaultCacheCapacity;
        _handle = LyricsSessionSafeHandle.Create(M10SessionChannel.Shared.SessionHandle, cap);
        _subscription = M10SessionChannel.Shared.Subscribe(OnSessionEvent);
    }

    public async Task<LyricsResult?> FetchSyncedLyricsAsync(
        string trackName,
        string artistName,
        int durationSeconds,
        string? providerOrder = null,
        string? spotifyTrackId = null,
        Action<LyricsResult>? onLyricsAvailable = null,
        CancellationToken cancellationToken = default,
        string? album = null,
        string? youtubeVideoId = null,
        bool findWordTiming = true)
    {
        if (string.IsNullOrWhiteSpace(trackName) ||
            cancellationToken.IsCancellationRequested ||
            !NetworkPrivacy.Current.IsAllowed(NetworkFeature.Lyrics))
        {
            return null;
        }

        return await _jobs.RunJobAsync(
            () =>
            {
                lock (_handleLock)
                {
                    if (_disposed)
                    {
                        return 0;
                    }

                    return _handle.FetchLyricsAsync(
                        trackName,
                        artistName ?? string.Empty,
                        album: album ?? string.Empty,
                        durationSeconds,
                        providerOrder,
                        spotifyTrackId,
                        findWordTiming: findWordTiming,
                        youtubeVideoId: youtubeVideoId);
                }
            },
            onLyricsAvailable,
            cancellationToken,
            M10SessionChannel.JobTimeout,
            "LYRICS",
            "Timed out waiting for lyrics completion.").ConfigureAwait(false);
    }

    public void Reset()
    {
        LyricsSessionSafeHandle? oldHandle;
        lock (_handleLock)
        {
            if (_disposed)
            {
                return;
            }

            CancelAllPending();
            oldHandle = _handle;
            _handle = LyricsSessionSafeHandle.Create(M10SessionChannel.Shared.SessionHandle, DefaultCacheCapacity);
        }

        oldHandle.Dispose();
    }

    public void Dispose()
    {
        LyricsSessionSafeHandle? oldHandle;
        lock (_handleLock)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            CancelAllPending();
            oldHandle = _handle;
        }

        _subscription.Dispose();
        oldHandle.Dispose();
    }

    private void CancelAllPending() => _jobs.CancelAll(setCanceled: false);

    private void OnSessionEvent(string kind, JsonElement root)
    {
        bool isPreview = string.Equals(kind, "lyricsPreview", StringComparison.Ordinal);
        bool isCompleted = string.Equals(kind, "lyricsCompleted", StringComparison.Ordinal);
        if (!isPreview && !isCompleted)
        {
            return;
        }

        if (!M10JobTracker<LyricsResult, Action<LyricsResult>?>.TryReadJobId(root, out ulong jobId))
        {
            return;
        }

        M10JobTracker<LyricsResult, Action<LyricsResult>?>.PendingEntry pending;
        if (isPreview)
        {
            if (!_jobs.TryGet(jobId, out pending))
            {
                return;
            }
        }
        else if (!_jobs.TryTake(jobId, out pending))
        {
            return;
        }

        LyricsResult? result = null;
        if (root.TryGetProperty("lyrics", out JsonElement lyricsProp) && lyricsProp.ValueKind == JsonValueKind.Object)
        {
            List<LyricLine> lines = M10Native.ConvertParsedLyricsJson(lyricsProp);
            if (lines.Count > 0)
            {
                string provider = root.TryGetProperty("provider", out JsonElement provProp) && provProp.ValueKind == JsonValueKind.String
                    ? provProp.GetString() ?? string.Empty
                    : string.Empty;
                result = new LyricsResult(lines, provider);
                pending.Meta?.Invoke(result);
            }
        }

        if (isCompleted)
        {
            pending.Tcs.TrySetResult(result);
        }
    }
}
