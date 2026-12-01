using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed class M10_MediaLyricsBaselineTests : IDisposable
{
    private const int VnErrInvalidArg = -1;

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

    private sealed class StubAudioVolume : IMediaAudioVolume
    {
        public float Volume { get; set; } = 0.5f;
        public bool Mute { get; set; }
        public bool IsActive { get; set; } = true;
        public bool Disposed { get; private set; }
        public void Dispose() => Disposed = true;
    }

    [Fact]
    public void Golden_LyricsParsing_LrcEnhancedTtmlAndTimedJson_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("lyrics-parsing-cases.json");
        var root = doc.RootElement;

        foreach (var lrcCase in root.GetProperty("lrcCases").EnumerateArray())
        {
            string lrc = lrcCase.GetProperty("lrc").GetString()!;
            var lines = M10Native.ParseLyricsText(lrc, M10Native.LyricKindLrc);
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
            var lines = M10Native.ParseLyricsBlob(xmlBytes, M10Native.LyricKindTtml);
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
            var lines = M10Native.ParseLyricsBlob(jsonBytes, kind);
            var expLines = jsonCase.GetProperty("expectedLines").EnumerateArray().ToArray();
            Assert.Equal(expLines.Length, lines.Count);
            for (int i = 0; i < expLines.Length; i++)
            {
                Assert.Equal(expLines[i].GetProperty("timeMs").GetInt64(), (long)lines[i].Time.TotalMilliseconds);
                Assert.Equal(expLines[i].GetProperty("text").GetString(), lines[i].Text);
            }
        }

        foreach (var orderCase in root.GetProperty("providerOrderCases").EnumerateArray())
        {
            var rawProp = orderCase.GetProperty("raw");
            string? raw = rawProp.ValueKind == JsonValueKind.Null ? null : rawProp.GetString();
            string[] expected = orderCase.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Equal(expected, LyricsProviderOrder.Normalize(raw));
        }
    }

    [Fact]
    public void NativeLyrics_KrcDecodeYrcWordMapAndConcurrent_BehaveDeterministically()
    {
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

        string decodedText = M10Native.DecodeKrc(rawKrc);
        var krcLines = M10Native.ParseLyricsText(decodedText, M10Native.LyricKindKugouKrc);
        Assert.Single(krcLines);
        Assert.Equal("Hello", krcLines[0].Text);
        Assert.Equal(2, krcLines[0].Words!.Length);

        const string wordMapJson = "{\"lines\":[{\"id\":0,\"start\":1000,\"text\":\"Hi all\"}],\"wordMap\":[[{\"start\":1000,\"end\":1300,\"text\":\"Hi\"},{\"start\":1300,\"end\":1800,\"text\":\"all\"}]]}";
        var mappedLines = M10Native.ParseLyricsBlob(Encoding.UTF8.GetBytes(wordMapJson), M10Native.LyricKindTimedJsonStartEnd);
        Assert.Single(mappedLines);
        Assert.Equal(2, mappedLines[0].Words!.Length);

        Parallel.For(0, 32, i =>
        {
            string payload = $"[00:01.00]Parallel line {i}\n[00:02.50]Second {i}";
            var parsed = M10Native.ParseLyricsText(payload, M10Native.LyricKindLrc);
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

    [Fact]
    public void Golden_YouTubeVideoIdAndSpotifyTotp_MatchExpectedOutputs()
    {
        using var doc = LoadGoldenJson("platform-link-metadata-cases.json");
        var root = doc.RootElement;

        foreach (var vid in root.GetProperty("youtubeVideoIdExtractions").EnumerateArray())
        {
            string input = vid.GetProperty("input").GetString()!;
            int mode = vid.GetProperty("mode").GetInt32();
            string? actualId = M10Native.ExtractYouTubeVideoId(input, mode);
            if (vid.GetProperty("expectedFound").GetBoolean())
            {
                Assert.Equal(vid.GetProperty("expectedId").GetString(), actualId);
            }
            else
            {
                Assert.Null(actualId);
            }
        }

        var sp = root.GetProperty("spotifyMatching");
        byte[] secret = Convert.FromHexString(sp.GetProperty("totpTestSecretHex").GetString()!);
        long tsMs = sp.GetProperty("totpTestTimestampMs").GetInt64();
        Assert.Equal(sp.GetProperty("expectedRfcTotp6").GetString(), M10Native.GenerateSpotifyTotp(secret, tsMs));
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
    public void VolumeService_AndVolumeScoring_BehaveDeterministically()
    {
        using var doc = LoadGoldenJson("session-scoring-arbiter-cases.json");
        foreach (var vol in doc.RootElement.GetProperty("volumeScoringCases").EnumerateArray())
        {
            var req = new M10Native.VnVolumeSessionScoreReq
            {
                Pid = vol.GetProperty("pid").GetUInt32(),
                LastPid = vol.GetProperty("lastPid").GetUInt32(),
                State = vol.GetProperty("state").GetInt32(),
                ProcessMatch = vol.GetProperty("processMatch").GetBoolean() ? (byte)1 : (byte)0,
                MetadataMatch = vol.GetProperty("metadataMatch").GetBoolean() ? (byte)1 : (byte)0,
                SameSource = vol.GetProperty("sameSource").GetBoolean() ? (byte)1 : (byte)0,
                SameSession = vol.GetProperty("sameSession").GetBoolean() ? (byte)1 : (byte)0,
            };
            Assert.Equal(vol.GetProperty("expectedScore").GetDouble(), M10Native.ComputeVolumeSessionScore(in req));
        }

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
        Assert.False(stubVol.Mute);
        Assert.True(volSvc.TryToggleMute("Spotify.exe"));
        Assert.True(stubVol.Mute);
    }

    [Fact]
    public void ProgressEngineAndArtworkHelpers_RemainConsistent()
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

        var applied = new List<MediaInfo>();
        using var updateQueue = new MediaUpdateQueue(a => a(), info => applied.Add(info));
        updateQueue.Enqueue(new MediaInfo { CurrentTrack = "Song", CurrentArtist = "Artist", MediaSource = "Spotify", SessionInstanceKey = "k1" });
        updateQueue.Enqueue(new MediaInfo { CurrentTrack = "Song", CurrentArtist = "Artist", MediaSource = "Spotify", SessionInstanceKey = "k1", IsThumbnailOnlyUpdate = true });
        Assert.Equal(2, applied.Count);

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
        Assert.True(M10Native.TryDetectArtworkBounds(bgra, stride: 32, sw: 8, sh: 8, width: 80, height: 80, scaleX: 0.1, scaleY: 0.1, out var bounds));
        Assert.Equal((0, 20, 80, 40), (bounds.X, bounds.Y, bounds.W, bounds.H));

        Assert.True(MediaProgressHelpers.HasLogicalSessionChanged("chrome.exe", "k1", "chrome.exe", "k2"));
        Assert.Equal("1:05:09", MediaProgressHelpers.FormatTime(new TimeSpan(1, 5, 9)));
        Assert.Equal("3:05", MediaProgressHelpers.FormatTime(new TimeSpan(0, 3, 5)));
    }

    [Fact]
    public void AbiV2_SafeHandleCreateDestroy_And_StatelessErrorPaths_DoNotLeakOrFail()
    {
        Assert.Equal(VnErrInvalidArg, MediaEventsSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, MediaEventsSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, MediaEngineSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, MediaEngineSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, LyricsSessionSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, LyricsSessionSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, SpotifyCanvasSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, SpotifyCanvasSafeHandle.DestroyRaw(-1));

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

        var disposedEvents = MediaEventsSafeHandle.Create();
        disposedEvents.Dispose();
        Assert.Throws<ObjectDisposedException>(() => disposedEvents.DrainEvents());

        var disposedEngine = MediaEngineSafeHandle.Create(0);
        disposedEngine.Dispose();
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.GetSnapshotJson());
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.ProgressTick(0));

        Assert.Throws<InvalidOperationException>(() => M10Native.ParseLyricsBlob("[]"u8, kind: 99));
        Assert.Throws<InvalidOperationException>(() => M10Native.DecodeKrc("bad01234"u8));
        Assert.Throws<InvalidOperationException>(() => M10Native.GenerateSpotifyTotp(ReadOnlySpan<byte>.Empty, 0));

        byte[] invalidPixels = [0, 1, 2, 3];
        Assert.False(M10Native.TryDetectArtworkBounds(invalidPixels, stride: -4, sw: 8, sh: 8, width: 8, height: 8, scaleX: 1.0, scaleY: 1.0, out _));
        Assert.False(M10Native.TryDetectArtworkBounds(invalidPixels, stride: 32, sw: 8, sh: 8, width: 8, height: 8, scaleX: 0.0, scaleY: 1.0, out _));

        const string emojiTtml = "<tt xmlns=\"http://www.w3.org/ns/ttml\"><body><p begin=\"1s\" end=\"3s\" xml:space=\"preserve\"><span begin=\"1s\" end=\"2s\">🎵</span> <span begin=\"2s\" end=\"3s\">Đây</span></p></body></tt>";
        var parsedEmoji = M10Native.ParseLyricsText(emojiTtml, M10Native.LyricKindTtml);
        Assert.Single(parsedEmoji);
        Assert.Equal("🎵 Đây", parsedEmoji[0].Text);
        Assert.Equal(new[] { 0, 3 }, parsedEmoji[0].Words!.Select(w => w.Offset));
        Assert.Equal(new[] { 2, 3 }, parsedEmoji[0].Words!.Select(w => w.Length));
        Assert.Equal("1:05:09", M10Native.FormatProgressTime(new TimeSpan(1, 5, 9)));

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
}
