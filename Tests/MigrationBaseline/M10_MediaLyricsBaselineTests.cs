using System;
using System.Buffers;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using System.Xml;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M10_MediaLyricsBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    private readonly string _tempRoot;

    public M10_MediaLyricsBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m10-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of isolated temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m10-media-lyrics", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m10-media-lyrics.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    // =========================================================================
    // Native Structs & P/Invoke Declarations for Direct Boundary Characterization
    // =========================================================================

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnLyricWord
    {
        public long Start;
        public long End;
        public int Offset;
        public int Length;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnLyricLine
    {
        public long Start;
        public int Offset;
        public int Length;
        public int WordOffset;
        public int WordCount;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private unsafe struct VnYoutubeJsonRow
    {
        public fixed int Offset[5];
        public fixed int Length[5];
        public long Ticks;
        public int Flags;
    }

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_parse(
        byte* bytes, int length, int encoding, int kind,
        out long handle, out VnLyricLine* lines, out int count, out VnLyricWord* words, out char* text);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_lyrics_parsed_close(long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_parse_enhanced(
        char* source, int length, long time,
        char* output, int capacity, out int written,
        VnLyricWord* words, int wordCapacity, out int count);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_try_parse_lrc_line(
        char* rawLine, int rawLineLen,
        out long outTicks, out int outTextStart, out int outTextLen, out byte outOk);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_contains_whole_phrase(
        char* text, int textLen, char* phrase, int phraseLen, out byte outContains);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_is_generic_platform_name(
        char* artist, int artistLen, out byte outIsGeneric);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_clean_artist_span(
        char* artist, int artistLen, out int outStart, out int outLength);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_normalize_for_matching(
        char* textPtr, int textLen, char* outBuf, int outCap, out int outWritten);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_strip_title_extras(
        char* titlePtr, int titleLen, byte isTurkic, char* outBuf, int outCap, out int outWritten);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_is_credit_header_line(
        char* textPtr, int textLen, long timeTicks, out byte outIsCredit);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_decode_krc_payload(
        byte* rawBytes, int rawLen, byte* outZlibBytes, out int outZlibLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_brightness_apply(
        byte* pixels, int byteCount, out byte outModified);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_lyrics_provider_order_parse(
        char* raw, int rawLen, byte isNull, byte* outIndices, int cap, out int outCount);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_youtube_parse_utf8(
        byte* bytes, int length, int kind, char* expected, int expectedLength,
        out long handle, out VnYoutubeJsonRow* rows, out int count, out char* characters, out byte hasCollection);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_youtube_parsed_close(long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_youtube_extract_api_key_utf8(
        byte* bytes, int length, char* output, int capacity, out int written);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_youtube_subtitle_normalize_cue_text(
        char* rawText, int rawLen, byte stripXmlTags, char* outBuf, int outCap, out int outWritten);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_youtube_subtitle_clamp_timestamp_ticks(
        long rawMs, double rawSeconds, byte useSeconds, out long outTicks, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_youtube_subtitle_determine_is_auto_generated(
        char* kind, int kindLen, char* vssId, int vssIdLen,
        char* baseUrl, int baseUrlLen, char* name, int nameLen,
        byte jsonIsAuto, byte jsonIsAsr, out byte outIsAuto);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_metadata_extract_youtube_video_id(
        char* input, int inputLen, byte mode, out int outStart, out int outLen, out byte outFound);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_metadata_format_spotify_artists(
        char* rawArtist, int rawArtistLen, char* primaryArtist, int primaryArtistLen,
        char* candTitle, int candTitleLen, char* expTitle, int expTitleLen,
        long candDurMs, long expDurMs, char* outBuf, int outCap, out int outLen, out int outScore);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_media_title_watch_create(IntPtr signal, out long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_title_watch_set_source(
        long handle, char* sourceApp, int sourceAppLen, out byte outActive);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_media_title_watch_close(long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_media_source_cache_resolve_capacity(
        int capacity, int defaultCapacity, out int outCapacity);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_media_source_cache_should_evict(
        int currentCount, int capacity, byte hasLast, out byte outEvict);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_session_volume_matches_source(
        char* displayPtr, int displayLen, char* sessionIdPtr, int sessionIdLen,
        char* instanceIdPtr, int instanceIdLen, char* sourceAppPtr, int sourceAppLen,
        out byte outMatches);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_media_session_volume_compute_score(
        byte processMatch, byte metadataMatch, byte sameSource,
        uint pid, uint lastPid, byte sameSession, int state, out double outScore);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_transport_should_rewind_track(
        long currentPosTicks, long startTimeTicks, long endTimeTicks, byte hasTimeline,
        long nowUtcTicks, long lastRewindUtcTicks,
        char* lastSessionId, int lastSessionLen, char* currentSessionId, int currentSessionLen,
        out long outStartTargetTicks, out double outRelativeSeconds, out byte outShouldRewind);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_transport_clamp_seek_target(
        long targetTicks, long endTimeTicks, long* outClampedTicks);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_artwork_detect_content_bounds(
        byte* pixels, int pixelsLen, int stride, int sw, int sh,
        int width, int height, double scaleX, double scaleY,
        out int outX, out int outY, out int outW, out int outH);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_media_artwork_compute_square_crop_metrics(
        int width, int height, out double outAspect, out int outSquareSize, out int outCenterX, out int outCenterY);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_mediaactivator_normalize_title(
        char* val, int valLen, char* outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_mediaactivator_score_tab_item(
        char* tabTitle, int tabTitleLen, char* tabHelp, int tabHelpLen,
        char* track, int trackLen, char* artist, int artistLen,
        char* ytTitle, int ytTitleLen, char* ytVideoId, int ytVideoIdLen,
        char* mediaSrc, int mediaSrcLen, int platform, out int outScore);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_mediaactivator_score_window(
        char* title, int titleLen, char* procName, int procLen,
        char* track, int trackLen, char* artist, int artistLen,
        char* mediaSrc, int mediaSrcLen, int platform,
        byte isVideoSource, byte isPipTitle, out int outScore);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_session_scorer_score(void* x, int* outScore);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_session_switch_should_hold(void* inputs, byte* outShouldHold);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_timeline_solver_solve(void* x, void* outRes);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_progress_engine_normalize_playback_rate(
        double reportedRate, byte isYouTube, out double outRate);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_engine_predict_position(
        long basePosTicks, long baseTimeTicks, long nowUtcTicks,
        double playbackRate, byte isIndeterminate, byte isPlaying, int state, long* outPredictedTicks);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_engine_clamp_position(
        long posTicks, long durTicks, long* outClampedTicks);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_engine_did_duration_change(
        long prevTicks, long currTicks, byte isYouTube, byte* outChanged);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_engine_smooth_correction(
        long diffTicks, long predictedNowTicks, long durTicks, byte isYouTube, long* outCorrectedTicks);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_browser_media_eval_likely_youtube_ad(
        byte isBrowserSession, byte hasStableTrack,
        char* lastSourcePtr, int lastSourceLen,
        char* lastSessionKeyPtr, int lastSessionKeyLen,
        char* curSessionKeyPtr, int curSessionKeyLen,
        char* curTrackPtr, int curTrackLen,
        long curDurationTicks, byte hasYouTubeWindow, byte curTrackMatchesYouTubeWindow,
        long transitionStartedUtcTicks, long nowUtcTicks, void* outDecision);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_catalog_select_utf8(
        byte* bytes, int length, int kind,
        char* title, int titleLength, char* artist, int artistLength,
        char* album, int albumLength, long milliseconds,
        byte* context, int contextLength, long candidateId,
        char* output, int capacity, out int written,
        char* key, int keyCapacity, out int keyWritten,
        out long id, out int apiCode, out int score);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_spotify_canvas_build_request(
        byte* trackIdUtf8, int trackIdLen, byte* outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_spotify_canvas_extract_next_candidate(
        byte* protobufPtr, int protobufLen, ref int ioOuterOffset,
        out int outUrlOffset, out int outUrlLen, out byte outFound);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_spotify_canvas_is_trusted_uri_parts(
        char* scheme, int schemeLen, char* host, int hostLen, char* absPath, int absPathLen, out byte outTrusted);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_timeline_policy_has_finite_duration(long durationTicks, out byte outFinite);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_timeline_policy_is_indeterminate(long durationTicks, byte reportedIndeterminate, out byte outIndeterminate);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_browser_media_eval_youtube_junk_metadata(
        byte isBrowserSession, byte hasStableTrack, char* lastSourcePtr, int lastSourceLen,
        byte hasYouTubeWindow, long transitionStartedUtcTicks, long nowUtcTicks, void* outDecision);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_browser_media_should_carry_youtube_source(
        byte isBrowserSession, char* hintPtr, int hintLen, char* lastSourcePtr, int lastSourceLen,
        char* stableSourcePtr, int stableSourceLen, byte isCompletingAdTransition, byte* outCarry);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_platform_detect_from_app_id(char* appPtr, int appLen, out int outPlatform);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_platform_is_browser_app(char* appPtr, int appLen, out byte outIsBrowser);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_platform_extract_title_from_window(
        char* titlePtr, int titleLen, char* fallbackPtr, int fallbackLen, char* outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_platform_parse_spotify_title(
        char* titlePtr, int titleLen, char* outArtistBuf, int outArtistCap, out int outArtistLen,
        char* outTrackBuf, int outTrackCap, out int outTrackLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_platform_parse_soundcloud_title(
        char* titlePtr, int titleLen, char* outArtistBuf, int outArtistCap, out int outArtistLen,
        char* outTrackBuf, int outTrackCap, out int outTrackLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_heuristics_build_track_identity(
        char* trackPtr, int trackLen, char* artistPtr, int artistLen, char* outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_media_heuristics_is_ignored_source_app(
        char* appPtr, int appLen, out byte outIgnored);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_soundcloud_extract_track_url(
        char* textPtr, int textLen, char* outBuf, int outCap, out int outLen, out byte outFound);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_youtube_parse_iso8601_duration_ticks(
        char* isoPtr, int isoLen, out long outTicks);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_pip_is_pip_title(char* titlePtr, int titleLen, out byte outIsPip);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_pip_is_known_browser_process(char* procPtr, int procLen, out byte outIsBrowser);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_wtscanner_matches_platform_title(char* titlePtr, int titleLen, out byte outMatches);

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnBrowserAdDecisionLegacy
    {
        public byte ShouldHold;
        public long TransitionStartedUtcTicks;
        public byte WasTransitionActive;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSessionScoreInputsLegacy
    {
        public byte HasTitle, HasArtist, HasThumbnail, ArtistIsNonGeneric, IsSpotify, IsMusic, IsYouTube, IsBrowser;
        public byte IsOsCurrent, DedicatedMusicAppPlaying, IsActive, HasPlayStartAge;
        public double PlayStartAgeSeconds;
        public byte HasLatestPlayingAge;
        public double LatestPlayingAgeSeconds;
        public byte HasLastPlayingIdle;
        public double LastPlayingIdleSeconds;
        public byte HasTimelineAge;
        public double TimelineAgeSeconds;
        public byte TimelineBoost, TimelinePenalty;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSessionSwitchInputsLegacy
    {
        public byte CurrentIsPremium, BestIsOsCurrent, BestIsRecentLatestPlayback, CurrentStillPlaying, BestHasFreshTimeline;
        public double PendingElapsedSeconds;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnTimelineSolveInputsLegacy
    {
        public long StartTimeTicks, EndTimeTicks, MaxSeekTimeTicks, PositionTicks;
        public long LastUpdatedUtcTicks, LastUpdatedOffsetTicks;
        public byte IsInitialOrBigChange, IsNewTrack, IsBrowserTimelineTrack, IsLiveTimeline, IsPlaying;
        public double PlaybackRate;
        public long NowUtcTicks, NowOffsetTicks;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnTimelineSolveResultLegacy
    {
        public long PositionTicks, DurationTicks, LastUpdatedUtcTicks, LastUpdatedOffsetTicks;
        public byte IsIndeterminate;
    }

    // =========================================================================
    // Test Doubles (Headless, Deterministic)
    // =========================================================================

    private sealed class StubAudioVolume : IMediaAudioVolume
    {
        public float Volume { get; set; } = 0.5f;
        public bool Mute { get; set; }
        public bool IsActive { get; set; } = true;
        public bool Disposed { get; private set; }
        public void Dispose() => Disposed = true;
    }

    // =========================================================================
    // 1. Lyrics Parsing, Normalization, Brightness & Provider Order
    // =========================================================================

    private static unsafe List<LyricLine> ParseLyricsViaAbi21(ReadOnlySpan<byte> bytes, int kind, int encoding = 0)
    {
        if (bytes.IsEmpty) return [];
        fixed (byte* pBytes = bytes)
        {
            Assert.Equal(VnOk, vn_lyrics_parse(pBytes, bytes.Length, encoding, kind, out long handle, out VnLyricLine* lines, out int count, out VnLyricWord* words, out char* text));
            try
            {
                var result = new List<LyricLine>(count);
                for (int i = 0; i < count; i++)
                {
                    VnLyricLine ln = lines[i];
                    string lineText = new(text, ln.Offset, ln.Length);
                    LyricWord[]? lineWords = null;
                    if (ln.WordCount > 0)
                    {
                        lineWords = new LyricWord[ln.WordCount];
                        for (int w = 0; w < ln.WordCount; w++)
                        {
                            VnLyricWord wd = words[ln.WordOffset + w];
                            lineWords[w] = new LyricWord(TimeSpan.FromTicks(wd.Start), TimeSpan.FromTicks(wd.End), wd.Offset, wd.Length);
                        }
                    }

                    result.Add(new LyricLine(TimeSpan.FromTicks(ln.Start), lineText, lineWords));
                }

                return result;
            }
            finally
            {
                Assert.Equal(VnOk, vn_lyrics_parsed_close(handle));
            }
        }
    }

    private static List<LyricLine> ParseLrcViaAbi21(string lrc) =>
        ParseLyricsViaAbi21(Encoding.UTF8.GetBytes(lrc), kind: 6);

    [Fact]
    public void Golden_LyricsParsing_LrcEnhancedTtmlAndTimedJson_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("lyrics-parsing-cases.json");
        var root = doc.RootElement;

        foreach (var lrcCase in root.GetProperty("lrcCases").EnumerateArray())
        {
            string lrc = lrcCase.GetProperty("lrc").GetString()!;
            var lines = ParseLrcViaAbi21(lrc);
            var expected = lrcCase.GetProperty("expectedLines").EnumerateArray().ToArray();
            Assert.Equal(expected.Length, lines.Count);
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.Equal(expected[i].GetProperty("timeMs").GetInt64(), (long)lines[i].Time.TotalMilliseconds);
                Assert.Equal(expected[i].GetProperty("text").GetString(), lines[i].Text);
                if (expected[i].TryGetProperty("words", out var wordsProp))
                {
                    var expWords = wordsProp.EnumerateArray().ToArray();
                    Assert.NotNull(lines[i].Words);
                    Assert.Equal(expWords.Length, lines[i].Words!.Length);
                    for (int w = 0; w < expWords.Length; w++)
                    {
                        Assert.Equal(expWords[w].GetProperty("startMs").GetInt64(), (long)lines[i].Words![w].Start.TotalMilliseconds);
                        Assert.Equal(expWords[w].GetProperty("endMs").GetInt64(), (long)lines[i].Words![w].End.TotalMilliseconds);
                        Assert.Equal(expWords[w].GetProperty("offset").GetInt32(), lines[i].Words![w].Offset);
                        Assert.Equal(expWords[w].GetProperty("length").GetInt32(), lines[i].Words![w].Length);
                    }
                }
            }
        }

        foreach (var ttmlCase in root.GetProperty("ttmlCases").EnumerateArray())
        {
            byte[] xmlBytes = Encoding.UTF8.GetBytes(ttmlCase.GetProperty("xml").GetString()!);
            var lines = ParseLyricsViaAbi21(xmlBytes, kind: 0);
            var expLines = ttmlCase.GetProperty("expectedLines").EnumerateArray().ToArray();
            Assert.Equal(expLines.Length, lines.Count);
            Assert.Equal(expLines[0].GetProperty("text").GetString(), lines[0].Text);
            Assert.NotNull(lines[0].Words);
            Assert.Equal(expLines[0].GetProperty("words").GetArrayLength(), lines[0].Words!.Length);
        }

        foreach (var jsonCase in root.GetProperty("timedJsonCases").EnumerateArray())
        {
            int kind = jsonCase.GetProperty("kind").GetInt32();
            string json = jsonCase.GetProperty("json").GetString()!;
            byte[] jsonBytes = Encoding.UTF8.GetBytes(json);
            var lines = ParseLyricsViaAbi21(jsonBytes, kind);
            var expLines = jsonCase.GetProperty("expectedLines").EnumerateArray().ToArray();
            Assert.Equal(expLines.Length, lines.Count);
            for (int i = 0; i < expLines.Length; i++)
            {
                Assert.Equal(expLines[i].GetProperty("timeMs").GetInt64(), (long)lines[i].Time.TotalMilliseconds);
                Assert.Equal(expLines[i].GetProperty("text").GetString(), lines[i].Text);
            }
        }
    }

    [Fact]
    public unsafe void Golden_LyricsNormalizationAndProviderOrder_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("lyrics-parsing-cases.json");
        Span<char> buf = stackalloc char[512];
        foreach (var normCase in doc.RootElement.GetProperty("normalizationCases").EnumerateArray())
        {
            string raw = normCase.GetProperty("raw").GetString()!;
            fixed (char* pIn = raw)
            fixed (char* pOut = buf)
            {
                Assert.Equal(VnOk, vn_lyrics_normalize_for_matching(pIn, raw.Length, pOut, buf.Length, out int normWritten));
                Assert.Equal(normCase.GetProperty("expectedMatchNorm").GetString(), new string(buf[..normWritten]));

                Assert.Equal(VnOk, vn_lyrics_strip_title_extras(pIn, raw.Length, 0, pOut, buf.Length, out int written));
                Assert.Equal(normCase.GetProperty("expectedTitleStripped").GetString(), new string(buf[..written]));
            }
        }

        foreach (var orderCase in doc.RootElement.GetProperty("providerOrderCases").EnumerateArray())
        {
            var rawProp = orderCase.GetProperty("raw");
            string? raw = rawProp.ValueKind == JsonValueKind.Null ? null : rawProp.GetString();
            string[] expected = orderCase.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Equal(expected, LyricsProviderOrder.Normalize(raw));
        }
    }

    [Fact]
    public unsafe void NativeLyrics_KrcDecodeYrcWordMapAndCreditHeader_BehaveDeterministically()
    {
        // Build valid XOR-encoded KRC payload ("krc1" + zlib stream XOR key)
        const string krcText = "[1000,1500]<0,500,0>Hel<500,1000,0>lo\n[0,100]作词：Test";
        byte[] compressed;
        using (var ms = new MemoryStream())
        {
            using (var zs = new ZLibStream(ms, CompressionLevel.Fastest, leaveOpen: true))
            {
                byte[] utf8 = Encoding.UTF8.GetBytes(krcText);
                zs.Write(utf8, 0, utf8.Length);
            }
            compressed = ms.ToArray();
        }
        byte[] krcKey = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];
        byte[] rawKrc = new byte[4 + compressed.Length];
        Encoding.ASCII.GetBytes("krc1", rawKrc);
        for (int i = 0; i < compressed.Length; i++)
        {
            rawKrc[4 + i] = (byte)(compressed[i] ^ krcKey[i & 15]);
        }

        byte[] outZlib = new byte[rawKrc.Length];
        fixed (byte* pRaw = rawKrc)
        fixed (byte* pZlib = outZlib)
        {
            Assert.Equal(VnOk, vn_lyrics_decode_krc_payload(pRaw, rawKrc.Length, pZlib, out int zlibLen));
            using var zms = new MemoryStream(outZlib, 0, zlibLen);
            using var zs = new ZLibStream(zms, CompressionMode.Decompress);
            using var outMs = new MemoryStream();
            zs.CopyTo(outMs);
            var krcLines = ParseLyricsViaAbi21(outMs.ToArray(), kind: 5);
            Assert.Single(krcLines);
            Assert.Equal("Hello", krcLines[0].Text);
            Assert.Equal(2, krcLines[0].Words!.Length);
        }

        // Credit header detection boundaries
        string credit = "作曲: John Doe";
        string normalLine = "作曲: Not credit after 15s";
        fixed (char* pCred = credit)
        fixed (char* pNorm = normalLine)
        {
            Assert.Equal(VnOk, vn_lyrics_is_credit_header_line(pCred, credit.Length, TimeSpan.FromSeconds(5).Ticks, out byte isCred1));
            Assert.Equal((byte)1, isCred1);
            Assert.Equal(VnOk, vn_lyrics_is_credit_header_line(pNorm, normalLine.Length, TimeSpan.FromSeconds(16).Ticks, out byte isCred2));
            Assert.Equal((byte)0, isCred2);
        }

        // Timed JSON with wordMap array (kind = 2)
        const string wordMapJson = "{\"lines\":[{\"id\":0,\"start\":1000,\"text\":\"Hi all\"}],\"wordMap\":[[{\"start\":1000,\"end\":1300,\"text\":\"Hi\"},{\"start\":1300,\"end\":1800,\"text\":\"all\"}]]}";
        var mappedLines = ParseLyricsViaAbi21(Encoding.UTF8.GetBytes(wordMapJson), kind: 2);
        Assert.Single(mappedLines);
        Assert.Equal(2, mappedLines[0].Words!.Length);

        // ParseEnhanced fallback when no '<' or invalid word tags
        string plainTagText = "Plain text";
        Span<char> enhTextBuf = stackalloc char[64];
        var enhWords = new VnLyricWord[256];
        fixed (char* pPlain = plainTagText)
        fixed (char* pEnhOut = enhTextBuf)
        fixed (VnLyricWord* pEnhWords = enhWords)
        {
            Assert.Equal(VnOk, vn_lyrics_parse_enhanced(pPlain, plainTagText.Length, TimeSpan.FromSeconds(2).Ticks, pEnhOut, enhTextBuf.Length, out int enhLen, pEnhWords, enhWords.Length, out int enhWordCount));
            Assert.Equal(0, enhWordCount);
            Assert.Equal("Plain text", new string(enhTextBuf[..enhLen]));
        }
    }

    [Fact]
    public unsafe void NativeLyrics_BoundaryErrorNullAndLargeInputs_ReturnExpectedErrorsOrResults()
    {
        // Invalid native args
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse(null, 10, 0, 6, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 0, 0, 6, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 4 * 1024 * 1024 + 1, 0, 6, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 3, 1, 6, out _, out _, out _, out _, out _)); // odd length UTF-16
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 4, 0, 99, out _, out _, out _, out _, out _)); // invalid kind
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parsed_close(0));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parsed_close(-12345));

        // Malformed XML returns VnErrFail
        byte[] badXml = "<tt><body><p>unclosed"u8.ToArray();
        fixed (byte* pBadXml = badXml)
        {
            Assert.Equal(VnErrFail, vn_lyrics_parse(pBadXml, badXml.Length, 0, 0, out _, out _, out _, out _, out _));
        }

        // Malformed KRC magic
        byte[] badMagic = Encoding.ASCII.GetBytes("bad012345");
        byte[] outZlib = new byte[16];
        fixed (byte* pBad = badMagic)
        fixed (byte* pOut = outZlib)
        {
            Assert.Equal(VnErrFail, vn_lyrics_decode_krc_payload(pBad, badMagic.Length, pOut, out _));
        }

        // Buffer too small on provider order & title strip
        byte[] smallIdx = new byte[3];
        string provRaw = "NetEase";
        fixed (char* pProv = provRaw)
        fixed (byte* pIdx = smallIdx)
        {
            Assert.Equal(VnErrBufferTooSmall, vn_lyrics_provider_order_parse(pProv, provRaw.Length, 0, pIdx, 3, out int req));
            Assert.Equal(6, req);
        }

        // Large LRC (1,200 lines)
        var sb = new StringBuilder(40_000);
        for (int i = 0; i < 1200; i++)
        {
            int mm = i / 60;
            int ss = i % 60;
            sb.Append(CultureInfo.InvariantCulture, $"[{mm:D2}:{ss:D2}.00]Line number {i}\n");
        }
        var largeLines = ParseLrcViaAbi21(sb.ToString());
        Assert.Equal(1200, largeLines.Count);
        Assert.Equal("Line number 0", largeLines[0].Text);
        Assert.Equal("Line number 1199", largeLines[^1].Text);

        // Brightness apply: dark pixels modified, bright pixels untouched, null args fail
        Assert.Equal(VnErrInvalidArg, vn_lyrics_brightness_apply(null, 4, out _));
        byte[] darkPixels = [10, 10, 10, 255, 20, 20, 20, 255];
        fixed (byte* pDark = darkPixels)
        {
            Assert.Equal(VnOk, vn_lyrics_brightness_apply(pDark, darkPixels.Length, out byte modDark));
            Assert.Equal((byte)1, modDark);
            Assert.True(darkPixels[0] > 10);
        }
        byte[] brightPixels = [220, 220, 220, 255, 230, 230, 230, 255];
        fixed (byte* pBright = brightPixels)
        {
            Assert.Equal(VnOk, vn_lyrics_brightness_apply(pBright, brightPixels.Length, out byte modBright));
            Assert.Equal((byte)0, modBright);
        }
    }

    [Fact]
    public unsafe void RepeatedCreateDestroy_And_Concurrent_NativeLyricsParse_DoNotLeakOrCorrupt()
    {
        byte[] lrcUtf8 = Encoding.UTF8.GetBytes("[00:01.00]Alpha\n[00:02.00]Beta\n[00:03.00]Gamma");
        for (int i = 0; i < 60; i++)
        {
            fixed (byte* pBytes = lrcUtf8)
            {
                Assert.Equal(VnOk, vn_lyrics_parse(pBytes, lrcUtf8.Length, 0, 6, out long handle, out VnLyricLine* lines, out int count, out _, out char* text));
                Assert.True(handle > 0);
                Assert.Equal(3, count);
                Assert.Equal("Alpha", new string(text + lines[0].Offset, 0, lines[0].Length));
                Assert.Equal(VnOk, vn_lyrics_parsed_close(handle));
                Assert.Equal(VnErrInvalidArg, vn_lyrics_parsed_close(handle));
            }
        }

        Parallel.For(0, 32, i =>
        {
            string payload = $"[00:01.00]Parallel line {i}\n[00:02.50]Second {i}";
            var parsed = ParseLrcViaAbi21(payload);
            Assert.Equal(2, parsed.Count);
            Assert.Equal($"Parallel line {i}", parsed[0].Text);
        });
    }

    [Fact]
    public async Task LyricsService_FacadeLifecycleAndGuardClauses_BehaveDeterministically()
    {
        using var service = new LyricsService(cacheCapacity: 4);
        Assert.Null(await service.FetchSyncedLyricsAsync("", "Artist", 180));
        service.Reset();
        service.Dispose();
        Assert.Null(await service.FetchSyncedLyricsAsync("AfterDispose", "Artist", 100));
    }

    // =========================================================================
    // 2. Browser Media Policy, Recovery Policy & Timing Decisions
    // =========================================================================

    [Fact]
    public unsafe void Golden_BrowserMediaPolicyAndRecovery_MatchExpectedOutputs()
    {
        var baseUtc = new DateTime(2026, 7, 27, 2, 0, 0, DateTimeKind.Utc);
        using var doc = LoadGoldenJson("browser-media-policy-cases.json");
        var root = doc.RootElement;

        foreach (var ad in root.GetProperty("youtubeAdCases").EnumerateArray())
        {
            long startOff = ad.GetProperty("transitionStartedOffsetSeconds").GetInt64();
            long nowOff = ad.GetProperty("nowOffsetSeconds").GetInt64();
            DateTime started = startOff < 0 ? DateTime.MinValue : baseUtc.AddSeconds(startOff);
            DateTime now = baseUtc.AddSeconds(nowOff);
            string lastSrc = ad.GetProperty("lastSource").GetString() ?? "";
            string lastKey = ad.GetProperty("lastSessionKey").GetString() ?? "";
            string curKey = ad.GetProperty("currentSessionKey").GetString() ?? "";
            string curTrack = ad.GetProperty("currentTrack").GetString() ?? "";
            long durTicks = TimeSpan.FromSeconds(ad.GetProperty("durationSeconds").GetDouble()).Ticks;

            VnBrowserAdDecisionLegacy dec = default;
            fixed (char* pLastSrc = lastSrc, pLastKey = lastKey, pCurKey = curKey, pCurTrack = curTrack)
            {
                Assert.Equal(VnOk, vn_browser_media_eval_likely_youtube_ad(
                    ad.GetProperty("isBrowserSession").GetBoolean() ? (byte)1 : (byte)0,
                    ad.GetProperty("hasStableTrack").GetBoolean() ? (byte)1 : (byte)0,
                    pLastSrc, lastSrc.Length,
                    pLastKey, lastKey.Length,
                    pCurKey, curKey.Length,
                    pCurTrack, curTrack.Length,
                    durTicks,
                    ad.GetProperty("hasYouTubeWindow").GetBoolean() ? (byte)1 : (byte)0,
                    ad.GetProperty("currentTrackMatchesYouTubeWindow").GetBoolean() ? (byte)1 : (byte)0,
                    started.Ticks,
                    now.Ticks,
                    &dec));
            }

            Assert.Equal(ad.GetProperty("expectedHold").GetBoolean(), dec.ShouldHold != 0);
            Assert.Equal(ad.GetProperty("expectedWasActive").GetBoolean(), dec.WasTransitionActive != 0);
            if (ad.GetProperty("expectedStartedAtNow").GetBoolean())
            {
                Assert.Equal(now.Ticks, dec.TransitionStartedUtcTicks);
            }
        }

        foreach (var junk in root.GetProperty("junkMetadataCases").EnumerateArray())
        {
            string lastSrc = junk.GetProperty("lastSource").GetString() ?? "";
            VnBrowserAdDecisionLegacy dec = default;
            fixed (char* pLastSrc = lastSrc)
            {
                Assert.Equal(VnOk, vn_browser_media_eval_youtube_junk_metadata(
                    junk.GetProperty("isBrowserSession").GetBoolean() ? (byte)1 : (byte)0,
                    junk.GetProperty("hasStableTrack").GetBoolean() ? (byte)1 : (byte)0,
                    pLastSrc, lastSrc.Length,
                    junk.GetProperty("hasYouTubeWindow").GetBoolean() ? (byte)1 : (byte)0,
                    baseUtc.Ticks,
                    baseUtc.AddSeconds(junk.GetProperty("elapsedSeconds").GetDouble()).Ticks,
                    &dec));
            }
            Assert.Equal(junk.GetProperty("expectedHold").GetBoolean(), dec.ShouldHold != 0);
        }

        foreach (var carry in root.GetProperty("carrySourceCases").EnumerateArray())
        {
            string hint = carry.GetProperty("hint").GetString() ?? "";
            string lastSrc = carry.GetProperty("lastSource").GetString() ?? "";
            string stableSrc = carry.GetProperty("stableSource").GetString() ?? "";
            fixed (char* pHint = hint, pLast = lastSrc, pStable = stableSrc)
            {
                byte actual = 0;
                Assert.Equal(VnOk, vn_browser_media_should_carry_youtube_source(
                    carry.GetProperty("isBrowserSession").GetBoolean() ? (byte)1 : (byte)0,
                    pHint, hint.Length,
                    pLast, lastSrc.Length,
                    pStable, stableSrc.Length,
                    carry.GetProperty("completingAd").GetBoolean() ? (byte)1 : (byte)0,
                    &actual));
                Assert.Equal(carry.GetProperty("expectedCarry").GetBoolean(), actual != 0);
            }
        }
    }

    [Fact]
    public unsafe void MediaTimingAndRecoveryPolicies_InvalidArgsAndEdgeCases_MatchContract()
    {
        Assert.Equal(VnErrInvalidArg, vn_browser_media_eval_likely_youtube_ad(
            1, 1, null, 0, null, 0, null, 0, null, 0, 0, 1, 0, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_browser_media_eval_youtube_junk_metadata(
            1, 1, null, 0, 1, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_browser_media_should_carry_youtube_source(
            1, null, 0, null, 0, null, 0, 0, null));
    }

    // =========================================================================
    // 3. Platform Classification, Link Parsing, SoundCloud, YouTube, Spotify
    // =========================================================================

    [Fact]
    public unsafe void Golden_PlatformDetectionAndWindowTitleParsing_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var root = doc.RootElement;
        Span<char> buf = stackalloc char[512];
        Span<char> artistBuf = stackalloc char[256];
        Span<char> trackBuf = stackalloc char[256];

        foreach (var item in root.GetProperty("appIdClassification").EnumerateArray())
        {
            string appId = item.GetProperty("appId").GetString()!;
            var expectedPlat = Enum.Parse<MediaPlatform>(item.GetProperty("expectedPlatform").GetString()!);
            fixed (char* pApp = appId)
            {
                Assert.Equal(VnOk, vn_platform_detect_from_app_id(pApp, appId.Length, out int platId));
                Assert.Equal(expectedPlat, (MediaPlatform)platId);
                Assert.Equal(VnOk, vn_platform_is_browser_app(pApp, appId.Length, out byte isBrowser));
                Assert.Equal(item.GetProperty("expectedIsBrowser").GetBoolean(), isBrowser != 0);
            }
        }

        foreach (var wt in root.GetProperty("windowTitleParsing").EnumerateArray())
        {
            string title = wt.GetProperty("windowTitle").GetString()!;
            var platform = Enum.Parse<MediaPlatform>(wt.GetProperty("platform").GetString()!);
            string platDisplay = platform.ToDisplayString();
            string extracted;
            fixed (char* pTitle = title, pPlat = platDisplay, pOut = buf)
            {
                Assert.Equal(VnOk, vn_platform_extract_title_from_window(pTitle, title.Length, pPlat, platDisplay.Length, pOut, buf.Length, out int extLen));
                extracted = new string(buf[..extLen]);
            }
            Assert.Equal(wt.GetProperty("expectedExtracted").GetString(), extracted);

            if (platform == MediaPlatform.Spotify)
            {
                fixed (char* pExt = extracted, pArt = artistBuf, pTrk = trackBuf)
                {
                    Assert.Equal(VnOk, vn_platform_parse_spotify_title(pExt, extracted.Length, pArt, artistBuf.Length, out int artLen, pTrk, trackBuf.Length, out int trkLen));
                    Assert.Equal(wt.GetProperty("expectedSpotifyArtist").GetString(), new string(artistBuf[..artLen]));
                    Assert.Equal(wt.GetProperty("expectedSpotifyTrack").GetString(), new string(trackBuf[..trkLen]));
                }
            }
            else if (platform == MediaPlatform.SoundCloud)
            {
                fixed (char* pExt = extracted, pArt = artistBuf, pTrk = trackBuf)
                {
                    Assert.Equal(VnOk, vn_platform_parse_soundcloud_title(pExt, extracted.Length, pArt, artistBuf.Length, out int artLen, pTrk, trackBuf.Length, out int trkLen));
                    Assert.Equal(wt.GetProperty("expectedScArtist").GetString(), new string(artistBuf[..artLen]));
                    Assert.Equal(wt.GetProperty("expectedScTrack").GetString(), new string(trackBuf[..trkLen]));
                }
            }
        }

        Assert.Equal(MediaPlatform.Unknown, MediaPlatformExtensions.ParsePlatform(""));
        Assert.Equal("YouTube", MediaPlatform.YouTube.ToDisplayString());
        Assert.Equal(MediaPlatform.SoundCloud, MediaPlatformExtensions.ParsePlatform("SoundCloud"));
        Assert.Equal(MediaPlatform.Bilibili, MediaPlatformExtensions.ParsePlatform("Bilibili"));
    }

    [Fact]
    public unsafe void Golden_SoundCloudAndHeuristics_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var sc = doc.RootElement.GetProperty("soundcloudMatching");
        Span<char> buf = stackalloc char[512];

        foreach (var ex in sc.GetProperty("urlExtractions").EnumerateArray())
        {
            string raw = ex.GetProperty("raw").GetString()!;
            string? expected = ex.GetProperty("expected").ValueKind == JsonValueKind.Null ? null : ex.GetProperty("expected").GetString();
            fixed (char* pRaw = raw, pOut = buf)
            {
                Assert.Equal(VnOk, vn_soundcloud_extract_track_url(pRaw, raw.Length, pOut, buf.Length, out int len, out byte found));
                Assert.Equal(expected, found != 0 ? new string(buf[..len]) : null);
            }
        }

        fixed (char* pTrack = "Hello World!", pArt = "Artist", pOut = buf)
        {
            Assert.Equal(VnOk, vn_media_heuristics_build_track_identity(pTrack, 12, pArt, 6, pOut, buf.Length, out int idLen));
            Assert.Equal("hello world!|artist", new string(buf[..idLen]));
        }

        fixed (char* pIgn = "V-Notch.exe", pKeep = "Spotify.exe")
        {
            Assert.Equal(VnOk, vn_media_heuristics_is_ignored_source_app(pIgn, 11, out byte ignored));
            Assert.Equal((byte)1, ignored);
            Assert.Equal(VnOk, vn_media_heuristics_is_ignored_source_app(pKeep, 11, out byte kept));
            Assert.Equal((byte)0, kept);
        }
    }

    [Fact]
    public unsafe void Golden_YouTubeParsingSubtitlesAndCooldown_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var root = doc.RootElement;

        foreach (var iso in root.GetProperty("youtubeIsoDurations").EnumerateArray())
        {
            string isoStr = iso.GetProperty("iso").GetString()!;
            fixed (char* pIso = isoStr)
            {
                Assert.Equal(VnOk, vn_youtube_parse_iso8601_duration_ticks(pIso, isoStr.Length, out long ticks));
                Assert.Equal(iso.GetProperty("expectedSeconds").GetInt64(), (long)TimeSpan.FromTicks(ticks).TotalSeconds);
            }
        }

        foreach (var vid in root.GetProperty("youtubeVideoIdExtractions").EnumerateArray())
        {
            string input = vid.GetProperty("input").GetString()!;
            byte mode = vid.GetProperty("mode").GetByte();
            fixed (char* pIn = input)
            {
                Assert.Equal(VnOk, vn_media_metadata_extract_youtube_video_id(pIn, input.Length, mode, out int start, out int len, out byte found));
                Assert.Equal(vid.GetProperty("expectedFound").GetBoolean(), found != 0);
                if (found != 0)
                {
                    Assert.Equal(vid.GetProperty("expectedId").GetString(), input.Substring(start, len));
                }
            }
        }

        // Direct vn_youtube_parse_utf8 across JSON3 & XML & Innertube + API key extraction
        byte[] json3Bytes = "{\"events\":[{\"tStartMs\":2500,\"segs\":[{\"utf8\":\"Second cue\"}]},{\"tStartMs\":1000,\"segs\":[{\"utf8\":\"First &amp; cue\"}]}]}"u8.ToArray();
        fixed (byte* pJ3 = json3Bytes)
        {
            Assert.Equal(VnOk, vn_youtube_parse_utf8(pJ3, json3Bytes.Length, 6, null, 0, out long h, out VnYoutubeJsonRow* rows, out int cnt, out char* chars, out _));
            Assert.Equal(2, cnt);
            Assert.Equal("First &amp; cue", new string(chars, rows[0].Offset[0], rows[0].Length[0]));
            Assert.Equal(TimeSpan.FromMilliseconds(1000).Ticks, rows[0].Ticks);
            Assert.Equal(VnOk, vn_youtube_parsed_close(h));
        }

        byte[] watchHtml = Encoding.UTF8.GetBytes("{\"INNERTUBE_API_KEY\":\"AIzaSyTestKey_123456\"}");
        Span<char> apiKeyBuf = stackalloc char[64];
        fixed (byte* pHtml = watchHtml)
        fixed (char* pKey = apiKeyBuf)
        {
            Assert.Equal(VnOk, vn_youtube_extract_api_key_utf8(pHtml, watchHtml.Length, pKey, apiKeyBuf.Length, out int keyLen));
            Assert.Equal("AIzaSyTestKey_123456", new string(apiKeyBuf[..keyLen]));
        }
    }

    [Fact]
    public async Task YouTubeSubtitleService_FacadeLifecycleAndGuardClauses_BehaveDeterministically()
    {
        using var subs = new YouTubeSubtitleService();
        subs.SetMode("native,english,auto");
        subs.SetIgnoreAutoGenerated(true);
        Assert.Null(await subs.FetchSubtitlesAsync(""));
        subs.Reset();
        subs.Dispose();
        Assert.Null(await subs.FetchSubtitlesAsync("dQw4w9WgXcQ"));
    }

    [Fact]
    public unsafe void Golden_SpotifyAndMusixmatch_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var sp = doc.RootElement.GetProperty("spotifyMatching");
        byte[] pfBytes = Encoding.UTF8.GetBytes(sp.GetProperty("pathfinderJson").GetString()!);
        Span<char> outBuf = stackalloc char[256];
        Span<char> keyBuf = stackalloc char[256];
        const string spTitle = "Never Gonna Give You Up", spArtist = "Rick Astley";

        fixed (byte* pPf = pfBytes)
        fixed (char* pTitle = spTitle, pArtist = spArtist, pOut = outBuf, pKey = keyBuf)
        {
            Assert.Equal(VnOk, vn_catalog_select_utf8(
                pPf, pfBytes.Length, 1,
                pTitle, spTitle.Length, pArtist, spArtist.Length, null, 0, 0, null, 0, 0,
                pOut, outBuf.Length, out int outLen, pKey, keyBuf.Length, out int keyLen,
                out _, out _, out _));
            Assert.Equal(sp.GetProperty("expectedTrackId").GetString(), new string(outBuf[..outLen]));
            Assert.Equal(sp.GetProperty("expectedCoverUrl").GetString(), new string(keyBuf[..keyLen]));
        }

        // RFC 4226/6238 SHA-1 TOTP test vector via ABI 2.2 vn_spotify_totp_generate
        byte[] secret = Convert.FromHexString(sp.GetProperty("totpTestSecretHex").GetString()!);
        long tsMs = sp.GetProperty("totpTestTimestampMs").GetInt64();
        Assert.Equal(sp.GetProperty("expectedRfcTotp6").GetString(), M10Native.GenerateSpotifyTotp(secret, tsMs));

        // Spotify Canvas request encoding + protobuf extraction + URI allowlist via ABI 2.1
        byte[] trackUtf8 = Encoding.ASCII.GetBytes("4cOdK2wGLETKBW3PvgPWqT");
        byte[] reqBuf = new byte[128];
        fixed (byte* pTrk = trackUtf8, pReq = reqBuf)
        {
            Assert.Equal(VnOk, vn_spotify_canvas_build_request(pTrk, trackUtf8.Length, pReq, reqBuf.Length, out int reqLen));
            Assert.True(reqLen > 14);
            Assert.Contains("spotify:track:4cOdK2wGLETKBW3PvgPWqT", Encoding.ASCII.GetString(reqBuf, 0, reqLen));
        }

        byte[] urlBytes = Encoding.UTF8.GetBytes("https://canvaz.scdn.co/upload/artist/video.mp4");
        byte[] innerCanvas = new byte[2 + urlBytes.Length];
        innerCanvas[0] = 0x12;
        innerCanvas[1] = (byte)urlBytes.Length;
        Buffer.BlockCopy(urlBytes, 0, innerCanvas, 2, urlBytes.Length);
        byte[] outerResp = new byte[2 + innerCanvas.Length];
        outerResp[0] = 0x0A;
        outerResp[1] = (byte)innerCanvas.Length;
        Buffer.BlockCopy(innerCanvas, 0, outerResp, 2, innerCanvas.Length);
        int outerOff = 0;
        fixed (byte* pResp = outerResp)
        {
            Assert.Equal(VnOk, vn_spotify_canvas_extract_next_candidate(pResp, outerResp.Length, ref outerOff, out int uOff, out int uLen, out byte found));
            Assert.Equal((byte)1, found);
            Assert.Equal("https://canvaz.scdn.co/upload/artist/video.mp4", Encoding.UTF8.GetString(outerResp, uOff, uLen));
        }

        // Consent state transitions
        var settings = new NotchSettings();
        Assert.False(SpotifyCanvasConsent.HasAccepted(settings));
        Assert.False(SpotifyCanvasConsent.TryEnable(settings, () => false));
        Assert.True(SpotifyCanvasConsent.TryEnable(settings, () => true));
        Assert.True(SpotifyCanvasConsent.HasAccepted(settings));
        SpotifyCanvasConsent.Revoke(settings);
        Assert.False(SpotifyCanvasConsent.HasAccepted(settings));

        using var canvasService = new SpotifyCanvasService(CreateSubDir("canvas-cache"));
        canvasService.ClearCache();
        canvasService.Dispose();
    }

    [Fact]
    public unsafe void NativeYouTubeAndCatalog_ErrorBoundaryAndLargeJson_BehaveDeterministically()
    {
        Assert.Equal(VnErrInvalidArg, vn_youtube_parse_utf8(null, 5, 0, null, 0, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_youtube_parse_utf8((byte*)1, 2 * 1024 * 1024 + 1, 0, null, 0, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_youtube_parse_utf8((byte*)1, 5, 99, null, 0, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_youtube_parsed_close(0));
        fixed (byte* pBadJson = "{malformed"u8)
        {
            Assert.Equal(VnErrFail, vn_youtube_parse_utf8(pBadJson, 10, 0, null, 0, out _, out _, out _, out _, out _));
        }

        // Oversized & null on catalog select / canvas build
        Assert.Equal(VnErrInvalidArg, vn_catalog_select_utf8(null, 10, 0, null, 0, null, 0, null, 0, 0, null, 0, 0, null, 0, out _, null, 0, out _, out _, out _, out _));
        Assert.Equal(VnErrBufferTooSmall, vn_spotify_canvas_build_request(null, 0, null, 0, out int reqLen));
        Assert.True(reqLen > 0);

        // Large YouTube JSON3 (600 events) + repeated handle create/close
        var sb = new StringBuilder("{\"events\":[");
        for (int i = 0; i < 600; i++)
        {
            if (i > 0) sb.Append(',');
            sb.Append(CultureInfo.InvariantCulture, $"{{\"tStartMs\":{(599 - i) * 500},\"segs\":[{{\"utf8\":\"Cue {i}\"}}]}}");
        }
        sb.Append("]}");
        byte[] hugeJson3 = Encoding.UTF8.GetBytes(sb.ToString());

        for (int i = 0; i < 50; i++)
        {
            fixed (byte* p = hugeJson3)
            {
                Assert.Equal(VnOk, vn_youtube_parse_utf8(p, hugeJson3.Length, 6, null, 0, out long h, out VnYoutubeJsonRow* rows, out int cnt, out char* chars, out _));
                Assert.Equal(600, cnt);
                if (i == 0)
                {
                    Assert.Equal("Cue 599", new string(chars, rows[0].Offset[0], rows[0].Length[0]));
                }
                Assert.Equal(VnOk, vn_youtube_parsed_close(h));
                Assert.Equal(VnErrInvalidArg, vn_youtube_parsed_close(h));
            }
        }
    }

    // =========================================================================
    // 4. Session Scoring, Switch Arbitration, Pin Reconnect & Session Volume
    // =========================================================================

    [Fact]
    public unsafe void Golden_SessionScorerSwitchArbiterAndVolumeScoring_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("session-scoring-arbiter-cases.json");
        var root = doc.RootElement;

        foreach (var sc in root.GetProperty("sessionScorerCases").EnumerateArray())
        {
            var inp = sc.GetProperty("inputs");
            static (byte Has, double Val) OptDouble(JsonElement e, string prop) =>
                e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.Number
                    ? ((byte)1, v.GetDouble())
                    : ((byte)0, 0.0);

            var (hasPlayStart, playStart) = OptDouble(inp, "playStartAgeSeconds");
            var (hasLatestPlay, latestPlay) = OptDouble(inp, "latestPlayingAgeSeconds");
            var (hasIdle, idle) = OptDouble(inp, "lastPlayingIdleSeconds");
            var (hasTimeline, timeline) = OptDouble(inp, "timelineAgeSeconds");

            var nativeIn = new VnSessionScoreInputsLegacy
            {
                HasTitle = inp.GetProperty("hasTitle").GetBoolean() ? (byte)1 : (byte)0,
                HasArtist = inp.GetProperty("hasArtist").GetBoolean() ? (byte)1 : (byte)0,
                HasThumbnail = inp.GetProperty("hasThumbnail").GetBoolean() ? (byte)1 : (byte)0,
                ArtistIsNonGeneric = inp.GetProperty("artistIsNonGeneric").GetBoolean() ? (byte)1 : (byte)0,
                IsSpotify = inp.GetProperty("isSpotify").GetBoolean() ? (byte)1 : (byte)0,
                IsMusic = inp.GetProperty("isMusic").GetBoolean() ? (byte)1 : (byte)0,
                IsYouTube = inp.GetProperty("isYouTube").GetBoolean() ? (byte)1 : (byte)0,
                IsBrowser = inp.GetProperty("isBrowser").GetBoolean() ? (byte)1 : (byte)0,
                IsOsCurrent = inp.GetProperty("isOsCurrent").GetBoolean() ? (byte)1 : (byte)0,
                DedicatedMusicAppPlaying = inp.GetProperty("dedicatedMusicAppPlaying").GetBoolean() ? (byte)1 : (byte)0,
                IsActive = inp.GetProperty("isActive").GetBoolean() ? (byte)1 : (byte)0,
                HasPlayStartAge = hasPlayStart,
                PlayStartAgeSeconds = playStart,
                HasLatestPlayingAge = hasLatestPlay,
                LatestPlayingAgeSeconds = latestPlay,
                HasLastPlayingIdle = hasIdle,
                LastPlayingIdleSeconds = idle,
                HasTimelineAge = hasTimeline,
                TimelineAgeSeconds = timeline,
                TimelineBoost = inp.GetProperty("timelineBoost").GetBoolean() ? (byte)1 : (byte)0,
                TimelinePenalty = inp.GetProperty("timelinePenalty").GetBoolean() ? (byte)1 : (byte)0,
            };
            int score = 0;
            Assert.Equal(VnOk, vn_session_scorer_score(&nativeIn, &score));
            Assert.Equal(sc.GetProperty("expectedScore").GetInt32(), score);
        }

        foreach (var sw in root.GetProperty("switchArbiterCases").EnumerateArray())
        {
            var nativeSw = new VnSessionSwitchInputsLegacy
            {
                CurrentIsPremium = sw.GetProperty("currentIsPremium").GetBoolean() ? (byte)1 : (byte)0,
                BestIsOsCurrent = sw.GetProperty("bestIsOsCurrent").GetBoolean() ? (byte)1 : (byte)0,
                BestIsRecentLatestPlayback = sw.GetProperty("bestIsRecentLatestPlayback").GetBoolean() ? (byte)1 : (byte)0,
                CurrentStillPlaying = sw.GetProperty("currentStillPlaying").GetBoolean() ? (byte)1 : (byte)0,
                BestHasFreshTimeline = sw.GetProperty("bestHasFreshTimeline").GetBoolean() ? (byte)1 : (byte)0,
                PendingElapsedSeconds = sw.GetProperty("pendingElapsedSeconds").GetDouble(),
            };
            byte hold = 0;
            Assert.Equal(VnOk, vn_session_switch_should_hold(&nativeSw, &hold));
            Assert.Equal(sw.GetProperty("expectedHold").GetBoolean(), hold != 0);
        }

        foreach (var vol in root.GetProperty("volumeScoringCases").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_media_session_volume_compute_score(
                vol.GetProperty("processMatch").GetBoolean() ? (byte)1 : (byte)0,
                vol.GetProperty("metadataMatch").GetBoolean() ? (byte)1 : (byte)0,
                vol.GetProperty("sameSource").GetBoolean() ? (byte)1 : (byte)0,
                vol.GetProperty("pid").GetUInt32(),
                vol.GetProperty("lastPid").GetUInt32(),
                vol.GetProperty("sameSession").GetBoolean() ? (byte)1 : (byte)0,
                vol.GetProperty("state").GetInt32(),
                out double actualScore));
            Assert.Equal(vol.GetProperty("expectedScore").GetDouble(), actualScore);
        }

        Assert.Equal(VnErrInvalidArg, vn_session_scorer_score(null, null));
        Assert.Equal(VnErrInvalidArg, vn_session_switch_should_hold(null, null));
    }

    [Fact]
    public void VolumeService_BehavesDeterministically()
    {
        // MediaSessionVolumeService with stub audio sessions & process IDs
        var stubVol = new StubAudioVolume { Volume = 0.42f, Mute = true };
        DateTime now = new(2026, 7, 27, 12, 0, 0, DateTimeKind.Utc);
        using var volSvc = new MediaSessionVolumeService(
            () => new MediaAudioSessions([
                new MediaAudioSessionSnapshot(4242, "Spotify", "sess-spotify", "inst-spotify", false, () => 0.1f, () => stubVol, State: 1)
            ]),
            _ => new HashSet<uint>([4242]),
            () => now);

        Assert.True(volSvc.TryGetVolume("Spotify.exe", out float v, out bool muted));
        Assert.Equal(0.42f, v, 3);
        Assert.True(muted);
        Assert.True(volSvc.TrySetVolume("Spotify.exe", 0.8f));
        Assert.Equal(0.8f, stubVol.Volume, 3);
        Assert.False(stubVol.Mute); // setting > 0.001 unmutes
        Assert.True(volSvc.TryToggleMute("Spotify.exe"));
        Assert.True(stubVol.Mute);
    }

    // =========================================================================
    // 5. Progress Engine, Timeline Solver, Artwork & ABI 2.2 Handle Lifecycle
    // =========================================================================

    [Fact]
    public unsafe void Golden_TimelineSolverAndTransportRewind_MatchExpectedOutputs()
    {
        var baseUtc = new DateTimeOffset(2026, 7, 27, 8, 0, 0, TimeSpan.Zero);
        using var doc = LoadGoldenJson("progress-timeline-solver-cases.json");
        var root = doc.RootElement;

        foreach (var sc in root.GetProperty("timelineSolverCases").EnumerateArray())
        {
            long latencyMs = sc.GetProperty("latencyMs").GetInt64();
            var lastUpd = baseUtc.AddMilliseconds(-latencyMs);
            var inputs = new VnTimelineSolveInputsLegacy
            {
                StartTimeTicks = TimeSpan.FromSeconds(sc.GetProperty("startSeconds").GetDouble()).Ticks,
                EndTimeTicks = TimeSpan.FromSeconds(sc.GetProperty("endSeconds").GetDouble()).Ticks,
                MaxSeekTimeTicks = TimeSpan.FromSeconds(sc.GetProperty("maxSeekSeconds").GetDouble()).Ticks,
                PositionTicks = TimeSpan.FromSeconds(sc.GetProperty("positionSeconds").GetDouble()).Ticks,
                LastUpdatedUtcTicks = lastUpd.UtcTicks,
                LastUpdatedOffsetTicks = lastUpd.Offset.Ticks,
                IsInitialOrBigChange = sc.GetProperty("isInitialOrBigChange").GetBoolean() ? (byte)1 : (byte)0,
                IsNewTrack = sc.GetProperty("isNewTrack").GetBoolean() ? (byte)1 : (byte)0,
                IsBrowserTimelineTrack = sc.GetProperty("isBrowserTimelineTrack").GetBoolean() ? (byte)1 : (byte)0,
                IsLiveTimeline = sc.GetProperty("isLiveTimeline").GetBoolean() ? (byte)1 : (byte)0,
                IsPlaying = sc.GetProperty("isPlaying").GetBoolean() ? (byte)1 : (byte)0,
                PlaybackRate = sc.GetProperty("playbackRate").GetDouble(),
                NowUtcTicks = baseUtc.UtcTicks,
                NowOffsetTicks = baseUtc.Offset.Ticks,
            };
            VnTimelineSolveResultLegacy res = default;
            Assert.Equal(VnOk, vn_timeline_solver_solve(&inputs, &res));
            Assert.Equal(sc.GetProperty("expectedPositionSeconds").GetDouble(), TimeSpan.FromTicks(res.PositionTicks).TotalSeconds, 3);
            Assert.Equal(sc.GetProperty("expectedDurationSeconds").GetDouble(), TimeSpan.FromTicks(res.DurationTicks).TotalSeconds, 3);
            Assert.Equal(sc.GetProperty("expectedIndeterminate").GetBoolean(), res.IsIndeterminate != 0);
        }

        foreach (var rw in root.GetProperty("rewindCases").EnumerateArray())
        {
            string lastId = "Spotify.exe";
            string curId = rw.GetProperty("sameSession").GetBoolean() ? "Spotify.exe" : "chrome.exe";
            fixed (char* pLast = lastId)
            fixed (char* pCur = curId)
            {
                Assert.Equal(VnOk, vn_media_transport_should_rewind_track(
                    TimeSpan.FromSeconds(rw.GetProperty("positionSeconds").GetDouble()).Ticks,
                    TimeSpan.FromSeconds(rw.GetProperty("startSeconds").GetDouble()).Ticks,
                    TimeSpan.FromSeconds(rw.GetProperty("endSeconds").GetDouble()).Ticks,
                    rw.GetProperty("hasTimeline").GetBoolean() ? (byte)1 : (byte)0,
                    baseUtc.UtcTicks,
                    baseUtc.AddSeconds(-rw.GetProperty("elapsedSinceRewindSeconds").GetDouble()).UtcTicks,
                    pLast, lastId.Length, pCur, curId.Length,
                    out _, out _, out byte shouldRewind));
                Assert.Equal(rw.GetProperty("expectedRewind").GetBoolean(), shouldRewind != 0);
            }
        }

        Assert.Equal(VnErrInvalidArg, vn_timeline_solver_solve(null, null));
        Assert.Equal(VnErrInvalidArg, vn_media_transport_clamp_seek_target(0, 0, null));
        long clamped = 0;
        Assert.Equal(VnOk, vn_media_transport_clamp_seek_target(-5, 100, &clamped));
        Assert.Equal(0, clamped);
        Assert.Equal(VnOk, vn_media_transport_clamp_seek_target(200, 100, &clamped));
        Assert.Equal(100, clamped);

        Assert.Equal(VnOk, vn_timeline_policy_has_finite_duration(TimeSpan.FromDays(30).Ticks, out byte finiteOk));
        Assert.Equal((byte)1, finiteOk);
        Assert.Equal(VnOk, vn_timeline_policy_has_finite_duration(TimeSpan.FromDays(30).Ticks + 1, out byte finiteOver));
        Assert.Equal((byte)0, finiteOver);
        Assert.Equal(VnOk, vn_timeline_policy_is_indeterminate(0, 0, out byte indetZero));
        Assert.Equal((byte)1, indetZero);
    }

    [Fact]
    public unsafe void ProgressEngineAndNativeRate_RemainConsistent()
    {
        var engine = new ProgressEngine();
        DateTime now = DateTime.UtcNow;

        engine.OnMediaSnapshot(new ProgressSnapshot
        {
            Position = TimeSpan.FromSeconds(20),
            Duration = TimeSpan.FromSeconds(180),
            IsPlaying = true,
            IsSeekEnabled = true,
            PlaybackRate = 1.0,
            Timestamp = now,
            SequenceNumber = 1
        });
        var frame1 = engine.GetUiFrame();
        Assert.Equal(ProgressState.Playing, frame1.State);
        Assert.InRange(frame1.Position.TotalSeconds, 19.9, 22.0);
        Assert.True(engine.RequiresPositionUpdates);

        // Out-of-order sequence rejected
        engine.OnMediaSnapshot(new ProgressSnapshot
        {
            Position = TimeSpan.FromSeconds(50),
            Duration = TimeSpan.FromSeconds(180),
            IsPlaying = true,
            Timestamp = now,
            SequenceNumber = 1
        });
        Assert.InRange(engine.GetUiFrame().Position.TotalSeconds, 19.9, 25.0);

        engine.NotifyUserSeek(TimeSpan.FromSeconds(90), isPlaying: false);
        var seekFrame = engine.GetUiFrame();
        Assert.Equal(90.0, seekFrame.Position.TotalSeconds, 1);
        Assert.Equal(ProgressState.Paused, seekFrame.State);

        engine.NotifyUserPlayPause(true);
        Assert.Equal(ProgressState.Playing, engine.GetUiFrame().State);
        engine.Reset();
        Assert.Equal(ProgressState.Idle, engine.GetUiFrame().State);

        // Native rate clamp & NaN handling
        Assert.Equal(VnOk, vn_progress_engine_normalize_playback_rate(double.NaN, 0, out double rateNan));
        Assert.Equal(1.0, rateNan);
        Assert.Equal(VnOk, vn_progress_engine_normalize_playback_rate(5.0, 0, out double rateHigh));
        Assert.Equal(2.5, rateHigh);
        Assert.Equal(VnOk, vn_progress_engine_normalize_playback_rate(1.10, 1, out double rateYt));
        Assert.Equal(1.0, rateYt);

        Parallel.For(0, 100, i =>
        {
            engine.OnMediaSnapshot(new ProgressSnapshot
            {
                Position = TimeSpan.FromSeconds(i % 60),
                Duration = TimeSpan.FromSeconds(200),
                IsPlaying = true,
                Timestamp = DateTime.UtcNow,
                SequenceNumber = i + 10
            });
            _ = engine.GetUiFrame();
        });
    }

    [Fact]
    public unsafe void CachesQueuesArtworkAndWindowTitle_CoverNormalBoundaryConcurrencyAndLifecycle()
    {
        Assert.Equal(VnOk, vn_media_source_cache_resolve_capacity(0, 500, out int defCap));
        Assert.Equal(500, defCap);
        Assert.Equal(VnOk, vn_media_source_cache_should_evict(3, 2, 1, out byte shouldEvict));
        Assert.Equal((byte)1, shouldEvict);

        // MediaUpdateQueue
        var applied = new List<MediaInfo>();
        using var updateQueue = new MediaUpdateQueue(a => a(), info => applied.Add(info));
        updateQueue.Enqueue(new MediaInfo { CurrentTrack = "Song", CurrentArtist = "Artist", MediaSource = "Spotify", SessionInstanceKey = "k1" });
        updateQueue.Enqueue(new MediaInfo { CurrentTrack = "Song", CurrentArtist = "Artist", MediaSource = "Spotify", SessionInstanceKey = "k1", IsThumbnailOnlyUpdate = true });
        Assert.Equal(2, applied.Count);

        // MediaArtworkService crop metrics & bounds
        Assert.Equal(VnOk, vn_media_artwork_compute_square_crop_metrics(1920, 1080, out _, out int sq, out int cx, out int cy));
        Assert.True(sq > 0 && cx > 0 && cy >= 0);
        AssertLetterboxedArtworkBounds();

        // PiP & WindowTitleScanner ABI 2.1 checks
        fixed (char* pPip = "Picture-in-Picture", pProc = "msedge", pWt = "Song - YouTube - Chrome")
        {
            Assert.Equal(VnOk, vn_pip_is_pip_title(pPip, 18, out byte isPip));
            Assert.Equal((byte)1, isPip);
            Assert.Equal(VnOk, vn_pip_is_known_browser_process(pProc, 6, out byte isBrowser));
            Assert.Equal((byte)1, isBrowser);
            Assert.Equal(VnOk, vn_wtscanner_matches_platform_title(pWt, 23, out byte wtMatches));
            Assert.Equal((byte)1, wtMatches);
        }

        // Repeated create/close of vn_media_title_watch_*
        VerifyRepeatedTitleWatchLifecycle();

        // MediaProgressHelpers
        Assert.True(MediaProgressHelpers.HasLogicalSessionChanged("chrome.exe", "k1", "chrome.exe", "k2"));
        Assert.Equal("1:05:09", MediaProgressHelpers.FormatTime(new TimeSpan(1, 5, 9)));
        Assert.Equal("3:05", MediaProgressHelpers.FormatTime(new TimeSpan(0, 3, 5)));
    }

    [Fact]
    public void AbiV2_SafeHandleCreateDestroy_And_StatelessErrorPaths_DoNotLeakOrFail()
    {
        // Invalid raw handle destroy returns InvalidArgument
        Assert.Equal(VnErrInvalidArg, MediaEventsSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, MediaEventsSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, MediaEngineSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, MediaEngineSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, LyricsSessionSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, LyricsSessionSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, SpotifyCanvasSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, SpotifyCanvasSafeHandle.DestroyRaw(-1));

        // Repeated create/destroy SafeHandle leak checks
        for (int i = 0; i < 32; i++)
        {
            using var events = MediaEventsSafeHandle.Create();
            long sessionId = (long)events.DangerousGetHandle();
            Assert.True(sessionId > 0);
            events.SetWakeHwnd(0);
            Assert.Empty(events.DrainEvents());

            if (i < 6)
            {
                using var engine = MediaEngineSafeHandle.Create(sessionId, enableBrowserUrlInspection: false);
                engine.SetBrowserUrlInspection(true);
                Assert.NotEqual(string.Empty, engine.GetSnapshotJson());
                _ = engine.ProgressTick(DateTime.UtcNow.Ticks);
                engine.SeekNotify(TimeSpan.FromSeconds(15).Ticks, DateTime.UtcNow.Ticks);
                Assert.True(engine.TogglePin("sess-a", keepOnChange: false));
                Assert.False(engine.TogglePin("sess-a", keepOnChange: false));
            }

            using var lyrics = LyricsSessionSafeHandle.Create(sessionId, cacheCapacity: 16);
            lyrics.ConfigureSubtitles("en", allowAutoGenerated: true);

            using var canvas = SpotifyCanvasSafeHandle.Create(sessionId, _tempRoot);
            canvas.ClearCache();
        }

        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();

        // Post-dispose throws ObjectDisposedException
        var disposedEvents = MediaEventsSafeHandle.Create();
        disposedEvents.Dispose();
        Assert.Throws<ObjectDisposedException>(() => disposedEvents.DrainEvents());

        var disposedEngine = MediaEngineSafeHandle.Create(0);
        disposedEngine.Dispose();
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.GetSnapshotJson());
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.ProgressTick(0));

        // ABI 2.2 stateless error paths & multi-byte UTF-8 -> UTF-16 offset round-trips
        Assert.Throws<InvalidOperationException>(() => M10Native.ParseLyricsBlob("[]"u8, kind: 99));
        Assert.Throws<InvalidOperationException>(() => M10Native.DecodeKrc("bad01234"u8));
        Assert.Throws<InvalidOperationException>(() => M10Native.GenerateSpotifyTotp(ReadOnlySpan<byte>.Empty, 0));

        byte[] invalidPixels = [0, 1, 2, 3];
        Assert.False(M10Native.TryDetectArtworkBounds(invalidPixels, stride: -4, sw: 8, sh: 8, width: 8, height: 8, scaleX: 1.0, scaleY: 1.0, out _));
        Assert.False(M10Native.TryDetectArtworkBounds(invalidPixels, stride: 32, sw: 8, sh: 8, width: 8, height: 8, scaleX: 0.0, scaleY: 1.0, out _));

        // TTML multi-byte emoji UTF-8 -> UTF-16 offset alignment
        const string emojiTtml = "<tt xmlns=\"http://www.w3.org/ns/ttml\"><body><p begin=\"1s\" end=\"3s\" xml:space=\"preserve\"><span begin=\"1s\" end=\"2s\">🎵</span> <span begin=\"2s\" end=\"3s\">Đây</span></p></body></tt>";
        var parsedEmoji = M10Native.ParseLyricsText(emojiTtml, M10Native.LyricKindTtml);
        Assert.Single(parsedEmoji);
        Assert.Equal("🎵 Đây", parsedEmoji[0].Text);
        Assert.Equal(new[] { 0, 3 }, parsedEmoji[0].Words!.Select(w => w.Offset));
        Assert.Equal(new[] { 2, 3 }, parsedEmoji[0].Words!.Select(w => w.Length));
        Assert.Equal("1:05:09", M10Native.FormatProgressTime(new TimeSpan(1, 5, 9)));

        // ABI 2.2 YouTube ID extraction and volume session interop
        Assert.Equal("dQw4w9WgXcQ", M10Native.ExtractYouTubeVideoId("https://www.youtube.com/watch?v=dQw4w9WgXcQ"));
        Assert.Null(M10Native.ExtractYouTubeVideoId("not a youtube id"));

        var aliases = M10Native.GetVolumeProcessAliases();
        Assert.Contains(aliases, a => string.Equals(a.Token, "spotify", StringComparison.OrdinalIgnoreCase));
        Assert.True(M10Native.VolumeContainsSourceToken("Spotify Free", "spotify"));
        Assert.True(M10Native.VolumeMatchesExecutable(@"C:\App\msedge.exe", "msedge;chrome"));
        Assert.True(M10Native.VolumeSessionMatchesSource("Spotify", "", "", "Spotify.exe"));
        var scoreReq = new M10Native.VnVolumeSessionScoreReq { Pid = 10, LastPid = 10, State = 1, ProcessMatch = 1, SameSource = 1 };
        Assert.True(M10Native.ComputeVolumeSessionScore(in scoreReq) > 10_000.0);
    }

    [Fact]
    public async Task ViewModelsAndMarqueeController_UpdateRenderAndCleanup_Deterministically()
    {
        var fakeMedia = new FakeMediaDetectionService();
        var mediaVm = new MediaViewModel(fakeMedia);
        mediaVm.Update(new MediaInfo
        {
            CurrentTrack = "Bohemian Rhapsody",
            CurrentArtist = "Queen",
            MediaSource = "Spotify",
            IsPlaying = true
        });
        Assert.Equal("Bohemian Rhapsody", mediaVm.Title);
        Assert.Equal("Queen", mediaVm.Artist);
        Assert.Equal("Spotify", mediaVm.SourceIcon);

        // Generic platform artist falls back to MediaSource
        mediaVm.Update(new MediaInfo
        {
            CurrentTrack = "Live Stream",
            CurrentArtist = "YouTube",
            MediaSource = "YouTube",
            IsPlaying = true
        });
        Assert.Equal("YouTube", mediaVm.Artist);

        await mediaVm.PlayPauseCommand.ExecuteAsync(null);
        Assert.Equal(1, fakeMedia.PlayPauseCount);

        var progVm = new ProgressViewModel(fakeMedia) { IsExpandedCheck = () => true };
        progVm.Update(new MediaInfo
        {
            IsAnyMediaPlaying = true,
            IsPlaying = false,
            IsSeekEnabled = true,
            Duration = TimeSpan.FromSeconds(120),
            Position = TimeSpan.FromSeconds(30),
            MediaSource = "Spotify",
            CurrentTrack = "Song",
            CurrentArtist = "Artist",
            LastUpdated = DateTimeOffset.UtcNow
        });
        Assert.True(progVm.HasTimeline);
        Assert.Equal("0:30", progVm.CurrentTimeText);
        Assert.Equal("2:00", progVm.RemainingTimeText);
        Assert.Equal(0.25, progVm.Position, 2);

        await progVm.SeekToPosition(TimeSpan.FromSeconds(60));
        Assert.Equal(TimeSpan.FromSeconds(60), fakeMedia.LastSeek);

        // MarqueeController on isolated STA thread
        Exception? staError = null;
        var staThread = new Thread(() =>
        {
            try
            {
                MarqueeLayer MakeLayer() => new(
                    new Grid { Opacity = 1 },
                    new TextBlock(),
                    new TranslateTransform(),
                    new TranslateTransform());

                var titleTargets = new MarqueeTargets(MakeLayer(), MakeLayer());
                var artistTargets = new MarqueeTargets(MakeLayer(), MakeLayer());
                using var marquee = new MarqueeController(titleTargets, artistTargets, _ => 120);
                marquee.TransitionTrackText("Long Track Title", "Artist Name");
                marquee.UpdateTitleText("Updated Title");
                marquee.UpdateArtistText("Updated Artist");
                var tr = new TranslateTransform();
                MarqueeController.StartMarqueeAnimation(tr, 80);
                marquee.Stop();
            }
            catch (Exception ex)
            {
                staError = ex;
            }
            finally
            {
                Dispatcher.CurrentDispatcher.InvokeShutdown();
            }
        });
        staThread.SetApartmentState(ApartmentState.STA);
        staThread.Start();
        staThread.Join();
        Assert.Null(staError);
    }

    private static unsafe void AssertLetterboxedArtworkBounds()
    {
        byte[] bgra = new byte[8 * 8 * 4];
        for (int y = 2; y < 6; y++)
        {
            for (int x = 0; x < 8; x++)
            {
                int off = (y * 8 + x) * 4;
                bgra[off] = 200;
                bgra[off + 1] = 200;
                bgra[off + 2] = 200;
                bgra[off + 3] = 255;
            }
        }
        fixed (byte* pImg = bgra)
        {
            Assert.Equal(VnOk, vn_media_artwork_detect_content_bounds(pImg, bgra.Length, 32, 8, 8, 80, 80, 0.1, 0.1, out int ox, out int oy, out int ow, out int oh));
            Assert.Equal(0, ox);
            Assert.Equal(20, oy);
            Assert.Equal(80, ow);
            Assert.Equal(40, oh);
        }
    }

    private static unsafe void VerifyRepeatedTitleWatchLifecycle()
    {
        for (int i = 0; i < 15; i++)
        {
            using var ev = new ManualResetEvent(false);
            Assert.Equal(VnOk, vn_media_title_watch_create(ev.SafeWaitHandle.DangerousGetHandle(), out long watchHandle));
            Assert.True(watchHandle > 0);
            string nonExistent = "nonexistent.player.exe";
            fixed (char* pSrc = nonExistent)
            {
                Assert.Equal(VnOk, vn_media_title_watch_set_source(watchHandle, pSrc, nonExistent.Length, out byte active));
                Assert.Equal((byte)0, active);
            }
            Assert.Equal(VnOk, vn_media_title_watch_close(watchHandle));
        }
    }
}
