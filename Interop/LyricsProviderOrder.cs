using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin presentation constants and Rust FFI normalization facade for the Settings lyrics-provider priority list.
/// </summary>
internal static class LyricsProviderOrder
{
    internal const string BiniLyrics = "BiniLyrics";
    internal const string BetterLyrics = "BetterLyrics";
    internal const string BetterLyricsPortato = "BetterLyrics Portato";
    internal const string PaxSenix = "PaxSenix";
    internal const string PaxSenixSpotify = "PaxSenix: Spotify";
    internal const string PaxSenixMusixmatch = "PaxSenix: Musixmatch";
    internal const string LyricsPlus = "LyricsPlus";
    internal const string SimpMusic = "SimpMusic";
    internal const string Unison = "Unison";
    internal const string YouTubeCaptions = "YouTube captions";
    internal const string YouTubeMusic = "YouTube Music";
    internal const string Megalobiz = "Megalobiz";
    internal const string KuGou = "KuGou";
    internal const string Lrclib = "LRCLIB";
    internal const string Musixmatch = "Musixmatch";
    internal const string Genius = "Genius";
    internal const string Qobuzify = "Qobuzify";
    internal const string Default =
        "BiniLyrics,BetterLyrics,BetterLyrics Portato,PaxSenix,PaxSenix: Spotify,PaxSenix: Musixmatch,LyricsPlus,SimpMusic,Unison,YouTube captions,YouTube Music,Megalobiz,KuGou,LRCLIB,Musixmatch,Genius,Qobuzify";

    internal static string[] Normalize(string? order) =>
        M10Native.NormalizeLyricsProviderOrder(order);
}
