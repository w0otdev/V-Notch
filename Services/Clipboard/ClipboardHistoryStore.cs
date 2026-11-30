using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Media.Imaging;
using VNotch.ApplicationServices;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Clipboard;

public sealed class ClipboardHistoryStore : IDisposable, IAsyncDisposable
{
    public const int MaxImportItems = M08Native.DefaultMaxImportItems;
    public const long ApprovalThreshold = M08Native.DefaultApprovalThresholdBytes;

    private static readonly string[] DefaultGroupNames = ["Work", "Ideas", "Email", "Shopping", "Receipts", "Important"];
    private static readonly string[] DefaultCategoryOrder =
    [
        "All", "Pin", "Links", "Text", "Code", "Images", "Colors", "Files",
        "Work", "Ideas", "Email", "Shopping", "Receipts", "Personal", "Important", "Archive"
    ];

    private readonly string _root;
    private readonly Func<long>? _availableSpace;
    private readonly BoundedSerialQueue _writes = new(64);
    private readonly LatestQuery<M08Postcard.SearchPageResult> _queries = new();
    private readonly object _stateGate = new();
    private readonly Dictionary<string, int> _categoryCounts = new(StringComparer.OrdinalIgnoreCase);
    private readonly HashSet<string> _personalExportPaths = new(StringComparer.OrdinalIgnoreCase);
    private readonly Dictionary<Guid, List<string>> _exportedPathsByEntry = [];

    private ClipboardStoreSafeHandle? _handle;
    private ClipboardLabel[] _labels = CreateDefaultLabels();
    private string[] _categoryOrder = [.. DefaultCategoryOrder];
    private bool _personalUnlocked;
    private bool _disposed;

    private int _maxUnpinnedEntries = M08Native.DefaultMaxUnpinnedEntries;
    private long _maxUnpinnedBytes = M08Native.DefaultMaxUnpinnedBytes;
    private int _retentionDays = M08Native.DefaultRetentionDays;
    private int _sensitiveTtlSeconds = M08Native.DefaultSensitiveTtlSeconds;
    private bool _autoDeleteSensitive = true;
    private bool _lastAllowNetworkArtwork;

