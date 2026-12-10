using VNotch.Interop;

namespace VNotch.Services;

internal static class SettingsSearchMatcher
{
    public static string Normalize(string? input) =>
        SettingsSearchNative.NormalizeUtf8(input);

    public static bool IsMatch(string sourceText, string query) =>
        SettingsSearchNative.MatchUtf8(
            mode: 1,
            titleOrSource: sourceText,
            content: null,
            combined: null,
            query: query,
            allowFuzzy: false) != 0;

    public static int GetRowMatchScore(
        string normalizedTitle,
        string normalizedContent,
        string normalizedCombined,
        string normalizedQuery,
        bool allowFuzzy = true)
    {
        if (string.IsNullOrEmpty(normalizedQuery))
        {
            return 0;
        }

        return SettingsSearchNative.MatchUtf8(
            mode: 0,
            titleOrSource: normalizedTitle,
            content: normalizedContent,
            combined: normalizedCombined,
            query: normalizedQuery,
            allowFuzzy: allowFuzzy);
    }
}
