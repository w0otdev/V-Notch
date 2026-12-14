using System.Collections.ObjectModel;
using System.Windows;
using System.Windows.Media;
using System.Windows.Threading;
using CommunityToolkit.Mvvm.ComponentModel;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;

namespace VNotch.ViewModels;

internal sealed partial class SpotlightViewModel : ObservableObject, IDisposable
{
    private const int ResultLimit = 10;

    private const int MaxIconConcurrency = 4;
    // Shared across query generations: cancellation cannot interrupt a native
    // shell icon call that has already started.
    private static readonly SemaphoreSlim IconSlots = new(MaxIconConcurrency, MaxIconConcurrency);
    private readonly HashSet<(string Id, string? Path)> _requestedIcons = new();
    private bool _disposed;
    private bool _publishingSelection;
    private bool _userSelectedResult;

    private readonly ISpotlightSearchBackend _search;
    private readonly SpotlightUsageStore _usage;
    private readonly Dispatcher _dispatcher;
    private CancellationTokenSource? _searchCts;
    private readonly object _hydrationLock = new();
    private readonly List<CancellationTokenSource> _activeHydrationCts = new();
    private long _queryGeneration;

    public ObservableCollection<SpotlightSearchItem> Results { get; } = new();

    public event EventHandler? ResultsPublished;

    [ObservableProperty] private string _query = string.Empty;
    [ObservableProperty] private string _publishedQuery = string.Empty;
    [ObservableProperty] private SpotlightSearchItem? _selectedResult;
    [ObservableProperty] private bool _isSearching;
    [ObservableProperty] private bool _hasNoResults;
    [ObservableProperty] private bool _isWindowsSearchUnavailable;
    [ObservableProperty] private bool _isFileSearchPartial;

    partial void OnSelectedResultChanged(SpotlightSearchItem? value)
    {
        if (!_publishingSelection) _userSelectedResult = value != null;
    }

    public SpotlightViewModel(
        ISpotlightSearchBackend search,
        SpotlightUsageStore usage,
        Dispatcher? dispatcher = null)
    {
        _search = search;
        _usage = usage;
        _dispatcher = dispatcher ?? Application.Current?.Dispatcher ?? Dispatcher.CurrentDispatcher;
    }

    internal void StartWarmupInBackground() => _search.StartWarmupInBackground();

