using System.IO;
using System.Runtime.CompilerServices;
using VNotch.Models;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightIncrementalSearchTests
{
    [Fact]
    public async Task LaterProviderResultsPreserveAnExplicitSelectionAndDoNotDeclareNoResultsEarly()
    {
        var deferred = new TaskCompletionSource<IReadOnlyList<SpotlightSearchItem>>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        var backend = new TwoPhaseBackend(
            query => [Item("first", 20), Item("selected", 10)],
            _ => deferred.Task);
        string usagePath = Path.Combine(Path.GetTempPath(), $"vnotch-incremental-{Guid.NewGuid():N}.json");
        await using var usage = new SpotlightUsageStore(usagePath);
        using var vm = new SpotlightViewModel(backend, usage);
        var published = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        vm.ResultsPublished += (_, _) => { if (vm.Results.Count == 2) published.TrySetResult(); };
        Task search = vm.SearchAsync("fixture");
        await published.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.True(vm.IsSearching);
        Assert.False(vm.HasNoResults);
        vm.SelectedResult = vm.Results.Single(item => item.Id == "selected");
        deferred.SetResult([Item("highest", 100), Item("first", 20), Item("selected", 10)]);
        await search.WaitAsync(TimeSpan.FromSeconds(5));

        Assert.False(vm.IsSearching);
        Assert.Equal("highest", vm.Results[0].Id);
        Assert.Equal("selected", vm.SelectedResult?.Id);
    }

    [Fact]
    public async Task EmptyImmediatePhaseClearsStaleRowsWhileDeferredSearchRemainsPending()
    {
        var deferred = new TaskCompletionSource<IReadOnlyList<SpotlightSearchItem>>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        var backend = new TwoPhaseBackend(
            query => query == "initial" ? [Item("old", 10)] : [],
            query => query == "initial" ? Task.FromResult<IReadOnlyList<SpotlightSearchItem>>([Item("old", 10)]) : deferred.Task);
        string usagePath = Path.Combine(Path.GetTempPath(), $"vnotch-empty-phase-{Guid.NewGuid():N}.json");
        await using var usage = new SpotlightUsageStore(usagePath);
        using var vm = new SpotlightViewModel(backend, usage);
        await vm.SearchAsync("initial");
        Assert.Equal("old", Assert.Single(vm.Results).Id);
        var staleRowsCleared = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        vm.ResultsPublished += (_, _) => { if (vm.Results.Count == 0) staleRowsCleared.TrySetResult(); };

        Task replacement = vm.SearchAsync("replacement");
        await staleRowsCleared.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.True(vm.IsSearching);
        Assert.False(vm.HasNoResults);
        Assert.False(replacement.IsCompleted);
        Assert.Null(vm.SelectedResult);

        deferred.SetResult([]);
        await replacement.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.False(vm.IsSearching);
        Assert.True(vm.HasNoResults);
    }

    private static SpotlightSearchItem Item(string id, double score) =>
        new(id, SpotlightResultKind.Application, id, "fixture", $"shell:AppsFolder\\{id}!App") { Score = score };

    private sealed class TwoPhaseBackend(
        Func<string, IReadOnlyList<SpotlightSearchItem>> instant,
        Func<string, Task<IReadOnlyList<SpotlightSearchItem>>> deferred) : ISpotlightSearchBackend
    {
        public bool IsWindowsSearchAvailable => true;

        public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
            string query,
            int limit,
            [EnumeratorCancellation] CancellationToken cancellationToken)
        {
            IReadOnlyList<SpotlightSearchItem> first = instant(query);
            yield return new SearchUpdate(first, false, true);
            IReadOnlyList<SpotlightSearchItem> finalItems = await deferred(query).WaitAsync(cancellationToken);
            yield return new SearchUpdate(finalItems, true, true);
        }

        public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit) => [];
        public void CancelQuery() { }
        public void UpdateLocale() { }
    }
}
