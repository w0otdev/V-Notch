using System.Collections.Concurrent;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin presentation facade over Rust ABI 2.2 <c>SpotifyCanvasSafeHandle</c> and <c>M10SessionChannel</c>.
/// </summary>
public sealed class SpotifyCanvasService : IDisposable
{
    private const int MaxVideoBytes = 16 * 1024 * 1024;
    private readonly object _handleLock = new();
    private readonly NetworkPrivacy _privacy;
    private readonly SpotifyCanvasSafeHandle _handle;
    private readonly IDisposable _subscription;
    private readonly ConcurrentDictionary<ulong, TaskCompletionSource<Uri?>> _pendingJobs = new();
    private CanvasMemoryStream? _playback;
    private int _disposed;

    public SpotifyCanvasService()
        : this(string.Empty, NetworkPrivacy.Current)
    {
    }

    internal SpotifyCanvasService(string cacheDirectory, NetworkPrivacy? privacy = null)
    {
        _privacy = privacy ?? NetworkPrivacy.Current;
        _handle = SpotifyCanvasSafeHandle.Create(M10SessionChannel.Shared.SessionHandle, cacheDirectory);
        _subscription = M10SessionChannel.Shared.Subscribe(OnSessionEvent);
    }

    public async Task<Uri?> FetchCanvasAsync(
        string trackName,
        string artistName,
        TimeSpan duration,
        CancellationToken cancellationToken = default)
    {
        if (Volatile.Read(ref _disposed) != 0 ||
            cancellationToken.IsCancellationRequested ||
            string.IsNullOrWhiteSpace(trackName))
        {
            return null;
        }

        bool canvasAllowed = _privacy.IsAllowed(NetworkFeature.Canvas);
        if (!canvasAllowed)
        {
            return null;
        }

        var tcs = new TaskCompletionSource<Uri?>(TaskCreationOptions.RunContinuationsAsynchronously);
        long durationMs = duration > TimeSpan.Zero ? (long)duration.TotalMilliseconds : 0;
        ulong jobId = M10SessionChannel.Shared.SubmitJob(
            () =>
            {
                lock (_handleLock)
                {
                    if (Volatile.Read(ref _disposed) != 0)
                    {
                        return 0;
                    }

                    return _handle.FetchAsync(
                        trackName,
                        artistName,
                        trackIdOrUri: null,
                        durationMs,
                        consentGranted: canvasAllowed,
                        featureEnabled: canvasAllowed);
                }
            },
            id => _pendingJobs[id] = tcs);

        if (jobId == 0)
        {
            return null;
        }

        M10SessionChannel.Shared.DrainEvents();

        using CancellationTokenRegistration reg = cancellationToken.Register(() =>
        {
            if (_pendingJobs.TryRemove(jobId, out TaskCompletionSource<Uri?>? pending))
            {
                pending.TrySetCanceled(cancellationToken);
            }
        });

        try
        {
            Uri? remote = await tcs.Task.ConfigureAwait(false);
            if (remote == null) return null;
            if (remote.Scheme != Uri.UriSchemeHttps || remote.Host != "canvaz.scdn.co" ||
                !remote.IsDefaultPort || !string.IsNullOrEmpty(remote.UserInfo))
            {
                throw new InvalidOperationException("Canvas lookup returned an untrusted media URL.");
            }

            using var permitted = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken,
                _privacy.Acquire(NetworkFeature.Canvas));
            byte[] video = await DownloadSafeHandle.DownloadAsync(remote.AbsoluteUri, 15000, MaxVideoBytes,
                permitted.Token).ConfigureAwait(false);
            permitted.Token.ThrowIfCancellationRequested();
            var playback = new CanvasMemoryStream(video);
            CanvasMemoryStream? previous;
            lock (_handleLock)
            {
                if (Volatile.Read(ref _disposed) != 0 || permitted.IsCancellationRequested)
                {
                    playback.Dispose();
                    permitted.Token.ThrowIfCancellationRequested();
                    return null;
                }
                previous = _playback;
                _playback = playback;
            }
            previous?.Dispose();
            return playback.Source;
        }
        finally
        {
            _pendingJobs.TryRemove(jobId, out _);
        }
    }

    public void ClearCache()
    {
        lock (_handleLock)
        {
            if (Volatile.Read(ref _disposed) == 0)
            {
                _handle.ClearCache();
                _playback?.Dispose();
                _playback = null;
            }
        }
    }

    internal void ReleasePlayback()
    {
        lock (_handleLock)
        {
            _playback?.Dispose();
            _playback = null;
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        _subscription.Dispose();
        foreach (KeyValuePair<ulong, TaskCompletionSource<Uri?>> entry in _pendingJobs)
        {
            if (_pendingJobs.TryRemove(entry.Key, out TaskCompletionSource<Uri?>? pending))
            {
                pending.TrySetCanceled();
            }
        }

        lock (_handleLock)
        {
            _playback?.Dispose();
            _playback = null;
            _handle.Dispose();
        }
    }

    private void OnSessionEvent(string kind, JsonElement root)
    {
        if (!string.Equals(kind, "canvasCompleted", StringComparison.Ordinal))
        {
            return;
        }

        if (!root.TryGetProperty("job_id", out JsonElement jobProp) || !jobProp.TryGetUInt64(out ulong jobId))
        {
            return;
        }

        if (!_pendingJobs.TryRemove(jobId, out TaskCompletionSource<Uri?>? tcs))
        {
            return;
        }

        Uri? uri = null;
        if (root.TryGetProperty("canvas_url", out JsonElement urlProp) &&
            urlProp.ValueKind == JsonValueKind.String &&
            Uri.TryCreate(urlProp.GetString(), UriKind.Absolute, out Uri? parsed))
        {
            uri = parsed;
        }

        tcs.TrySetResult(uri);
    }
}
