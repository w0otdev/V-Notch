namespace VNotch.Services;

/// <summary>
/// Presentation constants and normalization helper for the Settings lyrics-provider priority list.
/// </summary>
internal static class LyricsProviderOrder
{
    internal const string Amll = "AMLL TTML DB";
    internal const string NetEase = "NetEase";
    internal const string Kugou = "Kugou";
    internal const string QqMusic = "QQ Music";
    internal const string Lrclib = "LRCLIB";
    internal const string LrcMux = "lrc mux";
    internal const string Default = "AMLL TTML DB,NetEase,Kugou,QQ Music,LRCLIB,lrc mux";
    internal const string Legacy = "LRCLIB,lrc mux";

    private static readonly string[] CanonicalNames =
    [
        Amll,
        NetEase,
        Kugou,
        QqMusic,
        Lrclib,
        LrcMux,
    ];

    internal static string[] Normalize(string? order)
    {
        if (string.IsNullOrWhiteSpace(order) ||
            string.Equals(order, "LRCLIB,NetEase,lrc mux", StringComparison.Ordinal) ||
            string.Equals(order, "NetEase,Kugou,QQ Music,LRCLIB,lrc mux", StringComparison.Ordinal))
        {
            return [.. CanonicalNames];
        }

        var result = new List<string>(CanonicalNames.Length);
        var seen = new HashSet<string>(StringComparer.Ordinal);

        foreach (string rawToken in order.Split(',', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries))
        {
            string? match = CanonicalNames.FirstOrDefault(c => string.Equals(c, rawToken, StringComparison.Ordinal));
            if (match is not null && seen.Add(match))
            {
                result.Add(match);
            }
        }

        foreach (string name in CanonicalNames)
        {
            if (seen.Add(name))
            {
                result.Add(name);
            }
        }

        return [.. result];
    }
}
