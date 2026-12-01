using System;
using System.Collections.Generic;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin async facade over Rust pinned GitHub Discussions announcements fetcher and local seen-state.
/// </summary>
internal static class RepoAnnouncementService
{
    private const string CacheFileName = "announcements-cache.json";

    internal static string DefaultCachePath => Path.Combine(AppPaths.LocalAppDataRoot, CacheFileName);

    internal static Task<IReadOnlyList<PinnedAnnouncementDto>> FetchUnseenAsync(
        bool forceRefresh = false,
        CancellationToken cancellationToken = default)
    {
        return Task.Run<IReadOnlyList<PinnedAnnouncementDto>>(() =>
        {
            cancellationToken.ThrowIfCancellationRequested();
            var response = RepoAnnouncementsNative.FetchUnseen(DefaultCachePath, url: null, forceRefresh: forceRefresh);
            return response.Announcements ?? [];
        }, cancellationToken);
    }

    internal static void MarkSeen(string announcementId)
    {
        if (string.IsNullOrWhiteSpace(announcementId))
        {
            return;
        }

        try
        {
            _ = RepoAnnouncementsNative.MarkSeen(DefaultCachePath, [announcementId]);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("ANNOUNCEMENT", $"Failed to record seen announcement '{announcementId}': {ex.Message}");
        }
    }
}
