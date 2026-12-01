using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

internal sealed record PinnedAnnouncementDto(
    [property: JsonPropertyName("id")] string Id,
    [property: JsonPropertyName("number")] ulong Number,
    [property: JsonPropertyName("title")] string Title,
    [property: JsonPropertyName("summary")] string Summary,
    [property: JsonPropertyName("url")] string Url,
    [property: JsonPropertyName("category")] string Category);

internal sealed record FetchAnnouncementsResponseDto(
    [property: JsonPropertyName("announcements")] List<PinnedAnnouncementDto>? Announcements,
    [property: JsonPropertyName("totalPinned")] int TotalPinned,
    [property: JsonPropertyName("fromCache")] bool FromCache);

/// <summary>
/// Thin ABI 2.2 P/Invoke wrapper for pinned repository announcements in <c>vnotch_rust.dll</c>.
/// </summary>
internal static partial class RepoAnnouncementsNative
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true
    };

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_announcements_fetch_unseen_utf8(
        byte* reqJson,
        uint reqLen,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_announcements_mark_seen_utf8(
        byte* reqJson,
        uint reqLen,
        out uint outCount);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_announcements_parse_pinned_utf8(
        byte* htmlUtf8,
        uint htmlLen,
        out VnOwnedBytes outJson);

    internal static unsafe FetchAnnouncementsResponseDto FetchUnseen(
        string cachePath,
        string? url = null,
        bool forceRefresh = false)
    {
        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            cachePath,
            url,
            forceRefresh
        });

        VnOwnedBytes owned = default;
        try
        {
            int status;
            fixed (byte* ptr = reqBytes)
            {
                status = vn_announcements_fetch_unseen_utf8(ptr, checked((uint)reqBytes.Length), out owned);
            }

            NativeResult.RequireSuccess(status, nameof(vn_announcements_fetch_unseen_utf8));
            ReadOnlySpan<byte> span = owned.AsSpan();
            if (span.IsEmpty)
            {
                return new FetchAnnouncementsResponseDto([], 0, false);
            }

            return JsonSerializer.Deserialize<FetchAnnouncementsResponseDto>(span, JsonOptions)
                ?? new FetchAnnouncementsResponseDto([], 0, false);
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe uint MarkSeen(string cachePath, IReadOnlyList<string> ids)
    {
        if (ids.Count == 0)
        {
            return 0;
        }

        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            cachePath,
            ids
        });

        int status;
        uint count;
        fixed (byte* ptr = reqBytes)
        {
            status = vn_announcements_mark_seen_utf8(ptr, checked((uint)reqBytes.Length), out count);
        }

        NativeResult.RequireSuccess(status, nameof(vn_announcements_mark_seen_utf8));
        return count;
    }

    internal static unsafe IReadOnlyList<PinnedAnnouncementDto> ParsePinnedHtml(string html)
    {
        byte[] htmlBytes = Encoding.UTF8.GetBytes(html ?? string.Empty);
        VnOwnedBytes owned = default;
        try
        {
            int status;
            fixed (byte* ptr = htmlBytes)
            {
                status = vn_announcements_parse_pinned_utf8(ptr, checked((uint)htmlBytes.Length), out owned);
            }

            NativeResult.RequireSuccess(status, nameof(vn_announcements_parse_pinned_utf8));
            ReadOnlySpan<byte> span = owned.AsSpan();
            if (span.IsEmpty)
            {
                return [];
            }

            return JsonSerializer.Deserialize<List<PinnedAnnouncementDto>>(span, JsonOptions) ?? [];
        }
        finally
        {
            owned.Free();
        }
    }
}
