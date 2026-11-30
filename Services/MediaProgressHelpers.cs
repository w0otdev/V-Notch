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

    public static bool IsLikelyBrowserProgressSource(MediaInfo info)
    {
        if (info.Platform is MediaPlatform.YouTube or MediaPlatform.SoundCloud or MediaPlatform.Browser)
        {
            return true;
        }

        if (!string.IsNullOrWhiteSpace(info.YouTubeVideoId))
        {
            return true;
        }

        string appId = info.SourceAppId;
        if (string.IsNullOrWhiteSpace(appId))
        {
            return false;
        }

        return appId.Contains("youtube", StringComparison.OrdinalIgnoreCase) ||
               appId.Contains("chrome", StringComparison.OrdinalIgnoreCase) ||
               appId.Contains("msedge", StringComparison.OrdinalIgnoreCase) ||
               appId.Contains("firefox", StringComparison.OrdinalIgnoreCase) ||
               appId.Contains("brave", StringComparison.OrdinalIgnoreCase) ||
               appId.Contains("opera", StringComparison.OrdinalIgnoreCase);
    }

    public static bool HasLogicalSessionChanged(
        string? lastSourceAppId,
        string? lastSessionInstanceKey,
        string? currentSourceAppId,
        string? currentSessionInstanceKey)
    {
        string la = lastSourceAppId ?? string.Empty;
        string lk = lastSessionInstanceKey ?? string.Empty;
        string ca = currentSourceAppId ?? string.Empty;
        string ck = currentSessionInstanceKey ?? string.Empty;

        if (la.Length == 0 && lk.Length == 0)
        {
            return false;
        }

        if (lk.Length > 0 && ck.Length > 0)
        {
            return !string.Equals(lk, ck, StringComparison.OrdinalIgnoreCase);
        }

        return !string.Equals(la, ca, StringComparison.OrdinalIgnoreCase);
    }

    public static string FormatTime(TimeSpan time) => M10Native.FormatProgressTime(time);
}
