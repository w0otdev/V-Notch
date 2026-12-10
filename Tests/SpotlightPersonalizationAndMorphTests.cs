using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using VNotch.Windows;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SpotlightPersonalizationAndMorphTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void PinMenuUpdatesMatchingRowsAndRebuildsEmptyQueryResultsAfterFeedback(bool reducedMotion) => WithFixture(async (fixture, ct) =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            var window = fixture.Window;
            window.ShowSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "personalization entrance", ct);
            var item = ApplicationItem(fixture, "fixture");
            var vm = (SpotlightViewModel)window.DataContext;
            vm.Results.Add(item);
            var menu = new ContextMenu();
            Invoke(window, "AddPersonalizationActions", menu, item);
            Assert.Equal(new[] { Loc.Get("spotlight.pin"), Loc.Get("spotlight.alias"), Loc.Get("spotlight.excludedFolders") }, menu.Items.Cast<MenuItem>().Select(row => row.Header));
            ((MenuItem)menu.Items[0]).RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.True(item.IsPinned);
            Assert.True(vm.Preferences.IsPinned(item.Target));
            await WpfFrameWaiter.UntilAsync(() => vm.Results.Count == 1 && vm.Results[0].IsPinned && vm.Results[0].Target == item.Target, "pinned empty-query result", ct);
            await Task.Delay(280, ct);
            menu = new ContextMenu();
            Invoke(window, "AddPersonalizationActions", menu, item);
            Assert.Equal(Loc.Get("spotlight.unpin"), ((MenuItem)menu.Items[0]).Header);
            ((MenuItem)menu.Items[0]).RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
            Assert.False(item.IsPinned);
            await WpfFrameWaiter.UntilAsync(() => vm.Results.Count == 0, "unpinned empty-query result removed", ct);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void PinLimitShowsAnExplanationAndRapidPinUnpinKeepsTheLatestChoice() => WithFixture(async (fixture, ct) =>
    {
        var window = fixture.Window;
        var vm = (SpotlightViewModel)window.DataContext;
        for (int i = 0; i < SpotlightPreferences.MaxPinnedApps; i++) Assert.True(vm.Preferences.SetApp(ApplicationItem(fixture, "pinned" + i), true, ""));
        var overflow = ApplicationItem(fixture, "overflow");
        Invoke(window, "TogglePinnedApplication", overflow);
        Assert.False(overflow.IsPinned);
        Assert.False(vm.Preferences.IsPinned(overflow.Target));
        Assert.Equal(Loc.Get("spotlight.pinLimit"), window.FailureText.Text);
        Assert.Equal(Visibility.Visible, window.FailureBar.Visibility);
        var item = ApplicationItem(fixture, "pinned0");
        Invoke(window, "TogglePinnedApplication", item);
        Invoke(window, "TogglePinnedApplication", item);
        Assert.True(vm.Preferences.IsPinned(item.Target));
        await Task.Delay(300, ct);
        Assert.True(item.IsPinned);
        await vm.SearchAsync("");
        Assert.Equal(10, vm.Results.Count);
    });

    [Theory]
    [InlineData(SpotlightResultKind.File)]
    [InlineData(SpotlightResultKind.Folder)]
    public void ExcludingAResultExcludesItsContainingFolderAndTracksContextMenuLifetime(SpotlightResultKind kind) => WithFixture(async (fixture, ct) =>
    {
        string folder = Path.Combine(fixture.DirectoryPath, "excluded");
        Directory.CreateDirectory(folder);
        string target = kind == SpotlightResultKind.Folder ? folder : Path.Combine(folder, "document.txt");
        var item = new SpotlightSearchItem("excluded", kind, "Fixture", "", target);
        var menu = new ContextMenu();
        Invoke(fixture.Window, "AddPersonalizationActions", menu, item);
        Assert.Equal(2, menu.Items.Count);
        ((MenuItem)menu.Items[0]).RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        var preferences = ((SpotlightViewModel)fixture.Window.DataContext).Preferences;
        Assert.Contains(folder, preferences.GetExcludedFolders(), StringComparer.OrdinalIgnoreCase);
        menu.RaiseEvent(new RoutedEventArgs(ContextMenu.OpenedEvent));
        Assert.True(Field<bool>(fixture.Window, "_resultMenuOpen"));
        menu.RaiseEvent(new RoutedEventArgs(ContextMenu.ClosedEvent));
        Assert.False(Field<bool>(fixture.Window, "_resultMenuOpen"));
        await Task.CompletedTask;
    });

    [Fact]
    public void RightArrowAtEndOfQueryOpensQuickActionsMenuAndKeyboardNavigatesItems() => WithFixture(async (fixture, ct) =>
    {
        var window = fixture.Window;
        window.ShowSpotlight();
        await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "quick actions entrance", ct);
        var vm = (SpotlightViewModel)window.DataContext;
        window.SearchBox.Text = "pow";
        Invoke(window, "CancelSearchDebounce");
        // Search now starts immediately; cancel its publication before seeding the keyboard-navigation fixture.
        vm.CancelPendingSearch();
        var item1 = ApplicationItem(fixture, "app1");
        for (int i = 0; i < 9; i++)
            vm.Results.Add(i == 0 ? item1 : ApplicationItem(fixture, $"app{i + 1}"));
        vm.SelectedResult = item1;
        await WpfFrameWaiter.UntilAsync(() => window.ContentRegion.ActualHeight > 320 && !window.ContentRegion.ClipToBounds, "initial results expanded", ct);
        double resultsHeight = window.ContentRegion.ActualHeight;
        window.SearchBox.CaretIndex = 2; // middle of text

        var source = PresentationSource.FromVisual(window)!;
        var midRight = new System.Windows.Input.KeyEventArgs(System.Windows.Input.Keyboard.PrimaryDevice, source, Environment.TickCount, System.Windows.Input.Key.Right) { RoutedEvent = UIElement.PreviewKeyDownEvent };
        Invoke(window, "Window_PreviewKeyDown", window, midRight);
        Assert.False(midRight.Handled);
        Assert.Null(Field<ContextMenu?>(window, "_activeResultMenu"));

        window.SearchBox.CaretIndex = 3; // end of text
        var endRight = new System.Windows.Input.KeyEventArgs(System.Windows.Input.Keyboard.PrimaryDevice, source, Environment.TickCount, System.Windows.Input.Key.Right) { RoutedEvent = UIElement.PreviewKeyDownEvent };
        Invoke(window, "Window_PreviewKeyDown", window, endRight);
        Assert.True(endRight.Handled);
        var menu = Field<ContextMenu?>(window, "_activeResultMenu");
        Assert.NotNull(menu);
        Assert.Equal(Visibility.Visible, window.QuickActionsPanel.Visibility);
        Assert.True(window.QuickActionsItems.Children.Count >= 3);
        Assert.Equal("Selected", ((MenuItem)menu!.Items[0]).Tag);

        var rightIcons = Field<List<System.Windows.Shapes.Path>>(window, "_quickActionRightIcons");
        Assert.Equal(window.QuickActionsItems.Children.Count, rightIcons.Count);
        Assert.All(rightIcons, icon => Assert.False(icon.Data.Bounds.IsEmpty));

        await WpfFrameWaiter.UntilAsync(() => window.ContentRegion.ActualHeight < resultsHeight - 20, "quick actions height contracted", ct);
        double contractedHeight = window.ContentRegion.ActualHeight;

        var downKey = new System.Windows.Input.KeyEventArgs(System.Windows.Input.Keyboard.PrimaryDevice, source, Environment.TickCount, System.Windows.Input.Key.Down) { RoutedEvent = UIElement.PreviewKeyDownEvent };
        Invoke(window, "Window_PreviewKeyDown", window, downKey);
        Assert.True(downKey.Handled);
        Assert.Same(item1, vm.SelectedResult); // ResultsList selection unchanged while menu is open
        Assert.Null(((MenuItem)menu.Items[0]).Tag);
        Assert.Equal("Selected", ((MenuItem)menu.Items[1]).Tag);

        var leftKey = new System.Windows.Input.KeyEventArgs(System.Windows.Input.Keyboard.PrimaryDevice, source, Environment.TickCount, System.Windows.Input.Key.Left) { RoutedEvent = UIElement.PreviewKeyDownEvent };
        Invoke(window, "Window_PreviewKeyDown", window, leftKey);
        Assert.True(leftKey.Handled);
        Assert.Null(Field<ContextMenu?>(window, "_activeResultMenu"));
        Assert.True(window.ContentRegion.HasAnimatedProperties);
        await WpfFrameWaiter.UntilAsync(() => window.ContentRegion.ActualHeight > contractedHeight + 20, "results height re-expanded", ct);
        Assert.True(window.IsSpotlightOpen);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void RepeatedQuickActionOpenKeysPreserveThePanelAndSelectedAction(bool reducedMotion) => WithFixture(async (fixture, ct) =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            var window = fixture.Window;
            window.ShowSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "quick actions entrance", ct);
            var vm = (SpotlightViewModel)window.DataContext;
            window.SearchBox.Text = "fixture";
            Invoke(window, "CancelSearchDebounce");
            vm.CancelPendingSearch();
            var item = ApplicationItem(fixture, "fixture");
            vm.Results.Add(item);
            vm.SelectedResult = item;
            window.SearchBox.CaretIndex = window.SearchBox.Text.Length;

            Assert.True(SendQuickActionKey(window, Key.Right).Handled);
            var menu = Field<ContextMenu>(window, "_activeResultMenu");
            var firstRow = window.QuickActionsItems.Children[0];
            int slideVersion = Field<int>(window, "_quickActionsSlideVersion");
            Assert.True(SendQuickActionKey(window, Key.Down, repeat: true).Handled);
            Assert.Equal(1, Field<int>(window, "_activeResultMenuIndex"));

            for (int i = 0; i < 24; i++)
            {
                var key = i % 2 == 0 ? Key.Right : Key.Apps;
                Assert.True(SendQuickActionKey(window, key, repeat: i % 3 != 0).Handled);
                Assert.Same(menu, Field<ContextMenu>(window, "_activeResultMenu"));
                Assert.Same(firstRow, window.QuickActionsItems.Children[0]);
                Assert.Equal(slideVersion, Field<int>(window, "_quickActionsSlideVersion"));
                Assert.Equal(1, Field<int>(window, "_activeResultMenuIndex"));
                await WpfFrameWaiter.NextAsync(ct);
            }
            await WpfFrameWaiter.UntilAsync(() => window.QuickActionsPanel.Opacity == 1 && window.QuickActionsTranslate.X == 0,
                "quick actions animation finishes while opening keys repeat", ct);

            Assert.True(SendQuickActionKey(window, Key.Left).Handled);
            int closeVersion = Field<int>(window, "_quickActionsSlideVersion");
            Assert.True(SendQuickActionKey(window, Key.Right, repeat: true).Handled);
            Assert.False(Field<bool>(window, "_quickActionsOpen"));
            Assert.Equal(closeVersion, Field<int>(window, "_quickActionsSlideVersion"));
            window.SearchBox.CaretIndex = 1;
            Assert.False(SendQuickActionKey(window, Key.Right, repeat: true).Handled);
            window.SearchBox.CaretIndex = window.SearchBox.Text.Length;
            Assert.True(SendQuickActionKey(window, Key.Right).Handled);
            Assert.True(Field<bool>(window, "_quickActionsOpen"));
            Assert.NotSame(menu, Field<ContextMenu>(window, "_activeResultMenu"));
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    private static KeyEventArgs SendQuickActionKey(SpotlightWindow window, Key key, bool repeat = false)
    {
        var args = new KeyEventArgs(Keyboard.PrimaryDevice, PresentationSource.FromVisual(window)!, Environment.TickCount, key)
        {
            RoutedEvent = Keyboard.PreviewKeyDownEvent
        };
        if (repeat) typeof(KeyEventArgs).GetMethod("SetRepeat", Private)!.Invoke(args, [true]);
        Assert.Equal(repeat, args.IsRepeat);
        window.SearchBox.RaiseEvent(args);
        return args;
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PreferenceEditorsPrepareAccessibleFolderAndApplicationFormsAndRejectInvalidFolders(bool application) => WithFixture(async (fixture, ct) =>
    {
        var preferences = ((SpotlightViewModel)fixture.Window.DataContext).Preferences;
        var item = application ? ApplicationItem(fixture, "fixture") : null;
        if (item != null) Assert.True(preferences.SetApp(item, false, "Fixture alias"));
        var dialog = new SpotlightPreferencesDialog(preferences, item) { Opacity = 0 };
        BackgroundTestWindows.ProtectInput(dialog);
        try
        {
            Assert.Equal(dialog.Title, dialog.Heading.Text);
            Assert.Equal(dialog.Title, System.Windows.Automation.AutomationProperties.GetName(dialog.Editor));
            Assert.Equal(application, dialog.SaveButton.IsDefault);
            if (application)
            {
                Assert.Equal("Fixture alias", dialog.Editor.Text);
                Assert.Equal(80, dialog.Editor.MaxLength);
                Assert.Equal("fixture", dialog.AppTitle.Text);
                Assert.Equal(Visibility.Visible, dialog.AppGlyph.Visibility);
            }
            else
            {
                Assert.True(dialog.Editor.AcceptsReturn);
                dialog.Editor.Text = "relative/folder";
                Invoke(dialog, "Save_Click", dialog.SaveButton, new RoutedEventArgs());
                Assert.Equal(Visibility.Visible, dialog.ErrorText.Visibility);
                Assert.Equal(Loc.Get("spotlight.invalidFolder"), dialog.ErrorText.Text);
                Assert.Empty(preferences.GetExcludedFolders());
                dialog.Editor.Text = fixture.DirectoryPath;
                Assert.Equal(Visibility.Collapsed, dialog.ErrorText.Visibility);
            }
            Invoke(dialog, "Window_Loaded", dialog, new RoutedEventArgs());
            await WpfFrameWaiter.NextAsync(ct);
            await WpfFrameWaiter.UntilAsync(() => dialog.Shell.Opacity == 1 && dialog.EntranceOffset.Y == 0, "preference form animation resting values", ct);
            Assert.Equal(1, dialog.Shell.Opacity);
            Assert.Equal(0, dialog.EntranceOffset.Y);
        }
        finally { dialog.Close(); }
    });

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void ClosingAndReversingSpotlightMorphRestoresLayoutAndReleasesSourceOwnership(bool notch, bool snapshot) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new SpotlightWindowFixture(
                new NotchSettings { EnableSpotlightHistory = false, AutoCheckUpdates = false },
                searchBackend: new EmptySearchBackend());
            var window = fixture.Window;
            var host = new MorphHost(snapshot);
            if (notch) window.MorphHostOverride = host;
            window.ShowSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "Spotlight entrance completed", ct);
            Assert.Equal(1, window.Shell.Opacity);
            Assert.True(double.IsNaN(window.Shell.Width));
            if (notch) Assert.True(host.SessionActive);
            window.SearchBox.Text = "fixture query";
            await WpfFrameWaiter.UntilAsync(() => window.ContentRegion.Visibility == Visibility.Visible, "query status content revealed", ct);
            window.HideSpotlight();
            Assert.True(Field<bool>(window, "_isClosing"));
            if (notch) Assert.True(window.ContentRegion.ClipToBounds);
            window.ToggleFromHotkey();
            Assert.False(Field<bool>(window, "_isClosing"));
            Assert.True(window.SearchBox.IsEnabled);
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive") && !window.ContentRegion.ClipToBounds, "reversed Spotlight entrance and content layout completed", ct);
            Assert.Equal("fixture query", window.SearchBox.Text);
            Assert.True(double.IsNaN(window.Shell.Width));
            Assert.True(double.IsNaN(window.ContentRegion.Width));
            Assert.False(window.ContentRegion.ClipToBounds);
            AssertMorphEarsHidden(window);
            window.HideSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !window.IsSpotlightOpen, "Spotlight exit handoff completed", ct);
            Assert.False(Field<bool>(window, "_isClosing"));
            Assert.Equal(Visibility.Hidden, window.Shell.Visibility);
            Assert.Equal(0, window.Shell.Opacity);
            Assert.Null(window.NotchMorphSnapshotBrush.ImageSource);
            if (notch)
            {
                Assert.False(host.SessionActive);
                Assert.False(host.MorphActive);
                Assert.Equal(TimeSpan.FromMilliseconds(500), Assert.Single(host.Handoffs));
            }
            window.ShowSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "parked Spotlight reopened", ct);
            Assert.Equal("fixture query", window.SearchBox.Text);
            window.DismissFromGlobalShortcut();
            window.DismissFromGlobalShortcut();
            Assert.False(window.IsSpotlightOpen);
            window.ShowSpotlight();
            Assert.Equal("", window.SearchBox.Text);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ReopeningSpotlightDoesNotRestoreNotchEars(bool reducedMotion) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new SpotlightWindowFixture(
                new NotchSettings { EnableSpotlightHistory = false, AutoCheckUpdates = false },
                searchBackend: new EmptySearchBackend());
            var window = fixture.Window;
            window.MorphHostOverride = new MorphHost(snapshot: true);
            window.ShowSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "initial entrance completed", ct);
            window.HideSpotlight();
            await WpfFrameWaiter.UntilAsync(() => window.ShellLeftEar.Opacity > 0.1,
                "notch ears visible during return morph", ct);
            await WpfFrameWaiter.UntilAsync(() => !window.IsSpotlightOpen, "return morph completed", ct);
            AssertMorphEarsHidden(window);

            AnimationConfig.SetReduceMotion(reducedMotion);
            window.ShowSpotlight();
            AssertMorphEarsHidden(window);
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "reopened entrance completed", ct);
            AssertMorphEarsHidden(window);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void DynamicIslandExitRemovesAiOutlineAndReversalRestoresIt() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new SpotlightWindowFixture(new NotchSettings
            {
                EnableDynamicIslandMode = true,
                SpotlightDefaultAi = true,
                AutoCheckUpdates = false
            });
            var window = fixture.Window;
            window.MorphHostOverride = new MorphHost(false);
            window.ShowSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "AI entrance", ct);
            Assert.Equal(Visibility.Visible, window.AiGlowBorder.Visibility);
            window.HideSpotlight();
            Assert.Equal(Visibility.Collapsed, window.AiGlowBorder.Visibility);
            Assert.Equal(Visibility.Collapsed, window.GlassRimBorder.Visibility);
            Assert.Equal(0, window.AiGlowBorder.Opacity);
            window.ToggleFromHotkey();
            Assert.Equal(Visibility.Visible, window.AiGlowBorder.Visibility);
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "AI reversed entrance", ct);
            window.HideSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !window.IsSpotlightOpen, "AI return to island", ct);
            Assert.Equal(Visibility.Collapsed, window.AiGlowBorder.Visibility);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void WideFileTrayMorphFitsTheWindowInBothDirections() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new SpotlightWindowFixture(
                new NotchSettings { EnableSpotlightHistory = false, AutoCheckUpdates = false },
                searchBackend: new EmptySearchBackend());
            var window = fixture.Window;
            window.MorphHostOverride = new MorphHost(true, 920, 268);
            window.ShowSpotlight();
            window.UpdateLayout();
            AssertShellFits(window);
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "wide tray entrance", ct);
            window.UpdateLayout();
            Assert.Equal(720, window.Shell.ActualWidth, 1);

            window.HideSpotlight();
            await WpfFrameWaiter.UntilAsync(() => window.Shell.ActualWidth > 880, "wide tray exit geometry", ct);
            AssertShellFits(window);
            window.ToggleFromHotkey();
            await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_entranceActive"), "wide tray reversed entrance", ct);
            window.UpdateLayout();
            Assert.Equal(720, window.Shell.ActualWidth, 1);
            window.HideSpotlight();
            await WpfFrameWaiter.UntilAsync(() => !window.IsSpotlightOpen, "wide tray return", ct);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    private static void AssertMorphEarsHidden(SpotlightWindow window)
    {
        foreach (var ear in new[] { window.ShellLeftEar, window.ShellRightEar })
        {
            Assert.Equal(Visibility.Collapsed, ear.Visibility);
            Assert.Equal(0, ear.Opacity);
            Assert.False(ear.HasAnimatedProperties);
        }
    }

    private static void AssertShellFits(SpotlightWindow window)
    {
        var bounds = window.Shell.TransformToAncestor(window).TransformBounds(new Rect(window.Shell.RenderSize));
        Assert.True(bounds.Left >= 0 && bounds.Right <= window.ActualWidth,
            $"Shell {bounds} exceeds window width {window.ActualWidth}");
        var clip = System.Windows.Controls.Primitives.LayoutInformation.GetLayoutClip(window.Shell);
        if (clip != null) Assert.True(clip.Bounds.Width >= window.Shell.ActualWidth - 1);
    }

    private static void WithFixture(Func<SpotlightWindowFixture, CancellationToken, Task> action) => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new SpotlightWindowFixture(new NotchSettings { EnableSpotlightHistory = false, AutoCheckUpdates = false });
        try { await action(fixture, ct); }
        finally
        {
            await ((SpotlightViewModel)fixture.Window.DataContext).Preferences.FlushAsync();
        }
    });

    private static SpotlightSearchItem ApplicationItem(SpotlightWindowFixture fixture, string name)
    {
        string path = Path.Combine(fixture.DirectoryPath, name + ".exe");
        File.WriteAllBytes(path, []);
        return new SpotlightSearchItem(name, SpotlightResultKind.Application, name + ".exe", "", path);
    }

    private sealed class EmptySearchBackend : ISpotlightSearchBackend
    {
        public bool IsWindowsSearchAvailable => true;

        public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
            string query,
            int limit,
            [EnumeratorCancellation] CancellationToken cancellationToken)
        {
            await Task.Yield();
            cancellationToken.ThrowIfCancellationRequested();
            yield return new SearchUpdate([], true, true);
        }

        public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit) => [];
        public void CancelQuery() { }
        public void UpdateLocale() { }
    }

    private sealed class MorphHost(bool snapshot, double width = 230, double height = 34) : ISpotlightMorphHost
    {
        internal bool SessionActive { get; private set; }
        internal bool MorphActive { get; private set; }
        internal List<TimeSpan> Handoffs { get; } = [];
        public (double Left, double Top, double Width, double Height, double TopCornerRadius, double BottomCornerRadius) GetSpotlightMorphRect() => (240, 0, width, height, 0, 12);
        public ImageSource? CaptureSpotlightMorphVisual()
        {
            if (!snapshot) return null;
            var bitmap = BitmapSource.Create(1, 1, 96, 96, PixelFormats.Bgra32, null, new byte[] { 0, 0, 0, 255 }, 4);
            bitmap.Freeze();
            return bitmap;
        }
        public void SetSpotlightMorphSessionActive(bool active) => SessionActive = active;
        public void SetSpotlightMorphActive(bool active) => MorphActive = active;
        public void BeginSpotlightReturnHandoff(TimeSpan duration) => Handoffs.Add(duration);
    }

    private static T Field<T>(object target, string name) => (T)target.GetType().GetField(name, Private)!.GetValue(target)!;
    private static void Invoke(object target, string method, params object?[] arguments) => target.GetType().GetMethod(method, Private)!.Invoke(target, arguments);
}
