using System.Collections.Concurrent;
using System.IO;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin presentation facade over Rust ABI 2.2 <c>SpotifyCanvasSafeHandle</c> and <c>M10SessionChannel</c>.
/// </summary>
public sealed class SpotifyCanvasService : IDisposable
{
    private readonly SpotifyCanvasSafeHandle _handle;
    private readonly IDisposable _subscription;
    private readonly ConcurrentDictionary<ulong, TaskCompletionSource<Uri?>> _pendingJobs = new();
    private int _disposed;

    public SpotifyCanvasService()
        : this(Path.Combine(AppPaths.LocalAppDataRoot, "CanvasMedia"))
    {
    }

    internal SpotifyCanvasService(string cacheDirectory)
    {
        _handle = SpotifyCanvasSafeHandle.Create(M10SessionChannel.Shared.SessionHandle, cacheDirectory);
        _subscription = M10SessionChannel.Shared.Subscribe(OnSessionEvent);
    }

    public async Task<Uri?> FetchCanvasAsync(
        string trackName,
        string artistName,
        TimeSpan duration,
        string? spDcCookie,
        CancellationToken cancellationToken = default)
    {
        if (Volatile.Read(ref _disposed) != 0 || cancellationToken.IsCancellationRequested)
        {
            return null;
        }

        if (string.IsNullOrWhiteSpace(trackName))
        {
            return null;
        }

        var tcs = new TaskCompletionSource<Uri?>(TaskCreationOptions.RunContinuationsAsynchronously);
        long durationMs = duration > TimeSpan.Zero ? (long)duration.TotalMilliseconds : 0;
        ulong jobId = _handle.FetchAsync(
            trackName,
            artistName,
            trackIdOrUri: null,
            durationMs,
            consentGranted: true,
            featureEnabled: true,
            bearerToken: null,
            sessionCookie: spDcCookie);

        _pendingJobs[jobId] = tcs;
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
            return await tcs.Task.ConfigureAwait(false);
        }
        finally
        {
            _pendingJobs.TryRemove(jobId, out _);
        }
    }

    public void ClearCache()
    {
        if (Volatile.Read(ref _disposed) == 0)
        {
            _handle.ClearCache();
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

        _handle.Dispose();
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
