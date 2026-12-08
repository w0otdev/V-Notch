using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// Thin ABI 2.2 interop facade for stateless M10 lyrics, artwork, Spotify TOTP, and progress formatting exports in <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M10Native
{
    internal const int LyricKindTtml = 0;
    internal const int LyricKindYouTubeXml = 1;
    internal const int LyricKindTimedJsonStartEnd = 2;
    internal const int LyricKindTimedJsonDuration = 3;
    internal const int LyricKindNetEaseYrc = 4;
    internal const int LyricKindKugouKrc = 5;
    internal const int LyricKindLrc = 6;
    internal const int LyricKindNetEaseJson = 7;
    internal const int LyricKindKugouKrcRaw = 8;

    internal const int LyricEncodingUtf16Le = 1;

    internal const int TransportToggle = 0;
    internal const int TransportNext = 1;
    internal const int TransportPrev = 2;
    internal const int TransportSeek = 3;

    internal const uint BrowserTabActivate = 0;
    internal const uint BrowserTabNavigateBack = 1;

    internal const int RenderActionApplyDirect = 0;
    internal const int RenderActionHoldAnomaly = 1;
    internal const int RenderActionAnimateExternalSeek = 2;

    internal const uint RenderFlagIsVisible = 1u << 0;
    internal const uint RenderFlagIsCatchUp = 1u << 1;
    internal const uint RenderFlagIsBrowserSource = 1u << 2;
    internal const uint RenderFlagIsBrowserPlayback = 1u << 3;

    private const int Utf8StackThreshold = 256;
    private const int TimeBufferCapacity = 32;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnProgressTickPod
    {
        public long PositionTicks;
        public long DurationTicks;
        public int State;
        public byte ShowIndeterminate;
        public byte DurationJustChanged;
        public ushort Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricWordPod
    {
        public long StartTicks;
        public long EndTicks;
        public int Utf8Offset;
        public int Utf8Len;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricLinePod
    {
        public long StartTicks;
        public int Utf8Offset;
        public int Utf8Len;
        public int WordOffset;
        public int WordCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTogglePinRequest
    {
        public byte* SessionKeyUtf8;
        public uint KeyLen;
        public byte KeepOnChange;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnArtworkBoundsRequest
    {
        public byte* BgraPixels;
        public double ScaleX;
        public double ScaleY;
        public int PixelsLen;
        public int Stride;
        public int Sw;
        public int Sh;
        public int Width;
        public int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnArtworkBoundsResult
    {
        public int X;
        public int Y;
        public int W;
        public int H;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSubtitleFetchRequest
    {
        public byte* VideoIdUtf8;
        public uint IdLen;
        public byte Force;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricTimelineReq
    {
        public long* TimestampsPtr;
        public long PositionTicks;
        public uint Count;
        public uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricTimelineEval
    {
        public int ActiveIndex;
        public int NextWakeupMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVolumeSessionScoreReq
    {
        public uint Pid;
        public uint LastPid;
        public int State;
        public byte ProcessMatch;
        public byte MetadataMatch;
        public byte SameSource;
        public byte SameSession;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVolumeSessionMatchReq
    {
        public byte* DisplayNameUtf8;
        public byte* SessionIdUtf8;
        public byte* InstanceIdUtf8;
        public byte* SourceAppIdUtf8;
        public uint DisplayLen;
        public uint SessionLen;
        public uint InstanceLen;
        public uint SourceLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnProgressRenderEvalReq
    {
        public double DisplayRatio;
        public double RawTargetRatio;
        public long DurationTicks;
        public long RenderNowTicks;
        public long SuppressSeekUntilTicks;
        public long AllowBackwardUntilTicks;
        public long BlockBackwardUntilTicks;
        public long PendingAnomalySinceTicks;
        public int State;
        public uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnProgressRenderEvalOut
    {
        public double NextDisplayRatio;
        public long NextPendingAnomalyTicks;
        public long NextSuppressSeekUntilTicks;
        public int Action;
        public int Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLogicalSessionChangeReq
    {
        public byte* LastAppUtf8;
        public byte* LastKeyUtf8;
        public byte* CurrAppUtf8;
        public byte* CurrKeyUtf8;
        public uint LastAppLen;
        public uint LastKeyLen;
        public uint CurrAppLen;
        public uint CurrKeyLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMediaVolumeCommandReq
    {
        public byte* SourceAppUtf8;
        public uint* OverridePidsPtr;
        public uint SourceAppLen;
        public uint OverridePidCount;
        public uint Op;
        public float TargetVolume;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMediaVolumeResultPod
    {
        public float Volume;
        public byte IsMuted;
        public byte Succeeded;
        public ushort Pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_artwork_detect_bounds(
        VnArtworkBoundsRequest* req,
        VnArtworkBoundsResult* outBounds);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_artwork_detect_spotify_cover(
        VnArtworkBoundsRequest* req,
        VnArtworkBoundsResult* outBounds);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_progress_format_time_utf8(
        long timeTicks,
        byte* outUtf8,
        uint cap,
        uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_try_get_youtube_video_id_v2(
        byte* inputUtf8,
        uint inputLen,
        int mode,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_session_volume_compute_score_v2(
        VnVolumeSessionScoreReq* req,
        double* outScore);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_session_volume_get_process_name_candidates_v2(
        byte* sourceAppIdUtf8,
        uint len,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_session_volume_matches_source_v2(
        VnVolumeSessionMatchReq* req,
        byte* outMatches);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_session_volume_get_process_ids_v2(
        byte* sourceAppIdUtf8,
        uint len,
        VnOwnedBytes* outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_lyrics_eval_timeline_v2(
        VnLyricTimelineReq* req,
        VnLyricTimelineEval* outEval);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_lyrics_normalize_provider_order_v2(
        byte* rawUtf8,
        uint rawLen,
        byte isNull,
        VnOwnedBytes* outJoinedUtf8);

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        byte[]? rented = null;
        try
        {
            Span<byte> buf = AllocateUtf8Buf(text, ref rented, stackalloc byte[Utf8StackThreshold]);
            return callback(buf);
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    private static Span<byte> AllocateUtf8Buf(string? text, ref byte[]? rented, Span<byte> stackBuf)
    {
        if (string.IsNullOrEmpty(text))
        {
            return Span<byte>.Empty;
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        Span<byte> buf = maxBytes > stackBuf.Length
            ? (rented = ArrayPool<byte>.Shared.Rent(maxBytes))
            : stackBuf;
        int written = Encoding.UTF8.GetBytes(text, buf);
        return buf[..written];
    }

    internal static string CopyOwnedUtf8AndFree(ref VnOwnedBytes owned)
    {
        try
        {
            ReadOnlySpan<byte> span = owned.AsSpan();
            return span.IsEmpty ? string.Empty : Encoding.UTF8.GetString(span);
        }
        finally
        {
            owned.Free();
        }
    }

    internal static bool TryDetectArtworkBounds(
        ReadOnlySpan<byte> bgraPixels,
        int stride,
        int sw,
        int sh,
        int width,
        int height,
        double scaleX,
        double scaleY,
        out VnArtworkBoundsResult bounds) =>
        TryDetectArtworkRect(isSpotifyCover: false, bgraPixels, stride, sw, sh, width, height, scaleX, scaleY, out bounds);

    internal static bool TryDetectSpotifyCoverBounds(
        ReadOnlySpan<byte> bgraPixels,
        int stride,
        int sw,
        int sh,
        int width,
        int height,
        double scaleX,
        double scaleY,
        out VnArtworkBoundsResult bounds) =>
        TryDetectArtworkRect(isSpotifyCover: true, bgraPixels, stride, sw, sh, width, height, scaleX, scaleY, out bounds)
        && bounds.W > 0
        && bounds.H > 0;

    private static bool TryDetectArtworkRect(
        bool isSpotifyCover,
        ReadOnlySpan<byte> bgraPixels,
        int stride,
        int sw,
        int sh,
        int width,
        int height,
        double scaleX,
        double scaleY,
        out VnArtworkBoundsResult bounds)
    {
        bounds = default;
        fixed (byte* pPixels = bgraPixels)
        {
            var req = new VnArtworkBoundsRequest
            {
                BgraPixels = pPixels,
                ScaleX = scaleX,
                ScaleY = scaleY,
                PixelsLen = bgraPixels.Length,
                Stride = stride,
                Sw = sw,
                Sh = sh,
                Width = width,
                Height = height,
            };
            VnArtworkBoundsResult res = default;
            int rc = isSpotifyCover
                ? vn_media_artwork_detect_spotify_cover(&req, &res)
                : vn_media_artwork_detect_bounds(&req, &res);
            if (rc != (int)NativeStatus.Ok)
            {
                return false;
            }

            bounds = res;
            return true;
        }
    }

    internal static string FormatProgressTime(TimeSpan time)
    {
        byte* buf = stackalloc byte[TimeBufferCapacity];
        uint outLen = 0;
        NativeResult.RequireSuccess(
            vn_progress_format_time_utf8(time.Ticks, buf, TimeBufferCapacity, &outLen),
            nameof(vn_progress_format_time_utf8));
        return outLen > 0
            ? Encoding.UTF8.GetString(new ReadOnlySpan<byte>(buf, (int)outLen))
            : "0:00";
    }

    internal static List<LyricLine> ConvertParsedLyricsJson(JsonElement lyricsElement)
    {
        if (lyricsElement.ValueKind != JsonValueKind.Object)
        {
            return [];
        }

        string text = lyricsElement.TryGetProperty("text", out var textProp) && textProp.ValueKind == JsonValueKind.String
            ? textProp.GetString() ?? string.Empty
            : string.Empty;

        var lines = ReadLinePodsFromJson(lyricsElement);
        var words = ReadWordPodsFromJson(lyricsElement);
        if (text.Length == 0)
        {
            return BuildLyricLines(lines, words, []);
        }

        byte[] rented = ArrayPool<byte>.Shared.Rent(Encoding.UTF8.GetMaxByteCount(text.Length));
        try
        {
            int written = Encoding.UTF8.GetBytes(text, rented);
            return BuildLyricLines(lines, words, rented.AsSpan(0, written));
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static VnLyricLinePod[] ReadLinePodsFromJson(JsonElement root)
    {
        if (!root.TryGetProperty("lines", out var arr) || arr.ValueKind != JsonValueKind.Array)
        {
            return [];
        }

        var lines = new VnLyricLinePod[arr.GetArrayLength()];
        int i = 0;
        foreach (var item in arr.EnumerateArray())
        {
            lines[i++] = new VnLyricLinePod
            {
                StartTicks = item.GetProperty("start_ticks").GetInt64(),
                Utf8Offset = item.GetProperty("utf8_offset").GetInt32(),
                Utf8Len = item.GetProperty("utf8_len").GetInt32(),
                WordOffset = item.GetProperty("word_offset").GetInt32(),
                WordCount = item.GetProperty("word_count").GetInt32(),
            };
        }

        return lines;
    }

    private static VnLyricWordPod[] ReadWordPodsFromJson(JsonElement root)
    {
        if (!root.TryGetProperty("words", out var arr) || arr.ValueKind != JsonValueKind.Array)
        {
            return [];
        }

        var words = new VnLyricWordPod[arr.GetArrayLength()];
        int i = 0;
        foreach (var item in arr.EnumerateArray())
        {
            words[i++] = new VnLyricWordPod
            {
                StartTicks = item.GetProperty("start_ticks").GetInt64(),
                EndTicks = item.GetProperty("end_ticks").GetInt64(),
                Utf8Offset = item.GetProperty("utf8_offset").GetInt32(),
                Utf8Len = item.GetProperty("utf8_len").GetInt32(),
            };
        }

        return words;
    }

    private static List<LyricLine> BuildLyricLines(
        VnLyricLinePod[] lines,
        VnLyricWordPod[] words,
        ReadOnlySpan<byte> textUtf8)
    {
        var result = new List<LyricLine>(lines.Length);
        for (int i = 0; i < lines.Length; i++)
        {
            VnLyricLinePod line = lines[i];
            if (line.Utf8Offset < 0 || line.Utf8Len < 0 || line.Utf8Offset + line.Utf8Len > textUtf8.Length)
            {
                continue;
            }

            ReadOnlySpan<byte> lineUtf8 = textUtf8.Slice(line.Utf8Offset, line.Utf8Len);
            string lineText = Encoding.UTF8.GetString(lineUtf8);
            LyricWord[]? lineWords = BuildLineWords(lineUtf8, words, line.WordOffset, line.WordCount);
            result.Add(new LyricLine(TimeSpan.FromTicks(line.StartTicks), lineText, lineWords));
        }

        return result;
    }

    private static LyricWord[]? BuildLineWords(
        ReadOnlySpan<byte> lineUtf8,
        VnLyricWordPod[] allWords,
        int wordOffset,
        int wordCount)
    {
        if (wordCount <= 0 || wordOffset < 0 || wordOffset + wordCount > allWords.Length)
        {
            return null;
        }

        var result = new LyricWord[wordCount];
        for (int i = 0; i < wordCount; i++)
        {
            VnLyricWordPod w = allWords[wordOffset + i];
            int charOffset = 0;
            int charLen = 0;
            if (w.Utf8Offset >= 0 && w.Utf8Len >= 0 && w.Utf8Offset + w.Utf8Len <= lineUtf8.Length)
            {
                charOffset = Encoding.UTF8.GetCharCount(lineUtf8[..w.Utf8Offset]);
                charLen = Encoding.UTF8.GetCharCount(lineUtf8.Slice(w.Utf8Offset, w.Utf8Len));
            }

            result[i] = new LyricWord(
                TimeSpan.FromTicks(w.StartTicks),
                TimeSpan.FromTicks(w.EndTicks),
                charOffset,
                charLen);
        }

        return result;
    }

    internal static string? ExtractYouTubeVideoId(string? input, int mode = 2)
    {
        if (string.IsNullOrWhiteSpace(input))
        {
            return null;
        }

        string id = WithUtf8(input, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* pIn = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_media_try_get_youtube_video_id_v2(pIn, (uint)utf8.Length, mode, &owned),
                    nameof(vn_media_try_get_youtube_video_id_v2));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });
        return string.IsNullOrEmpty(id) ? null : id;
    }

    internal static double ComputeVolumeSessionScore(in VnVolumeSessionScoreReq req)
    {
        double score = 0;
        fixed (VnVolumeSessionScoreReq* pReq = &req)
        {
            NativeResult.RequireSuccess(
                vn_media_session_volume_compute_score_v2(pReq, &score),
                nameof(vn_media_session_volume_compute_score_v2));
        }

        return score;
    }

    internal static HashSet<string> GetVolumeProcessNameCandidates(string? sourceAppId)
    {
        var result = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        if (string.IsNullOrWhiteSpace(sourceAppId))
        {
            return result;
        }

        string joined = WithUtf8(sourceAppId, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* pSrc = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_media_session_volume_get_process_name_candidates_v2(pSrc, (uint)utf8.Length, &owned),
                    nameof(vn_media_session_volume_get_process_name_candidates_v2));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

        foreach (string item in joined.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            result.Add(item);
        }

        return result;
    }

    internal static bool VolumeSessionMatchesSource(
        string? displayName,
        string? sessionId,
        string? instanceId,
        string? sourceAppId)
    {
        if (string.IsNullOrWhiteSpace(sourceAppId))
        {
            return false;
        }

        byte[]? rDisp = null, rSid = null, rIid = null, rSrc = null;
        try
        {
            Span<byte> disp = AllocateUtf8Buf(displayName, ref rDisp, stackalloc byte[Utf8StackThreshold]);
            Span<byte> sid = AllocateUtf8Buf(sessionId, ref rSid, stackalloc byte[Utf8StackThreshold]);
            Span<byte> iid = AllocateUtf8Buf(instanceId, ref rIid, stackalloc byte[Utf8StackThreshold]);
            Span<byte> src = AllocateUtf8Buf(sourceAppId, ref rSrc, stackalloc byte[Utf8StackThreshold]);
            return MatchVolumeSourceNative(disp, sid, iid, src);
        }
        finally
        {
            ReturnRented(rDisp);
            ReturnRented(rSid);
            ReturnRented(rIid);
            ReturnRented(rSrc);
        }
    }

    private static bool MatchVolumeSourceNative(
        ReadOnlySpan<byte> disp,
        ReadOnlySpan<byte> sid,
        ReadOnlySpan<byte> iid,
        ReadOnlySpan<byte> src)
    {
        byte matches = 0;
        fixed (byte* pDisp = disp, pSid = sid, pIid = iid, pSrc = src)
        {
            var req = new VnVolumeSessionMatchReq
            {
                DisplayNameUtf8 = pDisp,
                SessionIdUtf8 = pSid,
                InstanceIdUtf8 = pIid,
                SourceAppIdUtf8 = pSrc,
                DisplayLen = (uint)disp.Length,
                SessionLen = (uint)sid.Length,
                InstanceLen = (uint)iid.Length,
                SourceLen = (uint)src.Length,
            };
            NativeResult.RequireSuccess(
                vn_media_session_volume_matches_source_v2(&req, &matches),
                nameof(vn_media_session_volume_matches_source_v2));
        }

        return matches != 0;
    }

    private static void ReturnRented(byte[]? rented)
    {
        if (rented is not null)
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static HashSet<uint> GetVolumeProcessIds(string? sourceAppId)
    {
        if (string.IsNullOrWhiteSpace(sourceAppId))
        {
            return [];
        }

        return WithUtf8<HashSet<uint>>(sourceAppId, utf8 =>
        {
            VnOwnedBytes owned = default;
            try
            {
                fixed (byte* pSrc = utf8)
                {
                    NativeResult.RequireSuccess(
                        vn_media_session_volume_get_process_ids_v2(pSrc, (uint)utf8.Length, &owned),
                        nameof(vn_media_session_volume_get_process_ids_v2));
                }

                ReadOnlySpan<byte> span = owned.AsSpan();
                if (span.IsEmpty)
                {
                    return [];
                }

                uint[]? pids = JsonSerializer.Deserialize<uint[]>(span);
                return pids is { Length: > 0 } ? [.. pids] : [];
            }
            finally
            {
                owned.Free();
            }
        });
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_progress_eval_render_v2(
        VnProgressRenderEvalReq* req,
        VnProgressRenderEvalOut* outEval);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_progress_clamp_seek_v2(
        long targetTicks,
        long durationTicks,
        long* outClampedTicks);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_is_browser_progress_source_v2(
        int platformAndYtFlag,
        byte* appIdUtf8,
        uint appIdLen,
        byte* outIsBrowser);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_has_logical_session_changed_v2(
        VnLogicalSessionChangeReq* req,
        byte* outChanged);

    internal static VnProgressRenderEvalOut EvalProgressRender(in VnProgressRenderEvalReq req)
    {
        VnProgressRenderEvalReq localReq = req;
        VnProgressRenderEvalOut outEval = default;
        NativeResult.RequireSuccess(
            vn_media_progress_eval_render_v2(&localReq, &outEval),
            nameof(vn_media_progress_eval_render_v2));
        return outEval;
    }

    internal static long ClampUserSeekTargetTicks(long targetTicks, long durationTicks)
    {
        long clamped = 0;
        NativeResult.RequireSuccess(
            vn_media_progress_clamp_seek_v2(targetTicks, durationTicks, &clamped),
            nameof(vn_media_progress_clamp_seek_v2));
        return clamped;
    }

    internal static bool IsBrowserProgressSource(int platform, bool hasYouTubeId, string? sourceAppId)
    {
        int packed = (platform & 0xFFFF) | (hasYouTubeId ? (1 << 16) : 0);
        byte[]? rented = null;
        try
        {
            Span<byte> utf8 = AllocateUtf8Buf(sourceAppId, ref rented, stackalloc byte[Utf8StackThreshold]);
            byte isBrowser = 0;
            byte dummy = 0;
            fixed (byte* pApp = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_media_is_browser_progress_source_v2(
                        packed,
                        utf8.IsEmpty ? &dummy : pApp,
                        (uint)utf8.Length,
                        &isBrowser),
                    nameof(vn_media_is_browser_progress_source_v2));
            }

            return isBrowser != 0;
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal static bool HasLogicalSessionChanged(
        string? lastSourceAppId,
        string? lastSessionInstanceKey,
        string? currentSourceAppId,
        string? currentSessionInstanceKey)
    {
        byte[]? rLa = null, rLk = null, rCa = null, rCk = null;
        try
        {
            Span<byte> la = AllocateUtf8Buf(lastSourceAppId, ref rLa, stackalloc byte[Utf8StackThreshold]);
            Span<byte> lk = AllocateUtf8Buf(lastSessionInstanceKey, ref rLk, stackalloc byte[Utf8StackThreshold]);
            Span<byte> ca = AllocateUtf8Buf(currentSourceAppId, ref rCa, stackalloc byte[Utf8StackThreshold]);
            Span<byte> ck = AllocateUtf8Buf(currentSessionInstanceKey, ref rCk, stackalloc byte[Utf8StackThreshold]);
            byte changed = 0;
            byte dummy = 0;
            fixed (byte* pLa = la, pLk = lk, pCa = ca, pCk = ck)
            {
                var req = new VnLogicalSessionChangeReq
                {
                    LastAppUtf8 = la.IsEmpty ? &dummy : pLa,
                    LastKeyUtf8 = lk.IsEmpty ? &dummy : pLk,
                    CurrAppUtf8 = ca.IsEmpty ? &dummy : pCa,
                    CurrKeyUtf8 = ck.IsEmpty ? &dummy : pCk,
                    LastAppLen = (uint)la.Length,
                    LastKeyLen = (uint)lk.Length,
                    CurrAppLen = (uint)ca.Length,
                    CurrKeyLen = (uint)ck.Length,
                };
                NativeResult.RequireSuccess(
                    vn_media_has_logical_session_changed_v2(&req, &changed),
                    nameof(vn_media_has_logical_session_changed_v2));
            }

            return changed != 0;
        }
        finally
        {
            ReturnRented(rLa);
            ReturnRented(rLk);
            ReturnRented(rCa);
            ReturnRented(rCk);
        }
    }

    internal static VnLyricTimelineEval EvalLyricTimeline(
        ReadOnlySpan<long> timestampsTicks,
        long positionTicks,
        bool playing,
        bool hasWordKaraoke)
    {
        uint flags = (playing ? 1u : 0u) | (hasWordKaraoke ? 2u : 0u);
        long dummy = 0;
        VnLyricTimelineEval eval = default;
        fixed (long* pTs = timestampsTicks)
        {
            var req = new VnLyricTimelineReq
            {
                TimestampsPtr = timestampsTicks.IsEmpty ? &dummy : pTs,
                PositionTicks = positionTicks,
                Count = (uint)timestampsTicks.Length,
                Flags = flags,
            };
            NativeResult.RequireSuccess(
                vn_lyrics_eval_timeline_v2(&req, &eval),
                nameof(vn_lyrics_eval_timeline_v2));
        }

        return eval;
    }

    internal static string[] NormalizeLyricsProviderOrder(string? order)
    {
        string joined = WithUtf8(order ?? string.Empty, utf8 =>
        {
            VnOwnedBytes owned = default;
            byte dummy = 0;
            fixed (byte* pRaw = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_lyrics_normalize_provider_order_v2(
                        utf8.IsEmpty ? &dummy : pRaw,
                        (uint)utf8.Length,
                        order is null ? (byte)1 : (byte)0,
                        &owned),
                    nameof(vn_lyrics_normalize_provider_order_v2));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });
        return string.IsNullOrEmpty(joined)
            ? []
            : joined.Split('\n', System.StringSplitOptions.RemoveEmptyEntries);
    }
}
