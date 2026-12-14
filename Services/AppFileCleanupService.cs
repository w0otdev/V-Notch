using System.IO;
using System.Linq;
using VNotch.Interop;
using VNotch.Services.Translation;

namespace VNotch.Services;

/// <summary>
/// Thin scheduler facade over native Rust M14 background temporary-artifact sweeper and ref-counted path lease table.
/// </summary>
public sealed class AppFileCleanupService : IDisposable, IAsyncDisposable
{
    internal enum CleanupMatchKind : uint
    {
        Any = 0,
        GuidName = 1,
        RoamingAtomics = 2,
        ExactNames = 3,
    }

    internal sealed record Policy(
        string Root,
        bool Directories,
        CleanupMatchKind MatchKind,
        TimeSpan Retention,
        long MaxBytes = long.MaxValue,
        TimeSpan? MinimumAge = null,
        IReadOnlyList<string>? ExactNames = null);

    internal readonly record struct Result(int FilesDeleted, long BytesDeleted);

    private readonly CancellationTokenSource _stop = new();
    private readonly object _gate = new();
    private Task? _worker;
    private bool _disposed;
    private int _stopDisposed;
    internal static readonly TimeSpan Interval = TimeSpan.FromHours(6);

    public void Start()
    {
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _worker ??= RunAsync();
        }
    }

    private async Task RunAsync()
    {
        try
        {
            await Task.Delay(TimeSpan.FromSeconds(30), _stop.Token).ConfigureAwait(false);
            while (!_stop.IsCancellationRequested)
            {
                try
                {
                    var result = Clean(CreatePolicies(), DateTime.UtcNow, _stop.Token);
                    if (result.FilesDeleted > 0)
                    {
                        RuntimeLog.Info("FILE-CLEANUP", $"Removed {result.FilesDeleted} temporary files ({result.BytesDeleted} bytes).");
                    }
                }
                catch (Exception ex) when (ex is not OperationCanceledException)
                {
                    RuntimeLog.Warn("FILE-CLEANUP", $"Cleanup deferred: {ex.GetType().Name}");
                }

                await Task.Delay(Interval, _stop.Token).ConfigureAwait(false);
            }
        }
        catch (OperationCanceledException) when (_disposed)
        {
            // Expected on shutdown.
        }
    }

    internal static IDisposable Protect(string path)
    {
        string normalized = Path.TrimEndingDirectorySeparator(Path.GetFullPath(path));
        if (!M14Native.ManageFileCleanupLease(0, normalized))
        {
            throw new IOException($"Unable to protect cleanup path '{normalized}'.");
        }
        return new PathLease(normalized);
    }

    private sealed class PathLease(string path) : IDisposable
    {
        private int _released;

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _released, 1) != 0)
            {
                return;
            }

            _ = M14Native.ManageFileCleanupLease(1, path);
        }
    }

    internal static Policy[] CreatePolicies(string? roaming = null, string? local = null, string? temp = null)
    {
        roaming ??= Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
        local ??= Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        temp ??= Path.GetTempPath();
        var day = TimeSpan.FromDays(1);
        const long cap256Mb = 256L * 1024 * 1024;
        var policies = new List<Policy>
        {
            new(Path.Combine(temp, "V-Notch"), true, CleanupMatchKind.GuidName, TimeSpan.FromDays(7), cap256Mb, day),
            new(Path.Combine(local, "V-Notch", "SpotifyWebView2"), true, CleanupMatchKind.GuidName, TimeSpan.FromDays(3), cap256Mb, day),
            new(Path.Combine(local, "V-Notch", "Clipboard", "staging"), true, CleanupMatchKind.GuidName, TimeSpan.FromDays(3), cap256Mb, day),
            new(Path.Combine(local, "V-Notch", "Clipboard", "exports", "public"), true, CleanupMatchKind.GuidName, TimeSpan.FromDays(3), cap256Mb, day),
            new(Path.Combine(roaming, "V-Notch"), false, CleanupMatchKind.RoamingAtomics, day),
        };
        foreach (string appRoot in new[] { Path.Combine(local, AppPaths.DirectoryName), Path.Combine(local, AppPaths.LegacyDirectoryName) })
        {
            policies.Add(new(appRoot, false, CleanupMatchKind.ExactNames, day, ExactNames: ["spotlight-chats.enc.tmp"]));
            foreach (var profile in TranslationModelCatalog.All)
            {
                string[] names = profile.Assets.Select(static asset => asset.Name + ".install.part").ToArray();
                policies.Add(new(Path.Combine(appRoot, "translation-models", profile.Id), false, CleanupMatchKind.ExactNames, day, ExactNames: names));
            }
        }

        return policies.ToArray();
    }

    internal static Result Clean(
        IEnumerable<Policy> policies,
        DateTime nowUtc,
        CancellationToken ct = default,
        int entryLimit = 10_000,
        TimeSpan? timeLimit = null)
    {
        if (ct.IsCancellationRequested || entryLimit <= 0)
        {
            return new Result(0, 0);
        }

        var specs = policies
            .Select(static p => new M14Native.CleanupPolicySpecDto(
                p.Root,
                p.Directories,
                (uint)p.MatchKind,
                p.ExactNames ?? [],
                p.Retention.Ticks,
                p.MaxBytes,
                (p.MinimumAge ?? p.Retention).Ticks))
            .ToArray();
        if (specs.Length == 0)
        {
            return new Result(0, 0);
        }

        ulong limitMs = (ulong)Math.Max(1.0, (timeLimit ?? TimeSpan.FromSeconds(5)).TotalMilliseconds);
        long nowFt = nowUtc.Kind == DateTimeKind.Utc
            ? nowUtc.ToFileTimeUtc()
            : DateTime.SpecifyKind(nowUtc, DateTimeKind.Utc).ToFileTimeUtc();
        (int files, long bytes) = M14Native.ExecuteCleanupSweep(
            new M14Native.CleanupSweepRequestDto(specs, nowFt, entryLimit, limitMs));
        return new Result(files, bytes);
    }

    private static bool IsProtected(string path) =>
        M14Native.ManageFileCleanupLease(2, path);

    internal static bool IsSafePath(string root, string path) =>
        M14Native.IsSafeCleanupPath(root, path);

    public void Dispose()
    {
        Task? worker;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            worker = _worker;
            try
            {
                _stop.Cancel();
            }
            catch (ObjectDisposedException)
            {
            }
        }

        if (worker is null || worker.IsCompleted)
        {
            DisposeStopCts();
        }
        else
        {
            _ = worker.ContinueWith(
                static (_, state) => ((AppFileCleanupService)state!).DisposeStopCts(),
                this,
                CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously,
                TaskScheduler.Default);
        }
    }

    public async ValueTask DisposeAsync()
    {
        Dispose();
        if (_worker != null)
        {
            try
            {
                await _worker.ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (_disposed)
            {
            }
        }

        DisposeStopCts();
        GC.SuppressFinalize(this);
    }

    private void DisposeStopCts()
    {
        if (Interlocked.Exchange(ref _stopDisposed, 1) == 0)
        {
            _stop.Dispose();
        }
    }
}
