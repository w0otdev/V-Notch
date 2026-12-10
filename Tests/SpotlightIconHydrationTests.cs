using System.ComponentModel;
using System.IO;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Models;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection(SpotlightWindowAnimationCollection.Name)]
public sealed class SpotlightIconHydrationTests : IDisposable
{
    private readonly string _tempDir;
    private readonly string _usagePath;

    public SpotlightIconHydrationTests()
    {
        _tempDir = Path.Combine(Path.GetTempPath(), "SpotlightIconHydrationTests_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tempDir);
        _usagePath = Path.Combine(_tempDir, "spotlight-usage.json");
    }

    public void Dispose()
    {
        try { Directory.Delete(_tempDir, recursive: true); } catch { /* cleanup best-effort */ }
    }

    [Fact]
    public void SpotlightSearchItem_RaisesPropertyChanged_WhenIconIsSet()
    {
        var item = new SpotlightSearchItem("test:1", SpotlightResultKind.Application, "Test App", "App", @"C:\test.exe");
        string? changedProperty = null;

        item.PropertyChanged += (s, e) =>
        {
            changedProperty = e.PropertyName;
        };

        var bitmap = BitmapSource.Create(1, 1, 96, 96, System.Windows.Media.PixelFormats.Bgr32, null, new byte[4], 4);
        bitmap.Freeze();

        item.Icon = bitmap;

        Assert.Equal(nameof(SpotlightSearchItem.Icon), changedProperty);
        Assert.Same(bitmap, item.Icon);
    }

    [Fact]
    public async Task SpotlightViewModel_PreservesSelection_WhenResultsArePublished()
    {
        var item1 = new SpotlightSearchItem("app:1", SpotlightResultKind.Application, "App One", "App", @"C:\app1.exe") { Score = 10 };
        var item2 = new SpotlightSearchItem("app:2", SpotlightResultKind.Application, "App Two", "App", @"C:\app2.exe") { Score = 5 };

        var backend = new TestBackend(item1, item2);
        using var usage = new SpotlightUsageStore(_usagePath);
        using var vm = new SpotlightViewModel(backend, usage);

        await vm.SearchAsync("app");

        Assert.Equal(2, vm.Results.Count);
        Assert.Equal("app:1", vm.SelectedResult?.Id);

        // Select the second item
        vm.SelectedResult = vm.Results[1];
        Assert.Equal("app:2", vm.SelectedResult.Id);

        // Simulate icon update on item 2
        var bitmap = BitmapSource.Create(1, 1, 96, 96, System.Windows.Media.PixelFormats.Bgr32, null, new byte[4], 4);
        bitmap.Freeze();
        vm.Results[1].Icon = bitmap;

        // Selection must remain on item 2
        Assert.Equal("app:2", vm.SelectedResult.Id);
        Assert.Same(bitmap, vm.Results[1].Icon);
    }

    [Theory]
    [InlineData(SpotlightResultKind.File, "naive.rs", true)]
    [InlineData(SpotlightResultKind.File, "notes.txt", true)]
    [InlineData(SpotlightResultKind.File, "photo.png", false)]
    [InlineData(SpotlightResultKind.Application, "sample.exe", false)]
    public void FileVectorsAndHydratedIconsNeverOverlap(SpotlightResultKind kind, string name, bool preferVector) =>
        SharedStaTestRunner.RunAsync(async ct =>
        {
            var item = new SpotlightSearchItem("icon", kind, name, "fixture", @"C:\missing\" + name);
            using var fixture = new SpotlightWindowFixture(new NotchSettings(), searchBackend: new TestBackend(item));
            var window = fixture.Window;
            window.ShowSpotlight();
            window.SearchBox.Text = name;
            await WpfFrameWaiter.UntilAsync(() => window.ResultsList.ItemContainerGenerator.ContainerFromIndex(0) != null,
                "icon result rendered", ct);
            window.UpdateLayout();
            var row = (ListBoxItem)window.ResultsList.ItemContainerGenerator.ContainerFromIndex(0);
            var presenter = FindVisual<ContentPresenter>(row)!;
            var native = (Image)window.ResultsList.ItemTemplate.FindName("NativeResultIcon", presenter);
            var solid = (Viewbox)window.ResultsList.ItemTemplate.FindName("SolidResultIcon", presenter);
            Assert.Equal(Visibility.Visible, solid.Visibility);

            var bitmap = BitmapSource.Create(1, 1, 96, 96, PixelFormats.Bgr32, null, new byte[4], 4);
            bitmap.Freeze();
            item.Icon = bitmap;
            await WpfFrameWaiter.UntilAsync(() => ReferenceEquals(native.Source, bitmap)
                && solid.Visibility == (preferVector ? Visibility.Visible : Visibility.Collapsed),
                "hydrated icon presentation applied", ct);
            Assert.Equal(preferVector ? Visibility.Collapsed : Visibility.Visible, native.Visibility);

            typeof(SpotlightWindow).GetMethod("BindQuickActionsHeader",
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.Invoke(window, [item]);
            Assert.Equal(solid.Visibility, window.QuickActionsTargetSolidBox.Visibility);
            Assert.Equal(native.Visibility, window.QuickActionsTargetIcon.Visibility);
        });

    private static T? FindVisual<T>(DependencyObject parent) where T : DependencyObject
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is T match) return match;
            if (FindVisual<T>(child) is { } descendant) return descendant;
        }
        return null;
    }

    [Fact]
    public async Task SpotlightViewModel_RapidCancelAndDisposeDuringHydration_DoesNotThrow()
    {
        string file = Path.Combine(_tempDir, "sample.txt");
        await File.WriteAllTextAsync(file, "x");
        var items = Enumerable.Range(0, 8)
            .Select(i => new SpotlightSearchItem($"file:{i}", SpotlightResultKind.File, $"File {i}", "File", file, file) { Score = 100 - i })
            .ToArray();
        var backend = new TestBackend(items);
        using var usage = new SpotlightUsageStore(_usagePath);
        using var vm = new SpotlightViewModel(backend, usage);

        for (int i = 0; i < 15; i++)
        {
            await vm.SearchAsync("f");
            vm.CancelPendingSearch();
        }
        await Task.Delay(50);
    }

    private sealed class TestBackend(params SpotlightSearchItem[] items) : ISpotlightSearchBackend
    {
        public bool IsWindowsSearchAvailable => true;

        public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
            string query,
            int limit,
            [EnumeratorCancellation] CancellationToken cancellationToken)
        {
            await Task.Yield();
            cancellationToken.ThrowIfCancellationRequested();
            yield return new SearchUpdate(items, true, true);
        }

        public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit) => [];
        public void CancelQuery() { }
        public void UpdateLocale() { }
    }
}
