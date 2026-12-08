using System.IO;
using VNotch.Models;

namespace VNotch.Services.Spotlight
{
    internal sealed record AiUsageSnapshot(
        long? Tokens = null,
        long? Remaining = null,
        long? Limit = null,
        string? Reset = null,
        DateTimeOffset? Updated = null);

    internal enum SearchCompleteness
    {
        Complete,
        Partial,
        Unavailable,
    }

    internal readonly record struct SearchUpdate(
        IReadOnlyList<SpotlightSearchItem> Results,
        bool IsComplete,
        bool IsImmediateComplete,
        SearchCompleteness FileCompleteness = SearchCompleteness.Complete);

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
}

namespace VNotch.Services.Clipboard
{
    public sealed class ClipboardImportLimitException()
        : IOException($"A clipboard import can contain at most {ClipboardHistoryStore.MaxImportItems} files and folders, including folder contents.");

    public sealed record ClipboardLabel(string Id, string Name)
    {
        public bool IsCustom => IsCustomId(Id);

        public static bool IsCustomId(string? id) =>
            !string.IsNullOrEmpty(id)
            && id.StartsWith("label:", StringComparison.Ordinal)
            && id.Length == 38
            && Guid.TryParseExact(id.AsSpan(6), "N", out _);
    }
}
