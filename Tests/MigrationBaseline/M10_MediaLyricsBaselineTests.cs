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

    // =========================================================================
    // Test Doubles (Headless, Deterministic)
    // =========================================================================

    private sealed class ManualTimeProvider : TimeProvider
    {
        private DateTimeOffset _utcNow;
        private long _timestamp;
        private readonly List<ManualTimer> _timers = [];

        public ManualTimeProvider(DateTimeOffset initialUtc)
        {
            _utcNow = initialUtc;
            _timestamp = initialUtc.UtcTicks;
        }

        public override DateTimeOffset GetUtcNow() => _utcNow;
        public override long GetTimestamp() => _timestamp;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;

        public void Advance(TimeSpan delta)
        {
            _utcNow += delta;
            _timestamp += delta.Ticks;
            foreach (var timer in _timers.ToArray())
            {
                timer.MaybeFire(_timestamp);
            }
        }

        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
        {
            var t = new ManualTimer(callback, state, _timestamp + dueTime.Ticks, period);
            _timers.Add(t);
            return t;
        }

        private sealed class ManualTimer(TimerCallback callback, object? state, long fireAtTicks, TimeSpan period) : ITimer
        {
            private long _fireAt = fireAtTicks;
            private bool _disposed;

            public void MaybeFire(long nowTicks)
            {
                if (_disposed || _fireAt == long.MaxValue || nowTicks < _fireAt) return;
                _fireAt = period == Timeout.InfiniteTimeSpan ? long.MaxValue : nowTicks + period.Ticks;
                callback(state);
            }

            public bool Change(TimeSpan dueTime, TimeSpan newPeriod)
            {
                if (_disposed) return false;
                _fireAt = dueTime == Timeout.InfiniteTimeSpan ? long.MaxValue : _fireAt + dueTime.Ticks;
                return true;
            }

            public ValueTask DisposeAsync()
            {
                Dispose();
                return ValueTask.CompletedTask;
            }

            public void Dispose() => _disposed = true;
        }
    }

    private sealed class StubHttpMessageHandler(Func<HttpRequestMessage, HttpResponseMessage> handler) : HttpMessageHandler
    {
        public List<Uri> RequestedUris { get; } = [];

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (request.RequestUri != null)
            {
                lock (RequestedUris) RequestedUris.Add(request.RequestUri);
            }
            return Task.FromResult(handler(request));
        }
    }

    private sealed class StubTransportSession : IMediaTransportSession
    {
        public object Identity { get; init; } = new();
        public string SourceAppUserModelId { get; init; } = "Spotify.exe";
        public MediaTransportControls? Controls { get; init; }
        public MediaTransportTimeline? Timeline { get; init; }
        public bool PlayPauseResult { get; init; } = true;
        public bool NextResult { get; init; } = true;
        public bool PreviousResult { get; init; } = true;
        public bool SeekResult { get; init; } = true;
        public List<long> SeekTargets { get; } = [];
        public int PlayPauseCalls { get; private set; }
        public int NextCalls { get; private set; }
        public int PreviousCalls { get; private set; }

        public MediaTransportControls? GetControls() => Controls;
        public MediaTransportTimeline? GetTimelineProperties() => Timeline;
        public Task<bool> TryTogglePlayPauseAsync() { PlayPauseCalls++; return Task.FromResult(PlayPauseResult); }
        public Task<bool> TrySkipNextAsync() { NextCalls++; return Task.FromResult(NextResult); }
        public Task<bool> TrySkipPreviousAsync() { PreviousCalls++; return Task.FromResult(PreviousResult); }
        public Task<bool> TryChangePlaybackPositionAsync(long ticks) { SeekTargets.Add(ticks); return Task.FromResult(SeekResult); }
        public Task<string?> GetTitleAsync() => Task.FromResult<string?>("Stub Title");
    }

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

    [Fact]
    public void Golden_LyricsParsing_LrcEnhancedTtmlAndTimedJson_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("lyrics-parsing-cases.json");
        var root = doc.RootElement;

        foreach (var lrcCase in root.GetProperty("lrcCases").EnumerateArray())
        {
            string lrc = lrcCase.GetProperty("lrc").GetString()!;
            var lines = LyricsService.ParseLrc(lrc);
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
            var lines = NativeLyricParser.Parse(xmlBytes, kind: 0);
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
            var lines = NativeLyricParser.Parse(jsonBytes, kind);
            var expLines = jsonCase.GetProperty("expectedLines").EnumerateArray().ToArray();
            Assert.Equal(expLines.Length, lines.Count);
            if (jsonCase.TryGetProperty("expectedProvider", out var provProp))
            {
                var lrcMux = LyricsService.ParseLrcMuxResult(json);
                Assert.NotNull(lrcMux);
                Assert.Equal(provProp.GetString(), lrcMux!.Provider);
            }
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
            Assert.Equal(normCase.GetProperty("expectedMatchNorm").GetString(), LyricsService.NormalizeForMatching(raw));

            fixed (char* pIn = raw)
            fixed (char* pOut = buf)
            {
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

        string krcJson = $"{{\"content\":\"{Convert.ToBase64String(rawKrc)}\"}}";
        using var kugouDoc = JsonDocument.Parse(krcJson);
        var kugouRes = LyricsService.ParseKugouDownloadResult(kugouDoc.RootElement);
        Assert.NotNull(kugouRes);
        Assert.Equal("Kugou", kugouRes!.Provider);
        Assert.Single(kugouRes.Lines);
        Assert.Equal("Hello", kugouRes.Lines[0].Text);
        Assert.NotNull(kugouRes.Lines[0].Words);
        Assert.Equal(2, kugouRes.Lines[0].Words!.Length);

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
        var mappedLines = NativeLyricParser.Parse(Encoding.UTF8.GetBytes(wordMapJson), kind: 2);
        Assert.Single(mappedLines);
        Assert.Equal(2, mappedLines[0].Words!.Length);

        // ParseEnhanced fallback when no '<' or invalid word tags
        var plainEnhanced = NativeLyricParser.ParseEnhanced(TimeSpan.FromSeconds(2), "Plain text");
        Assert.Null(plainEnhanced.Words);
        Assert.Equal("Plain text", plainEnhanced.Text);
    }

    [Fact]
    public unsafe void NativeLyrics_BoundaryErrorNullAndLargeInputs_ReturnExpectedErrorsOrResults()
    {
        // Empty input in managed wrapper
        Assert.Empty(NativeLyricParser.Parse(ReadOnlySpan<byte>.Empty, kind: 6));

        // Invalid native args
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse(null, 10, 0, 6, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 0, 0, 6, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 4 * 1024 * 1024 + 1, 0, 6, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 3, 1, 6, out _, out _, out _, out _, out _)); // odd length UTF-16
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parse((byte*)1, 4, 0, 99, out _, out _, out _, out _, out _)); // invalid kind
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parsed_close(0));
        Assert.Equal(VnErrInvalidArg, vn_lyrics_parsed_close(-12345));

        // Malformed XML throws XmlException
        Assert.Throws<XmlException>(() => NativeLyricParser.Parse("<tt><body><p>unclosed"u8, kind: 0));

        // Malformed KRC magic / invalid base64
        using var badBase64Doc = JsonDocument.Parse("{\"content\":\"not!base64\"}");
        Assert.Null(LyricsService.ParseKugouDownloadResult(badBase64Doc.RootElement));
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
        var largeLines = LyricsService.ParseLrc(sb.ToString());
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
            var parsed = LyricsService.ParseLrc(payload);
            Assert.Equal(2, parsed.Count);
            Assert.Equal($"Parallel line {i}", parsed[0].Text);
        });
    }

    [Fact]
    public async Task LyricsService_WithStubHttp_ResolvesAmllLrclibLrcMuxNetEaseAndCaches()
    {
        int amllCalls = 0;
        using var amllHttp = new HttpClient(new StubHttpMessageHandler(req =>
        {
            Interlocked.Increment(ref amllCalls);
            const string ttml = "<tt xmlns=\"http://www.w3.org/ns/ttml\"><body><div><p begin=\"00:01.000\" end=\"00:03.000\">AMLL Line</p></div></body></tt>";
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(ttml, Encoding.UTF8, "application/xml") };
        })) { BaseAddress = new Uri("https://raw.githubusercontent.com") };

        using var lrclibHttp = new HttpClient(new StubHttpMessageHandler(_ =>
            new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent("{\"syncedLyrics\":\"[00:01.00]LRCLIB Exact\"}", Encoding.UTF8, "application/json")
            })) { BaseAddress = new Uri("https://lrclib.net") };

        using var lrcMuxHttp = new HttpClient(new StubHttpMessageHandler(_ =>
            new HttpResponseMessage(HttpStatusCode.NotFound))) { BaseAddress = new Uri("https://api.lrcmux.dev") };

        using var netEaseHttp = new HttpClient(new StubHttpMessageHandler(req =>
        {
            if (req.RequestUri!.AbsolutePath.Contains("cloudsearch", StringComparison.Ordinal))
            {
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent("{\"code\":200,\"result\":{\"songs\":[{\"id\":9911,\"name\":\"Hello\",\"dt\":180000,\"ar\":[{\"name\":\"Adele\"}]}]}}", Encoding.UTF8, "application/json")
                };
            }
            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent("{\"lrc\":{\"lyric\":\"[00:01.00]NetEase Line\"}}", Encoding.UTF8, "application/json")
            };
        })) { BaseAddress = new Uri("https://music.163.com") };

        using var kugouHttp = new HttpClient(new StubHttpMessageHandler(_ =>
            new HttpResponseMessage(HttpStatusCode.NotFound))) { BaseAddress = new Uri("https://lyrics.kugou.com") };
        using var qqHttp = new HttpClient(new StubHttpMessageHandler(_ =>
            new HttpResponseMessage(HttpStatusCode.NotFound))) { BaseAddress = new Uri("https://c.y.qq.com") };

        using var service = new LyricsService(lrclibHttp, lrcMuxHttp, cacheCapacity: 4, netEaseHttp, amllHttp, null, kugouHttp, qqHttp);

        // 1. AMLL hit via Spotify track ID + cache hit on second call
        var r1 = await service.FetchSyncedLyricsAsync("Track A", "Artist A", 180, spotifyTrackId: "spotify:track:4cOdK2wGLETKBW3PvgPWqT");
        var r2 = await service.FetchSyncedLyricsAsync("Track A", "Artist A", 180, spotifyTrackId: "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=abc");
        Assert.NotNull(r1);
        Assert.Equal(LyricsProviderOrder.Amll, r1!.Provider);
        Assert.Equal("AMLL Line", r1.Lines[0].Text);
        Assert.Equal(1, amllCalls);
        Assert.Same(r1, r2);

        // 2. Explicit NetEase provider
        var ne = await service.FetchSyncedLyricsAsync("Hello", "Adele", 180, providerOrder: "NetEase");
        Assert.NotNull(ne);
        Assert.Equal("NetEase", ne!.Provider);
        Assert.Equal("NetEase Line", ne.Lines[0].Text);

        // 3. Explicit LRCLIB provider
        var lrc = await service.FetchSyncedLyricsAsync("Song (Official Video)", "Artist feat. Someone", 180, providerOrder: "LRCLIB");
        Assert.NotNull(lrc);
        Assert.Equal("LRCLIB", lrc!.Provider);
        Assert.Equal("LRCLIB Exact", lrc.Lines[0].Text);

        // 4. GenerateSearchCandidates pipe & dash decomposition
        var cands = LyricsService.GenerateSearchCandidates("Artist | Track Name (Official Video)", "YouTube");
        Assert.Contains(cands, c => c.Track == "Track Name" && c.Artist == "Artist");
        Assert.Contains(cands, c => c.Track == "Artist" && c.Artist == "Track Name");
        Assert.Contains(cands, c => c.Track == "Artist | Track Name" && c.Artist == "");

        service.Dispose();
        Assert.Null(await service.FetchSyncedLyricsAsync("AfterDispose", "Artist", 100));
    }

    // =========================================================================
    // 2. Browser Media Policy, Recovery Policy & Timing Decisions
    // =========================================================================

    [Fact]
    public void Golden_BrowserMediaPolicyAndRecovery_MatchExpectedOutputs()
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

            var dec = BrowserMediaTransitionPolicy.EvaluateLikelyYouTubeAd(
                ad.GetProperty("isBrowserSession").GetBoolean(),
                ad.GetProperty("hasStableTrack").GetBoolean(),
                ad.GetProperty("lastSource").GetString(),
                ad.GetProperty("lastSessionKey").GetString(),
                ad.GetProperty("currentSessionKey").GetString(),
                ad.GetProperty("currentTrack").GetString(),
                TimeSpan.FromSeconds(ad.GetProperty("durationSeconds").GetDouble()),
                ad.GetProperty("hasYouTubeWindow").GetBoolean(),
                ad.GetProperty("currentTrackMatchesYouTubeWindow").GetBoolean(),
                started,
                now);

            Assert.Equal(ad.GetProperty("expectedHold").GetBoolean(), dec.ShouldHold);
            Assert.Equal(ad.GetProperty("expectedWasActive").GetBoolean(), dec.WasTransitionActive);
            if (ad.GetProperty("expectedStartedAtNow").GetBoolean())
            {
                Assert.Equal(now, dec.TransitionStartedUtc);
            }
        }

        foreach (var junk in root.GetProperty("junkMetadataCases").EnumerateArray())
        {
            var dec = BrowserMediaTransitionPolicy.EvaluateYouTubeJunkMetadata(
                junk.GetProperty("isBrowserSession").GetBoolean(),
                junk.GetProperty("hasStableTrack").GetBoolean(),
                junk.GetProperty("lastSource").GetString(),
                junk.GetProperty("hasYouTubeWindow").GetBoolean(),
                baseUtc,
                baseUtc.AddSeconds(junk.GetProperty("elapsedSeconds").GetDouble()));
            Assert.Equal(junk.GetProperty("expectedHold").GetBoolean(), dec.ShouldHold);
        }

        foreach (var carry in root.GetProperty("carrySourceCases").EnumerateArray())
        {
            bool actual = BrowserMediaTransitionPolicy.ShouldCarryYouTubeSource(
                carry.GetProperty("isBrowserSession").GetBoolean(),
                carry.GetProperty("hint").GetString(),
                carry.GetProperty("lastSource").GetString(),
                carry.GetProperty("stableSource").GetString(),
                carry.GetProperty("completingAd").GetBoolean());
            Assert.Equal(carry.GetProperty("expectedCarry").GetBoolean(), actual);
        }

        foreach (var poll in root.GetProperty("recoveryPollIntervalsMs").EnumerateArray())
        {
            var interval = MediaMetadataRecoveryPolicy.GetAwaitingMetadataPollInterval(
                TimeSpan.FromMilliseconds(poll.GetProperty("elapsedMs").GetDouble()));
            Assert.Equal(poll.GetProperty("expectedMs").GetDouble(), interval.TotalMilliseconds);
        }

        foreach (var gap in root.GetProperty("transientSessionGapCases").EnumerateArray())
        {
            var dec = MediaMetadataRecoveryPolicy.EvaluateTransientSessionGap(
                gap.GetProperty("hasResolvedSession").GetBoolean(),
                gap.GetProperty("hasStableTrack").GetBoolean(),
                gap.GetProperty("lastSource").GetString(),
                baseUtc,
                baseUtc.AddMilliseconds(gap.GetProperty("elapsedMs").GetDouble()));
            Assert.Equal(gap.GetProperty("expectedHold").GetBoolean(), dec.ShouldHold);
        }
    }

    [Fact]
    public unsafe void MediaTimingAndRecoveryPolicies_InvalidArgsAndEdgeCases_MatchContract()
    {
        Assert.Equal(VnErrInvalidArg, vn_browser_media_eval_likely_youtube_ad(
            1, 1, null, 0, null, 0, null, 0, null, 0, 0, 1, 0, 0, 0, null));

        Assert.Equal(DetectionMode.AwaitingMetadata, MediaMetadataRecoveryPolicy.SelectDetectionMode(true, "", false));
        Assert.Equal(DetectionMode.AwaitingMetadata, MediaMetadataRecoveryPolicy.SelectDetectionMode(false, "Track", false, isSessionGapRecovery: true));
        Assert.Equal(DetectionMode.Idle, MediaMetadataRecoveryPolicy.SelectDetectionMode(false, "Track", false));
        Assert.Equal(DetectionMode.EventDriven, MediaMetadataRecoveryPolicy.SelectDetectionMode(true, "Track", false));
        Assert.Equal(DetectionMode.ThrottledMedia, MediaMetadataRecoveryPolicy.SelectDetectionMode(true, "Track", true));

        Assert.False(MediaMetadataRecoveryPolicy.CanUseBrowserWindowTitleFallback(true, "Browser"));
        Assert.True(MediaMetadataRecoveryPolicy.CanUseBrowserWindowTitleFallback(false, "Browser"));
        Assert.False(MediaMetadataRecoveryPolicy.CanUseBrowserWindowTitleFallback(false, "Spotify"));

        Assert.True(MediaMetadataRecoveryPolicy.ShouldContinueAfterJunkTitle(true, true));
        Assert.False(MediaMetadataRecoveryPolicy.ShouldContinueAfterJunkTitle(true, false));
        Assert.True(MediaMetadataRecoveryPolicy.ShouldSuppressActiveEmptyPublish(true, "   "));
        Assert.False(MediaMetadataRecoveryPolicy.ShouldSuppressActiveEmptyPublish(false, ""));

        var t0 = new DateTime(2026, 7, 27, 3, 0, 0, DateTimeKind.Utc);
        var (holdYt, startYt, sigYt) = MediaTimingDecisions.EvaluateEmptyMetadataHold(
            "", true, "", "YouTube", DateTime.MinValue, "Track|Artist|YouTube", t0);
        Assert.True(holdYt);
        Assert.Equal(t0, startYt);
        Assert.Equal("Track|Artist|YouTube", sigYt);

        // Long-hold source (YouTube) holds at 3.5s, expires at 4.0s
        var (holdAt35, _, _) = MediaTimingDecisions.EvaluateEmptyMetadataHold(
            "", true, "", "YouTube", t0, "sig", t0.AddSeconds(3.5));
        var (holdAt40, _, _) = MediaTimingDecisions.EvaluateEmptyMetadataHold(
            "", true, "", "YouTube", t0, "sig", t0.AddSeconds(4.0));
        Assert.True(holdAt35);
        Assert.False(holdAt40);

        // SoundCloud preservation within freshness window
        var scPreserve = MediaTimingDecisions.ShouldPreserveSoundCloud(new SoundCloudPreserveParams(
            MediaSource: "Browser",
            CurrentTrack: "Track",
            CurrentArtist: "Artist",
            SourceAppId: "chrome.exe",
            SessionInstanceKey: "chrome.exe|1",
            LastSource: "SoundCloud",
            LastPublishedSessionInstanceKey: "chrome.exe|1",
            LastMetadataChangeTime: t0,
            Now: t0.AddSeconds(1.5),
            HasSessionOverride: false,
            SessionOverride: "",
            FreshnessSeconds: 3.0));
        Assert.True(scPreserve);
    }

    // =========================================================================
    // 3. Platform Classification, Link Parsing, SoundCloud, YouTube, Spotify
    // =========================================================================

    [Fact]
    public void Golden_PlatformDetectionAndWindowTitleParsing_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("appIdClassification").EnumerateArray())
        {
            string appId = item.GetProperty("appId").GetString()!;
            var expectedPlat = Enum.Parse<MediaPlatform>(item.GetProperty("expectedPlatform").GetString()!);
            Assert.Equal(expectedPlat, PlatformDetector.DetectFromAppId(appId));
            Assert.Equal(item.GetProperty("expectedIsBrowser").GetBoolean(), PlatformDetector.IsBrowserApp(appId));
        }

        foreach (var wt in root.GetProperty("windowTitleParsing").EnumerateArray())
        {
            string title = wt.GetProperty("windowTitle").GetString()!;
            var platform = Enum.Parse<MediaPlatform>(wt.GetProperty("platform").GetString()!);
            string extracted = PlatformDetector.ExtractTitleFromWindow(title, platform);
            Assert.Equal(wt.GetProperty("expectedExtracted").GetString(), extracted);

            if (platform == MediaPlatform.Spotify)
            {
                var (artist, track) = PlatformDetector.ParseSpotifyTitle(extracted);
                Assert.Equal(wt.GetProperty("expectedSpotifyArtist").GetString(), artist);
                Assert.Equal(wt.GetProperty("expectedSpotifyTrack").GetString(), track);
            }
            else if (platform == MediaPlatform.SoundCloud)
            {
                var (artist, track) = PlatformDetector.ParseSoundCloudTitle(extracted);
                Assert.Equal(wt.GetProperty("expectedScArtist").GetString(), artist);
                Assert.Equal(wt.GetProperty("expectedScTrack").GetString(), track);
            }
        }

        // Retired enum IDs 6 & 7 parse as Unknown, valid ones round-trip
        Assert.Equal(MediaPlatform.Unknown, MediaPlatformExtensions.ParsePlatform(""));
        Assert.Equal("YouTube", MediaPlatform.YouTube.ToDisplayString());
        Assert.Equal(MediaPlatform.SoundCloud, MediaPlatformExtensions.ParsePlatform("SoundCloud"));
        Assert.Equal(MediaPlatform.Bilibili, MediaPlatformExtensions.ParsePlatform("Bilibili"));

        // MediaSourceClassifier
        var info = new MediaInfo();
        MediaSourceClassifier.ApplyFromAppId(info, "Spotify.exe");
        Assert.Equal(MediaPlatform.Spotify, info.Platform);
        Assert.True(info.IsSpotifyPlaying);
        Assert.True(info.IsSpotifyRunning);

        var browserInfo = new MediaInfo { MediaSource = "Browser" };
        MediaSourceClassifier.RefineFromMetadata(browserInfo, "video", "youtube", "");
        Assert.Equal(MediaPlatform.YouTube, browserInfo.Platform);

        Assert.True(MediaSourceClassifier.MatchesSpotifyWebCaption("Song • Artist - Google Chrome", "Song", "Artist"));
        Assert.True(MediaSourceClassifier.TryHandleJunkTitle(new MediaInfo { MediaSource = "YouTube" }, "Advertisement", "YouTube"));
    }

    [Fact]
    public void Golden_SoundCloudAndHeuristics_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var sc = doc.RootElement.GetProperty("soundcloudMatching");

        foreach (var ex in sc.GetProperty("urlExtractions").EnumerateArray())
        {
            string? expected = ex.GetProperty("expected").ValueKind == JsonValueKind.Null ? null : ex.GetProperty("expected").GetString();
            Assert.Equal(expected, SoundCloudMatching.ExtractTrackUrl(ex.GetProperty("raw").GetString()!));
        }

        foreach (var norm in sc.GetProperty("artworkNormalization").EnumerateArray())
        {
            Assert.Equal(norm.GetProperty("expected").GetString(), SoundCloudMatching.NormalizeArtworkUrl(norm.GetProperty("raw").GetString()!));
        }

        var ranked = SoundCloudMatching.ExtractTrackUrlsFromSearchHtml(
            sc.GetProperty("searchHtml").GetString()!,
            sc.GetProperty("searchTitle").GetString()!,
            sc.GetProperty("searchArtist").GetString()!);
        Assert.NotEmpty(ranked);
        Assert.Equal(sc.GetProperty("expectedTopUrl").GetString(), ranked[0].Url);

        Assert.False(SoundCloudMatching.IsValidTrackCandidate("charts", "top"));
        Assert.True(SoundCloudMatching.IsValidTrackCandidate("m83", "midnight-city"));
        Assert.True(SoundCloudMatching.IsOEmbedMatch("Midnight City", "M83", "Midnight City by M83", "M83", 5, strictMode: true));
        Assert.False(SoundCloudMatching.IsOEmbedMatch("Different Song", "M83", "Midnight City", "M83", 5, strictMode: true));

        // MediaHeuristics
        Assert.Equal("hello world!|artist", MediaHeuristics.BuildTrackIdentity("Hello World!", "Artist"));
        Assert.Equal("|", MediaHeuristics.BuildTrackIdentity("", ""));
        Assert.Equal("sess-1", MediaHeuristics.BuildSourceOverrideKey("sess-1", "chrome.exe"));
        Assert.Equal("", MediaHeuristics.BuildSourceOverrideKey("", "chrome.exe"));
        Assert.True(MediaHeuristics.IsIgnoredSourceApp("V-Notch.exe"));
        Assert.False(MediaHeuristics.IsIgnoredSourceApp("Spotify.exe"));
        Assert.True(MediaHeuristics.IsLikelySoundCloudPlaceholderArtworkUrl("https://a1.sndcdn.com/images/default_avatar_large.png"));
        Assert.False(MediaHeuristics.IsLikelySoundCloudPlaceholderArtworkUrl("https://i1.sndcdn.com/artworks-123-t500x500.jpg"));
        Assert.True(MediaHeuristics.SpotifyTitleContainsTrack("Daft Punk - One More Time (Radio Edit)", "One More Time"));
    }

    [Fact]
    public unsafe void Golden_YouTubeParsingSubtitlesAndCooldown_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var root = doc.RootElement;

        foreach (var iso in root.GetProperty("youtubeIsoDurations").EnumerateArray())
        {
            var actual = YouTubeMetadataParsing.ParseIso8601Duration(iso.GetProperty("iso").GetString()!);
            Assert.Equal(iso.GetProperty("expectedSeconds").GetInt64(), (long)actual.TotalSeconds);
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

        // YouTubeMetadataParsing.ParseUtf8 across kinds 0, 1, 2, 3, 4, 5, 6, 12
        var dataSearch = YouTubeMetadataParsing.ParseUtf8(
            "{\"items\":[{\"id\":{\"videoId\":\"dQw4w9WgXcQ\"},\"snippet\":{\"title\":\"Never Gonna Give You Up\",\"channelTitle\":\"Rick Astley\"}}]}"u8,
            kind: 0, expected: "Never Gonna Give You Up");
        Assert.True(dataSearch.HasCollection);
        Assert.Single(dataSearch.Items);
        Assert.Equal("dQw4w9WgXcQ", dataSearch.Items[0].First);

        var piped = YouTubeMetadataParsing.ParseUtf8(
            "{\"items\":[{\"url\":\"/watch?v=dQw4w9WgXcQ\",\"title\":\"Never Gonna Give You Up\",\"uploaderName\":\"Rick\",\"thumbnail\":\"https://i.ytimg.com/1.jpg\",\"duration\":213}]}"u8,
            kind: 1, expected: "Never Gonna Give You Up");
        Assert.Single(piped.Items);
        Assert.Equal(TimeSpan.FromSeconds(213).Ticks, piped.Items[0].Ticks);

        var invidious = YouTubeMetadataParsing.ParseUtf8(
            "[{\"videoId\":\"dQw4w9WgXcQ\",\"title\":\"Never Gonna Give You Up\",\"author\":\"Rick\",\"lengthSeconds\":213}]"u8,
            kind: 2, expected: "Never Gonna Give You Up");
        Assert.Single(invidious.Items);

        var oembed = YouTubeMetadataParsing.ParseUtf8(
            "{\"title\":\"Never Gonna Give You Up\",\"author_name\":\"Rick Astley\"}"u8,
            kind: 3, expected: "dQw4w9WgXcQ");
        Assert.Single(oembed.Items);
        Assert.Equal("Rick Astley", oembed.Items[0].Third);

        var dataVideo = YouTubeMetadataParsing.ParseUtf8(
            "{\"items\":[{\"snippet\":{\"title\":\"Video\",\"channelTitle\":\"Chan\",\"thumbnails\":{\"high\":{\"url\":\"https://i.ytimg.com/hq.jpg\"}}},\"contentDetails\":{\"duration\":\"PT3M33S\"}}]}"u8,
            kind: 4, expected: "dQw4w9WgXcQ");
        Assert.Single(dataVideo.Items);
        Assert.Equal(TimeSpan.FromSeconds(213).Ticks, dataVideo.Items[0].Ticks);

        var json3 = YouTubeMetadataParsing.ParseUtf8(
            "{\"events\":[{\"tStartMs\":2500,\"segs\":[{\"utf8\":\"Second cue\"}]},{\"tStartMs\":1000,\"segs\":[{\"utf8\":\"First &amp; cue\"}]}]}"u8,
            kind: 6);
        Assert.Equal(2, json3.Items.Count);
        Assert.Equal("First &amp; cue", json3.Items[0].First);
        Assert.Equal(TimeSpan.FromMilliseconds(1000).Ticks, json3.Items[0].Ticks);

        var innertubeLang = YouTubeMetadataParsing.ParseUtf8(
            "{\"videoDetails\":{\"title\":\"Song\",\"defaultAudioLanguage\":\"ja.4\"}}"u8,
            kind: 12);
        Assert.Single(innertubeLang.Items);
        Assert.Equal("ja", innertubeLang.Items[0].First);

        // API key extraction + quota detection
        byte[] watchHtml = Encoding.UTF8.GetBytes("{\"INNERTUBE_API_KEY\":\"AIzaSyTestKey_123456\"}");
        Assert.Equal("AIzaSyTestKey_123456", NativeCatalogParser.ExtractYouTubeApiKey(watchHtml));
        Assert.True(YouTubeMetadataParsing.LooksLikeQuotaExceeded("{\"error\":{\"errors\":[{\"reason\":\"quotaExceeded\"}]}}"u8));
        Assert.False(YouTubeMetadataParsing.LooksLikeQuotaExceeded("{\"items\":[]}"u8));

        // Subtitle track ordering & JSON3/XML parsing
        var tracks = new[]
        {
            new YouTubeCaptionTrack("en", "English (auto-generated)", "a.en", "https://example/a", true) { NativeLanguageCode = "ja" },
            new YouTubeCaptionTrack("ja", "Japanese", ".ja", "https://example/ja", false) { NativeLanguageCode = "ja" },
            new YouTubeCaptionTrack("en-US", "English", ".en", "https://example/en", false) { NativeLanguageCode = "ja" },
        };
        var ordered = YouTubeSubtitleService.GetOrderedCandidateTracks(tracks, ["native", "english", "auto"]);
        Assert.Equal(3, ordered.Count);
        Assert.Equal("ja", ordered[0].LanguageCode);
        Assert.Equal("en-US", ordered[1].LanguageCode);
        Assert.True(ordered[2].IsAutoGenerated);

        var filteredNoAuto = YouTubeSubtitleService.GetOrderedCandidateTracks(tracks, ["native", "english", "auto"], ignoreAutoGenerated: true);
        Assert.Equal(2, filteredNoAuto.Count);
        Assert.DoesNotContain(filteredNoAuto, t => t.IsAutoGenerated);

        // Quota cooldown deterministic clock
        DateTime fakeNow = new(2026, 7, 27, 10, 0, 0, DateTimeKind.Utc);
        var cooldown = new YouTubeQuotaCooldown(() => fakeNow);
        Assert.False(cooldown.IsActive("key-1"));
        cooldown.Trip("key-1");
        Assert.True(cooldown.IsActive("key-1"));
        fakeNow = fakeNow.AddHours(12);
        Assert.True(cooldown.IsActive("key-1"));
        // vn_youtube_quota_compute_until_ticks resets at UTC day + 1d + 8h (2026-07-28T08:00:00Z).
        fakeNow = fakeNow.AddHours(10);
        Assert.False(cooldown.IsActive("key-1"));
    }

    [Fact]
    public async Task YouTubeSubtitleService_WithStubHttp_FetchesAndCachesCaptions()
    {
        int playerCalls = 0;
        using var http = new HttpClient(new StubHttpMessageHandler(req =>
        {
            if (req.RequestUri!.AbsolutePath.Contains("youtubei/v1/player", StringComparison.Ordinal))
            {
                Interlocked.Increment(ref playerCalls);
                const string playerJson = "{\"videoDetails\":{\"title\":\"Test\",\"defaultAudioLanguage\":\"en\"},\"captions\":{\"playerCaptionsTracklistRenderer\":{\"captionTracks\":[{\"baseUrl\":\"https://www.youtube.com/api/timedtext?v=dQw4w9WgXcQ&lang=en\",\"languageCode\":\"en\",\"vssId\":\".en\",\"name\":{\"simpleText\":\"English\"}}]}}}";
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(playerJson, Encoding.UTF8, "application/json") };
            }
            const string timedJson3 = "{\"events\":[{\"tStartMs\":500,\"segs\":[{\"utf8\":\"Hello subtitle\"}]}]}";
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(timedJson3, Encoding.UTF8, "application/json") };
        }));

        using var subs = new YouTubeSubtitleService(http);
        subs.SetMode("native,english,auto");
        subs.SetNativeLangHint("en");
        var first = await subs.FetchSubtitlesAsync("dQw4w9WgXcQ");
        var second = await subs.FetchSubtitlesAsync("dQw4w9WgXcQ");
        Assert.NotNull(first);
        Assert.Single(first!);
        Assert.Equal("Hello subtitle", first[0].Text);
        Assert.Equal(1, playerCalls);
        Assert.Same(first, second);
    }

    [Fact]
    public async Task Golden_SpotifyAndMusixmatch_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var sp = doc.RootElement.GetProperty("spotifyMatching");
        string pfJson = sp.GetProperty("pathfinderJson").GetString()!;

        Assert.Equal(sp.GetProperty("expectedTrackId").GetString(), SpotifyTrackMatcher.ParsePathfinderTrackId(pfJson, "Never Gonna Give You Up", "Rick Astley"));
        Assert.Equal(sp.GetProperty("expectedArtists").GetString(), SpotifyTrackMatcher.ParsePathfinderTrackArtists(Encoding.UTF8.GetBytes(pfJson), "Never Gonna Give You Up", "Rick Astley", "Whenever You Need Somebody"));

        var sel = NativeCatalogParser.Select(pfJson, kind: 1, "Never Gonna Give You Up", "Rick Astley");
        Assert.Equal(sp.GetProperty("expectedTrackId").GetString(), sel.Text);
        Assert.Equal(sp.GetProperty("expectedCoverUrl").GetString(), sel.Key);

        // RFC 4226/6238 SHA-1 TOTP test vector (6 digits at t=59s -> 287082)
        byte[] secret = Convert.FromHexString(sp.GetProperty("totpTestSecretHex").GetString()!);
        long tsMs = sp.GetProperty("totpTestTimestampMs").GetInt64();
        Assert.Equal(sp.GetProperty("expectedRfcTotp6").GetString(), SpotifyTokenProvider.GenerateTotp(secret, tsMs));

        // SpotifyCanvasProtocol request encoding + protobuf response parsing + URI allowlist
        byte[] reqBytes = SpotifyCanvasProtocol.BuildCanvasRequest("4cOdK2wGLETKBW3PvgPWqT");
        Assert.True(reqBytes.Length > 14);
        Assert.Contains("spotify:track:4cOdK2wGLETKBW3PvgPWqT", Encoding.ASCII.GetString(reqBytes));

        byte[] urlBytes = Encoding.UTF8.GetBytes("https://canvaz.scdn.co/upload/artist/video.mp4");
        byte[] innerCanvas = new byte[2 + urlBytes.Length];
        innerCanvas[0] = 0x12; // field 2, wire type 2 (length-delimited)
        innerCanvas[1] = (byte)urlBytes.Length;
        Buffer.BlockCopy(urlBytes, 0, innerCanvas, 2, urlBytes.Length);
        byte[] outerResp = new byte[2 + innerCanvas.Length];
        outerResp[0] = 0x0A; // field 1, wire type 2
        outerResp[1] = (byte)innerCanvas.Length;
        Buffer.BlockCopy(innerCanvas, 0, outerResp, 2, innerCanvas.Length);
        var parsedUri = SpotifyCanvasProtocol.ParseCanvasResponse(outerResp);
        Assert.NotNull(parsedUri);
        Assert.Equal("https://canvaz.scdn.co/upload/artist/video.mp4", parsedUri!.ToString());
        Assert.False(SpotifyCanvasProtocol.TryCreateCanvasUri("http://evil.example.com/video.mp4", out _));
        Assert.False(SpotifyCanvasProtocol.TryCreateCanvasUri("https://canvaz.scdn.co/video.png", out _));

        // Consent state transitions
        var settings = new NotchSettings();
        Assert.False(SpotifyCanvasConsent.HasAccepted(settings));
        Assert.False(SpotifyCanvasConsent.TryEnable(settings, () => false));
        Assert.True(SpotifyCanvasConsent.TryEnable(settings, () => true));
        Assert.True(SpotifyCanvasConsent.HasAccepted(settings));
        SpotifyCanvasConsent.Revoke(settings);
        Assert.False(SpotifyCanvasConsent.HasAccepted(settings));

        // Script metadata hash extraction across chunk boundary
        string jsBundle = new string('x', 8170) + "'findTracks','query','" + new string('a', 64) + "','canvas','query','" + new string('b', 64) + "'";
        await using var jsStream = new MemoryStream(Encoding.Latin1.GetBytes(jsBundle));
        var hashes = await SpotifyScriptMetadataReader.ReadMetadataAsync(jsStream, 1024 * 1024, CancellationToken.None);
        Assert.NotNull(hashes);
        Assert.Equal(new string('a', 64), hashes!.FindTracksHash);
        Assert.Equal(new string('b', 64), hashes.CanvasHash);

        // SpotifyQueryMetadataProvider & SpotifyJson & SpotifyHttpResponseReader
        Assert.True(SpotifyQueryMetadataProvider.ContainsPersistedQueryNotFound("{\"errors\":[{\"message\":\"PersistedQueryNotFound\"}]}"));
        using var spJsonDoc = JsonDocument.Parse("{\"outer\":{\"User_Token\":\"tok-123\",\"Status_Code\":200}}");
        Assert.Equal("tok-123", SpotifyJson.FindStringProperty(spJsonDoc.RootElement, "user_token", 0));
        Assert.Equal(200d, SpotifyJson.FindNumberProperty(spJsonDoc.RootElement, "status_code", 0));

        // MusixmatchTrackResolver + SpotifyCanvasService end-to-end with stub HttpClient
        using var stubHttp = new HttpClient(new StubHttpMessageHandler(req =>
        {
            string uri = req.RequestUri!.ToString();
            if (uri.Contains("api/server-time", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"serverTime\":1700000000}", Encoding.UTF8, "application/json") };
            if (uri.Contains("api/token", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"accessToken\":\"tok-abc\",\"accessTokenExpirationTimestampMs\":4102444800000}", Encoding.UTF8, "application/json") };
            if (uri.Contains("pathfinder/v2/query", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"data\":{\"searchV2\":{\"tracksV2\":{\"items\":[]}}}}", Encoding.UTF8, "application/json") };
            if (uri.Contains("token.get", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"message\":{\"body\":{\"user_token\":\"mxm-tok\"}}}", Encoding.UTF8, "application/json") };
            if (uri.Contains("macro.subtitles.get", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("{\"message\":{\"body\":{\"macro_calls\":{\"matcher.track.get\":{\"message\":{\"body\":{\"track\":{\"track_name\":\"Never Gonna Give You Up\",\"artist_name\":\"Rick Astley\",\"track_length\":213,\"track_spotify_id\":\"4cOdK2wGLETKBW3PvgPWqT\"}}}}}}}}", Encoding.UTF8, "application/json") };
            if (uri.Contains("canvaz", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(outerResp) };
            return new HttpResponseMessage(HttpStatusCode.NotFound);
        }));

        using var mxm = new MusixmatchTrackResolver(stubHttp);
        Assert.Equal("4cOdK2wGLETKBW3PvgPWqT", await mxm.ResolveTrackIdAsync("Never Gonna Give You Up", "Rick Astley", TimeSpan.FromSeconds(213), CancellationToken.None));

        using var canvasService = new SpotifyCanvasService(stubHttp);
        var canvasUri = await canvasService.FetchCanvasAsync("Never Gonna Give You Up", "Rick Astley", TimeSpan.FromSeconds(213), "sp_dc=valid_cookie_value_123456");
        Assert.Equal("https://canvaz.scdn.co/upload/artist/video.mp4", canvasUri?.ToString());
    }

    [Fact]
    public unsafe void NativeYouTubeAndCatalog_ErrorBoundaryAndLargeJson_BehaveDeterministically()
    {
        Assert.Equal(VnErrInvalidArg, vn_youtube_parse_utf8(null, 5, 0, null, 0, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_youtube_parse_utf8((byte*)1, 2 * 1024 * 1024 + 1, 0, null, 0, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_youtube_parse_utf8((byte*)1, 5, 99, null, 0, out _, out _, out _, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_youtube_parsed_close(0));
        Assert.Throws<JsonException>(() => YouTubeMetadataParsing.ParseUtf8("{malformed"u8, 0, "x"));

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
        var parsedHuge = YouTubeMetadataParsing.ParseUtf8(hugeJson3, kind: 6);
        Assert.Equal(600, parsedHuge.Items.Count);
        Assert.Equal("Cue 599", parsedHuge.Items[0].First); // sorted ascending by tStartMs

        for (int i = 0; i < 50; i++)
        {
            fixed (byte* p = hugeJson3)
            {
                Assert.Equal(VnOk, vn_youtube_parse_utf8(p, hugeJson3.Length, 6, null, 0, out long h, out _, out int cnt, out _, out _));
                Assert.Equal(600, cnt);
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
            static double? OptDouble(JsonElement e, string prop) =>
                e.TryGetProperty(prop, out var v) && v.ValueKind == JsonValueKind.Number ? v.GetDouble() : null;

            int score = SessionScorer.Score(new SessionScoreInputs
            {
                HasTitle = inp.GetProperty("hasTitle").GetBoolean(),
                HasArtist = inp.GetProperty("hasArtist").GetBoolean(),
                HasThumbnail = inp.GetProperty("hasThumbnail").GetBoolean(),
                ArtistIsNonGeneric = inp.GetProperty("artistIsNonGeneric").GetBoolean(),
                IsSpotify = inp.GetProperty("isSpotify").GetBoolean(),
                IsMusic = inp.GetProperty("isMusic").GetBoolean(),
                IsYouTube = inp.GetProperty("isYouTube").GetBoolean(),
                IsBrowser = inp.GetProperty("isBrowser").GetBoolean(),
                IsOsCurrent = inp.GetProperty("isOsCurrent").GetBoolean(),
                DedicatedMusicAppPlaying = inp.GetProperty("dedicatedMusicAppPlaying").GetBoolean(),
                IsActive = inp.GetProperty("isActive").GetBoolean(),
                PlayStartAgeSeconds = OptDouble(inp, "playStartAgeSeconds"),
                LatestPlayingAgeSeconds = OptDouble(inp, "latestPlayingAgeSeconds"),
                LastPlayingIdleSeconds = OptDouble(inp, "lastPlayingIdleSeconds"),
                TimelineAgeSeconds = OptDouble(inp, "timelineAgeSeconds"),
                TimelineBoost = inp.GetProperty("timelineBoost").GetBoolean(),
                TimelinePenalty = inp.GetProperty("timelinePenalty").GetBoolean(),
            });
            Assert.Equal(sc.GetProperty("expectedScore").GetInt32(), score);
        }

        Assert.Equal(4.0, SessionSwitchArbiter.HoldSeconds(true));
        Assert.Equal(1.5, SessionSwitchArbiter.HoldSeconds(false));

        foreach (var sw in root.GetProperty("switchArbiterCases").EnumerateArray())
        {
            bool hold = SessionSwitchArbiter.ShouldHoldCurrentSession(new SessionSwitchInputs
            {
                CurrentIsPremium = sw.GetProperty("currentIsPremium").GetBoolean(),
                BestIsOsCurrent = sw.GetProperty("bestIsOsCurrent").GetBoolean(),
                BestIsRecentLatestPlayback = sw.GetProperty("bestIsRecentLatestPlayback").GetBoolean(),
                CurrentStillPlaying = sw.GetProperty("currentStillPlaying").GetBoolean(),
                BestHasFreshTimeline = sw.GetProperty("bestHasFreshTimeline").GetBoolean(),
                PendingElapsedSeconds = sw.GetProperty("pendingElapsedSeconds").GetDouble(),
            });
            Assert.Equal(sw.GetProperty("expectedHold").GetBoolean(), hold);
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
    public void SessionSelectionPublishedTrackPinReconnectAndVolumeService_BehaveDeterministically()
    {
        // MediaSessionSelectionPolicy
        object s1 = new(), s2 = new();
        Assert.Same(s1, MediaSessionSelectionPolicy.SelectNewlyPlayingSession([s1], null));
        Assert.Null(MediaSessionSelectionPolicy.SelectNewlyPlayingSession([s1, s2], null));
        Assert.Same(s2, MediaSessionSelectionPolicy.SelectNewlyPlayingSession([s1, s2], s2));

        // PublishedTrackMatcher
        var last = new PublishedTrackSnapshot("song|artist", "song|", "Spotify.exe", "Spotify.exe|1");
        Assert.True(PublishedTrackMatcher.IsSameTrack(last, "Song", "Artist", "Spotify.exe", "Spotify.exe|1"));
        Assert.False(PublishedTrackMatcher.IsSameTrack(last, "Other Song", "Artist", "Spotify.exe", "Spotify.exe|1"));
        Assert.True(PublishedTrackMatcher.IsNewTrackForThumbnail("song|", "Other Song"));
        Assert.False(PublishedTrackMatcher.IsNewTrackForThumbnail("song|", "Song"));

        // MediaPinReconnectWindow with ManualTimeProvider
        var clock = new ManualTimeProvider(new DateTimeOffset(2026, 7, 27, 12, 0, 0, TimeSpan.Zero));
        int expiredCallbacks = 0;
        using var pin = new MediaPinReconnectWindow(() => expiredCallbacks++, clock);
        Assert.False(pin.IsWaiting);
        Assert.False(pin.HasExpired);
        pin.Start();
        Assert.True(pin.IsWaiting);
        clock.Advance(TimeSpan.FromSeconds(3));
        Assert.False(pin.HasExpired);
        Assert.Equal(0, expiredCallbacks);
        clock.Advance(TimeSpan.FromSeconds(1));
        Assert.True(pin.HasExpired);
        Assert.Equal(1, expiredCallbacks);
        pin.Reset();
        Assert.False(pin.IsWaiting);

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
    // 5. Progress Engine, Timeline Solver/Classifier/Simulator, Transport, Cache
    // =========================================================================

    [Fact]
    public unsafe void Golden_TimelineSolverClassifierAndTransportRewind_MatchExpectedOutputs()
    {
        var baseUtc = new DateTimeOffset(2026, 7, 27, 8, 0, 0, TimeSpan.Zero);
        using var doc = LoadGoldenJson("progress-timeline-solver-cases.json");
        var root = doc.RootElement;

        foreach (var sc in root.GetProperty("timelineSolverCases").EnumerateArray())
        {
            long latencyMs = sc.GetProperty("latencyMs").GetInt64();
            var res = TimelinePositionSolver.Solve(new TimelineSolveInputs
            {
                StartTime = TimeSpan.FromSeconds(sc.GetProperty("startSeconds").GetDouble()),
                EndTime = TimeSpan.FromSeconds(sc.GetProperty("endSeconds").GetDouble()),
                MaxSeekTime = TimeSpan.FromSeconds(sc.GetProperty("maxSeekSeconds").GetDouble()),
                Position = TimeSpan.FromSeconds(sc.GetProperty("positionSeconds").GetDouble()),
                LastUpdatedUtc = baseUtc.AddMilliseconds(-latencyMs),
                IsInitialOrBigChange = sc.GetProperty("isInitialOrBigChange").GetBoolean(),
                IsNewTrack = sc.GetProperty("isNewTrack").GetBoolean(),
                IsBrowserTimelineTrack = sc.GetProperty("isBrowserTimelineTrack").GetBoolean(),
                IsLiveTimeline = sc.GetProperty("isLiveTimeline").GetBoolean(),
                IsPlaying = sc.GetProperty("isPlaying").GetBoolean(),
                PlaybackRate = sc.GetProperty("playbackRate").GetDouble(),
                NowUtc = baseUtc,
            });
            Assert.Equal(sc.GetProperty("expectedPositionSeconds").GetDouble(), res.Position.TotalSeconds, 3);
            Assert.Equal(sc.GetProperty("expectedDurationSeconds").GetDouble(), res.Duration.TotalSeconds, 3);
            Assert.Equal(sc.GetProperty("expectedIndeterminate").GetBoolean(), res.IsIndeterminate);
        }

        var classifier = new MediaTimelineClassifier();
        foreach (var step in root.GetProperty("timelineClassifierSequence").EnumerateArray())
        {
            bool live = classifier.Observe(
                step.GetProperty("identity").GetString()!,
                TimeSpan.FromSeconds(step.GetProperty("endSeconds").GetDouble()),
                TimeSpan.FromSeconds(step.GetProperty("seekWindowStartSeconds").GetDouble()),
                baseUtc.AddSeconds(step.GetProperty("offsetSeconds").GetDouble()),
                step.GetProperty("isPlaying").GetBoolean());
            Assert.Equal(step.GetProperty("expectedLive").GetBoolean(), live);
        }
        classifier.Reset();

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
        Assert.True(MediaTimelinePolicy.HasFiniteDuration(TimeSpan.FromDays(30)));
        Assert.False(MediaTimelinePolicy.HasFiniteDuration(TimeSpan.FromDays(30) + TimeSpan.FromTicks(1)));
        Assert.True(MediaTimelinePolicy.IsIndeterminate(TimeSpan.Zero, false));
    }

    [Fact]
    public async Task ProgressEngine_SeekRejectsFalseZeroAndConcurrentAccess_RemainsConsistent()
    {
        var engine = new ProgressEngine();
        DateTime now = DateTime.UtcNow;

        // 1. Normal playing snapshot at 20s / 180s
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

        // 2. Out-of-order sequence rejected
        engine.OnMediaSnapshot(new ProgressSnapshot
        {
            Position = TimeSpan.FromSeconds(50),
            Duration = TimeSpan.FromSeconds(180),
            IsPlaying = true,
            Timestamp = now,
            SequenceNumber = 1
        });
        Assert.InRange(engine.GetUiFrame().Position.TotalSeconds, 19.9, 25.0);

        // 3. False-zero glitch (>15s predicted, report <1s, same duration) rejected
        engine.OnMediaSnapshot(new ProgressSnapshot
        {
            Position = TimeSpan.FromSeconds(0.2),
            Duration = TimeSpan.FromSeconds(180),
            IsPlaying = true,
            Timestamp = now,
            SequenceNumber = 2
        });
        Assert.True(engine.GetUiFrame().Position.TotalSeconds > 15.0);

        // 4. NotifyPreviousTrackRequested arms acceptance of zero jump
        engine.NotifyPreviousTrackRequested();
        engine.OnMediaSnapshot(new ProgressSnapshot
        {
            Position = TimeSpan.Zero,
            Duration = TimeSpan.FromSeconds(180),
            IsPlaying = true,
            Timestamp = DateTime.UtcNow,
            SequenceNumber = 3
        });
        Assert.True(engine.GetUiFrame().Position.TotalSeconds < 2.0);

        // 5. User seek + pause + reset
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

        // Repeated create/reset + concurrent snapshots
        for (int i = 0; i < 40; i++)
        {
            var e = new ProgressEngine();
            e.OnMediaSnapshot(new ProgressSnapshot { Position = TimeSpan.FromSeconds(10), Duration = TimeSpan.FromSeconds(100), IsPlaying = true, Timestamp = DateTime.UtcNow, SequenceNumber = 1 });
            e.Reset();
            Assert.Equal(ProgressState.Idle, e.GetUiFrame().State);
        }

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

        // MediaTransportControlService with stub session
        DateTime ctrlNow = new(2026, 7, 27, 9, 0, 0, DateTimeKind.Utc);
        var stubSession = new StubTransportSession
        {
            Controls = new MediaTransportControls(IsNextEnabled: false, IsPreviousEnabled: true),
            Timeline = new MediaTransportTimeline(TimeSpan.Zero, TimeSpan.FromSeconds(120), TimeSpan.FromSeconds(10))
        };
        var sentKeys = new List<byte>();
        var ctrl = new MediaTransportControlService(() => stubSession, k => sentKeys.Add(k), _ => false, _ => false, () => ctrlNow);
        await ctrl.NextTrackAsync();
        Assert.Single(stubSession.SeekTargets);
        Assert.Equal(TimeSpan.FromSeconds(120).Ticks, stubSession.SeekTargets[0]);
        await ctrl.PreviousTrackAsync(); // >3s -> rewinds to start (0)
        Assert.Equal(2, stubSession.SeekTargets.Count);
        Assert.Equal(0, stubSession.SeekTargets[1]);
        ctrlNow = ctrlNow.AddSeconds(1); // rapid consecutive click -> skips previous
        await ctrl.PreviousTrackAsync();
        Assert.Equal(1, stubSession.PreviousCalls);
    }

    [Fact]
    public async Task CachesQueuesProtocolArtworkAndWindowTitle_CoverNormalBoundaryConcurrencyAndLifecycle()
    {
        // MediaSourceCache: capacity, LRU eviction, persistence, concurrency
        string cacheFile = Path.Combine(CreateSubDir("cache"), "source_cache.json");
        var cache = new MediaSourceCache(cacheFile, capacity: 2);
        cache.SetBoth("t1|a1", "t1|", "Spotify");
        Assert.Equal(2, cache.Count);
        Assert.True(cache.HasSource("t1|a1", "", "Spotify"));
        Assert.True(cache.HasSource("", "t1|", "Spotify"));
        cache.SetBoth("t2|a2", "", "YouTube");
        Assert.Equal(2, cache.Count);
        Assert.False(cache.HasSource("t1|a1", "", "Spotify"));
        Assert.True(cache.HasSource("", "t1|", "Spotify"));
        Assert.False(cache.HasSource("t2|a2", "", "Spotify"));
        Assert.True(cache.HasSource("t2|a2", "", "YouTube"));
        cache.Save();
        var reloaded = new MediaSourceCache(cacheFile, capacity: 2);
        reloaded.Load();
        Assert.Equal(2, reloaded.Count);
        reloaded.Clear();
        Assert.Equal(0, reloaded.Count);
        Assert.Equal(VnOk, vn_media_source_cache_resolve_capacity(0, 500, out int defCap));
        Assert.Equal(500, defCap);
        Assert.Equal(VnOk, vn_media_source_cache_should_evict(3, 2, 1, out byte shouldEvict));
        Assert.Equal((byte)1, shouldEvict);

        // VideoIdCache: capacity=50 eviction + mismatch cache
        var vidCache = new VideoIdCache();
        for (int i = 0; i < 60; i++)
        {
            vidCache.Set($"track-{i}|artist", $"vid-{i:D7}");
        }
        Assert.Equal(50, vidCache.Count);
        vidCache.MarkMismatch("bad-vid");
        Assert.True(vidCache.IsMismatch("bad-vid"));
        vidCache.ClearMismatches();
        Assert.False(vidCache.IsMismatch("bad-vid"));

        // MediaSessionState: timeline advance + 256 cap + concurrency
        var sessState = new MediaSessionState();
        DateTime stNow = new(2026, 7, 27, 11, 0, 0, DateTimeKind.Utc);
        Assert.Equal(MediaSessionState.TimelineAdvanceResult.Indeterminate, sessState.RecordTimelinePosition("s1", TimeSpan.FromSeconds(1), stNow));
        Assert.Equal(MediaSessionState.TimelineAdvanceResult.Advanced, sessState.RecordTimelinePosition("s1", TimeSpan.FromSeconds(3), stNow.AddSeconds(2)));
        Assert.True(sessState.IsRecentlyAdvancing("s1", stNow.AddSeconds(4), TimeSpan.FromSeconds(5)));
        Assert.Equal(MediaSessionState.TimelineAdvanceResult.Stalled, sessState.RecordTimelinePosition("s1", TimeSpan.FromSeconds(3), stNow.AddSeconds(4)));
        for (int i = 0; i < 270; i++) sessState.SetPlayingState($"k-{i}", true);
        Assert.Equal(256, sessState.SessionCount);

        // MediaUpdateQueue & MediaChangeQueue
        var applied = new List<MediaInfo>();
        using var updateQueue = new MediaUpdateQueue(a => a(), info => applied.Add(info));
        updateQueue.Enqueue(new MediaInfo { CurrentTrack = "Song", CurrentArtist = "Artist", MediaSource = "Spotify", SessionInstanceKey = "k1" });
        updateQueue.Enqueue(new MediaInfo { CurrentTrack = "Song", CurrentArtist = "Artist", MediaSource = "Spotify", SessionInstanceKey = "k1", IsThumbnailOnlyUpdate = true });
        Assert.Equal(2, applied.Count);

        var changeQueue = new MediaChangeQueue();
        changeQueue.Enqueue(ChangeTypes.Timeline);
        changeQueue.Enqueue(ChangeTypes.MediaProperties);
        changeQueue.Complete();
        var coalesced = new List<ChangeTypes>();
        await foreach (var c in changeQueue.ReadAllAsync(CancellationToken.None)) coalesced.Add(c);
        Assert.Single(coalesced);
        Assert.Equal(ChangeTypes.Timeline | ChangeTypes.MediaProperties, coalesced[0]);

        // MediaProtocolConfiguration invalid JSON fallback
        string badProtoPath = Path.Combine(CreateSubDir("proto"), "bad.json");
        File.WriteAllText(badProtoPath, "{invalid");
        var loadedProto = MediaProtocolConfiguration.Load(badProtoPath, MediaProtocolConfiguration.Current);
        Assert.Equal(MediaProtocolConfiguration.Current.SpotifyTotpVersion, loadedProto.SpotifyTotpVersion);

        // ThumbnailFetchPlanner + MediaArtworkService
        var plan = ThumbnailFetchPlanner.ClassifySources(new ThumbnailSourceInputs
        {
            PlatformIsBrowser = true,
            IsLikelyYouTube = false,
            BrowserHasYouTubeTabOpen = false,
            HasTrack = true,
            ThumbnailIsNullOrPlaceholder = true
        });
        Assert.False(plan.IsPotentialYouTube);
        Assert.True(plan.IsPotentialSoundCloud);
        Assert.Equal(VnOk, vn_media_artwork_compute_square_crop_metrics(1920, 1080, out _, out int sq, out int cx, out int cy));
        Assert.True(sq > 0 && cx > 0 && cy >= 0);

        // MediaArtworkService.DetectContentBounds with letterboxed 8x8 BGRA frame
        AssertLetterboxedArtworkBounds();

        // PipDetector & MediaWindowActivator & WindowTitleScanner
        Assert.True(PipDetector.IsPipTitle("Picture-in-Picture"));
        Assert.True(PipDetector.IsKnownBrowserProcess("msedge"));
        Assert.True(MediaWindowActivator.IsBrowserProcess("chrome"));
        Assert.Contains("Spotify", MediaWindowActivator.GetProcessCandidates(new MediaInfo { SourceAppId = "Spotify.exe" }));
        Assert.True(WindowTitleScanner.MatchesPlatformTitle("Song - YouTube - Chrome"));
        using var scanner = new WindowTitleScanner(() => false);
        Assert.Null(scanner.TryGetBrowserUrl());

        // Repeated create/close of vn_media_title_watch_* & NativeWindowTitleMonitor
        VerifyRepeatedTitleWatchLifecycle();

        using var monitor = new NativeWindowTitleMonitor(() => { });
        Assert.False(monitor.UpdateSource("", out _));

        // MediaTimelineSimulator & MediaProgressHelpers
        var sim = new MediaTimelineSimulator();
        var simInfo = new MediaInfo { Position = TimeSpan.FromSeconds(10), Duration = TimeSpan.FromSeconds(100), PlaybackRate = 1.0 };
        sim.UpdateObservedPosition(TimeSpan.FromSeconds(10));
        sim.ApplySimulatedTimeline(simInfo, atEndStuck: false);
        Assert.True(sim.IsThrottled);
        sim.Reset();
        Assert.False(sim.IsThrottled);
        Assert.True(MediaProgressHelpers.HasLogicalSessionChanged("chrome.exe", "k1", "chrome.exe", "k2"));
        Assert.Equal("1:05:09", MediaProgressHelpers.FormatTime(new TimeSpan(1, 5, 9)));
        Assert.Equal("3:05", MediaProgressHelpers.FormatTime(new TimeSpan(0, 3, 5)));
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
