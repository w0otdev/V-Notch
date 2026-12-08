using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

/// <summary>
/// Lightweight presentation helpers shared by <c>MediaPlaybackView</c> and UI test fakes.
/// </summary>
internal static class MediaProgressHelpers
{
    public static void NormalizeStartupSnapshotTimestamp(MediaInfo info)
    {
        if (!info.IsPlaying || info.Position <= TimeSpan.Zero)
        {
            return;
        }

        DateTimeOffset updatedUtc = info.LastUpdated.ToUniversalTime();
        DateTimeOffset nowUtc = DateTimeOffset.UtcNow;
        if (updatedUtc > nowUtc.AddMilliseconds(250))
        {
            info.LastUpdated = nowUtc;
        }
    }

    public static bool IsLikelyBrowserProgressSource(MediaInfo info) =>
        M10Native.IsBrowserProgressSource(
            (int)info.Platform,
            !string.IsNullOrWhiteSpace(info.YouTubeVideoId),
            info.SourceAppId);

    public static bool HasLogicalSessionChanged(
        string? lastSourceAppId,
        string? lastSessionInstanceKey,
        string? currentSourceAppId,
        string? currentSessionInstanceKey) =>
        M10Native.HasLogicalSessionChanged(
            lastSourceAppId,
            lastSessionInstanceKey,
            currentSourceAppId,
            currentSessionInstanceKey);

    public static string FormatTime(TimeSpan time) => M10Native.FormatProgressTime(time);
}
