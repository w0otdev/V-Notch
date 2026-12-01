using System.Buffers;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using VNotch.Interop;
using VNotch.Services.Translation;

namespace VNotch.Services;

/// <summary>Reclaims only disposable artifacts owned by this app, off the UI thread.</summary>
public sealed partial class AppFileCleanupService : IDisposable, IAsyncDisposable
{
    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnTwoUtf8SlicesRequest
    {
        public byte* FirstUtf8;
        public byte* SecondUtf8;
        public uint FirstLen;
        public uint SecondLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnCleanupCandidateRequest
    {
        public long AgeTicks;
        public long MinAgeTicks;
        public long RetentionTicks;
        public long TotalBytes;
        public long MaxBytes;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_app_file_cleanup_is_guid_name_v2(
        ReadOnlySpan<byte> nameUtf8,
        uint nameLen,
        out byte outIsGuid);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_app_file_cleanup_is_atomic_temporary_v2(
        in VnTwoUtf8SlicesRequest req,
        out byte outIsTemp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_app_file_cleanup_should_delete_candidate_v2(
        in VnCleanupCandidateRequest req,
        out byte outShouldDelete);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_app_file_cleanup_is_path_relation_protected_v2(
        in VnTwoUtf8SlicesRequest req,
        out byte outProtected);

    private static readonly ConcurrentDictionary<string, int> ActivePaths = new(StringComparer.OrdinalIgnoreCase);
    private readonly CancellationTokenSource _stop = new();
    private readonly object _gate = new();
    private Task? _worker;
    private bool _disposed;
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
            // Let startup and initial disk reads finish first.
            await Task.Delay(TimeSpan.FromSeconds(30), _stop.Token).ConfigureAwait(false);
            while (!_stop.IsCancellationRequested)
            {
                try
                {
                    var result = Clean(CreatePolicies(), DateTime.UtcNow, _stop.Token);
                    if (result.FilesDeleted > 0)
                        RuntimeLog.Info("FILE-CLEANUP", $"Removed {result.FilesDeleted} temporary files ({result.BytesDeleted} bytes).");
                }
                catch (Exception ex) when (ex is not OperationCanceledException)
                { RuntimeLog.Warn("FILE-CLEANUP", $"Cleanup deferred: {ex.GetType().Name}"); }
                await Task.Delay(Interval, _stop.Token).ConfigureAwait(false);
            }
        }
        catch (OperationCanceledException) when (_stop.IsCancellationRequested) { /* Expected on stop */ }
    }

    // Acquire before creating the path; retain until its producer and consumers finish.
    internal static IDisposable Protect(string path)
    {
        path = Path.TrimEndingDirectorySeparator(Path.GetFullPath(path));
        ActivePaths.AddOrUpdate(path, 1, (_, count) => count + 1);
        return new PathLease(path);
    }

    private sealed class PathLease(string path) : IDisposable
    {
        private int _released;
        public void Dispose()
        {
            if (Interlocked.Exchange(ref _released, 1) != 0) return;
            // Keep zero-valued slots out of the registry, without losing a concurrent lease.
            while (ActivePaths.TryGetValue(path, out int count))
            {
                if (count == 1)
                {
                    if (((ICollection<KeyValuePair<string, int>>)ActivePaths).Remove(new(path, count))) return;
                }
                else if (ActivePaths.TryUpdate(path, count - 1, count)) return;
            }
        }
    }

    internal sealed record Policy(string Root, bool Directories, Func<string, bool> Matches,
        TimeSpan Retention, long MaxBytes = long.MaxValue, TimeSpan? MinimumAge = null);
    internal readonly record struct Result(int FilesDeleted, long BytesDeleted);
    private sealed record Snapshot(string Path, List<FileInfo> Files, List<string> Directories,
        DateTime LastActivity, long Bytes);

    internal static Policy[] CreatePolicies(string? roaming = null, string? local = null, string? temp = null)
    {
        roaming ??= Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
        local ??= Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        temp ??= Path.GetTempPath();
        var day = TimeSpan.FromDays(1);
        var policies = new List<Policy>
        {
            new(Path.Combine(temp, "V-Notch"), true, IsGuidName, TimeSpan.FromDays(7), 256L * 1024 * 1024, day),
            new(Path.Combine(local, "V-Notch", "SpotifyWebView2"), true, IsGuidName, TimeSpan.FromDays(3), 256L * 1024 * 1024, day),
            new(Path.Combine(local, "V-Notch", "Clipboard", "staging"), true, IsGuidName, TimeSpan.FromDays(3), 256L * 1024 * 1024, day),
            new(Path.Combine(local, "V-Notch", "Clipboard", "exports", "public"), true, IsGuidName, TimeSpan.FromDays(3), 256L * 1024 * 1024, day),
            new(Path.Combine(roaming, "V-Notch"), false,
                name => IsAtomicTemporary(name, "settings.json") || IsAtomicTemporary(name, "spotlight-usage.json") ||
                        name == "spotlight-usage.preferences.json.tmp", day),
        };
        foreach (string appRoot in new[] { Path.Combine(local, AppPaths.DirectoryName), Path.Combine(local, AppPaths.LegacyDirectoryName) })
        {
            policies.Add(new(appRoot, false, name => name == "spotlight-chats.enc.tmp", day));
            foreach (var profile in TranslationModelCatalog.All)
            {
                var names = profile.Assets.Select(asset => asset.Name + ".install.part").ToHashSet(StringComparer.OrdinalIgnoreCase);
                policies.Add(new(Path.Combine(appRoot, "translation-models", profile.Id), false, names.Contains, day));
            }
        }
        // Resumable .part downloads, installed models, saved chats, clipboard history and
        // settings/backups are user data. They are deliberately absent from these policies.
        return policies.ToArray();
    }

    private static bool IsGuidName(string name)
    {
        if (string.IsNullOrEmpty(name)) return false;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(name, stackalloc byte[256], out rented);
            return vn_app_file_cleanup_is_guid_name_v2(utf8, (uint)utf8.Length, out byte isGuid) == 0 && isGuid != 0;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static unsafe bool IsAtomicTemporary(string name, string destination)
    {
        if (string.IsNullOrEmpty(name) || string.IsNullOrEmpty(destination)) return false;
        byte[]? rentedName = null;
        byte[]? rentedDest = null;
        try
        {
            ReadOnlySpan<byte> nameUtf8 = PlatformShellNative.EncodeUtf8(name, stackalloc byte[256], out rentedName);
            ReadOnlySpan<byte> destUtf8 = PlatformShellNative.EncodeUtf8(destination, stackalloc byte[512], out rentedDest);
            fixed (byte* pName = nameUtf8, pDest = destUtf8)
            {
                var req = new VnTwoUtf8SlicesRequest
                {
                    FirstUtf8 = pName,
                    SecondUtf8 = pDest,
                    FirstLen = (uint)nameUtf8.Length,
                    SecondLen = (uint)destUtf8.Length
                };
                return vn_app_file_cleanup_is_atomic_temporary_v2(in req, out byte isTemp) == 0 && isTemp != 0;
            }
        }
        finally
        {
            if (rentedName is not null) ArrayPool<byte>.Shared.Return(rentedName);
            if (rentedDest is not null) ArrayPool<byte>.Shared.Return(rentedDest);
        }
    }

    internal static Result Clean(IEnumerable<Policy> policies, DateTime nowUtc, CancellationToken ct = default,
        int entryLimit = 10_000, TimeSpan? timeLimit = null)
    {
        var budget = new ScanBudget(entryLimit, timeLimit ?? TimeSpan.FromSeconds(5), ct);
        int deleted = 0;
        long reclaimed = 0;
        foreach (var policy in policies)
        {
            if (!budget.Available) break;
            string root = Path.GetFullPath(policy.Root);
            if (!IsSafePath(root, root) || !Directory.Exists(root)) continue;
            var candidates = new List<(Snapshot Item, int Order)>();
            long total = 0;
            try
            {
                int order = 0;
                foreach (string path in Directory.EnumerateFileSystemEntries(root))
                {
                    if (!budget.Visit()) break;
                    if (!policy.Matches(Path.GetFileName(path)) || IsProtected(path) || !IsSafePath(root, path)) continue;
                    bool directory = (File.GetAttributes(path) & FileAttributes.Directory) != 0;
                    if (directory != policy.Directories) continue;
                    var snapshot = ReadSnapshot(root, path, budget);
                    if (snapshot != null)
                    {
                        candidates.Add((snapshot, order++));
                        total += snapshot.Bytes;
                    }
                }
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { /* Ignore locked/inaccessible entry */ }

            candidates.Sort(static (a, b) =>
            {
                int cmp = a.Item.LastActivity.CompareTo(b.Item.LastActivity);
                return cmp != 0 ? cmp : a.Order.CompareTo(b.Order);
            });

            long minAgeTicks = (policy.MinimumAge ?? policy.Retention).Ticks;
            long retentionTicks = policy.Retention.Ticks;
            for (int c = 0; c < candidates.Count; c++)
            {
                if (!budget.Available) break;
                var candidate = candidates[c].Item;
                var age = nowUtc - candidate.LastActivity;
                var candidateReq = new VnCleanupCandidateRequest
                {
                    AgeTicks = age.Ticks,
                    MinAgeTicks = minAgeTicks,
                    RetentionTicks = retentionTicks,
                    TotalBytes = total,
                    MaxBytes = policy.MaxBytes
                };
                vn_app_file_cleanup_should_delete_candidate_v2(in candidateReq, out byte shouldDelete);
                if (shouldDelete == 0 || IsProtected(candidate.Path)) continue;
                // Recheck before deleting: a producer may have touched an artifact since enumeration.
                if (!AreCandidateEntriesUnchangedAndSafe(root, candidate)) continue;
                for (int f = 0; f < candidate.Files.Count; f++)
                {
                    var file = candidate.Files[f];
                    if (!budget.Available || IsProtected(candidate.Path) || !Unchanged(root, file)) break;
                    try
                    {
                        // An exclusive open detects files still held by external consumers.
                        using (new FileStream(file.FullName, FileMode.Open, FileAccess.Read, FileShare.None)) { /* Probe exclusive lock */ }
                        File.Delete(file.FullName);
                        deleted++;
                        reclaimed += file.Length;
                        total -= file.Length;
                    }
                    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { /* Ignore locked/inaccessible entry */ }
                }
                for (int d = candidate.Directories.Count - 1; d >= 0; d--)
                {
                    if (!budget.Available || IsProtected(candidate.Path)) break;
                    string dir = candidate.Directories[d];
                    try
                    {
                        // Non-recursive deletion cannot follow links or remove new/locked contents.
                        if (IsSafePath(root, dir)) Directory.Delete(dir, recursive: false);
                    }
                    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { /* Ignore locked/inaccessible entry */ }
                }
            }
        }
        return new(deleted, reclaimed);
    }

    private static bool AreCandidateEntriesUnchangedAndSafe(string root, Snapshot candidate)
    {
        for (int i = 0; i < candidate.Files.Count; i++)
        {
            if (!Unchanged(root, candidate.Files[i]))
                return false;
        }
        for (int i = 0; i < candidate.Directories.Count; i++)
        {
            if (!IsSafePath(root, candidate.Directories[i]))
                return false;
        }
        return true;
    }

    private static Snapshot? ReadSnapshot(string root, string path, ScanBudget budget)
    {
        var files = new List<FileInfo>();
        var dirs = new List<string>();
        var pending = new Stack<string>();
        pending.Push(path);
        DateTime activity = DateTime.MinValue;
        long bytes = 0;
        try
        {
            while (pending.TryPop(out string? current))
            {
                if (!budget.Visit() || !IsSafePath(root, current)) return null;
                var attributes = File.GetAttributes(current);
                if ((attributes & FileAttributes.Directory) != 0)
                {
                    var info = new DirectoryInfo(current);
                    activity = Max(activity, Max(info.CreationTimeUtc, info.LastWriteTimeUtc));
                    dirs.Add(current);
                    foreach (string child in Directory.EnumerateFileSystemEntries(current))
                    {
                        if (!budget.Visit()) return null;
                        pending.Push(child);
                    }
                }
                else
                {
                    var info = new FileInfo(current);
                    activity = Max(activity, Max(info.CreationTimeUtc, info.LastWriteTimeUtc));
                    bytes = checked(bytes + info.Length);
                    files.Add(info);
                }
            }
            return new(path, files, dirs, activity, bytes);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or OverflowException) { return null; }
    }

    private static DateTime Max(DateTime a, DateTime b) => a > b ? a : b;
    private static bool Unchanged(string root, FileInfo previous)
    {
        try
        {
            if (!IsSafePath(root, previous.FullName)) return false;
            var current = new FileInfo(previous.FullName);
            return current.Exists && current.Length == previous.Length && current.LastWriteTimeUtc == previous.LastWriteTimeUtc &&
                   current.CreationTimeUtc == previous.CreationTimeUtc;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { return false; }
    }

    private static unsafe bool IsProtected(string path) => ActivePaths.Keys.Any(active =>
    {
        byte[]? rentedPath = null;
        byte[]? rentedActive = null;
        try
        {
            ReadOnlySpan<byte> pathUtf8 = PlatformShellNative.EncodeUtf8(path, stackalloc byte[512], out rentedPath);
            ReadOnlySpan<byte> activeUtf8 = PlatformShellNative.EncodeUtf8(active, stackalloc byte[512], out rentedActive);
            fixed (byte* pPath = pathUtf8, pActive = activeUtf8)
            {
                var req = new VnTwoUtf8SlicesRequest
                {
                    FirstUtf8 = pPath,
                    SecondUtf8 = pActive,
                    FirstLen = (uint)pathUtf8.Length,
                    SecondLen = (uint)activeUtf8.Length
                };
                return vn_app_file_cleanup_is_path_relation_protected_v2(in req, out byte prot) == 0 && prot != 0;
            }
        }
        finally
        {
            if (rentedPath is not null) ArrayPool<byte>.Shared.Return(rentedPath);
            if (rentedActive is not null) ArrayPool<byte>.Shared.Return(rentedActive);
        }
    });

    internal static bool IsSafePath(string root, string path)
    {
        try
        {
            root = Path.TrimEndingDirectorySeparator(Path.GetFullPath(root));
            path = Path.TrimEndingDirectorySeparator(Path.GetFullPath(path));
            if (root.Equals(Path.GetPathRoot(root), StringComparison.OrdinalIgnoreCase) ||
                root.StartsWith(@"\\", StringComparison.Ordinal) ||
                (!path.Equals(root, StringComparison.OrdinalIgnoreCase) &&
                 !path.StartsWith(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))) return false;
            // Check ancestors too: a junction at the app root must never redirect cleanup.
            for (string? current = path; current != null; current = Path.GetDirectoryName(current))
                if ((File.GetAttributes(current) & FileAttributes.ReparsePoint) != 0) return false;
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ArgumentException) { return false; }
    }

    private sealed class ScanBudget(int limit, TimeSpan duration, CancellationToken ct)
    {
        private readonly Stopwatch _clock = Stopwatch.StartNew();
        private int _visited;
        internal bool Available => !ct.IsCancellationRequested && _visited < limit && _clock.Elapsed < duration;
        internal bool Visit() => Available && ++_visited <= limit;
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
            _stop.Cancel();
            if (_worker is null || _worker.IsCompleted) _stop.Dispose();
        }
    }

    public async ValueTask DisposeAsync()
    {
        Dispose();
        if (_worker != null)
        {
            try { await _worker.ConfigureAwait(false); }
            catch (OperationCanceledException) when (_stop.IsCancellationRequested) { }
        }
        _stop.Dispose();
        // Synchronous WPF shutdown only signals cancellation; it never blocks the UI on disk I/O.
        GC.SuppressFinalize(this);
    }
}
