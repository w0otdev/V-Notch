using System;
using System.Collections.Generic;
using System.IO;
using System.Net.Http;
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

    internal static async Task<IReadOnlyList<PinnedAnnouncementDto>> FetchUnseenAsync(
        bool forceRefresh = false,
        CancellationToken cancellationToken = default)
    {
        if (!NetworkPrivacy.Current.IsAllowed(NetworkFeature.Updates))
        {
            return [];
        }

        CancellationToken privacyToken;
        try
        {
            privacyToken = NetworkPrivacy.Current.Acquire(NetworkFeature.Updates);
        }
        catch (HttpRequestException)
        {
            return [];
        }

        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, privacyToken);
        return await Task.Run<IReadOnlyList<PinnedAnnouncementDto>>(() =>
        {
            linked.Token.ThrowIfCancellationRequested();
            var response = RepoAnnouncementsNative.FetchUnseen(DefaultCachePath, url: null, forceRefresh: forceRefresh);
            linked.Token.ThrowIfCancellationRequested();
            return response.Announcements ?? [];
        }, linked.Token).ConfigureAwait(false);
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
