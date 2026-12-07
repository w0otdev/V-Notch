using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal interface ISpotlightSearchBackend
{
    bool IsWindowsSearchAvailable { get; }

    IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
        string query,
        int limit,
        CancellationToken cancellationToken);

    IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit);

    void CancelQuery();

    void UpdateLocale();

    void StartWarmupInBackground() { }
}
