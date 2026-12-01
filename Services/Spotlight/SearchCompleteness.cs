using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal enum SearchCompleteness
{
    Complete,
    Partial,
    Unavailable
}

internal readonly record struct SearchUpdate(
    IReadOnlyList<SpotlightSearchItem> Results,
    bool IsComplete,
    bool IsImmediateComplete,
    SearchCompleteness FileCompleteness = SearchCompleteness.Complete);
