using System.IO;
using System.Runtime.CompilerServices;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Threading;
using VNotch.Models;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection(SpotlightWindowAnimationCollection.Name)]
public sealed class SpotlightSelectionReproTests
{
    private sealed class SectionConverter : IValueConverter
    {
        public object Convert(object value, Type targetType, object parameter, System.Globalization.CultureInfo culture) =>
            new SpotlightResultPresentation((SpotlightSearchItem)value).SectionTitle;
        public object ConvertBack(object value, Type targetType, object parameter, System.Globalization.CultureInfo culture) => throw new NotSupportedException();
    }

    [Fact]
    public void ArrowNavigation_MovesSelection_AndSurvivesDeferredPublish()
    {
        RunSta(() =>
        {
            SynchronizationContext.SetSynchronizationContext(
                new DispatcherSynchronizationContext(Dispatcher.CurrentDispatcher));

            var apps = Enumerable.Range(0, 8).Select(i => new SpotlightSearchItem(
                    $"app:{i}", SpotlightResultKind.Application, $"App {i}", "Application",
                    $"shell:AppsFolder\\App{i}!App")
            { Score = 900 - i }).ToArray();
            var backend = new InstantBackend(apps);
            var usagePath = Path.Combine(Path.GetTempPath(), $"vnotch-repro-{Guid.NewGuid():N}.json");
            using var usage = new SpotlightUsageStore(usagePath);
            using var viewModel = new SpotlightViewModel(backend, usage);

            var list = new ListBox { DataContext = viewModel };
            list.SetBinding(ListBox.ItemsSourceProperty, new Binding(nameof(viewModel.Results)));
            list.SetBinding(ListBox.SelectedItemProperty,
                new Binding(nameof(viewModel.SelectedResult)) { Mode = BindingMode.TwoWay });
            var view = CollectionViewSource.GetDefaultView(viewModel.Results);
            view.GroupDescriptions.Add(
                new PropertyGroupDescription(null, new SectionConverter()));

            Task search = viewModel.SearchAsync("app");
            PumpUntil(() => viewModel.Results.Count > 0, "instant results never published");

            Assert.Equal("app:0", (list.SelectedItem as SpotlightSearchItem)?.Id);
            Assert.Equal(0, list.SelectedIndex);

            int count = viewModel.Results.Count;
            int next = (list.SelectedIndex + 1 + count) % count;
            list.SelectedIndex = next;

            PumpUntil(() => viewModel.SelectedResult?.Id == "app:1", "selection was not transferred to ViewModel");
            Assert.Equal(1, list.SelectedIndex);
            Assert.Equal("app:1", viewModel.SelectedResult?.Id);

            PumpUntil(() => search.IsCompleted, "search never completed");
            Assert.Equal(1, list.SelectedIndex);
            Assert.Equal("app:1", viewModel.SelectedResult?.Id);

            list.SelectedIndex = 2;
            PumpUntil(() => viewModel.SelectedResult?.Id == "app:2", "selection was not transferred to ViewModel");
            Assert.Equal(2, list.SelectedIndex);
            Assert.Equal("app:2", viewModel.SelectedResult?.Id);
            if (File.Exists(usagePath)) File.Delete(usagePath);
        });
    }

    private static void PumpUntil(Func<bool> condition, string timeoutMessage)
    {
        var deadline = DateTime.UtcNow + TimeSpan.FromSeconds(5);
        while (!condition())
        {
            if (DateTime.UtcNow > deadline) throw new TimeoutException(timeoutMessage);
            var frame = new DispatcherFrame();
            Dispatcher.CurrentDispatcher.BeginInvoke(
                DispatcherPriority.Background, () => frame.Continue = false);
            Dispatcher.PushFrame(frame);
        }
    }

    private static void RunSta(Action action)
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            try { VNotch.TestSupport.BackgroundTestDesktop.AttachCurrentThread(); action(); }
            catch (Exception ex) { failure = ex; }
            finally { Dispatcher.CurrentDispatcher.InvokeShutdown(); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join(TimeSpan.FromSeconds(30));
        if (failure != null) throw failure;
    }

    private sealed class InstantBackend(IReadOnlyList<SpotlightSearchItem> items) : ISpotlightSearchBackend
    {
        public bool IsWindowsSearchAvailable => true;

        public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
            string query,
            int limit,
            [EnumeratorCancellation] CancellationToken cancellationToken)
        {
            IReadOnlyList<SpotlightSearchItem> batch = items.Where(item => item.Score > 0).Take(limit).ToArray();
            yield return new SearchUpdate(batch, false, true);
            await Task.Yield();
            yield return new SearchUpdate(batch, true, true);
        }

        public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit) => [];
        public void CancelQuery() { }
        public void UpdateLocale() { }
    }
}