    public async Task SearchAsync(string query)
    {
        if (_disposed) return;
        if (!string.Equals(Query, query, StringComparison.Ordinal)) SelectedResult = null;
        Query = query;
        CancelPendingSearch();
        using var searchCts = new CancellationTokenSource();
        Interlocked.Exchange(ref _searchCts, searchCts)?.Cancel();
        CancellationToken cancellationToken = searchCts.Token;

        long generation = Interlocked.Increment(ref _queryGeneration);

        if (string.IsNullOrWhiteSpace(query))
        {
            // Pinned applications remain available without entering a query.
            IsSearching = false;
            HasNoResults = false;
            IsWindowsSearchUnavailable = false;
            IsFileSearchPartial = false;
            try
            {
                var pinned = await Task.Run(() => _search.GetPinnedApps(ResultLimit), cancellationToken);
                if (_disposed || generation != Interlocked.Read(ref _queryGeneration)) return;
                Publish(TakeUpTo(pinned, ResultLimit), string.Empty, markNoResults: false);
                StartIconHydration(Results, generation);
            }
            catch (OperationCanceledException) { /* Expected when query changes. */ }
            finally { Interlocked.CompareExchange(ref _searchCts, null, searchCts); }
            return;
        }

        IsSearching = true;
        HasNoResults = false;
        IsFileSearchPartial = false;
        IsWindowsSearchUnavailable = false;
        try
        {
            await foreach (var update in _search.SearchUpdatesAsync(query, ResultLimit, cancellationToken))
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (_disposed || generation != Interlocked.Read(ref _queryGeneration)) return;
                // Retain old rows until the immediate sources have answered. An
                // empty immediate phase must then clear stale rows so a pending
                // file query can show its searching status after the grace period.
                // Only the completed query may declare that it has no results.
                if (update.Results.Count == 0 && !update.IsImmediateComplete && !update.IsComplete) continue;
                IsFileSearchPartial = update.FileCompleteness == SearchCompleteness.Partial;
                IsWindowsSearchUnavailable = update.FileCompleteness == SearchCompleteness.Unavailable || !_search.IsWindowsSearchAvailable;
                Publish(update.Results, query, markNoResults: update.IsComplete);
                StartIconHydration(update.Results, generation);
            }
        }
        catch (OperationCanceledException)
        {
            // Expected when query is superseded.
        }
        catch (Exception ex)
        {
            // Search is also invoked from async-void text input handlers.
            RuntimeLog.Error("SPOTLIGHT-SEARCH", ex, "Search could not complete");
            if (!_disposed && generation == Interlocked.Read(ref _queryGeneration))
                HasNoResults = Results.Count == 0;
        }
        finally
        {
            Interlocked.CompareExchange(ref _searchCts, null, searchCts);
            if (!_disposed && generation == Interlocked.Read(ref _queryGeneration) &&
                !cancellationToken.IsCancellationRequested) IsSearching = false;
        }
    }

    public SpotlightPreferences Preferences => _usage.Preferences;
    public bool HistoryEnabled { get => _usage.Enabled; set => _usage.Enabled = value; }

    public void RecordLaunch(SpotlightSearchItem item, string query = "") => _usage.RecordLaunch(item, query);

    internal void UpdateLocale() => _search.UpdateLocale();

    public void RemoveResult(SpotlightSearchItem item)
    {
        int index = Results.IndexOf(item);
        if (index < 0) return;

        bool wasSelected = SelectedResult == item;
        Results.RemoveAt(index);
        if (wasSelected)
        {
            SelectedResult = Results.Count > 0
                ? Results[Math.Min(index, Results.Count - 1)]
                : null;
        }
        if (Results.Count == 0 && !string.IsNullOrWhiteSpace(Query)) HasNoResults = true;
    }

    private static IReadOnlyList<SpotlightSearchItem> TakeUpTo(IEnumerable<SpotlightSearchItem> source, int limit)
    {
        if (limit <= 0) return Array.Empty<SpotlightSearchItem>();
        if (source is IReadOnlyList<SpotlightSearchItem> list)
        {
            if (list.Count <= limit) return list;
            var slice = new SpotlightSearchItem[limit];
            for (int i = 0; i < limit; i++) slice[i] = list[i];
            return slice;
        }

        var buffer = new List<SpotlightSearchItem>(limit);
        foreach (var item in source)
        {
            buffer.Add(item);
            if (buffer.Count >= limit) break;
        }
        return buffer;
    }

    private void Publish(IReadOnlyList<SpotlightSearchItem> results, string publishedQuery, bool markNoResults = true)
    {
        // Keep the personalized rank order, including when file results arrive
        // after apps. Explicit keyboard/mouse selection still wins over reranking.
        IReadOnlyList<SpotlightSearchItem> ordered = ReferenceEquals(results, Results)
            ? CopySnapshot(results)
            : results;

        if (ordered.Count == 0)
        {
            SelectedResult = null;
            Results.Clear();
            PublishedQuery = publishedQuery;
            if (markNoResults) HasNoResults = true;
            ResultsPublished?.Invoke(this, EventArgs.Empty);
            return;
        }

        string? selectedId = _userSelectedResult ? SelectedResult?.Id : null;
        int selectedIndex = SelectedResult == null ? -1 : Results.IndexOf(SelectedResult);

        _publishingSelection = true;
        try
        {
            ApplyDiff(ordered);
            PublishedQuery = publishedQuery;
            var fallbackResult = Results.Count == 0 ? null : Results[Math.Clamp(selectedIndex, 0, Results.Count - 1)];
            SelectedResult = selectedId == null
                ? (Results.Count > 0 ? Results[0] : null)
                : FindResultById(selectedId) ?? fallbackResult;
        }
        finally { _publishingSelection = false; }
        if (markNoResults) HasNoResults = Results.Count == 0;
        ResultsPublished?.Invoke(this, EventArgs.Empty);
    }

    private static SpotlightSearchItem[] CopySnapshot(IReadOnlyList<SpotlightSearchItem> items)
    {
        if (items.Count == 0) return Array.Empty<SpotlightSearchItem>();
        var copy = new SpotlightSearchItem[items.Count];
        for (int i = 0; i < items.Count; i++) copy[i] = items[i];
        return copy;
    }

    private static bool ContainsResultId(IReadOnlyList<SpotlightSearchItem> items, string id)
    {
        for (int i = 0; i < items.Count; i++)
        {
            if (items[i].Id == id) return true;
        }
        return false;
    }

    private SpotlightSearchItem? FindResultById(string id)
    {
        for (int i = 0; i < Results.Count; i++)
        {
            var candidate = Results[i];
            if (candidate.Id == id) return candidate;
        }
        return null;
    }

    private void ApplyDiff(IReadOnlyList<SpotlightSearchItem> ordered)
    {
        for (int i = Results.Count - 1; i >= 0; i--)
        {
            if (!ContainsResultId(ordered, Results[i].Id)) Results.RemoveAt(i);
        }

        for (int target = 0; target < ordered.Count; target++)
        {
            SpotlightSearchItem incoming = ordered[target];
            int existing = -1;
            for (int i = target; i < Results.Count; i++)
            {
                if (Results[i].Id == incoming.Id)
                {
                    existing = i;
                    break;
                }
            }

            if (existing < 0)
            {
                Results.Insert(target, incoming);
                continue;
            }

            if (incoming.Icon == null && Results[existing].Icon != null && string.Equals(incoming.IconPath, Results[existing].IconPath, StringComparison.OrdinalIgnoreCase))
            {
                incoming.Icon = Results[existing].Icon;
            }

            if (existing != target) Results.Move(existing, target);
            // Keep the old instance (and its container) when the row would look
            // the same; Score changes alone are invisible.
            if (!VisuallyEqual(Results[target], incoming)) Results[target] = incoming;
            else Results[target].IsPinned = incoming.IsPinned;
        }

        while (Results.Count > ordered.Count) Results.RemoveAt(Results.Count - 1);
    }

    private static bool VisuallyEqual(SpotlightSearchItem current, SpotlightSearchItem incoming) =>
        current.Title == incoming.Title
        && current.Target == incoming.Target
        && current.Subtitle == incoming.Subtitle
        && current.Kind == incoming.Kind
        && current.IsRecent == incoming.IsRecent
        && current.IconPath == incoming.IconPath
        && (current.Icon == null) == (incoming.Icon == null);

    public void Reset()
    {
        CancelPendingSearch();
        Query = string.Empty;
        PublishedQuery = string.Empty;
        Results.Clear();
        SelectedResult = null;
        HasNoResults = false;
        IsWindowsSearchUnavailable = false;
    }

    public void CancelPendingSearch()
    {
        _requestedIcons.Clear();
        Interlocked.Increment(ref _queryGeneration);
        Interlocked.Exchange(ref _searchCts, null)?.Cancel();
        _search.CancelQuery();
        lock (_hydrationLock)
        {
            for (int i = 0; i < _activeHydrationCts.Count; i++)
            {
                try { _activeHydrationCts[i].Cancel(); }
                catch (ObjectDisposedException ex)
                {
                    VNotch.Services.RuntimeLog.Debug("SPOTLIGHT", $"Hydration CTS already disposed during cancel: {ex.ObjectName}");
                }
            }
        }
        IsSearching = false;
    }

    private void StartIconHydration(
        IReadOnlyList<SpotlightSearchItem> items,
        long generation)
    {
        if (_disposed || Interlocked.Read(ref _queryGeneration) != generation) return;

        List<SpotlightSearchItem>? toHydrate = null;
        for (int i = 0; i < items.Count; i++)
        {
            var item = items[i];
            if (item.Icon == null &&
                !string.IsNullOrEmpty(item.IconPath) &&
                _requestedIcons.Add((item.Id, item.IconPath)))
            {
                (toHydrate ??= new List<SpotlightSearchItem>()).Add(item);
            }
        }

        if (toHydrate == null) return;

        var hydrationCts = new CancellationTokenSource();
        lock (_hydrationLock)
        {
            if (_disposed || Interlocked.Read(ref _queryGeneration) != generation)
            {
                hydrationCts.Dispose();
                return;
            }
            _activeHydrationCts.Add(hydrationCts);
        }

        CancellationToken hydrationToken = hydrationCts.Token;
        _ = Task.Run(async () =>
        {
            var parallelOptions = new ParallelOptions
            {
                MaxDegreeOfParallelism = MaxIconConcurrency,
                CancellationToken = hydrationToken
            };

            try
            {
                await Parallel.ForEachAsync(toHydrate, parallelOptions, async (item, ct) =>
                {
                    ct.ThrowIfCancellationRequested();
                    if (Interlocked.Read(ref _queryGeneration) != generation) return;

                    ImageSource? icon;
                    await IconSlots.WaitAsync(ct).ConfigureAwait(false);
                    try
                    {
                        ct.ThrowIfCancellationRequested();
                        if (Interlocked.Read(ref _queryGeneration) != generation) return;
                        icon = FileIconProvider.GetFileIcon(item.IconPath!);
                        if (icon == null) return;
                        if (!icon.IsFrozen)
                        {
                            if (!icon.CanFreeze) return;
                            icon.Freeze();
                        }
                    }
                    finally { IconSlots.Release(); }

                    if (Interlocked.Read(ref _queryGeneration) != generation || ct.IsCancellationRequested) return;

                    if (_dispatcher.CheckAccess())
                    {
                        ApplyLoadedIcon(item, icon, generation);
                    }
                    else
                    {
                        await _dispatcher.InvokeAsync(
                            () => ApplyLoadedIcon(item, icon, generation),
                            DispatcherPriority.Background,
                            ct);
                    }
                });
            }
            catch (OperationCanceledException)
            {
                // Expected when search query changes or cancellation is requested
            }
            catch (Exception ex)
            {
                RuntimeLog.Warn("SPOTLIGHT-ICON", $"Icon hydration error: {ex.Message}");
            }
            finally
            {
                lock (_hydrationLock) _activeHydrationCts.Remove(hydrationCts);
                hydrationCts.Dispose();
            }
        });
    }

    private void ApplyLoadedIcon(SpotlightSearchItem item, ImageSource icon, long generation)
    {
        if (_disposed || Interlocked.Read(ref _queryGeneration) != generation) return;

        var matching = FindResultById(item.Id);
        if (matching != null && string.Equals(matching.IconPath, item.IconPath, StringComparison.OrdinalIgnoreCase))
        {
            matching.Icon = icon;
        }
        item.Icon = icon;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        CancelPendingSearch();
    }
}