    public ClipboardHistoryStore(string? root = null)
        : this(root ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "V-Notch", "clipboard"), null)
    {
    }

    internal ClipboardHistoryStore(string root, Func<long>? availableSpace)
    {
        _root = root;
        _availableSpace = availableSpace;
    }

    public int MaxUnpinnedEntries
    {
        get => _maxUnpinnedEntries;
        set { _maxUnpinnedEntries = value; SyncPolicyIfOpen(); }
    }

    public long MaxUnpinnedBytes
    {
        get => _maxUnpinnedBytes;
        set { _maxUnpinnedBytes = value; SyncPolicyIfOpen(); }
    }

    public int RetentionDays
    {
        get => _retentionDays;
        set { _retentionDays = value; SyncPolicyIfOpen(); }
    }

    public int SensitiveTtlSeconds
    {
        get => _sensitiveTtlSeconds;
        set { _sensitiveTtlSeconds = value; SyncPolicyIfOpen(); }
    }

    public bool AutoDeleteSensitive
    {
        get => _autoDeleteSensitive;
        set { _autoDeleteSensitive = value; SyncPolicyIfOpen(); }
    }

    public bool IsPersonalUnlocked => Volatile.Read(ref _personalUnlocked);

    public bool HasPersonalPasscode => File.Exists(Path.Combine(_root, "personal-key.json"));

    public event Action? Changed;

    public Task InitializeAsync(CancellationToken cancellation = default)
    {
        return RunWrite(() =>
        {
            var handle = EnsureOpen();
            var labels = LoadLabelsFromDisk();
            var order = LoadCategoryOrderFromDisk(labels);
            Volatile.Write(ref _labels, labels);
            Volatile.Write(ref _categoryOrder, order);
            var (_, page) = handle.Search(string.Empty, "All", 0, 1, DateTime.UtcNow.Ticks);
            UpdateCounts(page.CategoryCounts);
        }, cancellation);
    }

    public IReadOnlyList<ClipboardEntry> Snapshot(bool personal = false)
    {
        var handle = EnsureOpen();
        if (personal)
        {
            if (!IsPersonalUnlocked) return [];
            var page = SearchSnapshotWithRetry(handle, "Personal");
            return page.Cards.Select(c => c.Entry).ToArray();
        }

        var active = SearchSnapshotWithRetry(handle, "All");
        var archived = SearchSnapshotWithRetry(handle, "Archive");
        if (archived.Cards.Count == 0) return active.Cards.Select(c => c.Entry).ToArray();

        return active.Cards.Concat(archived.Cards)
            .Select(c => c.Entry)
            .OrderByDescending(e => e.CopiedUtc)
            .ToArray();
    }

    public IReadOnlyList<ClipboardLabel> GetLabels() => Volatile.Read(ref _labels).ToArray();

    public IReadOnlyList<string> GetCategoryOrder() => Volatile.Read(ref _categoryOrder).ToArray();

    public IReadOnlyDictionary<string, int> GetCategoryCounts()
    {
        lock (_stateGate)
        {
            return new Dictionary<string, int>(_categoryCounts, StringComparer.OrdinalIgnoreCase);
        }
    }

    public ClipboardEntry? GetEntry(Guid id)
    {
        return Snapshot(personal: false).FirstOrDefault(e => e.Id == id)
            ?? Snapshot(personal: true).FirstOrDefault(e => e.Id == id);
    }

    public bool IsLabel(string? category)
        => !string.IsNullOrEmpty(category) && (DefaultGroupNames.Contains(category, StringComparer.OrdinalIgnoreCase)
            || Volatile.Read(ref _labels).Any(l => string.Equals(l.Id, category, StringComparison.OrdinalIgnoreCase))
            || ClipboardLabel.IsCustomId(category));

    public Task<ClipboardImportResult> ImportAsync(ClipboardCapture capture, bool approved = false, CancellationToken cancellation = default)
        => ImportAsync(capture, approved, null, cancellation);

    public Task<ClipboardImportResult> ImportAsync(
        ClipboardCapture capture,
        bool approved,
        IProgress<double>? progress,
        CancellationToken cancellation = default)
    {
        ArgumentNullException.ThrowIfNull(capture);
        if (cancellation.IsCancellationRequested) return Task.FromCanceled<ClipboardImportResult>(cancellation);
        if (capture.FilePaths is { Length: > 0 })
        {
            try
            {
                EnsureOpen().ValidateImportPaths(capture.FilePaths);
            }
            catch (Exception ex)
            {
                return Task.FromException<ClipboardImportResult>(ex);
            }
        }

        return _writes.Enqueue(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            if (_availableSpace != null && _availableSpace() <= 0)
            {
                throw new IOException("Insufficient disk space for clipboard import.");
            }

            EnsurePolicyCurrent();
            progress?.Report(0.25);
            var result = EnsureOpen().Capture(capture, approved);
            progress?.Report(1.0);
            if (result.Entry != null || result.Entries.Count > 0) NotifyStoreMutated();
            return result;
        });
    }

    internal Task<ClipboardCapture> ResolveDropAsync(ClipboardDropReader.Payload payload, bool allowNetwork, CancellationToken cancellation = default)
    {
        ArgumentNullException.ThrowIfNull(payload);
        return Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            EnsurePolicyCurrent();
            return EnsureOpen().ResolveDrop(
                payload.Text,
                payload.Html,
                payload.DownloadUrl,
                payload.UriList,
                payload.ImageUrl,
                payload.RawImageBytes,
                payload.RawWidth,
                payload.RawHeight,
                payload.RawStride,
                payload.FilePaths,
                allowNetwork);
        }, cancellation);
    }

    public Task<IReadOnlyList<ClipboardEntry>> SearchAsync(string query, string category = "All", CancellationToken cancellation = default)
        => SearchPageAsync(query, category, 0, 100_000, cancellation)
            .ContinueWith(static t => t.GetAwaiter().GetResult().Entries, cancellation, TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);

    public async Task<ClipboardSearchPage> SearchPageAsync(
        string query,
        string category,
        int offset = 0,
        int count = 100,
        CancellationToken cancellation = default)
    {
        var page = await SearchCardsAsync(query, category, offset, count, cancellation).ConfigureAwait(false);
        return new ClipboardSearchPage(page.Cards.Select(c => c.Entry).ToArray(), page.HasMore, page.NextOffset);
    }

    internal Task<M08Postcard.SearchPageResult> SearchCardsAsync(
        string query,
        string category,
        int offset = 0,
        int count = 100,
        CancellationToken cancellation = default)
    {
        return _queries.Submit(ct =>
        {
            ct.ThrowIfCancellationRequested();
            var page = SearchWithPreemptRetry(EnsureOpen(), query ?? string.Empty, category ?? "All", offset, count, ct);
            ct.ThrowIfCancellationRequested();
            UpdateCounts(page.CategoryCounts);
            return page;
        }, cancellation);
    }

    public Task<ClipboardContent> GetContentAsync(Guid id)
    {
        return Task.Run(() =>
        {
            var content = EnsureOpen().TryGetContent(id)
                ?? throw new KeyNotFoundException($"Clipboard entry '{id}' was not found.");
            return GetEntry(id) is { } live ? content with { Entry = live } : content;
        });
    }

    public Task<byte[]?> GetImageAsync(Guid id, CancellationToken cancellation = default)
        => Task.Run(() => EnsureOpen().TryGetPreviewBytes(id), cancellation);

    internal Task<BitmapSource?> GetImagePreviewAsync(
        Guid id,
        CancellationToken cancellation = default,
        (int Width, int Height) target = default)
    {
        return Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            byte[]? png = EnsureOpen().TryGetPreviewBytes(id);
            return DecodePreviewBitmap(png, target, cancellation);
        }, cancellation);
    }

    public Task<ClipboardLabel> AddLabelAsync(string name)
    {
        return _writes.Enqueue(() =>
        {
            string trimmed = (name ?? string.Empty).Trim();
            if (string.IsNullOrEmpty(trimmed)) throw new ArgumentException("Label name cannot be empty.", nameof(name));

            var currentLabels = Volatile.Read(ref _labels);
            if (currentLabels.Any(l => string.Equals(l.Name, trimmed, StringComparison.CurrentCultureIgnoreCase)))
            {
                throw new ArgumentException("Label name already exists.", nameof(name));
            }

            byte[] payload = M08Postcard.EncodeLabelUpdate(0, string.Empty, trimmed);
            byte[] resp = EnsureOpen().Update(4, Guid.Empty, false, payload);
            var created = M08Postcard.DecodeLabel(resp);

            var updatedLabels = currentLabels.Append(created).ToArray();
            var prevOrder = Volatile.Read(ref _categoryOrder);
            string[] updatedOrder;
            if (!File.Exists(Path.Combine(_root, "category-order.json")))
            {
                int archiveIdx = Array.IndexOf(prevOrder, "Archive");
                updatedOrder = archiveIdx >= 0
                    ? [.. prevOrder[..archiveIdx], created.Id, .. prevOrder[archiveIdx..]]
                    : [.. prevOrder, created.Id];
            }
            else
            {
                updatedOrder = [.. prevOrder, created.Id];
            }
            Volatile.Write(ref _labels, updatedLabels);
            Volatile.Write(ref _categoryOrder, updatedOrder);
            NotifyStoreMutated();
            return created;
        });
    }

    public Task ReorderCategoryAsync(string id, string? beforeId)
    {
        return RunWrite(() =>
        {
            if (string.IsNullOrWhiteSpace(id)) return;
            var current = Volatile.Read(ref _categoryOrder);
            int sourceIndex = Array.IndexOf(current, id);
            if (sourceIndex < 0) return;

            int beforeIndex = beforeId == null ? -1 : Array.IndexOf(current, beforeId);
            if (beforeId != null && beforeIndex < 0) return;

            var evalReq = new M08Native.VnClipboardCategoryReorderReq
            {
                Op = 1,
                Count = current.Length,
                SourceIndex = sourceIndex,
                BeforeOrItemIndex = beforeIndex,
            };
            var evalResp = M08Native.EvalCategoryReorder(ref evalReq);
            if (evalResp.Changed == 0) return;

            var next = new List<string>(current);
            string moved = next[sourceIndex];
            next.RemoveAt(sourceIndex);
            int insertIndex = Math.Clamp(evalResp.DestinationIndex, 0, next.Count);
            next.Insert(insertIndex, moved);

            byte[] payload = M08Postcard.EncodeStringList(next);
            EnsureOpen().Update(5, Guid.Empty, false, payload);
            Volatile.Write(ref _categoryOrder, next.ToArray());
            NotifyStoreMutated();
        });
    }

    public Task UpdateAsync(Guid id, bool? pinned = null, bool? archived = null, IEnumerable<string>? groups = null)
        => UpdateManyAsync([id], pinned, archived, groups: groups);

    public Task UpdateManyAsync(
        IEnumerable<Guid> ids,
        bool? pinned = null,
        bool? archived = null,
        string? addGroup = null,
        IEnumerable<string>? groups = null)
    {
        Guid[] idArray = ids.ToArray();
        if (idArray.Length == 0) return Task.CompletedTask;
        string[]? groupArray = groups?.ToArray();
        return RunWrite(() =>
        {
            var handle = EnsureOpen();
            bool mutated = false;
            byte[]? groupPayload = groupArray != null ? M08Postcard.EncodeStringList(groupArray) : null;
            byte[]? addGroupPayload = !string.IsNullOrEmpty(addGroup)
                ? M08Postcard.EncodeLabelUpdate(3, addGroup, string.Empty)
                : null;

            foreach (var id in idArray)
            {
                if (pinned.HasValue)
                {
                    handle.Update(0, id, pinned.Value, ReadOnlySpan<byte>.Empty);
                    mutated = true;
                }
                if (archived.HasValue)
                {
                    handle.Update(1, id, archived.Value, ReadOnlySpan<byte>.Empty);
                    mutated = true;
                }
                if (groupPayload != null)
                {
                    handle.Update(2, id, false, groupPayload);
                    mutated = true;
                }
                if (addGroupPayload != null)
                {
                    handle.Update(4, id, true, addGroupPayload);
                    mutated = true;
                }
            }
            if (mutated) NotifyStoreMutated();
        });
    }

    public Task MovePersonalAsync(Guid id, bool personal)
    {
        return RunWrite(() =>
        {
            EnsureOpen().Update(3, id, personal, ReadOnlySpan<byte>.Empty);
            NotifyStoreMutated();
        });
    }

    public async Task<bool> UnlockPersonalAsync(SecureString pin, bool create = false)
        => (await UnlockPersonalWithResultAsync(pin, create).ConfigureAwait(false)).Succeeded;

    public Task<ClipboardUnlockResult> UnlockPersonalWithResultAsync(SecureString pin, bool create = false)
    {
        ArgumentNullException.ThrowIfNull(pin);
        if (pin.Length != M08Native.PasscodeLength)
        {
            return Task.FromResult(new ClipboardUnlockResult(ClipboardUnlockStatus.InvalidPin, default));
        }

        byte[] pinUtf8 = CopyPinUtf8(pin, out int pinLen);
        try
        {
            return _writes.Enqueue(() =>
            {
                try
                {
                    var result = EnsureOpen().Unlock(pinUtf8.AsSpan(0, pinLen), create);
                    if (result.Succeeded)
                    {
                        Volatile.Write(ref _personalUnlocked, true);
                        NotifyStoreMutated();
                    }
                    return result;
                }
                finally
                {
                    CryptographicOperations.ZeroMemory(pinUtf8);
                }
            });
        }
        catch
        {
            CryptographicOperations.ZeroMemory(pinUtf8);
            throw;
        }
    }

    private static unsafe byte[] CopyPinUtf8(SecureString pin, out int byteLen)
    {
        nint bstr = 0;
        try
        {
            bstr = Marshal.SecureStringToBSTR(pin);
            int charCount = pin.Length;
            ReadOnlySpan<char> chars = bstr == 0 ? ReadOnlySpan<char>.Empty : new ReadOnlySpan<char>((void*)bstr, charCount);
            byte[] utf8 = GC.AllocateArray<byte>(Math.Max(1, Encoding.UTF8.GetMaxByteCount(charCount)), pinned: true);
            byteLen = chars.IsEmpty ? 0 : Encoding.UTF8.GetBytes(chars, utf8);
            return utf8;
        }
        finally
        {
            if (bstr != 0) Marshal.ZeroFreeBSTR(bstr);
        }
    }

    public Task LockPersonalAsync()
    {
        Volatile.Write(ref _personalUnlocked, false);
        return RunWrite(() =>
        {
            EnsureOpen().Lock(resetVault: false);
            lock (_stateGate) _personalExportPaths.Clear();
            NotifyStoreMutated();
        });
    }

    public Task ResetPersonalAsync()
    {
        Volatile.Write(ref _personalUnlocked, false);
        return RunWrite(() =>
        {
            EnsureOpen().Lock(resetVault: true);
            lock (_stateGate) _personalExportPaths.Clear();
            NotifyStoreMutated();
        });
    }

    public Task<string[]> ExportFilesAsync(Guid id)
    {
        return Task.Run(() =>
        {
            string[] paths = EnsureOpen().Export(0, [id]);
            string personalExports = Path.GetFullPath(Path.Combine(_root, "exports", "personal")) + Path.DirectorySeparatorChar;
            lock (_stateGate)
            {
                if (!_exportedPathsByEntry.TryGetValue(id, out var list))
                {
                    list = [];
                    _exportedPathsByEntry[id] = list;
                }
                foreach (string path in paths)
                {
                    list.Add(path);
                    if (Path.GetFullPath(path).StartsWith(personalExports, StringComparison.OrdinalIgnoreCase))
                    {
                        _personalExportPaths.Add(path);
                    }
                }
            }
            return paths;
        });
    }

    public Task KeepClipboardExportsAsync(IEnumerable<string> paths)
    {
        ArgumentNullException.ThrowIfNull(paths);
        string[] pathArray = paths.ToArray();
        lock (_stateGate)
        {
            foreach (string path in pathArray) _personalExportPaths.Remove(path);
        }
        return Task.Run(() => EnsureOpen().Export(2, ReadOnlySpan<Guid>.Empty, pathArray));
    }

    public Task ReleasePersonalExportsAsync(IEnumerable<string>? paths = null)
    {
        (string personalRoot, string personalRootPrefix) = GetPersonalExportsRoot();

        string[]? pathArray;
        lock (_stateGate)
        {
            if (paths == null)
            {
                pathArray = _personalExportPaths
                    .Where(p => IsPersonalExportPath(p, personalRoot, personalRootPrefix))
                    .ToArray();
                _personalExportPaths.Clear();
            }
            else
            {
                List<string> filtered = [];
                foreach (string path in paths)
                {
                    if (!IsPersonalExportPath(path, personalRoot, personalRootPrefix)) continue;
                    string fullPath = Path.GetFullPath(path);
                    filtered.Add(fullPath);
                    _personalExportPaths.Remove(path);
                    _personalExportPaths.Remove(fullPath);
                }

                pathArray = filtered.ToArray();
            }
        }

        if (pathArray.Length == 0) return Task.CompletedTask;
        return Task.Run(() => EnsureOpen().Export(1, ReadOnlySpan<Guid>.Empty, pathArray));
    }

    private static bool IsPersonalExportPath(string? candidate, string personalRoot, string personalRootPrefix)
    {
        if (string.IsNullOrWhiteSpace(candidate)) return false;
        try
        {
            string full = Path.GetFullPath(candidate);
            return full.StartsWith(personalRootPrefix, StringComparison.OrdinalIgnoreCase)
                || string.Equals(full, personalRoot, StringComparison.OrdinalIgnoreCase);
        }
        catch (Exception)
        {
            return false;
        }
    }

    public Task DeleteAsync(Guid id) => DeleteManyAsync([id]);

    public Task DeleteManyAsync(IEnumerable<Guid> ids)
    {
        Guid[] idArray = ids.ToArray();
        if (idArray.Length == 0) return Task.CompletedTask;
        return RunWrite(() =>
        {
            var handle = EnsureOpen();
            handle.Delete(0, idArray);
            ReleaseExportsForEntries(handle, idArray);
            NotifyStoreMutated();
        });
    }

    public Task EmptyTrayAsync(IReadOnlyList<Guid>? entryIds = null)
    {
        if (entryIds != null && entryIds.Count == 0) return Task.CompletedTask;
        Guid[]? idsCopy = entryIds?.ToArray();
        return RunWrite(() =>
        {
            var handle = EnsureOpen();
            if (idsCopy == null)
            {
                var unprotectedIds = SearchSnapshotWithRetry(handle, "All").Cards
                    .Where(c => !c.Entry.IsPinned && !c.Entry.IsArchived && !c.Entry.IsPersonal)
                    .Select(c => c.Entry.Id)
                    .ToArray();
                handle.Delete(1, ReadOnlySpan<Guid>.Empty);
                ReleaseExportsForEntries(handle, unprotectedIds);
            }
            else
            {
                var unprotected = new HashSet<Guid>(
                    SearchSnapshotWithRetry(handle, "All").Cards
                        .Where(c => !c.Entry.IsPinned && !c.Entry.IsArchived && !c.Entry.IsPersonal)
                        .Select(c => c.Entry.Id));
                Guid[] confirmed = idsCopy.Where(unprotected.Contains).Distinct().ToArray();
                if (confirmed.Length == 0) return;
                handle.Delete(0, confirmed);
                ReleaseExportsForEntries(handle, confirmed);
            }
            NotifyStoreMutated();
        });
    }

    private (string Root, string Prefix) GetPersonalExportsRoot()
    {
        string root = Path.GetFullPath(Path.Combine(_root, "exports", "personal"));
        string prefix = root.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar)
            + Path.DirectorySeparatorChar;
        return (root, prefix);
    }

    private void ReleaseExportsForEntries(ClipboardStoreSafeHandle handle, IEnumerable<Guid> entryIds)
    {
        List<string> toRelease = [];
        string[] remainingPaths;
        lock (_stateGate)
        {
            foreach (var id in entryIds)
            {
                if (!_exportedPathsByEntry.Remove(id, out var paths)) continue;
                foreach (string path in paths)
                {
                    _personalExportPaths.Remove(path);
                    toRelease.Add(path);
                }
            }

            if (toRelease.Count == 0) return;
            remainingPaths = _exportedPathsByEntry.Values.SelectMany(list => list).ToArray();
        }

        (string personalRoot, string personalPrefix) = GetPersonalExportsRoot();
        string[] personalToRelease = toRelease.Where(p => IsPersonalExportPath(p, personalRoot, personalPrefix)).ToArray();
        if (personalToRelease.Length > 0) handle.Export(1, ReadOnlySpan<Guid>.Empty, personalToRelease);
        if (personalToRelease.Length == toRelease.Count) return;

        handle.Export(2, ReadOnlySpan<Guid>.Empty, remainingPaths);
        string publicRoot = Path.GetFullPath(Path.Combine(_root, "exports", "public"));
        foreach (string path in toRelease)
        {
            if (!IsPersonalExportPath(path, personalRoot, personalPrefix)) TryDeletePublicExportDirectory(path, publicRoot);
        }
    }

    private static void TryDeletePublicExportDirectory(string exportedPath, string publicRoot)
    {
        try
        {
            string? dir = Path.GetDirectoryName(Path.GetFullPath(exportedPath));
            if (dir == null) return;
            if (!string.Equals(Path.GetDirectoryName(dir), publicRoot, StringComparison.OrdinalIgnoreCase)) return;
            if (!Guid.TryParseExact(Path.GetFileName(dir), "N", out _)) return;
            if (Directory.Exists(dir)) Directory.Delete(dir, recursive: true);
        }
        catch (Exception)
        {
            // Ignore transient external locks; PruneAsync sweeps stale public exports later.
        }
    }

    public Task PruneAsync(DateTime nowUtc)
    {
        return RunWrite(() =>
        {
            EnsureOpen().Prune(nowUtc.ToUniversalTime().Ticks, clearPublicUnpinned: false);
            NotifyStoreMutated();
        });
    }

    public Task ExpireSensitiveAsync(DateTime nowUtc) => PruneAsync(nowUtc);

    public Task TrimMemoryCachesAsync(CancellationToken cancellation = default)
    {
        cancellation.ThrowIfCancellationRequested();
        return Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            EnsureOpen().Update(6, Guid.Empty, false, ReadOnlySpan<byte>.Empty);
        }, cancellation);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _queries.CompleteAsync().GetAwaiter().GetResult();
        _writes.CompleteAsync().GetAwaiter().GetResult();
        DisposeHandle();
    }

    public async ValueTask DisposeAsync()
    {
        if (_disposed) return;
        _disposed = true;
        await _queries.CompleteAsync().ConfigureAwait(false);
        await _writes.CompleteAsync().ConfigureAwait(false);
        DisposeHandle();
    }

    private Task RunWrite(Action action, CancellationToken cancellation = default)
    {
        if (cancellation.IsCancellationRequested) return Task.FromCanceled(cancellation);
        return _writes.Enqueue<object?>(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            action();
            return null;
        });
    }

    private void DisposeHandle()
    {
        lock (_stateGate)
        {
            _handle?.Dispose();
            _handle = null;
            _personalUnlocked = false;
        }
    }

    private ClipboardStoreSafeHandle EnsureOpen()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        lock (_stateGate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_handle != null && !_handle.IsInvalid && !_handle.IsClosed) return _handle;
            var policy = BuildPolicy();
            _handle = ClipboardStoreSafeHandle.Open(_root, policy);
            return _handle;
        }
    }

    private void EnsurePolicyCurrent()
    {
        bool currentAllowNetwork = NetworkPrivacy.Current.IsAllowed(NetworkFeature.Artwork);
        if (currentAllowNetwork != _lastAllowNetworkArtwork) SyncPolicyIfOpen();
    }

    private void SyncPolicyIfOpen()
    {
        ClipboardStoreSafeHandle? existing;
        lock (_stateGate)
        {
            existing = _handle;
        }

        if (existing == null || existing.IsInvalid || existing.IsClosed) return;
        var policy = BuildPolicy();
        existing.SetPolicy(policy);
    }

    private M08Native.VnClipboardPolicyPod BuildPolicy()
    {
        bool allowNetwork = NetworkPrivacy.Current.IsAllowed(NetworkFeature.Artwork);
        _lastAllowNetworkArtwork = allowNetwork;
        return new()
        {
            MaxUnpinnedEntries = _maxUnpinnedEntries,
            RetentionDays = _retentionDays,
            SensitiveTtlSeconds = _sensitiveTtlSeconds,
            MaxImportItems = M08Native.DefaultMaxImportItems,
            MaxImportContents = M08Native.DefaultMaxImportContents,
            AutoDeleteSensitive = _autoDeleteSensitive ? (byte)1 : (byte)0,
            AllowNetworkArtwork = allowNetwork ? (byte)1 : (byte)0,
            MaxUnpinnedBytes = _maxUnpinnedBytes,
            ApprovalThresholdBytes = M08Native.DefaultApprovalThresholdBytes,
            MaxArchiveExtractBytes = M08Native.DefaultMaxArchiveExtractBytes,
            MaxDropImageBytes = M08Native.DefaultMaxDropImageBytes,
        };
    }

    private static M08Postcard.SearchPageResult SearchSnapshotWithRetry(ClipboardStoreSafeHandle handle, string category, int count = 100_000)
        => SearchWithPreemptRetry(handle, string.Empty, category, 0, count, CancellationToken.None);

    private static M08Postcard.SearchPageResult SearchWithPreemptRetry(
        ClipboardStoreSafeHandle handle,
        string query,
        string category,
        int offset,
        int count,
        CancellationToken cancellation)
    {
        const int MaxPreemptRetries = 32;
        for (int attempt = 0; attempt < MaxPreemptRetries; attempt++)
        {
            cancellation.ThrowIfCancellationRequested();
            try
            {
                var (_, page) = handle.Search(query, category, offset, count, DateTime.UtcNow.Ticks);
                return page;
            }
            catch (OperationCanceledException) when (!cancellation.IsCancellationRequested && attempt + 1 < MaxPreemptRetries)
            {
                Thread.Yield();
            }
        }

        cancellation.ThrowIfCancellationRequested();
        return handle.Search(query, category, offset, count, DateTime.UtcNow.Ticks).Page;
    }

    private void NotifyStoreMutated()
    {
        if (_handle is { IsInvalid: false, IsClosed: false } handle)
        {
            try
            {
                var page = SearchSnapshotWithRetry(handle, "All", 1);
                UpdateCounts(page.CategoryCounts);
            }
            catch (OperationCanceledException)
            {
                // A newer search superseded count refresh; its completion updates counts.
            }
        }
        Changed?.Invoke();
    }

    private void UpdateCounts(Dictionary<string, int> counts)
    {
        lock (_stateGate)
        {
            _categoryCounts.Clear();
            foreach (var pair in counts) _categoryCounts[pair.Key] = pair.Value;
        }
    }

    private static ClipboardLabel[] CreateDefaultLabels()
        => DefaultGroupNames.Select(name => new ClipboardLabel(name, name)).ToArray();

    private ClipboardLabel[] LoadLabelsFromDisk()
    {
        var result = new List<ClipboardLabel>(CreateDefaultLabels());
        var seen = new HashSet<string>(result.Select(l => l.Id), StringComparer.OrdinalIgnoreCase);
        string path = Path.Combine(_root, "labels.json");
        if (!File.Exists(path)) return [.. result];

        try
        {
            var saved = JsonSerializer.Deserialize<ClipboardLabel[]>(File.ReadAllBytes(path)) ?? [];
            foreach (var label in saved)
            {
                if (ClipboardLabel.IsCustomId(label.Id) && !string.IsNullOrWhiteSpace(label.Name) && seen.Add(label.Id))
                {
                    result.Add(label with { Name = label.Name.Trim() });
                }
            }
        }
        catch (Exception)
        {
            // Keep default labels if metadata cannot be read.
        }
        return [.. result];
    }

    private string[] LoadCategoryOrderFromDisk(ClipboardLabel[] labels)
    {
        var valid = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (string id in DefaultCategoryOrder) valid[id] = id;
        foreach (var label in labels) valid[label.Id] = label.Id;

        var result = new List<string>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        string path = Path.Combine(_root, "category-order.json");
        if (File.Exists(path))
        {
            try
            {
                var saved = JsonSerializer.Deserialize<string[]>(File.ReadAllBytes(path)) ?? [];
                foreach (string? raw in saved)
                {
                    if (!string.IsNullOrEmpty(raw) && valid.TryGetValue(raw, out string? canonical) && seen.Add(canonical))
                    {
                        result.Add(canonical);
                    }
                }
            }
            catch (Exception)
            {
                // Fall back to default ordering.
            }
        }

        foreach (string id in DefaultCategoryOrder)
        {
            if (!string.Equals(id, "Archive", StringComparison.OrdinalIgnoreCase) && seen.Add(id)) result.Add(id);
        }
        foreach (var label in labels)
        {
            if (seen.Add(label.Id)) result.Add(label.Id);
        }
        if (seen.Add("Archive")) result.Add("Archive");
        return [.. result];
    }

    private static BitmapSource? DecodePreviewBitmap(byte[]? png, (int Width, int Height) target, CancellationToken cancellation)
    {
        cancellation.ThrowIfCancellationRequested();
        if (png == null || png.Length == 0) return null;
        try
        {
            using var stream = new MemoryStream(png, writable: false);
            var image = new BitmapImage();
            image.BeginInit();
            image.CacheOption = BitmapCacheOption.OnLoad;
            image.StreamSource = stream;
            if (target.Width > 0 && target.Height > 0)
            {
                var probe = BitmapDecoder.Create(stream, BitmapCreateOptions.DelayCreation, BitmapCacheOption.None);
                if (probe.Frames.Count > 0 && probe.Frames[0].PixelWidth > 0 && probe.Frames[0].PixelHeight > 0)
                {
                    int pw = probe.Frames[0].PixelWidth;
                    int ph = probe.Frames[0].PixelHeight;
                    double scale = Math.Min((double)target.Width / pw, (double)target.Height / ph);
                    if (scale < 1.0) image.DecodePixelWidth = Math.Max(1, (int)Math.Round(pw * scale));
                }
                stream.Position = 0;
            }
            image.EndInit();
            image.Freeze();
            cancellation.ThrowIfCancellationRequested();
            return image;
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            return null;
        }
    }
}
