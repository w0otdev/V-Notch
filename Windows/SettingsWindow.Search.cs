using System.Buffers;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private UiScheduledTimer? _searchDebounce;
    internal bool IsSearchMode => _isSearchMode;
    private bool _isSearchMode;
    private string _navBeforeSearch = NavSectionAppearance;
    private readonly List<SearchRowEntry> _searchRows = new();
    private SearchRowEntry[][] _rowsByParent = [];
    private byte[] _searchArenaUtf8 = new byte[32768];
    private int _searchArenaLen;
    private SettingsStoreSafeHandle.VnSettingsSearchRowSpan[] _searchRowSpans =
        new SettingsStoreSafeHandle.VnSettingsSearchRowSpan[128];


    private void SettingsSearchSurface_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        if (!SettingsSearchBox.IsKeyboardFocusWithin)
        {
            SettingsSearchBox.Focus();
            SettingsSearchBox.CaretIndex = SettingsSearchBox.Text?.Length ?? 0;
        }
    }

    private void SettingsSearchBox_PreviewKeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape && !string.IsNullOrEmpty(SettingsSearchBox.Text))
        {
            e.Handled = true;
            SettingsSearchBox.Clear();
        }
    }

    private void SettingsSearchBox_TextChanged(object sender, System.Windows.Controls.TextChangedEventArgs e)
    {
        string query = SettingsSearchBox.Text?.Trim() ?? "";

        UpdateSearchPlaceholderVisibility();

        if (string.IsNullOrEmpty(query))
        {
            _searchDebounce?.Stop();
            ExitSearchMode();
            return;
        }

        if (_searchDebounce == null)
        {
            _searchDebounce = new UiScheduledTimer(DispatcherPriority.Loaded)
            {
                Interval = TimeSpan.FromMilliseconds(35)
            };
            _searchDebounce.Tick += (s, _) =>
            {
                _searchDebounce.Stop();
                ExecuteSearch(SettingsSearchBox.Text?.Trim() ?? "");
            };
        }
        _searchDebounce.Stop();
        _searchDebounce.Start();
    }

    private void SettingsSearchBox_GotFocus(object sender, RoutedEventArgs e)
    {
        UpdateSearchPlaceholderVisibility();
    }

    private void SettingsSearchBox_LostFocus(object sender, RoutedEventArgs e)
    {
        UpdateSearchPlaceholderVisibility();
    }

    private void UpdateSearchPlaceholderVisibility()
    {
        string query = SettingsSearchBox.Text?.Trim() ?? "";
        bool hasText = !string.IsNullOrEmpty(query);
        SearchPlaceholder.Visibility = (SettingsSearchBox.IsFocused || hasText)
            ? Visibility.Collapsed
            : Visibility.Visible;

        if (FindName("SettingsSearchInlineClearButton") is UIElement clearBtn)
        {
            clearBtn.Visibility = hasText ? Visibility.Visible : Visibility.Collapsed;
        }
    }

    internal void ExecuteSearch(string query)
    {
        if (string.IsNullOrWhiteSpace(query)) return;

        bool enteredSearchMode = EnterSearchMode();

        int rowCount = _searchRows.Count;
        Span<SettingsStoreSafeHandle.VnSettingsSearchMatchResult> matchResults = rowCount <= 128
            ? stackalloc SettingsStoreSafeHandle.VnSettingsSearchMatchResult[128]
            : new SettingsStoreSafeHandle.VnSettingsSearchMatchResult[rowCount];

        int matchCount = 0;
        if (rowCount > 0)
        {
            Span<SettingsStoreSafeHandle.VnSettingsSearchRowSpan> searchableRows = rowCount <= 128
                ? stackalloc SettingsStoreSafeHandle.VnSettingsSearchRowSpan[rowCount]
                : new SettingsStoreSafeHandle.VnSettingsSearchRowSpan[rowCount];
            _searchRowSpans.AsSpan(0, rowCount).CopyTo(searchableRows);
            // Inactive settings must not suppress visible results in a weaker match tier.
            for (int i = 0; i < rowCount; i++)
            {
                if (IsRowHiddenByInactiveAncestor(_searchRows[i]))
                    searchableRows[i] = default;
            }

            int maxQueryBytes = Encoding.UTF8.GetMaxByteCount(query.Length);
            byte[]? rentedQuery = maxQueryBytes > 512 ? ArrayPool<byte>.Shared.Rent(maxQueryBytes) : null;
            Span<byte> queryUtf8 = rentedQuery is null ? stackalloc byte[512] : rentedQuery;
            try
            {
                int queryLen = Encoding.UTF8.GetBytes(query, queryUtf8);
                SettingsSearchNative.EvalBatch(
                    _searchArenaUtf8.AsSpan(0, _searchArenaLen),
                    searchableRows,
                    queryUtf8[..queryLen],
                    matchResults,
                    out matchCount);
                matchCount = Math.Min(matchCount, matchResults.Length);
            }
            finally
            {
                if (rentedQuery != null)
                {
                    ArrayPool<byte>.Shared.Return(rentedQuery);
                }
            }
        }

        int visibleMatches = ApplySearchResultDiff(matchResults[..matchCount]);

        bool wasShowingEmptyState = SearchingEmptyState.Visibility == Visibility.Visible;
        bool showEmptyState = visibleMatches == 0;
        SearchingEmptyQuery.Text = showEmptyState ? $"“{query}”" : string.Empty;
        SearchingEmptyState.Visibility = showEmptyState ? Visibility.Visible : Visibility.Collapsed;
        SettingsScrollViewer.ScrollToTop();
        UpdateViewportFadeBars();
        // Animate entering search or changing between results and 404, not query edits.
        if (enteredSearchMode || wasShowingEmptyState != showEmptyState)
        {
            AnimateActivePanel(NavSectionSearching, baseDelayMs: enteredSearchMode && !AnimationConfig.ReduceMotion ? 60 : 0);
        }
    }

    internal void SearchingClearButton_Click(object sender, RoutedEventArgs e)
    {
        SettingsSearchBox.Clear();
        SettingsSearchBox.Focus();
    }

    private bool EnterSearchMode()
    {
        bool leavingChangelog = ChangelogPage.IsVisible;
        if (!_isSearchMode || leavingChangelog)
            SettingsPageWave.Capture(SettingsPane, Orientation.Vertical, forward: false);
        HideChangelog();
        if (_isSearchMode)
        {
            RefreshSearchRowsIfNeeded();
            return leavingChangelog;
        }

        _isSearchMode = true;
        if (_activeNav != NavSectionSearching)
            _navBeforeSearch = _activeNav;
        EnsureSectionData(NavSectionSearching);
        IndexSearchRows();
        RefreshSearchRowsIfNeeded();
        _activeNav = NavSectionSearching;
        UpdateSectionHeader();

        foreach (var kvp in _navPanels)
        {
            kvp.Value.Visibility = kvp.Key == NavSectionSearching ? Visibility.Visible : Visibility.Collapsed;
        }

        UpdateNavButtonsForSearchMode();
        return true;
    }

    private void UpdateNavButtonsForSearchMode()
    {
        _hoveredNav = null;
        AnimateNavHoverIndicator(null);
        foreach (var kvp in _navButtons)
        {
            bool isSearching = kvp.Key == NavSectionSearching;
            // The content header already identifies search; an extra sidebar row causes overflow.
            kvp.Value.Visibility = isSearching ? Visibility.Collapsed : Visibility.Visible;
            kvp.Value.IsHitTestVisible = isSearching;
            kvp.Value.Opacity = isSearching ? 1.0 : 0.35;
            UpdateNavButtonVisual(kvp.Value, isSearching, animate: false);
        }
        NavItemsStack.UpdateLayout();
        SyncNavIndicators(animate: true);
    }

    internal void ExitSearchMode()
    {
        if (_isSearchMode)
        {
            SettingsPageWave.Capture(SettingsPane, Orientation.Vertical, forward: true);
            HideChangelog();
        }
        RestoreSearchRows();
        SearchResultsStack.Children.Clear();
        SearchingEmptyState.Visibility = Visibility.Collapsed;
        SearchingEmptyQuery.Text = string.Empty;
        _isSearchMode = false;

        if (_activeNav == NavSectionSearching)
        {
            _activeNav = string.IsNullOrEmpty(_navBeforeSearch) || _navBeforeSearch == NavSectionSearching
                ? NavSectionAppearance
                : _navBeforeSearch;
            UpdateSectionHeader();
        }

        if (_navButtons.TryGetValue(NavSectionSearching, out var searchButton))
        {
            searchButton.Visibility = Visibility.Collapsed;
        }

        // Restore the active indicator when returning to the previous section.
        NavItemsStack.UpdateLayout();
        ShowAllNavItems();

        foreach (var kvp in _navPanels)
        {
            kvp.Value.Visibility = kvp.Key == _activeNav ? Visibility.Visible : Visibility.Collapsed;
        }

        SettingsScrollViewer.ScrollToTop();
        UpdateViewportFadeBars();
        AnimateActivePanel(_activeNav, baseDelayMs: !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation ? 60 : 0);
    }

    private void IndexSearchRows()
    {
        if (_searchRows.Count > 0) return;

        var rowStyle = FindResource("SettingRowBorder") as Style;
        var rowBorders = new List<Border>(32);
        foreach (var kvp in _navPanels)
        {
            if (kvp.Key == NavSectionSearching) continue;

            rowBorders.Clear();
            CollectVisualBorders(kvp.Value, rowBorders);
            string sectionText = BuildSectionSearchText(kvp.Key);

            for (int i = 0; i < rowBorders.Count; i++)
            {
                var row = rowBorders[i];
                if (row.Style != rowStyle || row.Parent is not StackPanel parent)
                {
                    continue;
                }

                // The privacy switch mirrors the Canvas feature; search shows its full settings row.
                if (_privacyOptions.TryGetValue("canvas", out var canvasOption) && row.IsAncestorOf(canvasOption.Check))
                    continue;

                _searchRows.Add(new SearchRowEntry(
                    kvp.Key,
                    row,
                    parent,
                    parent.Children.IndexOf(row),
                    row.Visibility,
                    BuildPrimaryTitleText(row),
                    BuildSearchText(row),
                    sectionText));
            }
        }
        _rowsByParent = _searchRows.GroupBy(row => row.OriginalParent)
            .Select(group => group.OrderBy(row => row.OriginalIndex).ToArray()).ToArray();
        foreach (var row in _searchRows)
            ObserveSearchInputs(row.Row, row);
        foreach (var button in _navButtons.Values)
            ObserveSearchInputs(button, null);
        RebuildNativeSearchArena();
    }

    private void RestoreSearchRows()
    {
        _updatingSearchPresentation = true;
        try { RestoreRowsExcept(null); }
        finally { _updatingSearchPresentation = false; }
    }

    private string BuildSectionSearchText(string section)
    {
        var parts = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { section };
        if (_navButtons.TryGetValue(section, out var navButton))
        {
            CollectSearchText(navButton, parts);
        }

        return string.Join(" ", parts);
    }

    private string BuildPrimaryTitleText(DependencyObject root)
    {
        var parts = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        CollectPrimaryTitleText(root, parts);
        var titleStyle = FindResource("SettingTitleText") as Style;
        // Nested controls and choices identify the setting, just like the first heading.
        foreach (var element in FindVisualChildren<FrameworkElement>(root))
        {
            switch (element)
            {
                case TextBlock textBlock when textBlock.Style == titleStyle:
                    AddAllTranslations(textBlock.Text, parts);
                    break;
                case CheckBox checkBox when checkBox.Content is string checkText:
                    AddAllTranslations(checkText, parts);
                    break;
                case ElasticSlider slider:
                    AddAllTranslations(slider.Label, parts);
                    break;
                case ItemsControl itemsControl:
                    foreach (object item in itemsControl.Items)
                        AddSearchItemText(item, parts);
                    if (ReferenceEquals(itemsControl, LanguageCombo))
                        AddLanguageSearchTerms(parts);
                    break;
            }
        }
        return string.Join(" ", parts);
    }

    private static bool CollectPrimaryTitleText(DependencyObject current, ISet<string> parts)
    {
        switch (current)
        {
            case ElasticSlider slider when !string.IsNullOrWhiteSpace(slider.Label):
                AddAllTranslations(slider.Label, parts);
                return true;
            case CheckBox checkBox when checkBox.Content is string checkText && !string.IsNullOrWhiteSpace(checkText):
                AddAllTranslations(checkText, parts);
                return true;
            case TextBlock textBlock when !string.IsNullOrWhiteSpace(textBlock.Text) && textBlock.Text.Length > 1:
                AddAllTranslations(textBlock.Text, parts);
                return true;
        }

        int childCount = VisualTreeHelper.GetChildrenCount(current);
        for (int i = 0; i < childCount; i++)
        {
            if (CollectPrimaryTitleText(VisualTreeHelper.GetChild(current, i), parts))
                return true;
        }
        return false;
    }

    private string BuildSearchText(DependencyObject root)
    {
        var parts = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        CollectSearchText(root, parts);
        return string.Join(" ", parts);
    }

    private static void AddAllTranslations(string text, ISet<string> parts)
    {
        if (string.IsNullOrWhiteSpace(text)) return;

        foreach (string translation in Loc.GetAllTranslations(text))
        {
            parts.Add(translation);
        }
    }

    private void RefreshSearchRows()
    {
        InvalidateSearchIndex();
        RefreshSearchRowsIfNeeded();
    }

    private void RefreshSearchRowsIfNeeded()
    {
        if (_dirtySearchRows.Count == 0) return;
        var sectionTextCache = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var row in _dirtySearchRows)
        {
            ObserveSearchInputs(row.Row, row);
            if (!sectionTextCache.TryGetValue(row.Section, out string? sectionText))
            {
                sectionText = BuildSectionSearchText(row.Section);
                sectionTextCache[row.Section] = sectionText;
            }

            row.UpdateSearchText(BuildPrimaryTitleText(row.Row), BuildSearchText(row.Row), sectionText);
        }
        _dirtySearchRows.Clear();
        RebuildNativeSearchArena();
    }

    private void RebuildNativeSearchArena()
    {
        int rowCount = _searchRows.Count;
        if (_searchRowSpans.Length < rowCount)
        {
            _searchRowSpans = new SettingsStoreSafeHandle.VnSettingsSearchRowSpan[rowCount];
        }

        int maxBytes = 0;
        for (int i = 0; i < rowCount; i++)
        {
            var r = _searchRows[i];
            maxBytes += Encoding.UTF8.GetMaxByteCount(
                r.NormalizedTitleText.Length + r.NormalizedSearchText.Length + r.NormalizedCombinedText.Length);
        }

        if (_searchArenaUtf8.Length < maxBytes)
        {
            _searchArenaUtf8 = new byte[Math.Max(maxBytes, _searchArenaUtf8.Length * 2)];
        }

        int cursor = 0;
        Span<byte> arenaSpan = _searchArenaUtf8.AsSpan();
        for (int i = 0; i < rowCount; i++)
        {
            var r = _searchRows[i];
            int tOff = cursor;
            int tLen = Encoding.UTF8.GetBytes(r.NormalizedTitleText, arenaSpan[cursor..]);
            cursor += tLen;

            int cOff = cursor;
            int cLen = Encoding.UTF8.GetBytes(r.NormalizedSearchText, arenaSpan[cursor..]);
            cursor += cLen;

            int combOff = cursor;
            int combLen = Encoding.UTF8.GetBytes(r.NormalizedCombinedText, arenaSpan[cursor..]);
            cursor += combLen;

            _searchRowSpans[i] = new SettingsStoreSafeHandle.VnSettingsSearchRowSpan
            {
                TitleOffset = tOff,
                TitleLen = tLen,
                ContentOffset = cOff,
                ContentLen = cLen,
                CombinedOffset = combOff,
                CombinedLen = combLen
            };
        }

        _searchArenaLen = cursor;
    }

    private void CollectSearchText(DependencyObject current, ISet<string> parts)
    {
        switch (current)
        {
            case TextBlock textBlock when !string.IsNullOrWhiteSpace(textBlock.Text):
                AddAllTranslations(textBlock.Text, parts);
                break;
            case CheckBox checkBox when checkBox.Content is string checkText:
                AddAllTranslations(checkText, parts);
                break;
            case ContentControl contentControl when contentControl.Content is string contentText:
                AddAllTranslations(contentText, parts);
                break;
            case ElasticSlider slider:
                AddAllTranslations(slider.Label, parts);
                AddAllTranslations(slider.Description, parts);
                AddAllTranslations(slider.Unit, parts);
                break;
            case ItemsControl itemsControl:
                foreach (object item in itemsControl.Items)
                {
                    AddSearchItemText(item, parts);
                }

                if (ReferenceEquals(itemsControl, LanguageCombo))
                {
                    AddLanguageSearchTerms(parts);
                }

                break;
        }

        int childCount = VisualTreeHelper.GetChildrenCount(current);
        for (int i = 0; i < childCount; i++)
        {
            CollectSearchText(VisualTreeHelper.GetChild(current, i), parts);
        }
    }

    private static void AddSearchItemText(object? item, ISet<string> parts)
    {
        switch (item)
        {
            case null:
                return;
            case string text:
                AddAllTranslations(text, parts);
                return;
            case ContentControl contentControl:
                AddSearchItemText(contentControl.Content, parts);
                if (contentControl.Tag is string tag && !string.IsNullOrWhiteSpace(tag))
                {
                    parts.Add(tag);
                }

                return;
            case SubtitlePriorityItem subtitleItem:
                AddAllTranslations(subtitleItem.DisplayName, parts);
                parts.Add(subtitleItem.Key);
                return;
            case CameraDeviceItem camera:
                parts.Add(camera.Name);
                return;
            case AudioDeviceItem audioDevice:
                parts.Add(audioDevice.Name);
                return;
        }
    }

    internal static void AddLanguageSearchTerms(ISet<string> parts)
    {
        foreach (var (code, nativeName) in Loc.GetAvailableLanguages())
        {
            parts.Add(code);
            parts.Add(nativeName);

            try
            {
                var culture = System.Globalization.CultureInfo.GetCultureInfo(code);
                parts.Add(culture.EnglishName);
                parts.Add(culture.NativeName);
            }
            catch (System.Globalization.CultureNotFoundException)
            {
                // Ignore invalid culture codes if any
            }
        }
    }

    private static void CollectVisualBorders(DependencyObject parent, List<Border> results)
    {
        int childCount = VisualTreeHelper.GetChildrenCount(parent);
        for (int i = 0; i < childCount; i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is Border border)
            {
                results.Add(border);
            }

            CollectVisualBorders(child, results);
        }
    }

    private static IEnumerable<T> FindVisualChildren<T>(DependencyObject parent) where T : DependencyObject
    {
        int childCount = VisualTreeHelper.GetChildrenCount(parent);
        for (int i = 0; i < childCount; i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is T typedChild)
            {
                yield return typedChild;
            }

            foreach (var descendant in FindVisualChildren<T>(child))
            {
                yield return descendant;
            }
        }
    }

    internal string IndexedSearchText(Border row) => _searchRows.Single(entry => ReferenceEquals(entry.Row, row)).NormalizedSearchText;

    private sealed class SearchRowEntry
    {
        public SearchRowEntry(
            string section,
            Border row,
            StackPanel originalParent,
            int originalIndex,
            Visibility originalVisibility,
            string titleText,
            string searchText,
            string sectionText)
        {
            Section = section;
            Row = row;
            OriginalParent = originalParent;
            OriginalIndex = originalIndex;
            OriginalVisibility = originalVisibility;
            UpdateSearchText(titleText, searchText, sectionText);
        }

        public string Section { get; }
        public Border Row { get; }
        public StackPanel OriginalParent { get; }
        public int OriginalIndex { get; set; }
        public Visibility OriginalVisibility { get; set; }
        public bool HasSearchDisabledState { get; set; }
        public object? SavedLocalIsEnabled { get; set; }
        public object? SavedLocalOpacity { get; set; }
        public string NormalizedTitleText { get; private set; } = string.Empty;
        public string NormalizedSearchText { get; private set; } = string.Empty;
        public string NormalizedSectionText { get; private set; } = string.Empty;
        public string NormalizedCombinedText { get; private set; } = string.Empty;

        public void UpdateSearchText(string titleText, string searchText, string sectionText)
        {
            string normTitle = SettingsSearchMatcher.Normalize(titleText);
            string normContent = SettingsSearchMatcher.Normalize(searchText);
            string normSection = SettingsSearchMatcher.Normalize(sectionText);
            string normCombined = string.IsNullOrEmpty(normSection)
                ? normContent
                : string.IsNullOrEmpty(normContent)
                    ? normSection
                    : $"{normSection} {normContent}";

            NormalizedTitleText = ReuseIfEqual(NormalizedTitleText, normTitle);
            NormalizedSearchText = ReuseIfEqual(NormalizedSearchText, normContent);
            NormalizedSectionText = ReuseIfEqual(NormalizedSectionText, normSection);
            NormalizedCombinedText = ReuseIfEqual(NormalizedCombinedText, normCombined);
        }

        // Repeated queries keep the same strings so unchanged rows stay stable.
        private static string ReuseIfEqual(string? existing, string next) =>
            string.Equals(existing, next, StringComparison.Ordinal) ? existing! : next;
    }

    private static readonly SolidColorBrush _whiteBrush = VNotch.Services.UiPalette.PrimaryBrush;
    private static readonly SolidColorBrush _navInactiveBrush = VNotch.Services.UiPalette.IconBrush;
    private static readonly SolidColorBrush _transparentBrush = new(Colors.Transparent);

    static SettingsWindow()
    {
        _whiteBrush.Freeze();
        _navInactiveBrush.Freeze();
        _transparentBrush.Freeze();
    }

    private void ShowAllNavItems()
    {
        foreach (var kvp in _navButtons)
        {
            kvp.Value.IsHitTestVisible = true;
            kvp.Value.Opacity = 1.0;
            bool isActive = kvp.Key == _activeNav;
            UpdateNavButtonVisual(kvp.Value, isActive, animate: true);
        }
        SyncNavIndicators(animate: true);
    }
}
