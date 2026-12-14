using System.Buffers;
using System.Collections.Concurrent;
using System.Collections.ObjectModel;
using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using VNotch.ViewModels;

namespace VNotch.Controls;

public sealed partial class ClipboardTray : UserControl, IDisposable
{
    public static readonly DependencyProperty NavigationWidthProperty = DependencyProperty.Register(
        nameof(NavigationWidth), typeof(double), typeof(ClipboardTray), new PropertyMetadata(0d),
        value => value is double width && double.IsFinite(width) && width >= 0);
    public double NavigationWidth
    {
        get => (double)GetValue(NavigationWidthProperty);
        set => SetValue(NavigationWidthProperty, value);
    }

    private static readonly TrayIconKind[] CategoryKinds =
    [
        TrayIconKind.All, TrayIconKind.Pin, TrayIconKind.Links, TrayIconKind.Text, TrayIconKind.Code,
        TrayIconKind.Images, TrayIconKind.Colors, TrayIconKind.Files, TrayIconKind.Work, TrayIconKind.Ideas,
        TrayIconKind.Email, TrayIconKind.Shopping, TrayIconKind.Receipts, TrayIconKind.Personal,
        TrayIconKind.Important, TrayIconKind.Archive
    ];
    private static ClipboardCategoryViewModel[] CreateDefaultCategoryItems()
    {
        var items = new ClipboardCategoryViewModel[CategoryKinds.Length];
        for (int i = 0; i < CategoryKinds.Length; i++)
            items[i] = new ClipboardCategoryViewModel(CategoryKinds[i]);
        return items;
    }
    private ClipboardCategoryViewModel[] _categoryItems = CreateDefaultCategoryItems();
    internal ClipboardCardCollection ResultCards => _cards;
    internal void CancelPendingQuery()
    {
        _queryDirty = false;
        _searchTimer.Stop();
    }

    private readonly ClipboardCardCollection _cards = [];
    private readonly UiScheduledTimer _searchTimer;
    private readonly UiScheduledTimer _ageTimer;
    private readonly CancellationTokenSource _contentLifetime = new();
    private readonly Queue<(ClipboardCapture Capture, long Size)> _approvals = new();
    internal const int MaxPendingApprovals = 4;
    internal const long MaxApprovalPayloadBytes = 192L * 1024 * 1024;
    private ClipboardHistoryController? _controller;
    private CancellationTokenSource? _searchCancellation;
    internal string SelectedCategory { get => _category; set => _category = value; }
    private string _category = "All";
    public string CurrentCategory => _category;
    internal SecureString? PendingPin => _newPin;
    private SecureString? _newPin;
    private Guid? _moveToPersonal;
    private Point? _dragStart;
    private ClipboardCardViewModel? _pressedCard;
    private bool _disposed;
    private int _refreshVersion;
    private readonly HashSet<ContextMenu> _openMenus = [];
    internal SemaphoreSlim ThumbnailSlots => _thumbnailSlots;
    private readonly SemaphoreSlim _thumbnailSlots = new(2, 2);
    internal IReadOnlyDictionary<string, int> CategoryCounts { get => _categoryCounts; set => _categoryCounts = value; }
    private IReadOnlyDictionary<string, int> _categoryCounts = new Dictionary<string, int>();
    private long _menuInteractionUntil;
    internal bool DeleteConfirmationOpen { get => _deleteConfirmationOpen; set => _deleteConfirmationOpen = value; }
    private bool _deleteConfirmationOpen;
    public bool IsContextMenuOpen => _deleteConfirmationOpen || _labelEditorOpen || _openMenus.Count != 0 || Environment.TickCount64 < _menuInteractionUntil;

    private void CloseAllOpenMenus(ContextMenu? except = null)
    {
        if (_openMenus.Count == 0) return;
        var copy = new ContextMenu[_openMenus.Count];
        _openMenus.CopyTo(copy);
        for (int i = 0; i < copy.Length; i++)
        {
            if (!ReferenceEquals(copy[i], except))
                copy[i].IsOpen = false;
        }
    }

    public bool ContainsMenuPoint(Point screenPoint)
    {
        foreach (var menu in _openMenus)
        {
            if (!menu.IsOpen || !menu.IsVisible) continue;
            if (ContainsVisualPoint(menu, screenPoint) || ContainsSubmenuPoint(menu, screenPoint)) return true;
        }
        return false;
    }

    private static bool ContainsSubmenuPoint(ItemsControl parent, Point screenPoint)
    {
        foreach (var obj in parent.Items)
        {
            if (obj is not MenuItem item) continue;
            if (ContainsVisualPoint(item, screenPoint)) return true;
            if (item.IsSubmenuOpen && ContainsSubmenuPoint(item, screenPoint)) return true;
        }
        return false;
    }

    private static bool ContainsVisualPoint(FrameworkElement visual, Point screenPoint)
    {
        if (!visual.IsVisible || PresentationSource.FromVisual(visual) == null) return false;
        try { return new Rect(visual.RenderSize).Contains(visual.PointFromScreen(screenPoint)); }
        catch (InvalidOperationException) { return false; }
    }

    public bool TryDismissOverlay()
    {
        if (_categoryReorderSource != null)
        { CancelCategoryReorderAnimated(); return true; }
        if (_labelEditorOpen || LabelEditorPanel.Visibility == Visibility.Visible)
        {
            CloseLabelEditor();
            return true;
        }
        if (_deleteConfirmationOpen || DeleteConfirmationPanel.Visibility == Visibility.Visible)
        {
            ResolveDeleteConfirmation(false);
            return true;
        }
        if (DetailPanel.Visibility == Visibility.Visible)
        {
            _ = SafeAsync(DismissDetailsAsync);
            return true;
        }
        if (ApprovalPanel.Visibility == Visibility.Visible)
        {
            SkipApproval();
            return true;
        }
        if (SearchBox.Text.Length == 0) return false;
        SearchBox.Clear();
        return true;
    }

