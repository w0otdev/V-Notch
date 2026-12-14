using System.Collections.Concurrent;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Shared pending-job lifecycle helper for <see cref="M10SessionChannel"/> async facades.
/// </summary>
internal sealed class M10JobTracker<TResult, TMeta>
{
    internal readonly record struct PendingEntry(TaskCompletionSource<TResult?> Tcs, TMeta Meta);

    private readonly ConcurrentDictionary<ulong, PendingEntry> _pending = new();

    internal async Task<TResult?> RunJobAsync(
        Func<ulong> startJob,
        TMeta meta,
        CancellationToken cancellationToken,
        TimeSpan? timeout = null,
        string? logCategory = null,
        string? timeoutMessage = null)
    {
        var tcs = new TaskCompletionSource<TResult?>(TaskCreationOptions.RunContinuationsAsynchronously);
        ulong jobId = M10SessionChannel.Shared.SubmitJob(
            startJob,
            id => _pending[id] = new PendingEntry(tcs, meta));

        if (jobId == 0)
        {
            return default;
        }

        M10SessionChannel.Shared.DrainEvents();
        using CancellationTokenRegistration reg = cancellationToken.Register(() =>
        {
            if (_pending.TryRemove(jobId, out PendingEntry entry))
            {
                entry.Tcs.TrySetCanceled(cancellationToken);
            }
        });

        try
        {
            Task<TResult?> waitTask = timeout.HasValue
                ? tcs.Task.WaitAsync(timeout.Value)
                : tcs.Task;
            return await waitTask.ConfigureAwait(false);
        }
        catch (TimeoutException) when (timeout.HasValue)
        {
            if (!string.IsNullOrEmpty(logCategory) && !string.IsNullOrEmpty(timeoutMessage))
            {
                RuntimeLog.Warn(logCategory, timeoutMessage);
            }

            return default;
        }
        finally
        {
            _pending.TryRemove(jobId, out _);
        }
    }

    internal bool TryGet(ulong jobId, out PendingEntry entry) => _pending.TryGetValue(jobId, out entry);

    internal bool TryTake(ulong jobId, out PendingEntry entry) => _pending.TryRemove(jobId, out entry);

    internal static bool TryReadJobId(JsonElement root, out ulong jobId)
    {
        if (root.TryGetProperty("job_id", out JsonElement jobProp) && jobProp.TryGetUInt64(out jobId))
        {
            return true;
        }

        jobId = 0;
        return false;
    }

    internal void CancelAll(bool setCanceled)
    {
        foreach (ulong key in _pending.Keys)
        {
            if (_pending.TryRemove(key, out PendingEntry entry))
            {
                if (setCanceled)
                {
                    entry.Tcs.TrySetCanceled();
                }
                else
                {
                    entry.Tcs.TrySetResult(default);
                }
            }
        }
    }
}
