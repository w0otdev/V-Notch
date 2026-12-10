using System.IO;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

// UI presentation snapshot of the native allowlisted catalog.
internal static class SpotlightSystemCatalog
{
    internal sealed record Entry(
        string Key,
        SpotlightResultKind Kind,
        string Target,
        string Glyph,
        string Keywords,
        bool Confirm = false)
    {
        public SpotlightSearchItem CreateItem()
        {
            int len = M09Native.ExtractCatalogFallbackLength(Keywords);
            string fallback = len < Keywords.Length ? Keywords[..len] : Keywords;
            return new($"system:{Key}", Kind,
                GetLabel($"spotlight.system.{Key}", fallback), Kind switch
                {
                    SpotlightResultKind.Settings => GetLabel("spotlight.system.settings", "Windows Settings"),
                    SpotlightResultKind.SystemAction => GetLabel("spotlight.system.actions", "System actions"),
                    _ => GetLabel("spotlight.system.tools", "Windows tools")
                }, Target, Kind == SpotlightResultKind.Application ? Target : null);
        }
    }

    internal static IReadOnlyList<Entry> Entries { get; } = Array.AsReadOnly(LauncherNative.ReadCatalog<Entry[]>());

    private static readonly IReadOnlyDictionary<string, Entry> ByTarget =
        Entries.ToDictionary(entry => entry.Target, StringComparer.OrdinalIgnoreCase);

    internal static Entry? Find(string target) => ByTarget.GetValueOrDefault(target);

    internal static bool IsKnownTarget(SpotlightSearchItem item) => Find(item.Target)?.Kind == item.Kind;

    internal static bool RequiresConfirmation(SpotlightSearchItem item) =>
        (LauncherNative.Capabilities(item.Target, (int)item.Kind) & 16) != 0;

    private static string GetLabel(string key, string fallback)
    {
        string text = Loc.Get(key);
        return M09Native.ShouldUseCatalogFallback(text, key) ? fallback : text;
    }

}
