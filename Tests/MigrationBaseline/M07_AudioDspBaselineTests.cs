using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("AudioDevice")]
public sealed partial class M07_AudioDspBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;

    private readonly string _tempRoot;

    public M07_AudioDspBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m07-baseline-{Guid.NewGuid():N}");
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

    private static unsafe partial class RustM07Raw
    {
        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_audio_select_mixer_icon_glyph_v2(
            M07Native.VnMixerIconGlyphReq* req,
            uint* outCodepoint);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_visualizer_step_spring_v2(
            M07Native.VnVisualizerSpringReq* req,
            M07Native.VnVisualizerSpringState* outState);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_visualizer_bar_frame_v2(
            M07Native.VnVisualizerBarFrameReq* req,
            float* levels,
            M07Native.VnVisualizerBarsPod* outBars,
            M07Native.VnVisualizerFrameMetaPod* outMeta);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_interaction_sounds_create_wave_v2(
            M07Native.VnCreateWaveReq* req,
            VnOwnedBytes* outBytes);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_interaction_sounds_classify_action_v2(
            byte* actionUtf8,
            uint actionLen,
            byte isTabItem,
            int* outKind);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_interaction_gate_reset_v2(M07Native.VnInteractionGateStateV2* state);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_interaction_gate_evaluate_v2(
            M07Native.VnInteractionGateStateV2* state,
            M07Native.VnInteractionGateEvalReq* req,
            M07Native.VnInteractionGateEvalResult* outResult);
    }

    private static JsonDocument LoadGolden(string fileName)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir != null)
        {
            string candidate = Path.Combine(dir.FullName, "tests", "golden", "m07-audio-dsp", fileName);
            if (File.Exists(candidate))
            {
                return JsonDocument.Parse(File.ReadAllText(candidate, Encoding.UTF8));
            }
            dir = dir.Parent;
        }
        throw new FileNotFoundException($"Could not locate tests/golden/m07-audio-dsp/{fileName} from {AppContext.BaseDirectory}");
    }

    private static ulong ComputeFnv1a64(ReadOnlySpan<byte> bytes)
    {
        ulong hash = 14695981039346656037UL;
        foreach (byte b in bytes)
        {
            hash ^= b;
            hash *= 1099511628211UL;
        }
        return hash;
    }

    private static float ParseSpecialFloat(string value) => value switch
    {
        "NaN" => float.NaN,
        "Inf" => float.PositiveInfinity,
        "-Inf" => float.NegativeInfinity,
        _ => float.Parse(value, CultureInfo.InvariantCulture)
    };

    private sealed class FakeVolumeService : IVolumeService
    {
        public bool IsAvailable { get; set; } = true;
        public float StoredVolume { get; set; } = 0.5f;
        public bool StoredMuted { get; set; }
        public int SetVolumeCalls { get; private set; }
        public int ToggleMuteCalls { get; private set; }

        public bool RefreshDefaultDevice() => IsAvailable;
        public float GetVolume() => StoredVolume;
        public bool SetVolume(float volume)
        {
            SetVolumeCalls++;
            StoredVolume = Math.Clamp(volume, 0f, 1f);
            return true;
        }
        public bool GetMute() => StoredMuted;
        public void SetMute(bool mute) => StoredMuted = mute;
        public void ToggleMute()
        {
            ToggleMuteCalls++;
            StoredMuted = !StoredMuted;
        }
        public void Dispose() { }
    }

    private sealed class FakeVolumeEndpoint : IVolumeEndpoint
    {
        public float Volume { get; set; } = 0.4f;
        public bool IsMuted { get; set; }
        public bool ThrowOnAccess { get; set; }
        public int DisposeCount { get; private set; }

        float IVolumeEndpoint.Volume
        {
            get => ThrowOnAccess ? throw new COMException("Endpoint lost") : Volume;
            set
            {
                if (ThrowOnAccess) throw new COMException("Endpoint lost");
                Volume = value;
            }
        }

        bool IVolumeEndpoint.IsMuted
        {
            get => ThrowOnAccess ? throw new COMException("Endpoint lost") : IsMuted;
            set
            {
                if (ThrowOnAccess) throw new COMException("Endpoint lost");
                IsMuted = value;
            }
        }

        public void Dispose() => DisposeCount++;
    }

    private sealed class FakeVolumeEndpointSource : IVolumeEndpointSource
    {
        public event Action? DefaultDeviceChanged;
        public IVolumeEndpoint? NextEndpoint { get; set; }
        public int DisposeCount { get; private set; }

        public IVolumeEndpoint OpenDefault() =>
            NextEndpoint ?? throw new COMException("No default audio endpoint");

        public void RaiseChanged() => DefaultDeviceChanged?.Invoke();
        public void Dispose() => DisposeCount++;
    }

    [Fact]
    public void VisualizerMotion_GoldenHashesSpringAndBarFrames_MatchBaseline()
    {
        using var doc = LoadGolden("visualizer-stream-dsp-cases.json");

        foreach (var c in doc.RootElement.GetProperty("computeHashes").EnumerateArray())
        {
            string sid = c.GetProperty("sid").GetString()!;
            var noAudio = new uint[5];
            var floor = new uint[5];
            M07Native.ComputeVisualizerHashes(sid, noAudio, floor);

            int i = 0;
            foreach (var v in c.GetProperty("noAudioHash").EnumerateArray())
                Assert.Equal(v.GetUInt32(), noAudio[i++]);
            i = 0;
            foreach (var v in c.GetProperty("floorHash").EnumerateArray())
                Assert.Equal(v.GetUInt32(), floor[i++]);
        }

        var spring = doc.RootElement.GetProperty("stepSpring");
        double sv = 0.0, svel = 0.0;
        foreach (var s in spring.GetProperty("steps").EnumerateArray())
        {
            M07Native.StepVisualizerSpring(ref sv, ref svel, 1.0, 0.016);
            Assert.Equal(s.GetProperty("value").GetDouble(), sv, 12);
            Assert.Equal(s.GetProperty("velocity").GetDouble(), svel, 12);
        }
        double snapV = 0.9995, snapVel = 0.005;
        M07Native.StepVisualizerSpring(ref snapV, ref snapVel, 1.0, 0.016);
        Assert.Equal(spring.GetProperty("snapValue").GetDouble(), snapV, 12);
        Assert.Equal(spring.GetProperty("snapVelocity").GetDouble(), snapVel, 12);

        var trackNoAudio = new uint[5];
        var trackFloor = new uint[5];
        M07Native.ComputeVisualizerHashes("track-golden", trackNoAudio, trackFloor);
        foreach (var bf in doc.RootElement.GetProperty("barFrames").EnumerateArray())
        {
            int state = bf.GetProperty("state").GetInt32();
            bool fresh = bf.GetProperty("fresh").GetBoolean();
            double beatAccent = bf.GetProperty("beatAccent").GetDouble();
            var lvls = new float[5];
            int li = 0;
            foreach (var jl in bf.GetProperty("levels").EnumerateArray())
                lvls[li++] = jl.GetSingle();

            double op = 0.2;
            var h = new[] { 0.08, 0.08, 0.08, 0.08, 0.08 };
            var sm = new[] { 0.08, 0.08, 0.08, 0.08, 0.08 };
            var so = new double[5];
            var dr = new double[5];
            bool settled = M07Native.StepVisualizerBarFrame(
                state, 0.016, 1.25, fresh, beatAccent, lvls, trackNoAudio, trackFloor, ref op, h, sm, so, dr);

            Assert.Equal(bf.GetProperty("settled").GetBoolean(), settled);
            Assert.Equal(bf.GetProperty("opacity").GetDouble(), op, 12);

            int i = 0;
            foreach (var jv in bf.GetProperty("heights").EnumerateArray()) Assert.Equal(jv.GetDouble(), h[i++], 12);
            i = 0;
            foreach (var jv in bf.GetProperty("smoothed").EnumerateArray()) Assert.Equal(jv.GetDouble(), sm[i++], 12);
            i = 0;
            foreach (var jv in bf.GetProperty("sorted").EnumerateArray()) Assert.Equal(jv.GetDouble(), so[i++], 12);
            i = 0;
            foreach (var jv in bf.GetProperty("draw").EnumerateArray()) Assert.Equal(jv.GetDouble(), dr[i++], 12);
        }
    }

    [Fact]
    public void InteractionSounds_GoldenCases_MatchBaseline()
    {
        using var doc = LoadGolden("interaction-sounds-cases.json");

        foreach (var w in doc.RootElement.GetProperty("waveSynthesis").EnumerateArray())
        {
            int cue = w.GetProperty("cue").GetInt32();
            int variant = w.GetProperty("variant").GetInt32();
            byte[] buf = M07Native.CreateInteractionWave(cue, variant);
            int len = buf.Length;

            Assert.Equal(w.GetProperty("byteLen").GetInt32(), len);
            Assert.Equal("RIFF", Encoding.ASCII.GetString(buf, 0, 4));
            Assert.Equal("WAVEfmt ", Encoding.ASCII.GetString(buf, 8, 8));
            Assert.Equal("data", Encoding.ASCII.GetString(buf, 36, 4));
            Assert.Equal(w.GetProperty("riffChunkSize").GetUInt32(), BitConverter.ToUInt32(buf, 4));
            Assert.Equal(w.GetProperty("audioFormat").GetUInt16(), BitConverter.ToUInt16(buf, 20));
            Assert.Equal(w.GetProperty("channels").GetUInt16(), BitConverter.ToUInt16(buf, 22));
            Assert.Equal(w.GetProperty("sampleRate").GetUInt32(), BitConverter.ToUInt32(buf, 24));
            Assert.Equal(w.GetProperty("byteRate").GetUInt32(), BitConverter.ToUInt32(buf, 28));
            Assert.Equal(w.GetProperty("blockAlign").GetUInt16(), BitConverter.ToUInt16(buf, 32));
            Assert.Equal(w.GetProperty("bitsPerSample").GetUInt16(), BitConverter.ToUInt16(buf, 34));
            Assert.Equal(w.GetProperty("dataSize").GetUInt32(), BitConverter.ToUInt32(buf, 40));

            int sampleCount = (len - 44) / 2;
            Assert.Equal(w.GetProperty("sampleCount").GetInt32(), sampleCount);

            short minS = short.MaxValue, maxS = short.MinValue;
            int peakAbs = 0;
            for (int i = 0; i < sampleCount; i++)
            {
                short s = BitConverter.ToInt16(buf, 44 + i * 2);
                if (s < minS) minS = s;
                if (s > maxS) maxS = s;
                if (Math.Abs((int)s) > peakAbs) peakAbs = Math.Abs((int)s);
            }
            Assert.Equal(w.GetProperty("minSample").GetInt16(), minS);
            Assert.Equal(w.GetProperty("maxSample").GetInt16(), maxS);
            Assert.Equal(w.GetProperty("peakAbs").GetInt32(), peakAbs);

            foreach (var probe in w.GetProperty("sampleProbes").EnumerateArray())
            {
                int idx = probe.GetProperty("index").GetInt32();
                Assert.Equal(probe.GetProperty("value").GetInt16(), BitConverter.ToInt16(buf, 44 + idx * 2));
            }

            Assert.Equal(w.GetProperty("waveFnv1a64").GetString(), ComputeFnv1a64(buf).ToString("X16"));

            byte[] managedWave = InteractionSoundPlayer.CreateWave((InteractionCue)cue, variant);
            Assert.Equal(buf, managedWave);
        }

        foreach (var cl in doc.RootElement.GetProperty("classifyAction").EnumerateArray())
        {
            string name = cl.GetProperty("name").GetString()!;
            bool isTab = cl.GetProperty("isTabItem").GetBoolean();
            int actualCue = M07Native.ClassifyInteractionAction(name, isTab);
            Assert.Equal(cl.GetProperty("expectedCue").GetInt32(), actualCue);
        }

        M07Native.VnInteractionGateStateV2 gate = default;
        M07Native.ResetInteractionGate(ref gate);
        foreach (var gs in doc.RootElement.GetProperty("gateSequence").EnumerateArray())
        {
            int cue = gs.GetProperty("cue").GetInt32();
            long nowMs = gs.GetProperty("nowMs").GetInt64();
            bool hasOverride = gs.GetProperty("hasOverride").GetBoolean();
            uint random = gs.GetProperty("random").GetUInt32();

            bool allow = M07Native.EvaluateInteractionGate(
                ref gate, cue, nowMs, hasOverride, random, out int variant, out int burst);
            Assert.Equal(gs.GetProperty("allow").GetBoolean(), allow);
            Assert.Equal(gs.GetProperty("variant").GetInt32(), variant);
            Assert.Equal(gs.GetProperty("burstCount").GetInt32(), burst);
        }
    }

    [Fact]
    public void AudioMixer_GoldenGlyphsAndSnapshotKeys_MatchBaseline()
    {
        using var doc = LoadGolden("audio-mixer-snapshot-cases.json");

        foreach (var g in doc.RootElement.GetProperty("glyphSelection").EnumerateArray())
        {
            float vol = ParseSpecialFloat(g.GetProperty("volume").GetString()!);
            bool muted = g.GetProperty("muted").GetBoolean();
            string glyph = M07Native.SelectMixerIconGlyph(vol, muted);
            Assert.Equal(char.ConvertFromUtf32(g.GetProperty("codepoint").GetInt32()), glyph);
        }

        foreach (var sc in doc.RootElement.GetProperty("snapshotStructureKeys").EnumerateArray())
        {
            var sessions = new List<AudioSessionInfo>();
            foreach (var js in sc.GetProperty("sessions").EnumerateArray())
            {
                sessions.Add(new AudioSessionInfo
                {
                    ProcessId = js.GetProperty("pid").GetUInt32(),
                    IsSystemSounds = js.GetProperty("isSystemSounds").GetBoolean()
                });
            }

            var outputs = new List<AudioDeviceInfo>();
            foreach (var jo in sc.GetProperty("outputs").EnumerateArray())
            {
                outputs.Add(new AudioDeviceInfo
                {
                    Id = jo.GetProperty("id").GetString()!,
                    FriendlyName = jo.GetProperty("name").GetString()!,
                    IsDefault = jo.GetProperty("isDefault").GetBoolean()
                });
            }

            var inputs = new List<AudioDeviceInfo>();
            foreach (var ji in sc.GetProperty("inputs").EnumerateArray())
            {
                inputs.Add(new AudioDeviceInfo
                {
                    Id = ji.GetProperty("id").GetString()!,
                    FriendlyName = ji.GetProperty("name").GetString()!,
                    IsDefault = ji.GetProperty("isDefault").GetBoolean()
                });
            }

            var snapshot = new AudioMixerSnapshot
            {
                Sessions = sessions,
                Output = outputs,
                Input = inputs
            };

            Assert.Equal(sc.GetProperty("expectedStructureKey").GetString(), snapshot.StructureKey);
        }

        var emptySnap = new AudioMixerSnapshot();
        Assert.Equal("FallbackSpeakers", emptySnap.GetDefaultOutputName("FallbackSpeakers"));
        Assert.Equal("FallbackMic", emptySnap.GetDefaultInputName("FallbackMic"));

        var noDefaultSnap = new AudioMixerSnapshot
        {
            Output = [new AudioDeviceInfo { Id = "o1", FriendlyName = "First Out", IsDefault = false }],
            Input = [new AudioDeviceInfo { Id = "i1", FriendlyName = "First In", IsDefault = false }]
        };
        Assert.Equal("First Out", noDefaultSnap.GetDefaultOutputName("FallbackSpeakers"));
        Assert.Equal("First In", noDefaultSnap.GetDefaultInputName("FallbackMic"));
    }

    [Fact]
    public void WhiteNoise_GoldenCatalogAndPrefs_MatchBaseline()
    {
        using var doc = LoadGolden("white-noise-clamp-prefs-cases.json");

        var catalogList = new List<(int kind, string locKey)>();
        foreach (var item in doc.RootElement.GetProperty("catalog").EnumerateArray())
            catalogList.Add((item.GetProperty("kind").GetInt32(), item.GetProperty("locKey").GetString()!));

        Assert.Equal(catalogList.Count, WhiteNoiseService.Catalog.Count);
        for (int i = 0; i < catalogList.Count; i++)
        {
            Assert.Equal(catalogList[i].kind, WhiteNoiseService.Catalog[i].Kind);
            Assert.Equal(catalogList[i].locKey, WhiteNoiseService.Catalog[i].LocKey);
        }

        string prefsDir = Path.Combine(_tempRoot, "WhiteNoise");
        Directory.CreateDirectory(prefsDir);
        string prefsPath = Path.Combine(prefsDir, "preferences.txt");
        string tempPath = prefsPath + ".tmp";

        foreach (var pc in doc.RootElement.GetProperty("preferencesCases").EnumerateArray())
        {
            string raw = pc.GetProperty("content").GetString()!;
            File.WriteAllText(tempPath, raw);
            File.Move(tempPath, prefsPath, overwrite: true);

            bool sync = false;
            float vol = WhiteNoiseService.DefaultVolume;
            foreach (string line in File.ReadAllLines(prefsPath))
            {
                int split = line.IndexOf('=');
                if (split <= 0) continue;
                string key = line[..split].Trim();
                string value = line[(split + 1)..].Trim();
                if (key == "sync") sync = value == "1";
                else if (key == "volume" && float.TryParse(value, NumberStyles.Float, CultureInfo.InvariantCulture, out float parsed))
                    vol = Math.Clamp(parsed, 0f, 1f);
            }

            Assert.Equal(pc.GetProperty("expectedSync").GetBoolean(), sync);
            Assert.Equal(pc.GetProperty("expectedVolume").GetSingle(), vol, 5);
        }
    }

    [Fact]
    public unsafe void InteractionSpotlightAndNoise_InvalidArgsAndHeadlessGuards_MatchBaseline()
    {
        M07Native.VnCreateWaveReq badWave = new() { Cue = 0, Variant = -1 };
        VnOwnedBytes waveOwned = default;
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_sounds_create_wave_v2(null, &waveOwned));
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_sounds_create_wave_v2(&badWave, null));
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_sounds_create_wave_v2(&badWave, &waveOwned));
        badWave.Variant = 6;
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_sounds_create_wave_v2(&badWave, &waveOwned));

        // Out-of-range cue falls back to Click (cue 0) duration -> 1984 bytes
        Assert.Equal(1984, M07Native.CreateInteractionWave(999, 0).Length);

        Assert.Throws<ArgumentOutOfRangeException>(() => InteractionSoundPlayer.CreateWave(InteractionCue.Click, -1));
        Assert.Throws<ArgumentOutOfRangeException>(() => InteractionSoundPlayer.CreateWave(InteractionCue.Click, InteractionSoundPlayer.VariantCount));

        int outCue = -1;
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_sounds_classify_action_v2(null, 0, 0, null));
        Assert.Equal(VnOk, RustM07Raw.vn_interaction_sounds_classify_action_v2(null, 0, 0, &outCue));
        Assert.Equal(0, outCue);

        M07Native.VnInteractionGateStateV2 gate = default;
        M07Native.VnInteractionGateEvalReq badGateReq = new() { Cue = -1 };
        M07Native.VnInteractionGateEvalResult gateRes = default;
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_gate_reset_v2(null));
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_gate_evaluate_v2(null, &badGateReq, &gateRes));
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_gate_evaluate_v2(&gate, &badGateReq, &gateRes));
        badGateReq.Cue = 10;
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_gate_evaluate_v2(&gate, &badGateReq, &gateRes));
        badGateReq.Cue = 0;
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_interaction_gate_evaluate_v2(&gate, &badGateReq, null));

        // Managed InteractionSoundPlayer override & clock seam (100% headless)
        long fakeNow = 5000;
        var played = new List<(InteractionCue cue, int variant)>();
        using (var player = new InteractionSoundPlayer((cue, v) => played.Add((cue, v)), () => fakeNow))
        {
            player.Enabled = false;
            player.Play(InteractionCue.Click);
            Assert.Empty(played);

            player.Enabled = true;
            player.Volume = float.NaN;
            Assert.Equal(0f, player.Volume);
            player.Play(InteractionCue.Click);
            Assert.Empty(played);

            player.Volume = 2.0f;
            Assert.Equal(1.0f, player.Volume);
            player.Play(InteractionCue.Confirm);
            Assert.Single(played);
            Assert.Equal(InteractionCue.Confirm, played[0].cue);
        }

        var spotlightPlayer = new SpotlightSfxPlayer();
        spotlightPlayer.PlayClick(0);
        spotlightPlayer.PlayClick(-1);
        SpotlightSfxPlayer.Stop();

        bool prevMuted = WhiteNoiseService.Muted;
        int prevPlaying = WhiteNoiseService.PlayingKind;
        Action<Action>? prevMarshaler = WhiteNoiseService.CallbackMarshaler;
        try
        {
            WhiteNoiseService.Play(-1);
            WhiteNoiseService.Play(99);
            Assert.Equal(prevPlaying, WhiteNoiseService.PlayingKind);

            WhiteNoiseService.Muted = true;
            Assert.True(WhiteNoiseService.Muted);
            WhiteNoiseService.Muted = false;
            Assert.False(WhiteNoiseService.Muted);

            int stateChangedHits = 0;
            void OnStateChanged() => stateChangedHits++;
            WhiteNoiseService.CallbackMarshaler = action => action();
            WhiteNoiseService.StateChanged += OnStateChanged;
            try
            {
                WhiteNoiseService.SetPlayingKindForTest(2);
                Assert.True(WhiteNoiseService.IsPlaying);
                Assert.Equal(2, WhiteNoiseService.CurrentKind?.Kind);

                WhiteNoiseService.HandleNativePlaybackFailed(2, unchecked((int)0x80004005));
                Assert.False(WhiteNoiseService.IsPlaying);
                Assert.Null(WhiteNoiseService.CurrentKind);
                Assert.Equal(1, stateChangedHits);
            }
            finally
            {
                WhiteNoiseService.StateChanged -= OnStateChanged;
            }
        }
        finally
        {
            WhiteNoiseService.CallbackMarshaler = prevMarshaler;
            WhiteNoiseService.Muted = prevMuted;
            WhiteNoiseService.SetPlayingKindForTest(prevPlaying);
        }
    }

    [Fact]
    public unsafe void AudioMixerVolumeAndLoopback_InvalidArgsAndManagedSeams_MatchBaseline()
    {
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_audio_select_mixer_icon_glyph_v2(null, null));
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_visualizer_step_spring_v2(null, null));
        Assert.Equal(VnErrInvalidArg, RustM07Raw.vn_visualizer_bar_frame_v2(null, null, null, null));

        // Managed AudioMixerViewModel, AudioMixerService, and VolumeService seam tests
        var fakeVol = new FakeVolumeService { IsAvailable = true, StoredVolume = 0.42f, StoredMuted = false };
        var vm = new AudioMixerViewModel(fakeVol);
        vm.SyncFromSystem();
        Assert.Equal(0.42f, vm.CurrentVolume, 4);
        Assert.Equal("\uE994", vm.IconText);

        vm.SetVolume(2.0f);
        Assert.Equal(1.0f, vm.CurrentVolume);
        Assert.Equal("\uE995", vm.IconText);
        Assert.Equal(1.0f, fakeVol.StoredVolume);

        vm.ToggleMuteCommand.Execute(null);
        Assert.True(vm.IsMuted);
        Assert.Equal("\uE74F", vm.IconText);

        vm.Snapshot = new AudioMixerSnapshot
        {
            Sessions = [new AudioSessionInfo { ProcessId = 777, Volume = 0f, IsMuted = true }]
        };
        vm.CacheSessionVolume(777, 0.75f);
        Assert.Equal(0.75f, vm.Snapshot.Sessions[0].Volume, 4);
        Assert.False(vm.Snapshot.Sessions[0].IsMuted);

        using var mixer = new AudioMixerService();
        for (uint i = 1; i <= 130; i++)
        {
            mixer.GetOrResolveSessionMetadata(i, $"raw-{i}", (p, _) => ($"App-{p}", null), includeIcons: false);
        }
        Assert.Equal(128, mixer.MetadataCacheCount);
        mixer.PruneMetadataCache([129u, 130u]);
        Assert.Equal(1, mixer.MetadataCacheCount);
        mixer.PruneMetadataCache(ReadOnlySpan<uint>.Empty);
        Assert.Equal(0, mixer.MetadataCacheCount);

        var ep = new FakeVolumeEndpoint { Volume = 0.25f };
        var src = new FakeVolumeEndpointSource { NextEndpoint = ep };
        using var vs = new VolumeService(src);
        Assert.True(vs.SetVolume(1.5f));
        Assert.Equal(1.0f, ep.Volume);
        Assert.True(vs.SetVolume(float.NaN));
        Assert.Equal(0.0f, ep.Volume);
        ep.ThrowOnAccess = true;
        Assert.Equal(0.5f, vs.GetVolume());
        Assert.Equal(1, ep.DisposeCount);
    }

    [Fact]
    public void AudioDsp_ConcurrentExecution_IsThreadSafe()
    {
        Parallel.For(0, 24, iter =>
        {
            double val = 0.0, vel = 0.0;
            M07Native.StepVisualizerSpring(ref val, ref vel, 1.0, 0.016);
            Assert.InRange(val, 0.0, 2.0);

            byte[] wave = InteractionSoundPlayer.CreateWave((InteractionCue)(iter % 10), iter % 6);
            Assert.True(wave.Length > 44);

            string name = iter % 2 == 0 ? "SaveBtn" : "DeleteRow";
            int cue = M07Native.ClassifyInteractionAction(name, isTabItem: false);
            Assert.Equal(iter % 2 == 0 ? 7 : 8, cue);

            M07Native.VnInteractionGateStateV2 gate = default;
            M07Native.ResetInteractionGate(ref gate);
            bool allow = M07Native.EvaluateInteractionGate(ref gate, cue, 1000 + iter, false, (uint)iter, out _, out _);
            Assert.True(allow);

            Assert.Equal("\uE994", M07Native.SelectMixerIconGlyph(0.5f, muted: false));
        });
    }

    [Fact]
    public void AbiV2_SafeHandles_RoundTripErrorPathsAndRepeatedCreateDestroy_DoNotLeak()
    {
        Assert.Equal(VnErrInvalidArg, SfxEngineHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, SfxEngineHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, AudioMixerHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, AudioMixerHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, NoisePlayerHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, NoisePlayerHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, VolumeSourceSafeHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, VolumeSourceSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnErrInvalidArg, LoopbackHandle.DestroyRaw(0));
        Assert.Equal(VnErrInvalidArg, LoopbackHandle.DestroyRaw(-1));

        for (int i = 0; i < 15; i++)
        {
            using SfxEngineHandle sfx = SfxEngineHandle.Create();
            Assert.Equal(VnErrInvalidArg, sfx.PlayInteraction(-1, 0.5f, 1000, 0));
            Assert.Equal(VnErrInvalidArg, sfx.LoadSpotlight(string.Empty, out _));
            Assert.Equal(VnErrInvalidArg, sfx.PlaySpotlight(float.NaN));
            Assert.Equal(VnOk, sfx.StopInteraction());
            Assert.Equal(VnOk, sfx.StopSpotlight());
            sfx.Dispose();
            Assert.Throws<ObjectDisposedException>(() => sfx.PlaySpotlight(0.5f));

            using AudioMixerHandle mixer = AudioMixerHandle.Create(0);
            Assert.False(mixer.TryEnumerateDevices(99, out _, out _));
            _ = mixer.TryEnumerateDevices(M07Native.FlowRender, out _, out _);
            _ = mixer.TryGetSnapshot(out _, out _);
            M07Native.VnAudioMixerCommandResultPod glyphRes = mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod
            {
                Op = M07Native.MixerOpSelectIconGlyph,
                Scalar = 0.5f,
            });
            Assert.Equal(0xE994u, glyphRes.GlyphCodepoint);
            mixer.Dispose();
            Assert.Throws<ObjectDisposedException>(() => mixer.TryGetSnapshot(out _, out _));

            using NoisePlayerHandle noise = NoisePlayerHandle.Create(0, Path.Combine(_tempRoot, $"noise-{i}"));
            M07Native.VnNoiseStatePod ns = noise.SendCommand(M07Native.NoiseOpSetVolume, value: 0.42f);
            Assert.Equal(0.42f, ns.Volume, 4);
            Assert.Throws<InvalidOperationException>(() => noise.SendCommand(M07Native.NoiseOpSetVolume, value: float.NaN));
            noise.Dispose();
            Assert.Throws<ObjectDisposedException>(() => noise.SendCommand(M07Native.NoiseOpGetState));

            if (VolumeSourceSafeHandle.TryCreate(0, out VolumeSourceSafeHandle? vol, out _) && vol is not null)
            {
                using (vol)
                {
                    _ = vol.TryGetState(out _, out _, out _);
                }

                Assert.Throws<ObjectDisposedException>(() => vol.TryGetState(out _, out _, out _));
            }

            if (LoopbackHandle.TryCreate(0, string.Empty, out LoopbackHandle? lb, out _, out _) && lb is not null)
            {
                using (lb)
                {
                    _ = lb.TryPollSpectrum(out _);
                }

                Assert.False(lb.TryPollSpectrum(out _));
            }
        }
    }
}
