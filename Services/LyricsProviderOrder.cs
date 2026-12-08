using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin presentation constants and Rust FFI normalization facade for the Settings lyrics-provider priority list.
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

    internal static string[] Normalize(string? order) =>
        M10Native.NormalizeLyricsProviderOrder(order);
}
