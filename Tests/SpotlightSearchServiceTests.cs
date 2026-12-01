using System.IO;
using System.Runtime.CompilerServices;
using VNotch.Models;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightSearchServiceTests
{
    [Fact]
    public async Task ViewModel_DoesNotPublishAStaleQuery()
    {
        var backend = new ControlledBackend();
        string usagePath = Path.Combine(Path.GetTempPath(), $"vnotch-usage-{Guid.NewGuid():N}.json");
        using var usage = new SpotlightUsageStore(usagePath);
        using var viewModel = new SpotlightViewModel(backend, usage);

        Task slowSearch = viewModel.SearchAsync("slow");
        await backend.SlowStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        await viewModel.SearchAsync("fast");
        backend.CompleteSlow(Item("slow", "Slow", @"C:\Slow", 100));
        await slowSearch;

        Assert.Equal("fast", viewModel.Query);
        Assert.Equal("Fast", Assert.Single(viewModel.Results).Title);
    }

    private static SpotlightSearchItem Item(
        string id, string title, string target, double score) =>
        new(id, SpotlightResultKind.File, title, target, target) { Score = score };

    private sealed class ControlledBackend : ISpotlightSearchBackend
    {
        private readonly TaskCompletionSource<IReadOnlyList<SpotlightSearchItem>> _slowResults =
            new(TaskCreationOptions.RunContinuationsAsynchronously);

        public bool IsWindowsSearchAvailable => true;
        public TaskCompletionSource SlowStarted { get; } =
            new(TaskCreationOptions.RunContinuationsAsynchronously);

        public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
            string query,
            int limit,
            [EnumeratorCancellation] CancellationToken cancellationToken)
        {
            if (query == "fast")
            {
                yield return new SearchUpdate([Item("fast", "Fast", @"C:\Fast", 100)], true, true);
                yield break;
            }

            SlowStarted.TrySetResult();
            IReadOnlyList<SpotlightSearchItem> slow = await _slowResults.Task.WaitAsync(cancellationToken);
            yield return new SearchUpdate(slow, true, true);
        }

        public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit) => [];
        public void CancelQuery() { }
        public void UpdateLocale() { }
        public void CompleteSlow(SpotlightSearchItem result) => _slowResults.TrySetResult([result]);
    }
}
