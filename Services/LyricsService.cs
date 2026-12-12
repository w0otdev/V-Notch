using System.Collections.Concurrent;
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
    private readonly ConcurrentDictionary<ulong, PendingFetch> _pendingJobs = new();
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

        var tcs = new TaskCompletionSource<LyricsResult?>(TaskCreationOptions.RunContinuationsAsynchronously);
        ulong jobId = M10SessionChannel.Shared.SubmitJob(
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
            id => _pendingJobs[id] = new PendingFetch(tcs, onLyricsAvailable));

        if (jobId == 0)
        {
            return null;
        }

        M10SessionChannel.Shared.DrainEvents();
        using CancellationTokenRegistration reg = cancellationToken.Register(() =>
        {
            if (_pendingJobs.TryRemove(jobId, out PendingFetch pending))
            {
                pending.Tcs.TrySetCanceled(cancellationToken);
            }
        });

        try
        {
            return await tcs.Task.WaitAsync(M10SessionChannel.JobTimeout).ConfigureAwait(false);
        }
        catch (TimeoutException)
        {
            RuntimeLog.Warn("LYRICS", "Timed out waiting for lyrics completion.");
            return null;
        }
        finally
        {
            _pendingJobs.TryRemove(jobId, out _);
        }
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

    private void CancelAllPending()
    {
        foreach (KeyValuePair<ulong, PendingFetch> entry in _pendingJobs)
        {
            if (_pendingJobs.TryRemove(entry.Key, out PendingFetch pending))
            {
                pending.Tcs.TrySetResult(null);
            }
        }
    }

    private void OnSessionEvent(string kind, JsonElement root)
    {
        bool isPreview = string.Equals(kind, "lyricsPreview", StringComparison.Ordinal);
        bool isCompleted = string.Equals(kind, "lyricsCompleted", StringComparison.Ordinal);
        if (!isPreview && !isCompleted)
        {
            return;
        }

        if (!root.TryGetProperty("job_id", out JsonElement jobProp) || !jobProp.TryGetUInt64(out ulong jobId))
        {
            return;
        }

        PendingFetch pending;
        if (isPreview)
        {
            if (!_pendingJobs.TryGetValue(jobId, out pending))
            {
                return;
            }
        }
        else if (!_pendingJobs.TryRemove(jobId, out pending))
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
                pending.OnAvailable?.Invoke(result);
            }
        }

        if (isCompleted)
        {
            pending.Tcs.TrySetResult(result);
        }
    }

    private readonly record struct PendingFetch(
        TaskCompletionSource<LyricsResult?> Tcs,
        Action<LyricsResult>? OnAvailable);
}