    public ClipboardTray()
    {
        InitializeComponent();
        InitializeComponentMotion();
        InitializeCategoryScrolling();
        InitializeSelection();
        InitializeSearchEdgeFade();
        PasscodeBox.PasswordChanged += PasscodeBox_PasswordChanged;
        _statusTimer.Tick += StatusTimer_Tick;
        Cards.ClearingContainer = OnClearingCardContainer;
        Cards.ItemsSource = _cards;
        CategoryPanel.ItemsSource = _categoryItems;
        _searchTimer = new UiScheduledTimer { Interval = TimeSpan.FromMilliseconds(50) };
        _searchTimer.Tick += (_, _) =>
        {
            _searchTimer.Stop();
            _searchTimer.Interval = TimeSpan.FromMilliseconds(50);
            _ = SafeAsync(RefreshAsync);
        };
        Unloaded += Tray_Unloaded;
        Loaded += (_, _) =>
        {
            if (!_disposed && _queryDirty) QueueRefresh();
        };
        _ageTimer = new UiScheduledTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMinutes(1) };
        _ageTimer.Tick += AgeTimer_Tick;
        Loaded += (_, _) => UpdateAgeTimer();
        Unloaded += (_, _) =>
        {
            _ageTimer.Stop();
            EndSelection();
        };
        IsVisibleChanged += (_, _) =>
        {
            if (_disposed) return;
            UpdateAgeTimer();
            if (IsVisible)
            {
                CancelCacheRelease();
                _animateResults = false;
                if (_queryDirty && !IsEntranceWorkDeferred)
                {
                    _searchTimer.Stop();
                    // Defer background query until entrance settles (420ms) for buttery 60/120fps opening
                    _searchTimer.Interval = TimeSpan.FromMilliseconds(420);
                    _searchTimer.Start();
                }
            }
            else
            {
                _entranceWasHidden = true;
                CloseLabelEditor(immediately: true);
                StopEntranceWork();
                StopCategoryScrolling();
                StopViewportMotions();
                CancelCardPositionAnimation();
                CancelPendingPersonalDrop();
                HidePrivateContent();
                ScheduleCacheRelease();
                if (_controller?.Store.IsPersonalUnlocked == true) _ = SafeAsync(_controller.LockPersonalAsync);
            }
        };
        ApplyLocalization();
    }

    public void Attach(ClipboardHistoryController controller)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        ArgumentNullException.ThrowIfNull(controller);
        if (ReferenceEquals(_controller, controller)) return;
        if (_controller != null)
        {
            DetachController();
            HidePrivateContent();
            ReleaseAllCards();
        }
        _controller = controller;
        controller.Store.Changed += StoreChanged;
        controller.ApprovalRequired += RequestApproval;
        controller.StatusChanged += StatusChanged;
        controller.PersonalLocked += HidePrivateContent;
        controller.ImportProgress += OnImportProgress;
        RebuildCategories();
        QueueRefresh();
        ScheduleCacheRelease();
    }

    private void DetachController()
    {
        if (_controller == null) return;
        _controller.Store.Changed -= StoreChanged;
        _controller.ApprovalRequired -= RequestApproval;
        _controller.StatusChanged -= StatusChanged;
        _controller.PersonalLocked -= HidePrivateContent;
        _controller.ImportProgress -= OnImportProgress;
        _controller = null;
    }
    public void ApplyLocalization()
    {
        LocalizeLabelActions();
        SearchHint.Text = Loc.Get("clipboard.search");
        EmptyText.Text = string.IsNullOrWhiteSpace(SearchBox.Text) ? Loc.Get("clipboard.empty") : Loc.Get("clipboard.noResults", SearchBox.Text);
        EmptyDropHint.Text = Loc.Get("clipboard.dropHint");
        ApproveButton.Content = Loc.Get("clipboard.saveCopy");
        SkipButton.Content = Loc.Get("clipboard.skip");
        ForgotPinButton.Content = Loc.Get("clipboard.forgotPin");
        ResetPersonalLabel.Text = Loc.Get("clipboard.reset");
        ResetConfirmationTitle.Text = Loc.Get("clipboard.resetTitle");
        ResetCloseButton.Content = Loc.Get("clipboard.cancel");
        ResetConfirmationHint.Text = Loc.Get("clipboard.typeDelete");
        PinBackButton.Content = Loc.Get("clipboard.pinBack");
        CloseDetailButton.Content = Loc.Get("clipboard.close");
        CopyDetailButton.Content = Loc.Get("clipboard.copy");
        System.Windows.Automation.AutomationProperties.SetName(EmptyTrayButton, Loc.Get("clipboard.emptyTray"));
        System.Windows.Automation.AutomationProperties.SetName(ClearSearchButton, Loc.Get("settings.search.clear"));
        ConfirmDeleteButton.Content = Loc.Get("clipboard.delete");
        CancelDeleteButton.Content = Loc.Get("clipboard.cancel");
        System.Windows.Automation.AutomationProperties.SetName(SearchBox, Loc.Get("clipboard.search"));
        System.Windows.Automation.AutomationProperties.SetName(KeyboardButton, Loc.Get("clipboard.keyboardShortcuts"));
        System.Windows.Automation.AutomationProperties.SetName(InfoButton, Loc.Get("clipboard.information"));
        System.Windows.Automation.AutomationProperties.SetName(PasscodeBox, Loc.Get("clipboard.personalPasscode"));
        System.Windows.Automation.AutomationProperties.SetName(UnlockButton, Loc.Get("clipboard.unlockPersonal"));
        UpdatePauseLabel();
        LockTitle.Text = Loc.Get(_controller?.Store.HasPersonalPasscode == true ? "clipboard.locked" : "clipboard.setPin");
        UpdatePinStep();
        ShowApproval();
        if (_detailLocalizationKey != null) DetailText.Text = Loc.Get(_detailLocalizationKey);
        if (_deleteConfirmationOpen) UpdateDeleteConfirmationText();
        RefreshVisibleCardAges();
        foreach (var category in _categoryItems) category.ApplyLocalization();
        foreach (var card in _cards) card.ApplyLocalization();
        foreach (var choice in _groupChoices) choice.ApplyLocalization();
        RebuildCategories();
    }
    private int _storeRefreshQueued;
    private void StoreChanged()
    {
        if (_disposed || Interlocked.Exchange(ref _storeRefreshQueued, 1) != 0) return;
        Dispatcher.BeginInvoke(DispatcherPriority.Background, (Action)(() =>
        {
            Interlocked.Exchange(ref _storeRefreshQueued, 0);
            if (_disposed) return;
            _queryDirty = true;
            if (IsVisible || _cards.Count == 0) QueueRefresh();
        }));
    }
    private void SearchSurface_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        if (!SearchBox.IsKeyboardFocusWithin)
        {
            SearchBox.Focus();
            SearchBox.CaretIndex = SearchBox.Text?.Length ?? 0;
        }
    }
    private void Search_Changed(object sender, TextChangedEventArgs e)
    {
        _pendingSelectAll = null;
        if (SearchHint == null) return;
        UpdateSearchMotion();
        UpdateSearchEdgeFade();
        _animateResults = true;
        _searchTimer.Interval = TimeSpan.FromMilliseconds(120);
        QueueRefresh();
    }
    private void ClearSearch_Click(object sender, RoutedEventArgs e)
    {
        SearchBox.Clear();
        SearchBox.Focus();
        UpdateSearchEdgeFade();
    }
    private void Search_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Escape || SearchBox.Text.Length == 0) return;
        SearchBox.Clear();
        e.Handled = true;
    }
    private bool _queryDirty = true;
    private bool _hasMoreResults;
    private int _nextSearchOffset;
    private bool _loadingMoreResults;
    private CancellationToken _searchToken;
    private void CancelSearch()
    {
        _searchToken = CancellationToken.None;
        var cts = Interlocked.Exchange(ref _searchCancellation, null);
        if (cts == null) return;
        try { cts.Cancel(); }
        catch (ObjectDisposedException) { /* Intentionally ignored. */ }
        finally { cts.Dispose(); }
    }
    private void QueueRefresh()
    {
        if (_disposed) return;
        _queryDirty = true;
        CancelSearch();
        _searchTimer.Stop();
        _searchTimer.Start();
    }
    internal async Task RefreshAsync()
    {
        if (_controller == null || _disposed) return;
        if (IsVisible && IsEntranceWorkDeferred)
        {
            _queryDirty = true;
            return;
        }
        if (_groupEntryId != null)
        {
            _queryDirty = true;
            return;
        }
        if (_selectionStart != null)
        {
            QueueRefresh();
            return;
        }
        _searchTimer.Stop();
        CancelSearch();
        var searchCts = new CancellationTokenSource();
        _searchCancellation = searchCts;
        var cancellation = searchCts.Token;
        _searchToken = cancellation;
        int version = ++_refreshVersion;
        if (UpdateCategoryLockState())
        {
            CancelSearch();
            return;
        }
        try
        {
            var page = await _controller.Store.SearchCardsAsync(SearchBox.Text, _category, 0,
                _pendingSelectAll != null ? 100_000 : 100, cancellation);
            if (version != _refreshVersion || cancellation.IsCancellationRequested || _disposed) return;
            var entries = page.Cards.Select(c => c.Entry).ToArray();
            var presentations = page.Cards.Select(c => c.Presentation).ToArray();
            var counts = page.CategoryCounts;
            if (_cards.Count > 0)
            {
                await PrepareResultsAsync(cancellation);
                await AnimateCollectionChangesAsync(entries, cancellation);
            }
            if (version != _refreshVersion || cancellation.IsCancellationRequested || _disposed || _trayLeaving) return;
            _categoryCounts = counts;
            bool wasEmpty = _cards.Count == 0;
            if (_animateResults) FindScrollViewer(Cards)?.ScrollToHorizontalOffset(0);
            if (wasEmpty && entries.Length > 32)
            {
                var initial = new ClipboardCardViewModel[entries.Length];
                for (int i = 0; i < initial.Length; i++)
                    initial[i] = new ClipboardCardViewModel(entries[i], presentations[i]);
                _cards.ReplaceAll(initial);
            }
            else if (!AreEntriesIdentical(entries))
            {
                var positions = CaptureCardPositions();
                ReconcilePreparedCardsWithPresentations(entries, null, presentations);
                AnimateCardPositions(positions);
            }
            if (wasEmpty && _cards.Count > 0 && IsVisible && !_trayLeaving)
                _animateResults = true;
            // Publish the new collection before revealing it. A private/public
            // category transition must never make the previous results visible.
            Cards.Visibility = Visibility.Visible;
            SetTrayDropBorderVisible(true);
            RevealResults();
            RebuildCategories();
            bool isSearch = !string.IsNullOrWhiteSpace(SearchBox.Text);
            bool isEmpty = _cards.Count == 0;
            EmptyDropSilhouette.Visibility = isEmpty ? Visibility.Visible : Visibility.Collapsed;
            UpdateEmptyMessage(isEmpty, isSearch ? Loc.Get("clipboard.noResults", SearchBox.Text) : Loc.Get("clipboard.empty"));
            EmptyDropIcon.Visibility = isEmpty && !isSearch ? Visibility.Visible : Visibility.Collapsed;
            EmptyDropHint.Visibility = isEmpty && !isSearch ? Visibility.Visible : Visibility.Collapsed;
            _queryDirty = false;
            _hasMoreResults = page.HasMore;
            _nextSearchOffset = page.NextOffset;
            CompletePendingSelectAll();
        }
        catch (OperationCanceledException) { /* Intentionally ignored. */ }
        catch (ObjectDisposedException) { /* Intentionally ignored. */ }
        catch (Exception ex) when (ex is IOException or System.Security.Cryptography.CryptographicException or System.Text.Json.JsonException)
        { StatusChanged(Loc.Get("clipboard.error")); }
    }

    private async Task LoadMoreResultsAsync()
    {
        if (!_hasMoreResults || _queryDirty || _loadingMoreResults || _controller == null || _disposed || _trayLeaving) return;
        _loadingMoreResults = true;
        int version = _refreshVersion;
        var cancellation = _searchToken;
        try
        {
            var page = await _controller.Store.SearchCardsAsync(SearchBox.Text, _category, _nextSearchOffset, 100, cancellation);
            if (version != _refreshVersion || _queryDirty || _disposed || cancellation.IsCancellationRequested) return;
            if (_trayLeaving || _groupEntryId != null) return;
            var scroll = FindScrollViewer(Cards);
            // WPF pins the viewport to the end when its extent grows. An
            // explicit offset keeps the same card in view as this page arrives.
            double? endAnchor = scroll != null && scroll.ScrollableWidth > 0 &&
                scroll.HorizontalOffset >= scroll.ScrollableWidth - 1 ? scroll.HorizontalOffset : null;
            foreach (var card in page.Cards)
                if (!_cards.ById.ContainsKey(card.Entry.Id))
                    _cards.Add(new ClipboardCardViewModel(card.Entry, card.Presentation));
            if (scroll != null && endAnchor is double offset) scroll.ScrollToHorizontalOffset(offset);
            _hasMoreResults = page.HasMore;
            _nextSearchOffset = page.NextOffset;
        }
        catch (OperationCanceledException) { /* Superseded by a newer search or tray exit. */ }
        catch (ObjectDisposedException) { /* Store closed while paging results. */ }
        catch (Exception ex) when (ex is IOException or System.Security.Cryptography.CryptographicException or System.Text.Json.JsonException)
        { StatusChanged(Loc.Get("clipboard.error")); }
        finally { _loadingMoreResults = false; }
    }

    private bool AreEntriesIdentical(IReadOnlyList<ClipboardEntry> entries)
    {
        if (entries.Count != _cards.Count) return false;
        for (int i = 0; i < entries.Count; i++)
        {
            if (entries[i] != _cards[i].Entry) return false;
        }
        return true;
    }




    internal Task<Dictionary<Guid, bool>> PrepareCardMaskingAsync(IReadOnlyList<ClipboardEntry> entries, CancellationToken cancellation)
    {
        var existing = _cards.ById;
        var masking = new Dictionary<Guid, bool>(entries.Count);
        for (int i = 0; i < entries.Count; i++)
        {
            var entry = entries[i];
            cancellation.ThrowIfCancellationRequested();
            if (existing.TryGetValue(entry.Id, out var card) && card.GetCachedMasking(entry) is bool masked)
                masking[entry.Id] = masked;
            else
                masking[entry.Id] = entry.IsSensitive;
        }
        return Task.FromResult(masking);
    }

    internal void ReconcilePreparedCards(IReadOnlyList<ClipboardEntry> entries, IReadOnlyDictionary<Guid, bool>? masking)
        => ReconcilePreparedCardsWithPresentations(entries, masking, null);

    private void ReconcilePreparedCardsWithPresentations(
        IReadOnlyList<ClipboardEntry> entries,
        IReadOnlyDictionary<Guid, bool>? masking,
        IReadOnlyList<M08Postcard.CardPresentation>? presentations)
    {
        bool? MaskFor(ClipboardEntry entry) => masking != null && masking.TryGetValue(entry.Id, out bool masked) ? masked : null;
        var existingById = _cards.ById;
        int desiredCount = entries.Count;
        int existingCount = _cards.Count;

        int[]? rentedIndices = desiredCount > 1024 ? ArrayPool<int>.Shared.Rent(desiredCount) : null;
        byte[]? rentedMask = existingCount > 1024 ? ArrayPool<byte>.Shared.Rent(existingCount) : null;
        Span<int> desiredToExistingIndex = rentedIndices != null
            ? rentedIndices.AsSpan(0, desiredCount)
            : stackalloc int[desiredCount];
        Span<byte> existingSurvivorMask = rentedMask != null
            ? rentedMask.AsSpan(0, existingCount)
            : stackalloc byte[existingCount];

        try
        {
            for (int i = 0; i < desiredCount; i++)
            {
                desiredToExistingIndex[i] = existingById.TryGetValue(entries[i].Id, out var existingCard)
                    ? existingCard.SlotIndex
                    : -1;
            }

            int changes;
            unsafe
            {
                fixed (int* desiredPtr = desiredToExistingIndex)
                fixed (byte* maskPtr = existingSurvivorMask)
                {
                    var req = new M08Native.VnClipboardTrayReq
                    {
                        Op = 0,
                        DesiredCount = desiredCount,
                        ExistingCount = existingCount,
                        DesiredToExistingPtr = desiredCount == 0 ? null : desiredPtr,
                        OutSurvivorMaskPtr = existingCount == 0 ? null : maskPtr,
                    };
                    changes = M08Native.EvalTray(ref req).ChangesOrBucket;
                }
            }

            if (_arrivingCards.Count > 0)
            {
                _arrivingCards.RemoveWhere(id => !ContainsEntryId(entries, id));
            }

            if (changes > 32)
            {
                ReplaceAllPreparedCards(entries, masking, desiredToExistingIndex, existingSurvivorMask, existingCount, presentations);
                return;
            }

            for (int i = existingCount - 1; i >= 0; i--)
            {
                if (existingSurvivorMask[i] == 0)
                {
                    ReleaseRemovedCard(_cards[i]);
                    _cards.RemoveAt(i);
                }
            }

            for (int index = 0; index < desiredCount; index++)
            {
                var entry = entries[index];
                M08Postcard.CardPresentation? pres = presentations != null ? presentations[index] : null;
                if (!existingById.TryGetValue(entry.Id, out var card))
                {
                    var added = pres.HasValue
                        ? new ClipboardCardViewModel(entry, pres.Value)
                        : new ClipboardCardViewModel(entry, MaskFor(entry));
                    _cards.Insert(index, added);
                    continue;
                }
                int oldIndex = card.SlotIndex;
                if (oldIndex != index) _cards.Move(oldIndex, index);
                card.UpdatePreparedEntry(entry, MaskFor(entry), pres);
            }
        }
        finally
        {
            if (rentedIndices != null) ArrayPool<int>.Shared.Return(rentedIndices);
            if (rentedMask != null) ArrayPool<byte>.Shared.Return(rentedMask);
        }
    }

    private void ReplaceAllPreparedCards(
        IReadOnlyList<ClipboardEntry> entries,
        IReadOnlyDictionary<Guid, bool>? masking,
        ReadOnlySpan<int> desiredToExistingIndex,
        ReadOnlySpan<byte> existingSurvivorMask,
        int existingCount,
        IReadOnlyList<M08Postcard.CardPresentation>? presentations = null)
    {
        bool? MaskFor(ClipboardEntry entry) => masking != null && masking.TryGetValue(entry.Id, out bool masked) ? masked : null;

        ClipboardCardViewModel[] selected = CollectSurvivingSelectedCards(existingSurvivorMask, existingCount);
        var scroll = FindScrollViewer(Cards);
        double offset = scroll?.HorizontalOffset ?? 0;

        for (int i = 0; i < existingCount; i++)
        {
            if (existingSurvivorMask[i] == 0)
                ReleaseRemovedCard(_cards[i]);
        }

        int desiredCount = entries.Count;
        var replacement = new ClipboardCardViewModel[desiredCount];
        for (int i = 0; i < desiredCount; i++)
        {
            var entry = entries[i];
            M08Postcard.CardPresentation? pres = presentations != null ? presentations[i] : null;
            int oldIdx = desiredToExistingIndex[i];
            if (oldIdx >= 0 && oldIdx < existingCount)
            {
                var card = _cards[oldIdx];
                card.UpdatePreparedEntry(entry, MaskFor(entry), pres);
                replacement[i] = card;
            }
            else
            {
                replacement[i] = pres.HasValue
                    ? new ClipboardCardViewModel(entry, pres.Value)
                    : new ClipboardCardViewModel(entry, MaskFor(entry));
            }
        }

        _cards.ReplaceAll(replacement);
        Cards.ApplySelection(selected);
        scroll?.ScrollToHorizontalOffset(offset);
    }

    private ClipboardCardViewModel[] CollectSurvivingSelectedCards(ReadOnlySpan<byte> existingSurvivorMask, int existingCount)
    {
        int selectedCount = Cards.SelectedItems.Count;
        if (selectedCount == 0) return [];

        var survivingSelected = new List<ClipboardCardViewModel>(selectedCount);
        foreach (var obj in Cards.SelectedItems)
        {
            if (obj is ClipboardCardViewModel selCard &&
                selCard.SlotIndex >= 0 &&
                selCard.SlotIndex < existingCount &&
                existingSurvivorMask[selCard.SlotIndex] != 0)
            {
                survivingSelected.Add(selCard);
            }
        }
        return survivingSelected.Count == 0 ? [] : survivingSelected.ToArray();
    }

    private static bool ContainsEntryId(IReadOnlyList<ClipboardEntry> entries, Guid id)
    {
        for (int i = 0; i < entries.Count; i++)
        {
            if (entries[i].Id == id) return true;
        }
        return false;
    }

    internal void RebuildCategories()
    {
        SynchronizeLabels();
        foreach (var category in _categoryItems)
        {
            category.Count = _categoryCounts.GetValueOrDefault(category.Name);
            category.IsSelected = _category == category.Name;
            category.IsUnlocked = _controller?.Store.IsPersonalUnlocked == true;
        }
        CategoryPanel_LayoutUpdated(this, EventArgs.Empty);
    }
    private void Category_Click(object sender, RoutedEventArgs e)
    { if (sender is Button { DataContext: ClipboardCategoryViewModel category }) SelectCategory(category.Name); }
    private string CategoryLabel(string name)
    {
        if (ClipboardLabel.IsCustomId(name)) return _controller != null ? FindCustomLabelName(_controller.Store.GetLabels(), name) : name;
        string key = "clipboard.category." + name.ToLowerInvariant();
        return Loc.Get(key);
    }
    private const int MaxCachedBrushes = 256;
    private static readonly ConcurrentDictionary<string, Brush> CachedBrushes = new(StringComparer.Ordinal);
    private static Brush Brush(string value)
    {
        if (CachedBrushes.TryGetValue(value, out var existing)) return existing;
        var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(value));
        brush.Freeze();
        if (CachedBrushes.Count < MaxCachedBrushes) CachedBrushes.TryAdd(value, brush);
        return brush;
    }
    internal void SelectCategory(string category)
    {
        _pendingSelectAll = null;
        if (category != "Personal")
        {
            CancelPendingPersonalDrop();
            _moveToPersonal = null;
        }
        if (_category != category)
        {
            ResolveDeleteConfirmation(false);
            CloseLabelEditor();
        }
        if (_category == category) return;
        bool leavingPersonal = _category == "Personal";
        bool personalTransition = leavingPersonal || category == "Personal";
        CancelCardPositionAnimation();
        EndSelection();
        CloseAllOpenMenus();
        Cards.SelectedItems.Clear();
        _selection.Reset();

        _category = category;
        _animateResults = true;
        if (personalTransition)
        {
            ++_refreshVersion;
            CancelSearch();
            Cards.BeginAnimation(OpacityProperty, null);
            Cards.Opacity = 0;
            Cards.Visibility = Visibility.Hidden;
            EmptyText.Visibility = Visibility.Collapsed;
            EmptyDropSilhouette.Visibility = Visibility.Collapsed;
            CancelThumbnailLoads();
            ReleaseAllCards();
            _arrivingCards.Clear();
        }
        CloseDetails();
        ClearPendingPin();
        PasscodeBox.Clear();
        // PersonalLocked fires synchronously. Set the destination category and
        // hide the old content before it runs so it cannot re-show the lock UI.
        if (leavingPersonal && _controller != null) _ = SafeAsync(_controller.LockPersonalAsync);
        UpdateCategoryLockState();
        RebuildCategories();
        QueueRefresh();
    }

    private void ReleaseRemovedCard(ClipboardCardViewModel card, bool removeSelection = true)
    {
        foreach (var pair in _thumbnailLoads.ToArray())
            if (ReferenceEquals(pair.Value.Card, card)) CancelThumbnailLoad(pair.Key);
        foreach (var pair in _completedContentLoads.ToArray())
            if (ReferenceEquals(pair.Value, card)) _completedContentLoads.Remove(pair.Key);
        foreach (var pair in _cardViewportStates.ToArray())
            if (ReferenceEquals(pair.Value.Card, card)) ForgetCardViewport(pair.Key);
        card.IsMenuOpen = false;
        ReleaseCardPreview(card);
        if (!removeSelection) return;
        _selection.Remove(card);
        if (ReferenceEquals(_pressedCard, card))
        {
            _pressedCard = null;
            _dragStart = null;
            _copyOnRelease = false;
        }
        MenuHistory.Forget(card);
        if (ReferenceEquals(_detailCard, card) || _groupEntryId == card.Entry.Id)
            CloseDetails();
    }

    private void ReleaseAllCards()
    {
        CancelThumbnailLoads();
        ReleaseCardPreviews();
        for (int i = 0; i < _cards.Count; i++)
        {
            var card = _cards[i];
            card.IsMenuOpen = false;
            MenuHistory.Forget(card);
            if (ReferenceEquals(_detailCard, card) || _groupEntryId == card.Entry.Id)
                CloseDetails();
        }
        _selection.Reset();
        _pressedCard = null;
        _dragStart = null;
        _copyOnRelease = false;
        _cards.Clear();
    }

    internal bool UpdateCategoryLockState()
    {
        bool locked = _category == "Personal" && _controller?.Store.IsPersonalUnlocked != true;
        if (locked) ShowTransientLayer(LockPanel);
        else
        {
            if (PasscodeBox.IsKeyboardFocusWithin) SearchBox.Focus();
            DismissTransientLayer(LockPanel);
        }
        if (!locked)
        {
            SetTrayDropBorderVisible(true);
            return false;
        }
        Cards.Visibility = Visibility.Collapsed;
        SetTrayDropBorderVisible(false);
        EmptyText.Visibility = Visibility.Collapsed;
        EmptyDropSilhouette.Visibility = Visibility.Collapsed;
        ReleaseAllCards();
        LockTitle.Text = Loc.Get(_controller?.Store.HasPersonalPasscode == true ? "clipboard.locked" : "clipboard.setPin");
        UpdatePinStep();
        ForgotPinButton.Visibility = _controller?.Store.HasPersonalPasscode == true ? Visibility.Visible : Visibility.Collapsed;
        return true;
    }
    private void HidePrivateContent()
    {
        _pendingSelectAll = null;
        _pendingMenuEntrances.Clear();
        _menuAnimationTargets.Clear();
        CancelThumbnailLoads(personalOnly: IsLoaded && IsVisible);
        ReleaseCardPreviews();
        ClearGroupChoices();
        GroupChoices.Visibility = Visibility.Collapsed;
        EndSelection();
        CancelPendingPersonalDrop();
        // Pending approvals can expose private file names and target a locked store.
        _approvals.Clear();
        ApprovalPanel.Visibility = Visibility.Collapsed;
        ResolveDeleteConfirmation(false, immediately: true);
        CloseLabelEditor(immediately: true);
        ClearStatus(immediately: true);
        _selection.Reset();
        CloseAllOpenMenus();
        foreach (var card in _cards) card.IsMenuOpen = false;
        ++_refreshVersion;
        CancelSearch();
        ClearPendingPin();
        _moveToPersonal = null;
        PasscodeBox.Clear();
        ResetPinDots();
        _pressedCard = null;
        _dragStart = null;
        _copyOnRelease = false;
        _detailCard = null;
        _detailLocalizationKey = null;
        CopyDetailButton.Visibility = Visibility.Collapsed;
        RevealDetailButton.Visibility = Visibility.Collapsed;
        DetailImage.Source = null;
        DetailImage.Visibility = Visibility.Collapsed;
        ResetPersonalButton.Visibility = Visibility.Collapsed;
        ResetConfirmationPanel.Visibility = Visibility.Collapsed;
        ResetConfirmationBox.Clear();
        DetailText.Clear();
        DetailPanel.Visibility = Visibility.Collapsed;
        for (int i = 0; i < _cards.Count; i++) { if (_cards[i].Entry.IsPersonal) _cards[i].Image = null; }
        if (_category == "Personal")
        {
            _queryDirty = true;
            ReleaseAllCards();
            Cards.Visibility = Visibility.Collapsed;
            ShowTransientLayer(LockPanel);
        }
        else
        {
            for (int i = _cards.Count - 1; i >= 0; i--) if (_cards[i].Entry.IsPersonal)
            {
                ReleaseRemovedCard(_cards[i]);
                _cards.RemoveAt(i);
            }
        }
    }

    internal void Unlock_Click(object sender, RoutedEventArgs e)
        => SafeAsync(UnlockPersonalAsync).SafeFireAndForget("CLIPBOARD-UI");

    private void ClearPendingPin()
    {
        _newPin?.Dispose();
        _newPin = null;
    }

    internal async Task UnlockPersonalAsync()
    {
        var controller = _controller;
        if (controller == null || !UnlockButton.IsEnabled || _disposed) return;
        using var pin = PasscodeBox.SecurePassword;
        PasscodeBox.Clear();
        if (!IsSixDigitPin(pin))
        {
            LockHint.Text = Loc.Get("clipboard.sixDigits");
            ShakeLockContent();
            PasscodeBox.Focus();
            return;
        }
        bool create = !controller.Store.HasPersonalPasscode;
        if (create && _newPin == null)
        {
            _newPin = pin.Copy();
            _newPin.MakeReadOnly();
            UpdatePinStep();
            return;
        }
        if (create && !SecureStringsEqual(_newPin!, pin))
        {
            LockHint.Text = Loc.Get("clipboard.confirmRetry");
            ShakeLockContent();
            PasscodeBox.Focus();
            return;
        }
        ClearPendingPin();
        UnlockButton.IsEnabled = false;
        int version = _refreshVersion;
        try
        {
            var result = await controller.Store.UnlockPersonalWithResultAsync(pin, create);
            if (!result.Succeeded)
            {
                if (_disposed || controller != _controller) return;
                LockHint.Text = result.Status == ClipboardUnlockStatus.RateLimited
                    ? Loc.Get("clipboard.pinRetryAfter", Math.Max(1, (int)Math.Ceiling((result.RetryAfterUtc - DateTime.UtcNow).TotalSeconds)))
                    : Loc.Get("clipboard.wrongPin");
                ShakeLockContent();
                PasscodeBox.Focus();
                return;
            }
            if (_disposed || !IsLoaded || !IsVisible || _category != "Personal" || version != _refreshVersion)
            {
                await controller.LockPersonalAsync();
                return;
            }
            if (_moveToPersonal is Guid id)
            {
                _moveToPersonal = null;
                await controller.Store.MovePersonalAsync(id, true);
            }
            if (_disposed || controller != _controller) return;
            await CompletePersonalDropAsync();
            RebuildCategories();
            await RefreshAsync();
        }
        catch (Exception ex) when (IsContentError(ex))
        {
            LockHint.Text = Loc.Get("clipboard.error");
        }
        finally
        {
            UnlockButton.IsEnabled = true;
        }
    }

    private static unsafe bool IsSixDigitPin(SecureString pin)
    {
        if (pin.Length != M08Native.PasscodeLength) return false;
        nint bstr = 0;
        try
        {
            bstr = Marshal.SecureStringToBSTR(pin);
            var span = new ReadOnlySpan<char>((void*)bstr, pin.Length);
            foreach (char ch in span)
            {
                if (!char.IsAsciiDigit(ch)) return false;
            }
            return true;
        }
        finally
        {
            if (bstr != 0) Marshal.ZeroFreeBSTR(bstr);
        }
    }

    private static unsafe bool SecureStringsEqual(SecureString left, SecureString right)
    {
        if (left.Length != right.Length) return false;
        nint leftPtr = 0;
        nint rightPtr = 0;
        try
        {
            leftPtr = Marshal.SecureStringToBSTR(left);
            rightPtr = Marshal.SecureStringToBSTR(right);
            var leftSpan = new ReadOnlySpan<char>((void*)leftPtr, left.Length);
            var rightSpan = new ReadOnlySpan<char>((void*)rightPtr, right.Length);
            return leftSpan.SequenceEqual(rightSpan);
        }
        finally
        {
            if (leftPtr != 0) Marshal.ZeroFreeBSTR(leftPtr);
            if (rightPtr != 0) Marshal.ZeroFreeBSTR(rightPtr);
        }
    }
    private void UpdatePinStep()
    {
        bool create = _controller?.Store.HasPersonalPasscode != true;
        string createStepKey = _newPin == null ? "clipboard.createStep" : "clipboard.confirmStep";
        LockHint.Text = Loc.Get(!create ? "clipboard.enterPin" : createStepKey);
        PinBackButton.Visibility = create && _newPin != null ? Visibility.Visible : Visibility.Collapsed;
    }
    internal void PinBack_Click(object sender, RoutedEventArgs e)
    {
        ClearPendingPin();
        PasscodeBox.Clear();
        UpdatePinStep();
        PasscodeBox.Focus();
    }

    private void Passcode_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key != Key.Enter) return;
        e.Handled = true;
        _ = SafeAsync(UnlockPersonalAsync);
    }

    private Border[]? _pinDots;
    private int _previousPinLength;

    private void PasscodeBox_PasswordChanged(object sender, RoutedEventArgs e)
    {
        UpdatePinDotsAnimation();
    }

    private void UpdatePinDotsAnimation(bool immediately = false)
    {
        _pinDots ??= [PinDot0, PinDot1, PinDot2, PinDot3, PinDot4, PinDot5];
        // Each SecurePassword read allocates a fresh copy; dispose it immediately.
        int currentLength;
        using (var secure = PasscodeBox.SecurePassword)
            currentLength = Math.Clamp(secure.Length, 0, _pinDots.Length);
        bool reduced = immediately || AnimationConfig.ReduceMotion;

        if (currentLength > _previousPinLength)
        {
            for (int i = _previousPinLength; i < currentLength; i++)
                AnimatePinDotIn(_pinDots[i], reduced);
        }
        else if (currentLength < _previousPinLength)
        {
            for (int i = currentLength; i < _previousPinLength; i++)
                AnimatePinDotOut(_pinDots[i], reduced);
        }
        _previousPinLength = currentLength;
        UpdatePinCaret();
    }

    private static void AnimatePinDotIn(Border dot, bool reduced)
    {
        if (dot.RenderTransform is not ScaleTransform st)
        {
            st = new ScaleTransform(0, 0);
            dot.RenderTransform = st;
        }

        if (reduced)
        {
            dot.BeginAnimation(UIElement.OpacityProperty, null);
            st.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            st.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            dot.Opacity = 1.0;
            st.ScaleX = 1.0;
            st.ScaleY = 1.0;
            return;
        }

        dot.Opacity = 1.0;
        var opacityAnim = new DoubleAnimation
        {
            From = 0.0,
            To = 1.0,
            Duration = TimeSpan.FromMilliseconds(160),
            EasingFunction = PinDotInCubicOutEase
        };
        dot.BeginAnimation(UIElement.OpacityProperty, opacityAnim);

        var scaleAnim = new DoubleAnimationUsingKeyFrames
        {
            KeyFrames =
            {
                new DiscreteDoubleKeyFrame(0.2, KeyTime.FromTimeSpan(TimeSpan.Zero)),
                new SplineDoubleKeyFrame(1.22, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(110)), new KeySpline(0.2, 0.8, 0.4, 1.0)),
                new SplineDoubleKeyFrame(1.0, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(190)), new KeySpline(0.4, 0.0, 0.2, 1.0))
            }
        };
        st.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
        st.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim);
    }

    private static readonly CubicEase PinDotInCubicOutEase = CreateFrozenPinCubicEase(EasingMode.EaseOut);
    private static readonly CubicEase PinDotOutCubicInEase = CreateFrozenPinCubicEase(EasingMode.EaseIn);

    private static CubicEase CreateFrozenPinCubicEase(EasingMode mode)
    {
        var ease = new CubicEase { EasingMode = mode };
        ease.Freeze();
        return ease;
    }

    private static void AnimatePinDotOut(Border dot, bool reduced)
    {
        if (dot.RenderTransform is not ScaleTransform st)
        {
            st = new ScaleTransform(1, 1);
            dot.RenderTransform = st;
        }

        if (reduced)
        {
            dot.BeginAnimation(UIElement.OpacityProperty, null);
            st.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            st.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            dot.Opacity = 0.0;
            st.ScaleX = 0.0;
            st.ScaleY = 0.0;
            return;
        }

        dot.Opacity = 0.0;
        var opacityAnim = new DoubleAnimation
        {
            To = 0.0,
            Duration = TimeSpan.FromMilliseconds(140),
            EasingFunction = PinDotOutCubicInEase
        };
        dot.BeginAnimation(UIElement.OpacityProperty, opacityAnim);

        var scaleAnim = new DoubleAnimation
        {
            To = 0.15,
            Duration = TimeSpan.FromMilliseconds(140),
            EasingFunction = PinDotOutCubicInEase
        };
        st.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
        st.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim);
    }

    private void ResetPinDots()
    {
        _pinDots ??= [PinDot0, PinDot1, PinDot2, PinDot3, PinDot4, PinDot5];
        _previousPinLength = 0;
        foreach (var dot in _pinDots)
        {
            dot.BeginAnimation(UIElement.OpacityProperty, null);
            if (dot.RenderTransform is ScaleTransform st)
            {
                st.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                st.BeginAnimation(ScaleTransform.ScaleYProperty, null);
                st.ScaleX = 0;
                st.ScaleY = 0;
            }
            dot.Opacity = 0;
        }
    }

    private void Card_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (sender is not Border border || e.NewSize.Width <= 0 || e.NewSize.Height <= 0) return;
        if (border.DataContext is ClipboardCardViewModel { Entry.Kind: ClipboardKind.Image })
            QueueCardContentRefresh();
        var bounds = new Rect(e.NewSize);
        if (border.Clip is RectangleGeometry existing && existing.Rect == bounds) return;
        var clip = new RectangleGeometry(bounds, 12, 12);
        clip.Freeze();
        border.Clip = clip;
    }
    private void Card_Down(object sender, MouseButtonEventArgs e)
    {
        if (IsCardAction(e.OriginalSource as DependencyObject)) return;
        if (sender is not FrameworkElement { DataContext: ClipboardCardViewModel card }) return;
        AnimateCardPress((FrameworkElement)sender, true);
        _copyOnRelease = e.ClickCount == 1 && Keyboard.Modifiers == ModifierKeys.None && Cards.SelectedItems.Count <= 1;
        _pressedCard = card;
        _dragStart = e.GetPosition(this);
        SelectCard(card);
        e.Handled = true;
    }
    private void Card_Up(object sender, MouseButtonEventArgs e)
    {
        if (IsCardAction(e.OriginalSource as DependencyObject)) return;
        if (sender is FrameworkElement element) AnimateCardPress(element, false);
        if (_dragStart == null || sender is not FrameworkElement { DataContext: ClipboardCardViewModel card } || card != _pressedCard) return;
        _dragStart = null;
        _pressedCard = null;
        e.Handled = true;
        bool copy = _copyOnRelease;
        _copyOnRelease = false;
        if (copy && Keyboard.Modifiers == ModifierKeys.None && !_selection.Modified)
            SafeAsync(() => CopyAsync(card)).SafeFireAndForget("CLIPBOARD-UI");
    }
    private void DustOverlay_DissolveRequested(object sender, RoutedEventArgs e)
    {
        if (_controller == null || sender is not FrameworkElement { DataContext: ClipboardCardViewModel card }) return;
        SafeAsync(() => card.RevealAsync(_controller.Store)).SafeFireAndForget("CLIPBOARD-UI");
    }
    private bool _copyOnRelease;
    private void Card_Move(object sender, MouseEventArgs e)
    {
        if (e.LeftButton != MouseButtonState.Pressed || _dragStart is not Point start || _pressedCard == null || _controller == null || sender is not FrameworkElement element) return;
        var current = e.GetPosition(this);
        if (Math.Abs(current.X - start.X) < SystemParameters.MinimumHorizontalDragDistance && Math.Abs(current.Y - start.Y) < SystemParameters.MinimumVerticalDragDistance) return;

        _dragStart = null;
        _pressedCard = null;
        _copyOnRelease = false;
        AnimateCardPress(element, false);
        SafeAsync(() => _controller.DragManyAsync(element, ExtractEntries(SelectedCards()))).SafeFireAndForget("CLIPBOARD-UI");
    }
    private async Task CopyAsync(ClipboardCardViewModel card)
    {
        if (_controller == null) return;
        try
        {
            await _controller.CopyAsync(card.Entry);
            int copyVersion = card.NextCopyVersion();
            card.IsCopied = true;
            await Task.Delay(1600, _contentLifetime.Token);
            if (card.IsCopyVersionCurrent(copyVersion))
                card.IsCopied = false;
        }
        catch (Exception ex) when (IsContentError(ex) || ex is System.Runtime.InteropServices.ExternalException)
        { StatusChanged(Loc.Get("clipboard.error")); }
    }
    internal ClipboardMenuHistory MenuHistory { get; } = new();

    private static FrameworkElement? FindCardVisual(DependencyObject? element)
    {
        while (element != null)
        {
            if (element is Border { DataContext: ClipboardCardViewModel } border && Math.Abs(border.Width - 210) < 1)
                return border;
            element = VisualTreeHelper.GetParent(element);
        }
        return null;
    }

    private static ContextMenu PrepareCardMenu(FrameworkElement card, Button button)
    {
        var menu = card.ContextMenu ?? button.ContextMenu ?? new ContextMenu();
        card.ContextMenu = menu;
        menu.Placement = System.Windows.Controls.Primitives.PlacementMode.Custom;
        menu.CustomPopupPlacementCallback = PlaceCardMenu;
        menu.PlacementTarget = card;
        return menu;
    }

    private void OpenCardMenu(FrameworkElement card, ContextMenu menu, Button trigger)
    {
        if (_labelEditorOpen) CloseLabelEditor(immediately: true);
        CloseAllOpenMenus(except: menu);
        // Keep trigger menu open.
        _menuAnimationTargets[menu] = trigger;
        // Hold the actions before the popup transfers focus/mouse capture.
        if (card.DataContext is ClipboardCardViewModel cardVm) cardVm.IsMenuOpen = true;
        PopulateCardMenu(card);
        menu.IsOpen = true;
    }

    private void MoreActions_PointerDown(object sender, MouseButtonEventArgs e)
    {
        _dragStart = null;
        _pressedCard = null;
        _copyOnRelease = false;
        // Let Button receive the press so mouse and touch can raise Click.
    }

    private void MoreActions_Click(object sender, RoutedEventArgs e)
    {
        if (e.RoutedEvent != null) e.Handled = true;
        _dragStart = null;
        _pressedCard = null;
        _copyOnRelease = false;
        if (_disposed || _trayLeaving || _controller?.IsDragging == true || _selectionStart != null) return;
        if (sender is not Button button) return;
        var card = FindCardVisual(button) ?? (FrameworkElement)button;

        var menu = PrepareCardMenu(card, button);
        menu.StaysOpen = false;

        if (menu.IsOpen || _openMenus.Contains(menu))
        {
            menu.IsOpen = false;
            MenuHistory.Closed(menu, card, card.DataContext);
            if (card.DataContext is ClipboardCardViewModel cardVm) cardVm.IsMenuOpen = false;
            return;
        }

        if (MenuHistory.ConsumeRecentClose(menu, card, button)) return;

        OpenCardMenu(card, menu, button);
    }

    private static System.Windows.Controls.Primitives.CustomPopupPlacement[] PlaceCardMenu(Size popupSize, Size targetSize, Point offset)
    {
        double xRight = targetSize.Width > 100 ? targetSize.Width + 6 : targetSize.Width + 14;
        double xLeft = -popupSize.Width - 6;
        double yTop = targetSize.Width > 100 ? 0 : -6;
        return
        [
            new(new Point(xRight, yTop), System.Windows.Controls.Primitives.PopupPrimaryAxis.Horizontal),
            new(new Point(xLeft, yTop), System.Windows.Controls.Primitives.PopupPrimaryAxis.Horizontal),
            new(new Point(targetSize.Width - popupSize.Width, yTop), System.Windows.Controls.Primitives.PopupPrimaryAxis.Vertical)
        ];
    }

    private void Card_ContextMenu(object sender, ContextMenuEventArgs e)
    {
        if (sender is FrameworkElement element)
        {
            var menu = element.ContextMenu ??= new ContextMenu();
            menu.Placement = System.Windows.Controls.Primitives.PlacementMode.Custom;
            menu.CustomPopupPlacementCallback = PlaceCardMenu;
            menu.PlacementTarget = element;
        }
        PopulateCardMenu(sender);
    }
    private void PopulateCardMenu(object sender)
    {
        if (sender is not FrameworkElement { DataContext: ClipboardCardViewModel card, ContextMenu: { } menu } || _controller == null) return;
        if (menu.Parent is System.Windows.Controls.Primitives.Popup popup)
            popup.PopupAnimation = System.Windows.Controls.Primitives.PopupAnimation.None;
        _menuInteractionUntil = Environment.TickCount64 + 350;
        MenuHistory.Opened(menu, menu.PlacementTarget as FrameworkElement ?? sender as FrameworkElement, card);
        menu.Opened -= MenuOpened;
        menu.Closed -= MenuClosed;
        menu.Opened += MenuOpened;
        menu.Closed += MenuClosed;
        menu.Items.Clear();
        if (!Cards.SelectedItems.Contains(card))
        {
            Cards.SelectedItems.Clear();
            Cards.SelectedItems.Add(card);
        }
        var selection = SelectedCards();
        if (selection.Length > 1)
        {
            AddMenu(menu, "clipboard.copy", CopySelectionAsync);
            AddMenu(menu, "clipboard.pin", () => _controller.Store.UpdateManyAsync(ExtractEntryIds(selection), pinned: true));
            menu.Items.Add(new Separator());
            AddMenu(menu, "clipboard.archive", () => _controller.Store.UpdateManyAsync(ExtractEntryIds(selection), archived: true));
            AddMenu(menu, "clipboard.delete", () => ConfirmDeleteAsync(selection));
            return;
        }

        // Section 1: Quick Actions
        AddMenu(menu, "clipboard.copy", () => CopyAsync(card));
        AddMenu(menu, card.Entry.IsPinned ? "clipboard.unpin" : "clipboard.pin", () => _controller.Store.UpdateAsync(card.Entry.Id, pinned: !card.Entry.IsPinned));
        AddMenu(menu, "clipboard.details", () => ShowDetailsAsync(card));
        if (card.IsMasked)
            AddMenu(menu, card.IsRevealed ? "clipboard.hidePassword" : "clipboard.revealPassword", async () =>
            {
                if (card.IsRevealed) card.Hide();
                else await card.RevealAsync(_controller.Store);
                if (ReferenceEquals(_detailCard, card)) await ShowDetailsAsync(card);
            });

        menu.Items.Add(new Separator());

        // Section 2: Organization & Categories
        var groups = new MenuItem
        {
            Header = Loc.Get("clipboard.groups"),
            Icon = new TrayIcon { Kind = TrayIconKind.Shopping, Width = 14, Height = 14 }
        };
        foreach (var label in _controller.Store.GetLabels())
        {
            string group = label.Id;
            var groupKind = Enum.TryParse<TrayIconKind>(group, out var parsedKind) ? parsedKind : TrayIconKind.Files;
            var item = new MenuItem
            {
                Header = CategoryLabel(group),
                Tag = group,
                IsCheckable = true,
                IsChecked = ContainsGroup(card.Entry.Groups, group),
                Icon = new TrayIcon { Kind = groupKind, Width = 13, Height = 13 }
            };
            item.Click += async (_, _) => await SafeAsync(() => _controller.Store.UpdateAsync(card.Entry.Id,
                groups: GetCheckedGroupTags(groups.Items)));
            groups.Items.Add(item);
        }
        menu.Items.Add(groups);
        AddMenu(menu, card.Entry.IsPersonal ? "clipboard.moveOut" : "clipboard.movePersonal", async () =>
        {
            if (!_controller.Store.IsPersonalUnlocked)
            {
                SelectCategory("Personal");
                _moveToPersonal = card.Entry.Id;
                return;
            }
            await _controller.Store.MovePersonalAsync(card.Entry.Id, !card.Entry.IsPersonal);
        });
        AddMenu(menu, card.Entry.IsArchived ? "clipboard.unarchive" : "clipboard.archive", () => _controller.Store.UpdateAsync(card.Entry.Id, archived: !card.Entry.IsArchived));

        menu.Items.Add(new Separator());

        // Section 3: Destructive
        AddMenu(menu, "clipboard.delete", () => ConfirmDeleteAsync([card]));
    }
    private void MenuOpened(object sender, RoutedEventArgs e)
    {
        var menu = (ContextMenu)sender;
        if ((menu.PlacementTarget as FrameworkElement)?.DataContext is ClipboardCardViewModel cardVm)
            cardVm.IsMenuOpen = true;
        else if (MenuHistory.OpenCard is ClipboardCardViewModel lastCard)
            lastCard.IsMenuOpen = true;
        bool fresh = _openMenus.Add(menu);
        menu.ApplyTemplate();
        if (menu.Template.FindName("MenuSurface", menu) is FrameworkElement surface)
            QueueMenuEntrance(surface, _menuAnimationTargets.GetValueOrDefault(menu) ?? menu.PlacementTarget as FrameworkElement,
                () => menu.IsOpen, fresh);
        if (menu.Parent is System.Windows.Controls.Primitives.Popup popup)
            ConfigureMenuDismissal(popup);
        EnsureMenuTopmost(menu);
    }
    private void EnsureMenuTopmost(FrameworkElement element)
    {
        void SetTopmost()
        {
            if (_disposed || !element.IsVisible) return;
            if (PresentationSource.FromVisual(element) is HwndSource source && source.Handle != IntPtr.Zero)
            {
                Win32Interop.SetWindowPos(source.Handle, Win32Interop.HWND_TOPMOST, 0, 0, 0, 0,
                    Win32Interop.SWP_NOMOVE | Win32Interop.SWP_NOSIZE | Win32Interop.SWP_NOACTIVATE |
                    Win32Interop.SWP_NOOWNERZORDER | Win32Interop.SWP_SHOWWINDOW);
            }
        }
        SetTopmost();
        Dispatcher.BeginInvoke(new Action(SetTopmost), DispatcherPriority.Loaded);
    }
    private void MenuClosed(object sender, RoutedEventArgs e)
    {
        var menu = (ContextMenu)sender;
        menu.StaysOpen = false;
        var target = menu.PlacementTarget as FrameworkElement;
        var card = target?.DataContext as ClipboardCardViewModel;
        // A previous popup can finish its native fade after hover opens another
        // card's menu. Only clear state belonging to the popup that actually closed.
        if (ReferenceEquals(MenuHistory.OpenMenu, menu))
        {
            target ??= MenuHistory.OpenTarget;
            card ??= MenuHistory.OpenCard as ClipboardCardViewModel;
        }
        if (ReferenceEquals(MenuHistory.ClosedMenu, menu))
        {
            target ??= MenuHistory.ClosedTarget as FrameworkElement;
            card ??= MenuHistory.ClosedCard as ClipboardCardViewModel;
        }
        if (card != null) card.IsMenuOpen = false;
        if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface) CancelMenuEntrance(surface);
        _menuAnimationTargets.Remove(menu);
        if (menu.Parent is System.Windows.Controls.Primitives.Popup popup)
            popup.PopupAnimation = System.Windows.Controls.Primitives.PopupAnimation.None;
        _openMenus.Remove(menu);
        menu.Items.Clear();
        _menuInteractionUntil = Environment.TickCount64 + 250;
        MenuHistory.Closed(menu, target as FrameworkElement, card);
    }

    private ClipboardCardViewModel? _detailCard;
    private string? _detailLocalizationKey;
    private async Task ShowDetailsAsync(ClipboardCardViewModel card)
    {
        if (_controller == null) return;
        int version = _refreshVersion;
        int detailVersion = ++_detailDismissVersion;
        var content = card.Entry.Kind == ClipboardKind.Image ? null : await _controller.Store.GetContentAsync(card.Entry.Id);
        if (_disposed || !IsVisible || version != _refreshVersion || detailVersion != _detailDismissVersion || card.Entry.IsPersonal && !_controller.Store.IsPersonalUnlocked) return;
        CloseDetails();
        detailVersion = _detailDismissVersion;
        DetailTextScroll.Visibility = Visibility.Visible;
        bool isSensitive = card.Entry.IsSensitive;
        if (isSensitive && !card.IsMasked) card.UpdatePreparedEntry(card.Entry, true);
        string text;
        if (isSensitive && !card.IsRevealed)
            text = M08Native.SensitiveMask;
        else if (content == null)
            text = "";
        else
            text = content.Text.Length != 0 ? content.Text : FormatContentFileNames(content.Files);
        const int detailPreviewLimit = 16_000;
        DetailText.Text = text.Length > detailPreviewLimit ? text[..detailPreviewLimit] + "\n…" : text;
        if (card.Entry.Kind == ClipboardKind.Image)
        {
            byte[]? bytes = await _controller.Store.GetImageAsync(card.Entry.Id, _contentLifetime.Token);
            try
            {
                if (bytes == null) return;
                var image = await Task.Run(() =>
                {
                    using var stream = new ReleasingImageStream(bytes, bytes.Length);
                    var bitmap = new BitmapImage();
                    bitmap.BeginInit();
                    bitmap.CacheOption = BitmapCacheOption.OnLoad;
                    bitmap.DecodePixelWidth = 1200;
                    bitmap.StreamSource = stream;
                    bitmap.EndInit();
                    bitmap.Freeze();
                    return bitmap;
                }, _contentLifetime.Token);
                if (_disposed || !IsVisible || version != _refreshVersion || detailVersion != _detailDismissVersion || card.Entry.IsPersonal && !_controller.Store.IsPersonalUnlocked) return;
                DetailImage.Source = image;
                DetailImage.Visibility = Visibility.Visible;
                DetailTextScroll.Visibility = Visibility.Collapsed;
            }
            catch (Exception ex) when (IsContentError(ex))
            {
                if (_disposed || !IsVisible || version != _refreshVersion || detailVersion != _detailDismissVersion || card.Entry.IsPersonal && !_controller.Store.IsPersonalUnlocked) return;
                DetailImage.Source = null;
                DetailImage.Visibility = Visibility.Collapsed;
                DetailTextScroll.Visibility = Visibility.Visible;
                DetailText.Text = Loc.Get("clipboard.readError");
            }
            finally { if (bytes != null && card.Entry.IsPersonal) System.Security.Cryptography.CryptographicOperations.ZeroMemory(bytes); }
        }
        _detailCard = card;
        RevealDetailButton.Visibility = isSensitive ? Visibility.Visible : Visibility.Collapsed;
        RevealDetailButton.Content = card.RevealLabel;
        CopyDetailButton.Visibility = Visibility.Visible;
        DetailPanel.Visibility = Visibility.Visible;
    }
    private void AddMenu(ItemsControl menu, string key, Func<Task> action)
    {
        TrayIconKind icon = key.Split('.')[^1] switch
        {
            "copy" => TrayIconKind.Copy,
            "pin" or "unpin" => TrayIconKind.Pin,
            "archive" or "unarchive" => TrayIconKind.Archive,
            "movePersonal" or "moveOut" => TrayIconKind.Lock,
            "details" => TrayIconKind.Info,
            "delete" => TrayIconKind.Delete,
            _ => TrayIconKind.Files
        };
        var item = new MenuItem
        {
            Header = Loc.Get(key),
            InputGestureText = key switch { "clipboard.copy" => "Ctrl+C", "clipboard.delete" => "Del", _ => "" },
            Icon = new TrayIcon { Kind = icon, Width = 14, Height = 14 }
        };
        if (key == "clipboard.delete")
        {
            item.Tag = "danger";
        }
        item.Click += async (_, _) =>
        {
            _menuInteractionUntil = Environment.TickCount64 + 350;
            await SafeAsync(action);
        };
        menu.Items.Add(item);
    }
    internal async Task SafeAsync(Func<Task> action)
    {
        try { await action(); }
        catch (OperationCanceledException) { /* Intentionally ignored. */ }
        catch (Exception ex)
        {
            RuntimeLog.Error("CLIPBOARD", ex.GetType().Name);
            StatusChanged(Loc.Get("clipboard.error"));
        }
    }

    private static bool IsContentError(Exception exception) => exception is IOException or InvalidOperationException
        or KeyNotFoundException or UnauthorizedAccessException or NotSupportedException
        or FileFormatException or System.Security.Cryptography.CryptographicException or System.Text.Json.JsonException;

    private void RequestApproval(ClipboardCapture capture, long size)
    {
        if (_disposed) return;
        if (!HasPendingPayloadRoom(CapturePayloadBytes(capture))) return;
        _approvals.Enqueue((capture, size));
        ShowApproval();
    }

    private bool HasPendingPayloadRoom(long bytes)
    {
        if (_approvals.Count + _pendingBrowserDrops.Count < MaxPendingApprovals &&
            bytes + _approvals.Sum(p => CapturePayloadBytes(p.Capture)) + _pendingBrowserDrops.Sum(DropPayloadBytes) <= MaxApprovalPayloadBytes)
            return true;
        StatusChanged(Loc.Get("clipboard.approvalQueueFull"));
        return false;
    }

    private static long CapturePayloadBytes(ClipboardCapture capture)
    {
        long chars = (long)capture.Text.Length + capture.Html.Length + capture.Rtf.Length +
            capture.SourceApp.Length + capture.SourceExecutable.Length + (capture.TargetCategory?.Length ?? 0) +
            (capture.ImagePixelFingerprint?.Length ?? 0);
        foreach (string path in capture.FilePaths) chars += path.Length;
        return (capture.ImagePng?.LongLength ?? 0) + chars * sizeof(char) + (long)capture.FilePaths.Length * IntPtr.Size;
    }
    private void ShowApproval()
    {
        ApprovalPanel.Visibility = _approvals.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
        if (_approvals.TryPeek(out var pending))
        {
            var files = pending.Capture.FilePaths;
            string names = files.Length switch
            {
                0 => "Item",
                1 => Path.GetFileName(files[0]),
                <= 3 => JoinFileNames(files, files.Length),
                _ => $"{JoinFileNames(files, 2)} +{files.Length - 2}"
            };
            ApprovalText.Text = string.Format(Loc.GetCulture(), Loc.Get("clipboard.largeFile"), pending.Size / (1024d * 1024), names);
        }
    }
    private int _importProgressVersion;

    private void OnImportProgress(double progress)
    {
        if (_disposed) return;
        Dispatcher.InvokeAsync(() => SafeAsync(async () =>
        {
            if (_disposed) return;
            int version = ++_importProgressVersion;
            if (progress > 0 && progress < 1.0)
            {
                ImportProgressBar.Value = progress * 100;
                if (ImportProgressBar.Visibility != Visibility.Visible || ImportProgressBar.Opacity < 0.99)
                {
                    ImportProgressBar.Visibility = Visibility.Visible;
                    AnimateLayer(ImportProgressBar, true, 0);
                }
            }
            else
            {
                ImportProgressBar.Value = 100;
                AnimateLayer(ImportProgressBar, false, 0);
                await Task.Delay(250, _contentLifetime.Token);
                if (!_disposed && version == _importProgressVersion)
                {
                    ImportProgressBar.Visibility = Visibility.Collapsed;
                }
            }
        }));
    }
    private void Approve_Click(object sender, RoutedEventArgs e)
    {
        if (_controller == null || !_approvals.TryDequeue(out var pending)) return;
        ApprovePendingCaptureAsync(_controller, pending.Capture).SafeFireAndForget("CLIPBOARD-UI");
    }

    private async Task ApprovePendingCaptureAsync(ClipboardHistoryController controller, ClipboardCapture capture)
    {
        ApproveButton.IsEnabled = false;
        try { await SafeAsync(() => controller.ImportAsync(capture, true)); }
        finally
        {
            ApproveButton.IsEnabled = true;
            ShowApproval();
        }
    }
    private void Skip_Click(object sender, RoutedEventArgs e) => SkipApproval();
    private void SkipApproval()
    {
        _approvals.TryDequeue(out _);
        ShowApproval();
    }
    internal void CloseDetail_Click(object sender, RoutedEventArgs e) => SafeAsync(DismissDetailsAsync).SafeFireAndForget("CLIPBOARD-UI");
    private void RevealDetail_Click(object sender, RoutedEventArgs e)
    {
        if (_detailCard is not { } card || _controller == null) return;
        int version = _detailDismissVersion;
        RevealDetailAsync(card, _controller, version).SafeFireAndForget("CLIPBOARD-UI");
    }

    private Task RevealDetailAsync(ClipboardCardViewModel card, ClipboardHistoryController controller, int version) => SafeAsync(async () =>
    {
        if (card.IsRevealed)
        {
            card.Hide();
            DetailText.Text = M08Native.SensitiveMask;
            RevealDetailButton.Content = card.RevealLabel;
            return;
        }
        await card.RevealAsync(controller.Store);
        if (version == _detailDismissVersion && ReferenceEquals(_detailCard, card) && card.IsRevealed)
            await ShowDetailsAsync(card);
    });

    private void CopyDetail_Click(object sender, RoutedEventArgs e)
    {
        if (_detailCard is not { } card) return;
        CopyDetailAsync(card).SafeFireAndForget("CLIPBOARD-UI");
    }

    private async Task CopyDetailAsync(ClipboardCardViewModel card)
    {
        CopyDetailButton.IsEnabled = false;
        try { await SafeAsync(() => CopyAsync(card)); }
        finally { if (!_disposed) CopyDetailButton.IsEnabled = true; }
    }

    private int _detailDismissVersion;
    private async Task DismissDetailsAsync()
    {
        int version = ++_detailDismissVersion;
        AnimateLayer(DetailPanel, false, 0);
        if (!AnimationConfig.ReduceMotion) await Task.Delay(MotionStandard, _contentLifetime.Token);
        if (version == _detailDismissVersion && !_disposed) CloseDetails();
    }

    internal void CloseDetails()
    {
        ++_detailDismissVersion;
        _detailCard = null;
        _detailLocalizationKey = null;
        CopyDetailButton.Visibility = Visibility.Collapsed;
        RevealDetailButton.Visibility = Visibility.Collapsed;
        bool refreshGroups = _groupEntryId != null;
        GroupChoices.Visibility = Visibility.Collapsed;
        ClearGroupChoices();
        DetailPanel.Visibility = Visibility.Collapsed;
        ResetPersonalButton.Visibility = Visibility.Collapsed;
        ResetConfirmationPanel.Visibility = Visibility.Collapsed;
        ResetConfirmationBox.Clear();
        DetailImage.Source = null;
        DetailImage.Visibility = Visibility.Collapsed;
        DetailTextScroll.Visibility = Visibility.Visible;
        DetailText.Clear();
        if (refreshGroups && _queryDirty && !_disposed) QueueRefresh();
    }
    internal void ForgotPin_Click(object sender, RoutedEventArgs e)
    {
        CloseDetails();
        _detailLocalizationKey = "clipboard.resetConfirm";
        DetailText.Text = Loc.Get(_detailLocalizationKey);
        ResetPersonalButton.Visibility = Visibility.Visible;
        ResetConfirmationPanel.Visibility = Visibility.Visible;
        DetailPanel.Visibility = Visibility.Visible;
        ResetConfirmationBox.Focus();
    }
    private void ResetConfirmation_Changed(object sender, TextChangedEventArgs e)
    { if (ResetPersonalButton != null) ResetPersonalButton.IsEnabled = IsResetConfirmed(); }
    private bool IsResetConfirmed() => ResetConfirmationBox.Text.Trim() == "DELETE";

    internal void ResetPersonal_Click(object sender, RoutedEventArgs e)
        => SafeAsync(ResetPersonalAsync).SafeFireAndForget("CLIPBOARD-UI");
    private async Task ResetPersonalAsync()
    {
        if (_controller == null || ResetConfirmationPanel.Visibility != Visibility.Visible || !IsResetConfirmed()) return;
        ResetPersonalButton.IsEnabled = false;
        try
        {
            HidePrivateContent();
            await _controller.Store.ResetPersonalAsync();
            HidePrivateContent();
            ResetPersonalButton.Visibility = Visibility.Collapsed;
            ResetConfirmationPanel.Visibility = Visibility.Collapsed;
            ResetConfirmationBox.Clear();
            RebuildCategories();
            await RefreshAsync();
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        { StatusChanged(Loc.Get("clipboard.error")); }
        finally { ResetPersonalButton.IsEnabled = IsResetConfirmed(); }
    }
    private void Pause_Click(object sender, RoutedEventArgs e)
    {
        if (_controller == null) return;
        _controller.IsPaused = !_controller.IsPaused;
        PauseGlyph.Kind = _controller.IsPaused ? TrayIconKind.Resume : TrayIconKind.Pause;
        AnimateLayer(PauseGlyph, true, 0, true);
        if (_controller.IsPaused) PauseGlyph.SetResourceReference(TrayIcon.ForegroundProperty, "AccentBrushStrong");
        else PauseGlyph.Foreground = Brush("#BFFFFFFF");
        UpdatePauseLabel();
    }
    private void UpdatePauseLabel()
    {
        string label = Loc.Get(_controller?.IsPaused == true ? "clipboard.resume" : "clipboard.pause");
        System.Windows.Automation.AutomationProperties.SetName(PauseButton, label);
    }
    internal void Keyboard_Click(object sender, RoutedEventArgs e) => ShowInfo("clipboard.shortcuts");
    internal void Info_Click(object sender, RoutedEventArgs e) => ShowInfo("clipboard.info");
    internal void ShowInfo(string key)
    {
        CloseDetails();
        _detailLocalizationKey = key;
        DetailText.Text = Loc.Get(key);
        DetailPanel.Visibility = Visibility.Visible;
    }
    private static ScrollViewer? FindScrollViewer(DependencyObject parent)
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is ScrollViewer scroll) return scroll;
            if (FindScrollViewer(child) is { } nested) return nested;
        }
        return null;
    }
    private void Cards_KeyDown(object sender, KeyEventArgs e)
    {
        if (_controller == null) return;
        if (e.Key == Key.A && Keyboard.Modifiers == ModifierKeys.Control) { e.Handled = SelectAllTrayItems(e.OriginalSource as DependencyObject); }
        else if (e.Key == Key.Enter || e.Key == Key.C && Keyboard.Modifiers == ModifierKeys.Control)
        {
            e.Handled = true;
            SafeAsync(CopySelectionAsync).SafeFireAndForget("CLIPBOARD-UI");
        }
        else if (e.Key == Key.Delete)
        {
            e.Handled = true;
            var selected = SelectedCards();
            SafeAsync(() => ConfirmDeleteAsync(selected)).SafeFireAndForget("CLIPBOARD-UI");
        }
    }
    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        CancelCacheRelease();
        _cacheReleaseTimer?.Dispose();
        _cacheReleaseTimer = null;
        Unloaded -= Tray_Unloaded;
        StopEntranceWork();
        _entranceWorkTimer?.Dispose();
        try { _contentLifetime.Cancel(); }
        catch (ObjectDisposedException) { /* Intentionally ignored. */ }
        _contentLifetime.Dispose();
        _statusTimer.Stop();
        _statusTimer.Tick -= StatusTimer_Tick;
        _statusTimer.Dispose();
        _ageTimer.Stop();
        _ageTimer.Tick -= AgeTimer_Tick;
        _ageTimer.Dispose();
        ClearSelectionContainers();
        StopCategoryScrolling();
        StopViewportMotions();
        CancelPendingPersonalDrop();
        _categoryDropTimer.Dispose();
        CancelThumbnailLoads();
        CancelCardPositionAnimation();
        _realizedCardElements.Clear();
        _completedContentLoads.Clear();
        _arrivingCards.Clear();
        _searchTimer.Stop();
        _searchTimer.Dispose();
        CancelSearch();
        DetachController();
        HidePrivateContent();
        ReleaseAllCards();
        CloseAllOpenMenus();
        _openMenus.Clear();
        TrayDropBorder?.BeginAnimation(System.Windows.Shapes.Shape.StrokeDashOffsetProperty, null);
        TrayDropBorder?.BeginAnimation(OpacityProperty, null);
    }

    private void Tray_Unloaded(object sender, RoutedEventArgs e)
    {
        if (_disposed) return;
        StopEntranceWork();
        CancelPendingPersonalDrop();
        TrayDropBorder?.BeginAnimation(System.Windows.Shapes.Shape.StrokeDashOffsetProperty, null);
        TrayDropBorder?.BeginAnimation(OpacityProperty, null);
        StopCategoryScrolling();
        StopViewportMotions();
        CancelCardPositionAnimation();
        CancelThumbnailLoads();
        _menuAnimationTargets.Clear();
        _edgeFadeStates.Clear();
        _realizedCardElements.Clear();
        _completedContentLoads.Clear();
        _arrivingCards.Clear();
        _searchTimer.Stop();
        _queryDirty = true;
        HidePrivateContent();
        ScheduleCacheRelease();
        if (_controller?.Store.IsPersonalUnlocked == true) _ = SafeAsync(_controller.LockPersonalAsync);
    }

    private static Guid[] ExtractEntryIds(ClipboardCardViewModel[] cards)
    {
        if (cards.Length == 0) return [];
        var result = new Guid[cards.Length];
        for (int i = 0; i < cards.Length; i++) result[i] = cards[i].Entry.Id;
        return result;
    }

    private static bool ContainsGroup(string[] groups, string group)
    {
        for (int i = 0; i < groups.Length; i++)
        {
            if (string.Equals(groups[i], group, StringComparison.Ordinal)) return true;
        }
        return false;
    }

    private static string[] GetCheckedGroupTags(ItemCollection items)
    {
        int count = 0;
        for (int i = 0; i < items.Count; i++)
        {
            if (items[i] is MenuItem { IsChecked: true, Tag: string }) count++;
        }
        if (count == 0) return [];
        var result = new string[count];
        int write = 0;
        for (int i = 0; i < items.Count; i++)
        {
            if (items[i] is MenuItem { IsChecked: true, Tag: string tag }) result[write++] = tag;
        }
        return result;
    }

    private static string FormatContentFileNames(ClipboardFile[] files)
    {
        if (files.Length == 0) return "";
        if (files.Length == 1) return files[0].Name;
        var names = new string[files.Length];
        for (int i = 0; i < files.Length; i++) names[i] = files[i].Name;
        return string.Join(Environment.NewLine, names);
    }

    private static string JoinFileNames(string[] files, int takeCount)
    {
        int count = Math.Min(files.Length, takeCount);
        if (count <= 0) return "";
        if (count == 1) return Path.GetFileName(files[0]);
        var names = new string[count];
        for (int i = 0; i < count; i++) names[i] = Path.GetFileName(files[i]);
        return string.Join(", ", names);
    }
}
