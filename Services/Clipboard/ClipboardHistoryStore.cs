using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;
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

    private ClipboardStoreSafeHandle? _handle;
    private ClipboardLabel[] _labels = CreateDefaultLabels();
    private string[] _categoryOrder = [.. DefaultCategoryOrder];
    private bool _hasCustomCategoryOrder;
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
        get { lock (_stateGate) return _maxUnpinnedEntries; }
        set { lock (_stateGate) _maxUnpinnedEntries = value; SyncPolicyIfOpen(); }
    }

    public long MaxUnpinnedBytes
    {
        get { lock (_stateGate) return _maxUnpinnedBytes; }
        set { lock (_stateGate) _maxUnpinnedBytes = value; SyncPolicyIfOpen(); }
    }

    public int RetentionDays
    {
        get { lock (_stateGate) return _retentionDays; }
        set { lock (_stateGate) _retentionDays = value; SyncPolicyIfOpen(); }
    }

    public int SensitiveTtlSeconds
    {
        get { lock (_stateGate) return _sensitiveTtlSeconds; }
        set { lock (_stateGate) _sensitiveTtlSeconds = value; SyncPolicyIfOpen(); }
    }

    public bool AutoDeleteSensitive
    {
        get { lock (_stateGate) return _autoDeleteSensitive; }
        set { lock (_stateGate) _autoDeleteSensitive = value; SyncPolicyIfOpen(); }
    }

    public bool IsPersonalUnlocked => Volatile.Read(ref _personalUnlocked);

    public bool HasPersonalPasscode => File.Exists(Path.Combine(_root, "personal-key.json"));

    public event Action? Changed;

    public Task InitializeAsync(CancellationToken cancellation = default)
    {
        return RunWrite(() =>
        {
            var handle = EnsureOpen();
            var (customLabels, rawOrder) = handle.GetMetadata();
            var labels = BuildLabels(customLabels);
            var order = BuildCategoryOrder(rawOrder, labels);
            lock (_stateGate) _hasCustomCategoryOrder = rawOrder.Length > 0;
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

    public ClipboardEntry? GetEntry(Guid id) => EnsureOpen().TryGetEntry(id);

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
            return EnsureOpen().ResolveDrop(payload, allowNetwork);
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
            var handle = EnsureOpen();
            var content = handle.TryGetContent(id)
                ?? throw new KeyNotFoundException($"Clipboard entry '{id}' was not found.");
            return handle.TryGetEntry(id) is { } live ? content with { Entry = live } : content;
        });
    }

    public Task<byte[]?> GetImageAsync(Guid id, CancellationToken cancellation = default)
        => Task.Run(() => EnsureOpen().TryGetPreviewBytes(id), cancellation);

    internal Action? PreviewReadHook { get; set; }

    internal Task<BitmapSource?> GetImagePreviewAsync(
        Guid id,
        CancellationToken cancellation = default,
        (int Width, int Height) target = default)
    {
        return Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            PreviewReadHook?.Invoke();
            cancellation.ThrowIfCancellationRequested();
            if (target.Width > 0 && target.Height > 0)
            {
                try
                {
                    var scaled = EnsureOpen().TryGetScaledPreviewBitmap(id, target.Width, target.Height);
                    cancellation.ThrowIfCancellationRequested();
                    return scaled;
                }
                catch (Exception ex) when (ex is not OperationCanceledException and not ObjectDisposedException)
                {
                    return null;
                }
            }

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
            bool hasCustomOrder;
            lock (_stateGate) hasCustomOrder = _hasCustomCategoryOrder;
            string[] updatedOrder;
            if (!hasCustomOrder)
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
            lock (_stateGate) _hasCustomCategoryOrder = true;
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
        string? normalizedAddGroup = string.IsNullOrEmpty(addGroup) ? null : addGroup;
        if (!pinned.HasValue && !archived.HasValue && groupArray == null && normalizedAddGroup == null)
            return Task.CompletedTask;

        return RunWrite(() =>
        {
            byte[] payload = M08Postcard.EncodeBatchEntryUpdate(
                idArray,
                pinned,
                archived,
                groupArray,
                normalizedAddGroup);
            byte[] resp = EnsureOpen().Update(10, Guid.Empty, false, payload);
            uint mutated = resp.Length >= 4
                ? System.Buffers.Binary.BinaryPrimitives.ReadUInt32LittleEndian(resp)
                : 0u;
            if (mutated > 0) NotifyStoreMutated();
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
            NotifyStoreMutated();
        });
    }

    public Task ResetPersonalAsync()
    {
        Volatile.Write(ref _personalUnlocked, false);
        return RunWrite(() =>
        {
            EnsureOpen().Lock(resetVault: true);
            NotifyStoreMutated();
        });
    }

    public Task<string[]> ExportFilesAsync(Guid id)
        => Task.Run(() => EnsureOpen().Export(0, [id]));

    public Task KeepClipboardExportsAsync(IEnumerable<string> paths)
    {
        ArgumentNullException.ThrowIfNull(paths);
        string[] pathArray = paths.ToArray();
        return Task.Run(() => EnsureOpen().Export(2, ReadOnlySpan<Guid>.Empty, pathArray));
    }

    public Task ReleasePersonalExportsAsync(IEnumerable<string>? paths = null)
    {
        string[] pathArray = paths?.ToArray() ?? [];
        if (paths != null && pathArray.Length == 0) return Task.CompletedTask;
        return Task.Run(() => EnsureOpen().Export(1, ReadOnlySpan<Guid>.Empty, pathArray));
    }

    public Task DeleteAsync(Guid id) => DeleteManyAsync([id]);

    public Task DeleteManyAsync(IEnumerable<Guid> ids)
    {
        Guid[] idArray = ids.ToArray();
        if (idArray.Length == 0) return Task.CompletedTask;
        return RunWrite(() =>
        {
            EnsureOpen().Delete(0, idArray);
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
                handle.Delete(1, ReadOnlySpan<Guid>.Empty);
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
            }
            NotifyStoreMutated();
        });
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
            var policy = BuildPolicyLocked();
            _handle = ClipboardStoreSafeHandle.Open(_root, policy);
            return _handle;
        }
    }

    private void EnsurePolicyCurrent()
    {
        bool currentAllowNetwork = NetworkPrivacy.Current.IsAllowed(NetworkFeature.Artwork);
        bool changed;
        lock (_stateGate) changed = currentAllowNetwork != _lastAllowNetworkArtwork;
        if (changed) SyncPolicyIfOpen();
    }

    private void SyncPolicyIfOpen()
    {
        ClipboardStoreSafeHandle? existing;
        M08Native.VnClipboardPolicyPod policy;
        lock (_stateGate)
        {
            existing = _handle;
            if (existing == null || existing.IsInvalid || existing.IsClosed) return;
            policy = BuildPolicyLocked();
        }

        existing.SetPolicy(policy);
    }

    private M08Native.VnClipboardPolicyPod BuildPolicyLocked()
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

    private static ClipboardLabel[] BuildLabels(ClipboardLabel[] customLabels)
    {
        var result = new List<ClipboardLabel>(CreateDefaultLabels());
        var seen = new HashSet<string>(result.Select(l => l.Id), StringComparer.OrdinalIgnoreCase);
        foreach (var label in customLabels)
        {
            if (ClipboardLabel.IsCustomId(label.Id) && !string.IsNullOrWhiteSpace(label.Name) && seen.Add(label.Id))
            {
                result.Add(label with { Name = label.Name.Trim() });
            }
        }
        return [.. result];
    }

    private static string[] BuildCategoryOrder(string[] rawOrder, ClipboardLabel[] labels)
    {
        var valid = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (string id in DefaultCategoryOrder) valid[id] = id;
        foreach (var label in labels) valid[label.Id] = label.Id;

        var result = new List<string>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (string raw in rawOrder)
        {
            if (!string.IsNullOrEmpty(raw) && valid.TryGetValue(raw, out string? canonical) && seen.Add(canonical))
            {
                result.Add(canonical);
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
