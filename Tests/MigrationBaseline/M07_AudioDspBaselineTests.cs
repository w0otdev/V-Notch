using System;
using System.Buffers;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("AudioDevice")]
public sealed unsafe partial class M07_AudioDspBaselineTests : IDisposable
{
    private const string NativeDll = "VNotch.Native.dll";
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct SpectrumComplex
    {
        public float X;
        public float Y;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VisualizerDspState
    {
        public double AgcPeak;
        public double PrevKickEnergy;
        public double PrevSnareEnergy;
        public double KickAccent;
        public double SnareAccent;
        public double PrevRmsForBeat;
        public double BeatAccent;
        public fixed double RolePeaks[5];
        public double RmsSumSquares;
        public int RmsSampleCount;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnInteractionGateState
    {
        public long LastPlayed;
        public byte HasLast;
        public fixed long LastCuePlayed[10];
        public fixed int LastVariants[10];
        public int RapidBurstCount;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAudioSessionState
    {
        public uint ProcessId;
        public float Volume;
        public byte Muted;
        public byte SystemSounds;
        public int NameOffset;
        public int NameLength;
        public int PathOffset;
        public int PathLength;
        public int RawOffset;
        public int RawLength;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAudioDeviceState
    {
        public int IdOffset;
        public int IdLength;
        public int NameOffset;
        public int NameLength;
        public byte IsDefault;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnLoopbackFormat
    {
        public int SampleRate;
        public int Channels;
        public int BitsPerSample;
        public byte IsFloat;
    }

    // Visualizer DSP & Spectrum Bands (Native/Services/VisualizerDsp.cpp, VisualizerSpectrumBands.cpp, UiMotionAndParticles.cpp)
    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_read_sample(
        byte* buffer, int length, int offset, byte isFloat, int bitsPerSample, float* outSample);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_mix_frames_to_mono(
        byte* buffer, int length, int bytesRecorded, int channelCount, int bitsPerSample, byte isFloat,
        float* outMono, int monoCap, int* outFramesWritten);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_windowed_fft(
        float* samples, int length, SpectrumComplex* outFft);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_dsp_reset(VisualizerDspState* outState);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_normalize_amplitude(double amplitude, float* outNormalized);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_compute_display_targets(
        double* energies, int energyCount, float rmsNormalized, VisualizerDspState* ioState, float* outTargets);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_compute_hashes(
        char* sid, int sidLen, uint* outNoAudioHash, uint* outFloorHash);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_step_spring(
        double* ioValue, double* ioVelocity, double target, double dt);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_bar_frame(
        int state, double dt, double totalSec, byte fresh, double beat,
        float* levels, uint* noAudio, uint* floor,
        double* opacity, double* heights, double* smoothed, double* sorted, double* draw, byte* settled);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_spectrum_update_ranges(
        int sampleRate, int fftLength, int powersLength, int* outStarts, int* outEnds, int* outLastBin);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_spectrum_compute(
        SpectrumComplex* fft, int fftLength, int* starts, int* ends, int lastBin,
        double powerScale, double* powersScratch, double* outEnergies);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_step_bars(
        double* currentHeights, double* smoothedHeights, double* drawHeights, int barCount,
        double width, double height, double dpiScaleX, double dpiScaleY, double currentOpacity, double iconMix,
        double* outBarRectsXywh, int outRectsCapDoubles,
        double* outCornerRadius, double* outFrameOpacity, double* outMorphOpacity, double* outBarsOpacity, byte* outDrawSettled);

    [LibraryImport(NativeDll)]
    private static partial int vn_visualizer_compute_morph_quads(
        double* barRectsXywh, int barCount, double width, double height,
        double playMix, double checkMix, double iconMix,
        double* outQuadPointsXy, int outCapDoubles);

    // Interaction Sounds & Spotlight SFX (Native/Services/InteractionSounds.cpp, InteractionSoundPlayback.cpp, SpotlightSfx.cpp)
    [LibraryImport(NativeDll)]
    private static partial int vn_interaction_sounds_create_wave(
        int cue, int variant, byte* outBuf, int outCap, int* outLen);

    [LibraryImport(NativeDll)]
    private static partial int vn_interaction_sounds_classify_action(
        char* namePtr, int nameLen, byte isTabItem, int* outCue);

    [LibraryImport(NativeDll)]
    private static partial int vn_interaction_gate_reset(VnInteractionGateState* state);

    [LibraryImport(NativeDll)]
    private static partial int vn_interaction_gate_evaluate(
        VnInteractionGateState* state, int cue, long nowMs, byte hasOverride, uint random,
        byte* outAllow, int* outVariant, int* outBurstCount);

    [LibraryImport(NativeDll)]
    private static partial int vn_interaction_play(int cue, int variant, float volume, int burstCount);

    [LibraryImport(NativeDll)]
    private static partial int vn_interaction_stop();

    [LibraryImport(NativeDll)]
    private static partial int vn_spotlight_sfx_load(char* path, int pathLength, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_spotlight_sfx_play(float volume);

    [LibraryImport(NativeDll)]
    private static partial int vn_spotlight_sfx_stop();

    [LibraryImport(NativeDll)]
    private static partial int vn_spotlight_sfx_is_loaded(byte* outLoaded);

    // Noise Player (Native/Services/NoisePlayer.cpp)
    [LibraryImport(NativeDll)]
    private static partial int vn_noise_play(int kind, float volume);

    [LibraryImport(NativeDll)]
    private static partial int vn_noise_set_volume(float volume);

    [LibraryImport(NativeDll)]
    private static partial int vn_noise_stop_fade(float seconds);

    [LibraryImport(NativeDll)]
    private static partial int vn_noise_set_failure_callback(nint callback);

    // Audio Mixer / Devices / Sessions / Volume / Loopback
    [LibraryImport(NativeDll)]
    private static partial int vn_audio_mixer_select_icon_glyph(float volume, byte muted, int* outCodepoint);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_service_clamp_scalar(float volume, float* outClamped);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_source_create(nint callback, long context, long* outHandle, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_source_destroy(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_endpoint_open(long sourceHandle, long* outHandle, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_endpoint_close(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_endpoint_get(long handle, float* outScalar, byte* outMuted, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_endpoint_set_volume(long handle, float scalar, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_volume_endpoint_set_mute(long handle, byte muted, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_capture_volume_get(float* outScalar);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_capture_volume_set(float scalar);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_capture_invalidate();

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_enumerate_devices_batch(
        int flow, VnAudioDeviceState* output, int capacity, char* text, int textCapacity,
        int* count, int* textLength, int* hresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_set_default_endpoint(
        char* deviceId, int deviceIdLength, int* outConsoleHr, int* outMultimediaHr, int* outCommunicationsHr);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_sessions_open(long* outSnapshot, int* outCount, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_sessions_open_all(long* outSnapshot, int* outCount, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_sessions_close(long snapshot);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_session_get_state(long snapshot, int index, int* outState);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_session_get_info(
        long snapshot, int index, uint* outProcessId, byte* outIsSystemSounds);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_session_get_string(
        long snapshot, int index, int kind, char* buffer, int capacity, int* outLength);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_session_read_peak(long snapshot, int index, float* outPeak);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_session_open_volume(long snapshot, int index, long* outVolume);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_volume_get_state(long volume, int* outState);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_volume_get(long volume, float* outScalar, byte* outMuted, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_volume_set_volume(long volume, float scalar, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_volume_set_mute(long volume, byte muted, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_volume_close(long volume);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_set_session_volume(uint processId, float scalar, int* outHresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_toggle_session_mute(uint processId, byte* outMuted);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_invalidate_session_cache();

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_resolve_session_metadata(
        uint pid, char* raw, int rawLength, VnAudioSessionState* output, char* text, int capacity, int* required);

    [LibraryImport(NativeDll)]
    private static partial int vn_audio_get_sessions_batch(
        VnAudioSessionState* output, int capacity, char* text, int textCapacity,
        int* count, int* textLength, int* hresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_loopback_start(
        char* deviceId, int length, nint data, nint stopped, long context,
        long* handle, VnLoopbackFormat* format, int* hresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_loopback_start_levels(
        char* deviceId, int length, nint levels, nint stopped, long context,
        long* handle, VnLoopbackFormat* format, int* hresult);

    [LibraryImport(NativeDll)]
    private static partial int vn_loopback_stop(long handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_loopback_get_device(
        long handle, char* buffer, int capacity, int* outLength, byte* outActive);

    [LibraryImport(NativeDll)]
    private static partial int vn_loopback_resolve_device_id(
        char* requested, int requestedLength, char* buffer, int capacity, int* outLength);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static void NoOpDeviceChanged(long context) { }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static void NoOpLoopbackLevels(long context, float* levels, float beat) { }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static void NoOpLoopbackStopped(long context, int hresult) { }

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

    private static float[] BuildGoldenFftInput(string kind, int n)
    {
        var samples = new float[n];
        switch (kind)
        {
            case "sine_440":
                for (int i = 0; i < n; i++)
                    samples[i] = 0.75f * MathF.Sin(2f * MathF.PI * 440f * i / 44100f);
                break;
            case "chirp_100_4000":
                {
                    double dur = n / 48000.0;
                    for (int i = 0; i < n; i++)
                    {
                        double t = i / 48000.0;
                        samples[i] = (float)(0.8 * Math.Sin(2.0 * Math.PI * (100.0 * t + 0.5 * (3900.0 / dur) * t * t)));
                    }
                    break;
                }
            case "multitone_50_1k_12k":
                for (int i = 0; i < n; i++)
                {
                    double t = i / 96000.0;
                    samples[i] = (float)(
                        0.4 * Math.Sin(2.0 * Math.PI * 50.0 * t) +
                        0.35 * Math.Sin(2.0 * Math.PI * 1000.0 * t) +
                        0.25 * Math.Sin(2.0 * Math.PI * 12000.0 * t));
                }
                break;
            case "silence":
                break;
            case "impulse_center":
                samples[n / 2] = 1.0f;
                break;
            default:
                throw new ArgumentException($"Unknown FFT input kind: {kind}", nameof(kind));
        }
        return samples;
    }

    private static byte[] BuildGoldenStreamPcmStereo(int frameCount, int sampleRate)
    {
        var pcmStereo = new byte[frameCount * 4];
        for (int f = 0; f < frameCount; f++)
        {
            double s = 0.0;
            if (f >= 512 && f < 1024)
            {
                double t = (f - 512) / (double)sampleRate;
                s = 0.4 * Math.Sin(2.0 * Math.PI * 80.0 * t) + 0.25 * Math.Sin(2.0 * Math.PI * 3000.0 * t);
            }
            else if (f >= 1024 && f < 1536)
            {
                double t = (f - 1024) / (double)sampleRate;
                s = 0.6 * Math.Sin(2.0 * Math.PI * 60.0 * t) + 0.35 * Math.Sin(2.0 * Math.PI * 10000.0 * t);
            }
            else if (f >= 1536)
            {
                double t = (f - 1536) / (double)sampleRate;
                s = 0.15 * Math.Sin(2.0 * Math.PI * 440.0 * t);
            }
            short l = (short)Math.Clamp(Math.Round(s * 32767.0), -32768, 32767);
            short r = (short)Math.Clamp(Math.Round(s * 0.8 * 32767.0), -32768, 32767);
            BitConverter.TryWriteBytes(pcmStereo.AsSpan(f * 4, 2), l);
            BitConverter.TryWriteBytes(pcmStereo.AsSpan(f * 4 + 2, 2), r);
        }
        return pcmStereo;
    }

    private static float ParseSpecialFloat(string value) => value switch
    {
        "NaN" => float.NaN,
        "Inf" => float.PositiveInfinity,
        "-Inf" => float.NegativeInfinity,
        _ => float.Parse(value, CultureInfo.InvariantCulture)
    };

    private static double ParseSpecialDouble(string value) => value switch
    {
        "NaN" => double.NaN,
        "Inf" => double.PositiveInfinity,
        "-Inf" => double.NegativeInfinity,
        _ => double.Parse(value, CultureInfo.InvariantCulture)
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

    private static float ReadSampleShim(byte[] buffer, int offset, bool isFloat, int bitsPerSample)
    {
        float sample = 0f;
        fixed (byte* p = buffer)
        {
            return vn_visualizer_read_sample(p, buffer.Length, offset, isFloat ? (byte)1 : (byte)0, bitsPerSample, &sample) == VnOk
                ? sample
                : 0f;
        }
    }

    private static int MixFramesToMonoShim(byte[] buffer, int bytesRecorded, int channelCount, int bitsPerSample, bool isFloat, Span<float> outMono)
    {
        int written = 0;
        fixed (byte* pBuf = buffer)
        fixed (float* pMono = outMono)
        {
            return vn_visualizer_mix_frames_to_mono(
                pBuf, buffer.Length, bytesRecorded, channelCount, bitsPerSample, isFloat ? (byte)1 : (byte)0,
                pMono, outMono.Length, &written) == VnOk
                ? written
                : 0;
        }
    }

    private static bool WindowedFftShim(float[] samples, SpectrumComplex[] output)
    {
        if (output.Length < samples.Length) return false;
        fixed (float* pIn = samples)
        fixed (SpectrumComplex* pOut = output)
        {
            return vn_visualizer_windowed_fft(pIn, samples.Length, pOut) == VnOk;
        }
    }

    private static double[] ComputeSpectrumBandsShim(SpectrumComplex[] fft, int sampleRate)
    {
        var energies = new double[11];
        if (sampleRate <= 0 || fft.Length < 4) return energies;
        int powersLen = fft.Length / 2;
        var starts = new int[11];
        var ends = new int[11];
        var scratch = new double[powersLen];
        double norm = 2.0 / fft.Length;
        double scale = norm * norm;
        int lastBin = 0;
        fixed (SpectrumComplex* pFft = fft)
        fixed (int* pSt = starts, pEn = ends)
        fixed (double* pScr = scratch, pEng = energies)
        {
            if (vn_visualizer_spectrum_update_ranges(sampleRate, fft.Length, powersLen, pSt, pEn, &lastBin) != VnOk)
                return energies;
            _ = vn_visualizer_spectrum_compute(pFft, fft.Length, pSt, pEn, lastBin, scale, pScr, pEng);
        }
        return energies;
    }

    private static float NormalizeAmplitudeShim(double amplitude)
    {
        float normalized = 0f;
        return vn_visualizer_normalize_amplitude(amplitude, &normalized) == VnOk ? normalized : 0f;
    }

    private static void ResetDspStateShim(ref VisualizerDspState state)
    {
        fixed (VisualizerDspState* p = &state) _ = vn_visualizer_dsp_reset(p);
    }

    private static void ComputeDisplayTargetsShim(ReadOnlySpan<double> energies, float rms, ref VisualizerDspState state, float[] targets)
    {
        fixed (double* pE = energies)
        fixed (VisualizerDspState* pS = &state)
        fixed (float* pT = targets)
        {
            _ = vn_visualizer_compute_display_targets(pE, energies.Length, rms, pS, pT);
        }
    }

    private static void ComputeHashesShim(string sid, uint[] noAudio, uint[] floor)
    {
        fixed (char* pSid = sid)
        fixed (uint* pN = noAudio, pF = floor)
        {
            _ = vn_visualizer_compute_hashes(pSid, sid.Length, pN, pF);
        }
    }

    private static void StepSpringShim(ref double value, ref double velocity, double target, double dt)
    {
        fixed (double* pV = &value, pVel = &velocity) _ = vn_visualizer_step_spring(pV, pVel, target, dt);
    }

    private static bool BarFrameShim(
        int state, double dt, double totalSec, bool fresh, double beatAccent,
        float[] levels, uint[] noAudio, uint[] floor, ref double opacity,
        double[] heights, double[] smoothed, double[] sorted, double[] draw)
    {
        byte settled = 1;
        fixed (float* pL = levels)
        fixed (uint* pN = noAudio, pF = floor)
        fixed (double* pOp = &opacity, pH = heights, pSm = smoothed, pSo = sorted, pDr = draw)
        {
            _ = vn_visualizer_bar_frame(
                state, dt, totalSec, fresh ? (byte)1 : (byte)0, beatAccent,
                pL, pN, pF, pOp, pH, pSm, pSo, pDr, &settled);
        }
        return settled != 0;
    }

    [Fact]
    public void FftAndSpectrum_GoldenCases_MatchExactNativeBits()
    {
        using var doc = LoadGolden("fft-and-spectrum-cases.json");

        foreach (var c in doc.RootElement.GetProperty("windowedFft").EnumerateArray())
        {
            string kind = c.GetProperty("kind").GetString()!;
            int n = c.GetProperty("fftLength").GetInt32();
            int sampleRate = c.GetProperty("sampleRate").GetInt32();

            float[] samples = BuildGoldenFftInput(kind, n);
            var fft = new SpectrumComplex[n];
            Assert.True(WindowedFftShim(samples, fft));

            fixed (SpectrumComplex* pFft = fft)
            {
                string actualHash = ComputeFnv1a64(new ReadOnlySpan<byte>(pFft, n * sizeof(SpectrumComplex))).ToString("X16");
                Assert.Equal(c.GetProperty("allBinsFnv1a64").GetString(), actualHash);
            }

            int peakBin = 0;
            double peakMagSq = -1;
            for (int i = 0; i <= n / 2; i++)
            {
                double m = (double)fft[i].X * fft[i].X + (double)fft[i].Y * fft[i].Y;
                if (m > peakMagSq)
                {
                    peakMagSq = m;
                    peakBin = i;
                }
            }
            Assert.Equal(c.GetProperty("peakBin").GetInt32(), peakBin);

            foreach (var b in c.GetProperty("sampledBins").EnumerateArray())
            {
                int idx = b.GetProperty("index").GetInt32();
                Assert.Equal(b.GetProperty("xBits").GetUInt32(), BitConverter.SingleToUInt32Bits(fft[idx].X));
                Assert.Equal(b.GetProperty("yBits").GetUInt32(), BitConverter.SingleToUInt32Bits(fft[idx].Y));
            }

            double[] actualEnergies = ComputeSpectrumBandsShim(fft, sampleRate);
            int bandIndex = 0;
            foreach (var bitElem in c.GetProperty("bandEnergyBits").EnumerateArray())
            {
                Assert.Equal(bitElem.GetInt64(), BitConverter.DoubleToInt64Bits(actualEnergies[bandIndex]));
                bandIndex++;
            }
            Assert.Equal(11, bandIndex);

            var starts = new int[11];
            var ends = new int[11];
            int lastBin = 0;
            fixed (int* pSt = starts, pEn = ends)
            {
                Assert.Equal(VnOk, vn_visualizer_spectrum_update_ranges(sampleRate, n, n / 2, pSt, pEn, &lastBin));
            }
            Assert.Equal(c.GetProperty("lastBin").GetInt32(), lastBin);

            int idxRange = 0;
            foreach (var s in c.GetProperty("starts").EnumerateArray())
                Assert.Equal(s.GetInt32(), starts[idxRange++]);
            idxRange = 0;
            foreach (var e in c.GetProperty("ends").EnumerateArray())
                Assert.Equal(e.GetInt32(), ends[idxRange++]);
        }

        foreach (var r in doc.RootElement.GetProperty("spectrumRangesMatrix").EnumerateArray())
        {
            int sr = r.GetProperty("sampleRate").GetInt32();
            int fl = r.GetProperty("fftLength").GetInt32();
            int pl = r.GetProperty("powersLength").GetInt32();
            var starts = new int[11];
            var ends = new int[11];
            int lastBin = 0;
            fixed (int* pSt = starts, pEn = ends)
            {
                Assert.Equal(VnOk, vn_visualizer_spectrum_update_ranges(sr, fl, pl, pSt, pEn, &lastBin));
            }
            Assert.Equal(r.GetProperty("lastBin").GetInt32(), lastBin);

            int i = 0;
            foreach (var s in r.GetProperty("starts").EnumerateArray())
                Assert.Equal(s.GetInt32(), starts[i++]);
            i = 0;
            foreach (var e in r.GetProperty("ends").EnumerateArray())
                Assert.Equal(e.GetInt32(), ends[i++]);
        }
    }

    [Fact]
    public void VisualizerStreamDsp_GoldenCases_MatchBaseline()
    {
        using var doc = LoadGolden("visualizer-stream-dsp-cases.json");

        foreach (var c in doc.RootElement.GetProperty("decodeSample").EnumerateArray())
        {
            byte[] bytes = Convert.FromHexString(c.GetProperty("bytesHex").GetString()!);
            int offset = c.GetProperty("offset").GetInt32();
            bool isFloat = c.GetProperty("isFloat").GetBoolean();
            int bits = c.GetProperty("bitsPerSample").GetInt32();

            float sample = ReadSampleShim(bytes, offset, isFloat, bits);
            Assert.Equal(c.GetProperty("expectedBits").GetUInt32(), BitConverter.SingleToUInt32Bits(sample));
        }

        foreach (var c in doc.RootElement.GetProperty("normalizeAmplitude").EnumerateArray())
        {
            double amp = ParseSpecialDouble(c.GetProperty("amplitude").GetString()!);
            float actual = NormalizeAmplitudeShim(amp);
            Assert.Equal(c.GetProperty("expectedBits").GetUInt32(), BitConverter.SingleToUInt32Bits(actual));
        }

        var cadence = doc.RootElement.GetProperty("streamCadence");
        int sr = cadence.GetProperty("sampleRate").GetInt32();
        int rmsWindow = cadence.GetProperty("rmsWindow").GetInt32();
        byte[] pcmStereo = BuildGoldenStreamPcmStereo(2048, sr);
        var mono = new float[2048];
        int framesWritten = MixFramesToMonoShim(pcmStereo, pcmStereo.Length, 2, 16, isFloat: false, mono);
        Assert.Equal(2048, framesWritten);

        string monoHash = ComputeFnv1a64(MemoryMarshal.AsBytes(mono.AsSpan())).ToString("X16");
        Assert.Equal(cadence.GetProperty("monoFnv1a64").GetString(), monoHash);

        VisualizerDspState dsp = default;
        ResetDspStateShim(ref dsp);

        var ring = new float[512];
        var fft = new SpectrumComplex[512];
        var targets = new float[5];
        int pos = 0;
        int rmsCount = 0;
        double rmsSum = 0;
        float rms = 0;

        using var stepEnum = cadence.GetProperty("steps").EnumerateArray().GetEnumerator();
        for (int f = 0; f < 2048; f++)
        {
            float m = mono[f];
            ring[pos++] = m;
            rmsSum += (double)m * m;
            if (++rmsCount >= rmsWindow)
            {
                rms = NormalizeAmplitudeShim(Math.Sqrt(rmsSum / rmsCount));
                rmsSum = 0;
                rmsCount = 0;
            }
            if (pos == 512)
            {
                pos = 0;
                Assert.True(WindowedFftShim(ring, fft));
                double[] energies = ComputeSpectrumBandsShim(fft, sr);
                ComputeDisplayTargetsShim(energies, rms, ref dsp, targets);

                Assert.True(stepEnum.MoveNext());
                var step = stepEnum.Current;
                Assert.Equal(f + 1, step.GetProperty("frameEnd").GetInt32());
                Assert.Equal(step.GetProperty("rmsNormalized").GetSingle(), rms, 6);

                int ei = 0;
                foreach (var je in step.GetProperty("energies").EnumerateArray())
                    Assert.Equal(je.GetDouble(), energies[ei++], 12);

                int ti = 0;
                foreach (var jt in step.GetProperty("targets").EnumerateArray())
                    Assert.Equal(jt.GetSingle(), targets[ti++], 6);

                Assert.Equal(step.GetProperty("agcPeak").GetDouble(), dsp.AgcPeak, 12);
                Assert.Equal(step.GetProperty("beatAccent").GetDouble(), dsp.BeatAccent, 12);
                Assert.Equal(step.GetProperty("kickAccent").GetDouble(), dsp.KickAccent, 12);
                Assert.Equal(step.GetProperty("snareAccent").GetDouble(), dsp.SnareAccent, 12);

                int ri = 0;
                foreach (var jr in step.GetProperty("rolePeaks").EnumerateArray())
                    Assert.Equal(jr.GetDouble(), dsp.RolePeaks[ri++], 12);
            }
        }
        Assert.False(stepEnum.MoveNext());

        foreach (var c in doc.RootElement.GetProperty("computeHashes").EnumerateArray())
        {
            string sid = c.GetProperty("sid").GetString()!;
            var noAudio = new uint[5];
            var floor = new uint[5];
            ComputeHashesShim(sid, noAudio, floor);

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
            StepSpringShim(ref sv, ref svel, 1.0, 0.016);
            Assert.Equal(s.GetProperty("value").GetDouble(), sv, 12);
            Assert.Equal(s.GetProperty("velocity").GetDouble(), svel, 12);
        }
        double snapV = 0.9995, snapVel = 0.005;
        StepSpringShim(ref snapV, ref snapVel, 1.0, 0.016);
        Assert.Equal(spring.GetProperty("snapValue").GetDouble(), snapV, 12);
        Assert.Equal(spring.GetProperty("snapVelocity").GetDouble(), snapVel, 12);

        var trackNoAudio = new uint[5];
        var trackFloor = new uint[5];
        ComputeHashesShim("track-golden", trackNoAudio, trackFloor);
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
            bool settled = BarFrameShim(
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

            var rects = new double[20];
            var quads = new double[40];
            double rad, fop, mop, bop;
            byte drawSettled;
            fixed (double* pH = h, pSm = sm, pDr = dr, pR = rects, pQ = quads)
            {
                Assert.Equal(VnOk, vn_visualizer_step_bars(
                    pH, pSm, pDr, 5, 24.0, 24.0, 1.25, 1.25, op, 0.10, pR, 20, &rad, &fop, &mop, &bop, &drawSettled));
                Assert.Equal(VnOk, vn_visualizer_compute_morph_quads(pR, 5, 24.0, 24.0, 0.5, 0.25, 0.5, pQ, 40));
            }
            Assert.Equal(bf.GetProperty("cornerRadius").GetDouble(), rad, 12);
            Assert.Equal(bf.GetProperty("frameOpacity").GetDouble(), fop, 12);
            Assert.Equal(bf.GetProperty("morphOpacity").GetDouble(), mop, 12);
            Assert.Equal(bf.GetProperty("barsOpacity").GetDouble(), bop, 12);
            Assert.Equal(bf.GetProperty("drawSettled").GetBoolean(), drawSettled != 0);

            i = 0;
            foreach (var jv in bf.GetProperty("barRects").EnumerateArray()) Assert.Equal(jv.GetDouble(), rects[i++], 12);
            i = 0;
            foreach (var jv in bf.GetProperty("morphQuads").EnumerateArray()) Assert.Equal(jv.GetDouble(), quads[i++], 12);
        }
    }

    [Fact]
    public void VisualizerDsp_StreamCadence_UpdatesTargetsAndResetsCleanly()
    {
        byte[] pcm = BuildGoldenStreamPcmStereo(1024, 44100);
        var mono = new float[1024];
        int written = MixFramesToMonoShim(pcm, pcm.Length, 2, 16, isFloat: false, mono);
        Assert.Equal(1024, written);

        VisualizerDspState dsp = default;
        ResetDspStateShim(ref dsp);
        var fft = new SpectrumComplex[512];
        var targets = new float[5];
        float rms = NormalizeAmplitudeShim(0.25);

        Assert.True(WindowedFftShim(mono[512..1024], fft));
        double[] energies = ComputeSpectrumBandsShim(fft, 44100);
        ComputeDisplayTargetsShim(energies, rms, ref dsp, targets);
        Assert.True(rms > 0f);
        Assert.Contains(targets, t => t > 0f);

        ResetDspStateShim(ref dsp);
        Assert.Equal(0.35, dsp.AgcPeak);
        Assert.Equal(0.0, dsp.BeatAccent);
    }

    [Fact]
    public void InteractionSounds_GoldenCases_MatchBaseline()
    {
        using var doc = LoadGolden("interaction-sounds-cases.json");
        var buf = new byte[16384];

        foreach (var w in doc.RootElement.GetProperty("waveSynthesis").EnumerateArray())
        {
            int cue = w.GetProperty("cue").GetInt32();
            int variant = w.GetProperty("variant").GetInt32();
            int len = 0;
            fixed (byte* pBuf = buf)
            {
                Assert.Equal(VnOk, vn_interaction_sounds_create_wave(cue, variant, pBuf, buf.Length, &len));
            }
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

            Assert.Equal(w.GetProperty("waveFnv1a64").GetString(), ComputeFnv1a64(buf.AsSpan(0, len)).ToString("X16"));

            byte[] managedWave = InteractionSoundPlayer.CreateWave((InteractionCue)cue, variant);
            Assert.Equal(buf.AsSpan(0, len).ToArray(), managedWave);
        }

        foreach (var cl in doc.RootElement.GetProperty("classifyAction").EnumerateArray())
        {
            string name = cl.GetProperty("name").GetString()!;
            byte isTab = cl.GetProperty("isTabItem").GetBoolean() ? (byte)1 : (byte)0;
            int actualCue = -1;
            fixed (char* pName = name)
            {
                Assert.Equal(VnOk, vn_interaction_sounds_classify_action(pName, name.Length, isTab, &actualCue));
            }
            Assert.Equal(cl.GetProperty("expectedCue").GetInt32(), actualCue);
        }

        VnInteractionGateState gate = default;
        Assert.Equal(VnOk, vn_interaction_gate_reset(&gate));
        foreach (var gs in doc.RootElement.GetProperty("gateSequence").EnumerateArray())
        {
            int cue = gs.GetProperty("cue").GetInt32();
            long nowMs = gs.GetProperty("nowMs").GetInt64();
            byte hasOverride = gs.GetProperty("hasOverride").GetBoolean() ? (byte)1 : (byte)0;
            uint random = gs.GetProperty("random").GetUInt32();

            byte allow = 99;
            int variant = -1;
            int burst = -1;
            Assert.Equal(VnOk, vn_interaction_gate_evaluate(&gate, cue, nowMs, hasOverride, random, &allow, &variant, &burst));
            Assert.Equal(gs.GetProperty("allow").GetBoolean() ? (byte)1 : (byte)0, allow);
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
            byte muted = g.GetProperty("muted").GetBoolean() ? (byte)1 : (byte)0;
            int codepoint = 0;
            Assert.Equal(VnOk, vn_audio_mixer_select_icon_glyph(vol, muted, &codepoint));
            Assert.Equal(g.GetProperty("codepoint").GetInt32(), codepoint);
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
    public void WhiteNoise_GoldenClampCatalogAndPrefs_MatchBaseline()
    {
        using var doc = LoadGolden("white-noise-clamp-prefs-cases.json");

        foreach (var c in doc.RootElement.GetProperty("volumeClampScalar").EnumerateArray())
        {
            float input = ParseSpecialFloat(c.GetProperty("input").GetString()!);
            float clamped = -999f;
            Assert.Equal(VnOk, vn_volume_service_clamp_scalar(input, &clamped));
            Assert.Equal(c.GetProperty("expected").GetSingle(), clamped);
        }

        var catalogList = new List<(int kind, string locKey)>();
        foreach (var item in doc.RootElement.GetProperty("catalog").EnumerateArray())
            catalogList.Add((item.GetProperty("kind").GetInt32(), item.GetProperty("locKey").GetString()!));

        Assert.Equal(catalogList.Count, WhiteNoiseService.Catalog.Count);
        for (int i = 0; i < catalogList.Count; i++)
        {
            Assert.Equal(catalogList[i].kind, WhiteNoiseService.Catalog[i].Kind);
            Assert.Equal(catalogList[i].locKey, WhiteNoiseService.Catalog[i].LocKey);
        }

        // Verify preference file format & isolated atomic persistence in _tempRoot without touching user LocalAppData.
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
    public void VisualizerDsp_InvalidArgsAndBoundaries_ReturnExpectedErrors()
    {
        byte[] sampleBuf = [0x01, 0x02, 0x03, 0x04];
        float outSample = 0f;
        fixed (byte* pBuf = sampleBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_read_sample(null, 4, 0, 0, 16, &outSample));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_read_sample(pBuf, 4, 0, 0, 16, null));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_read_sample(pBuf, -1, 0, 0, 16, &outSample));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_read_sample(pBuf, 4, -1, 0, 16, &outSample));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_read_sample(pBuf, 4, 3, 0, 16, &outSample));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_read_sample(pBuf, 4, 0, 0, 4, &outSample));
        }

        var outMono = new float[8];
        int written = -1;
        fixed (byte* pBuf = sampleBuf)
        fixed (float* pMono = outMono)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(null, 4, 4, 1, 16, 0, pMono, 8, &written));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 1, 16, 0, null, 8, &written));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 1, 16, 0, pMono, 8, null));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, -1, 4, 1, 16, 0, pMono, 8, &written));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 0, 16, 0, pMono, 8, &written));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 65, 16, 0, pMono, 8, &written));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 1, 0, 0, pMono, 8, &written));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 1, 65, 0, pMono, 8, &written));

            Assert.Equal(VnOk, vn_visualizer_mix_frames_to_mono(pBuf, 4, 0, 1, 16, 0, pMono, 8, &written));
            Assert.Equal(0, written);
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_mix_frames_to_mono(pBuf, 4, 4, 1, 16, 0, pMono, 1, &written));
        }

        var fftIn = new float[16];
        var fftOut = new SpectrumComplex[16];
        fixed (float* pIn = fftIn)
        fixed (SpectrumComplex* pOut = fftOut)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(null, 16, pOut));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(pIn, 16, null));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(pIn, 0, pOut));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(pIn, 2, pOut));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(pIn, 3, pOut));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(pIn, 6, pOut));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_windowed_fft(pIn, 8192, pOut));
            Assert.Equal(VnOk, vn_visualizer_windowed_fft(pIn, 4, pOut));
        }

        var starts = new int[11];
        var ends = new int[11];
        var scratch = new double[8];
        var energies = new double[11];
        int lastBin = 0;
        fixed (int* pSt = starts, pEn = ends)
        fixed (double* pScr = scratch, pEng = energies)
        fixed (SpectrumComplex* pOut = fftOut)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_update_ranges(0, 16, 8, pSt, pEn, &lastBin));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_update_ranges(44100, 3, 8, pSt, pEn, &lastBin));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_update_ranges(44100, 16, 1, pSt, pEn, &lastBin));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_update_ranges(44100, 16, 8, null, pEn, &lastBin));

            Assert.Equal(VnOk, vn_visualizer_spectrum_update_ranges(44100, 16, 8, pSt, pEn, &lastBin));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_compute(null, 16, pSt, pEn, lastBin, 1.0, pScr, pEng));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_compute(pOut, 16, pSt, pEn, lastBin, -1.0, pScr, pEng));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_compute(pOut, 16, pSt, pEn, lastBin, double.NaN, pScr, pEng));
            starts[0] = 0;
            Assert.Equal(VnErrInvalidArg, vn_visualizer_spectrum_compute(pOut, 16, pSt, pEn, lastBin, 1.0, pScr, pEng));
        }

        double[] zeroSr = ComputeSpectrumBandsShim(new SpectrumComplex[16], 0);
        Assert.Equal(11, zeroSr.Length);
        foreach (double e in zeroSr) Assert.Equal(0.0, e);

        Assert.Equal(VnErrInvalidArg, vn_visualizer_dsp_reset(null));
        Assert.Equal(VnErrInvalidArg, vn_visualizer_normalize_amplitude(1.0, null));

        VisualizerDspState dsp = default;
        var targets = new float[5];
        fixed (double* pEng = energies)
        fixed (float* pTar = targets)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_display_targets(null, 11, 0.5f, &dsp, pTar));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_display_targets(pEng, 10, 0.5f, &dsp, pTar));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_display_targets(pEng, 11, 0.5f, null, pTar));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_display_targets(pEng, 11, 0.5f, &dsp, null));
        }

        var u1 = new uint[5];
        var u2 = new uint[5];
        fixed (uint* pu1 = u1, pu2 = u2)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_hashes(null, 0, null, pu2));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_hashes(null, -1, pu1, pu2));
            Assert.Equal(VnOk, vn_visualizer_compute_hashes(null, 0, pu1, pu2));
        }

        double sv = 0, svel = 0;
        Assert.Equal(VnErrInvalidArg, vn_visualizer_step_spring(null, &svel, 1.0, 0.016));
        Assert.Equal(VnErrInvalidArg, vn_visualizer_step_spring(&sv, null, 1.0, 0.016));

        var d5 = new double[5];
        var rects = new double[20];
        var quads = new double[40];
        fixed (double* pd = d5, pr = rects, pq = quads)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_step_bars(pd, pd, pd, 0, 24, 24, 1, 1, 1, 0, pr, 20, null, null, null, null, null));
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_step_bars(pd, pd, pd, 5, 24, 24, 1, 1, 1, 0, pr, 19, null, null, null, null, null));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_morph_quads(null, 5, 24, 24, 0, 0, 0, pq, 40));
            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_morph_quads(pr, 0, 24, 24, 0, 0, 0, pq, 40));
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_compute_morph_quads(pr, 5, 24, 24, 0, 0, 0, pq, 39));
        }
    }

    [Fact]
    public void InteractionSpotlightAndNoise_InvalidArgsAndHeadlessGuards_MatchBaseline()
    {
        var waveBuf = new byte[16384];
        int outLen = 0;
        fixed (byte* pWave = waveBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_interaction_sounds_create_wave(0, 0, null, waveBuf.Length, &outLen));
            Assert.Equal(VnErrInvalidArg, vn_interaction_sounds_create_wave(0, 0, pWave, waveBuf.Length, null));
            Assert.Equal(VnErrInvalidArg, vn_interaction_sounds_create_wave(0, -1, pWave, waveBuf.Length, &outLen));
            Assert.Equal(VnErrInvalidArg, vn_interaction_sounds_create_wave(0, 6, pWave, waveBuf.Length, &outLen));
            Assert.Equal(VnErrBufferTooSmall, vn_interaction_sounds_create_wave(0, 0, pWave, 44, &outLen));

            // Out-of-range cue falls back to Click (cue 0) duration -> 1984 bytes
            Assert.Equal(VnOk, vn_interaction_sounds_create_wave(999, 0, pWave, waveBuf.Length, &outLen));
            Assert.Equal(1984, outLen);
        }

        Assert.Throws<ArgumentOutOfRangeException>(() => InteractionSoundPlayer.CreateWave(InteractionCue.Click, -1));
        Assert.Throws<ArgumentOutOfRangeException>(() => InteractionSoundPlayer.CreateWave(InteractionCue.Click, InteractionSoundPlayer.VariantCount));

        int outCue = -1;
        Assert.Equal(VnErrInvalidArg, vn_interaction_sounds_classify_action(null, 0, 0, null));
        Assert.Equal(VnOk, vn_interaction_sounds_classify_action(null, 0, 0, &outCue));
        Assert.Equal(0, outCue);

        VnInteractionGateState gate = default;
        byte allow = 0;
        int variant = 0;
        int burst = 0;
        Assert.Equal(VnErrInvalidArg, vn_interaction_gate_reset(null));
        Assert.Equal(VnErrInvalidArg, vn_interaction_gate_evaluate(null, 0, 100, 0, 0, &allow, &variant, &burst));
        Assert.Equal(VnErrInvalidArg, vn_interaction_gate_evaluate(&gate, -1, 100, 0, 0, &allow, &variant, &burst));
        Assert.Equal(VnErrInvalidArg, vn_interaction_gate_evaluate(&gate, 10, 100, 0, 0, &allow, &variant, &burst));
        Assert.Equal(VnErrInvalidArg, vn_interaction_gate_evaluate(&gate, 0, 100, 0, 0, null, &variant, &burst));

        Assert.Equal(VnErrInvalidArg, vn_interaction_play(-1, 0, 0.5f, 0));
        Assert.Equal(VnErrInvalidArg, vn_interaction_play(10, 0, 0.5f, 0));
        Assert.Equal(VnErrInvalidArg, vn_interaction_play(0, -1, 0.5f, 0));
        Assert.Equal(VnErrInvalidArg, vn_interaction_play(0, 6, 0.5f, 0));
        Assert.Equal(VnErrInvalidArg, vn_interaction_play(0, 0, float.NaN, 0));
        Assert.Equal(VnOk, vn_interaction_stop());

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

        // Spotlight SFX invalid args & missing file guard
        byte loaded = 99;
        int hr = 0;
        Assert.Equal(VnErrInvalidArg, vn_spotlight_sfx_is_loaded(null));
        Assert.Equal(VnOk, vn_spotlight_sfx_is_loaded(&loaded));
        Assert.Equal(VnErrInvalidArg, vn_spotlight_sfx_load(null, 5, &hr));
        Assert.Equal(VnErrInvalidArg, vn_spotlight_sfx_load((char*)1, 0, &hr));
        Assert.Equal(VnErrInvalidArg, vn_spotlight_sfx_load((char*)1, 32768, &hr));
        Assert.Equal(VnErrInvalidArg, vn_spotlight_sfx_play(float.NaN));
        Assert.Equal(VnErrInvalidArg, vn_spotlight_sfx_play(float.PositiveInfinity));
        Assert.Equal(VnOk, vn_spotlight_sfx_stop());

        if (loaded == 0)
        {
            string missingSfx = Path.Combine(_tempRoot, "missing_click.m4a");
            fixed (char* pMissing = missingSfx)
            {
                Assert.Equal(VnErrFail, vn_spotlight_sfx_load(pMissing, missingSfx.Length, &hr));
                Assert.NotEqual(0, hr);
            }
            Assert.Equal(VnErrFail, vn_spotlight_sfx_play(0.5f));
        }

        var spotlightPlayer = new SpotlightSfxPlayer();
        spotlightPlayer.PlayClick(0);
        spotlightPlayer.PlayClick(-1);
        SpotlightSfxPlayer.Stop();

        // Noise player invalid args & WhiteNoiseService headless state transitions
        Assert.Equal(VnErrInvalidArg, vn_noise_play(-1, 0.5f));
        Assert.Equal(VnErrInvalidArg, vn_noise_play(8, 0.5f));
        Assert.Equal(VnOk, vn_noise_set_volume(0.25f));
        Assert.Equal(VnOk, vn_noise_stop_fade(0.1f));
        Assert.Equal(VnOk, vn_noise_set_failure_callback(0));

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
    public void AudioMixerVolumeAndLoopback_InvalidArgsAndManagedSeams_MatchBaseline()
    {
        float clamped = 0f;
        int codepoint = 0;
        Assert.Equal(VnErrInvalidArg, vn_volume_service_clamp_scalar(0.5f, null));
        Assert.Equal(VnErrInvalidArg, vn_audio_mixer_select_icon_glyph(0.5f, 0, null));
        Assert.Equal(VnOk, vn_volume_service_clamp_scalar(0.5f, &clamped));
        Assert.Equal(VnOk, vn_audio_mixer_select_icon_glyph(0.5f, 0, &codepoint));

        Assert.Equal(VnErrInvalidArg, vn_audio_capture_volume_get(null));
        Assert.Equal(VnErrInvalidArg, vn_audio_capture_volume_set(float.NaN));
        Assert.Equal(VnErrInvalidArg, vn_audio_capture_volume_set(float.PositiveInfinity));
        Assert.Equal(VnOk, vn_audio_capture_invalidate());

        int count = 0, textLen = 0, hr = 0;
        var devBuf = new VnAudioDeviceState[1];
        var txtBuf = new char[16];
        fixed (VnAudioDeviceState* pDev = devBuf)
        fixed (char* pTxt = txtBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_audio_enumerate_devices_batch(-1, pDev, 1, pTxt, 16, &count, &textLen, &hr));
            Assert.Equal(VnErrInvalidArg, vn_audio_enumerate_devices_batch(2, pDev, 1, pTxt, 16, &count, &textLen, &hr));
            Assert.Equal(VnErrInvalidArg, vn_audio_enumerate_devices_batch(0, null, 1, pTxt, 16, &count, &textLen, &hr));
            Assert.Equal(VnErrInvalidArg, vn_audio_enumerate_devices_batch(0, pDev, 1, null, 16, &count, &textLen, &hr));
            Assert.Equal(VnErrInvalidArg, vn_audio_enumerate_devices_batch(0, pDev, -1, pTxt, 16, &count, &textLen, &hr));
            Assert.Equal(VnErrInvalidArg, vn_audio_enumerate_devices_batch(0, pDev, 1, pTxt, 16, null, &textLen, &hr));
        }

        int cHr = 0, mHr = 0, commHr = 0;
        string bogusId = "nonexistent-endpoint-id";
        string tooLongId = new('x', 512);
        fixed (char* pBogus = bogusId, pLong = tooLongId)
        {
            Assert.Equal(VnErrInvalidArg, vn_audio_set_default_endpoint(null, 5, &cHr, &mHr, &commHr));
            Assert.Equal(VnErrInvalidArg, vn_audio_set_default_endpoint(pBogus, 0, &cHr, &mHr, &commHr));
            Assert.Equal(VnErrInvalidArg, vn_audio_set_default_endpoint(pLong, tooLongId.Length, &cHr, &mHr, &commHr));
            Assert.Equal(VnErrInvalidArg, vn_audio_set_default_endpoint(pBogus, bogusId.Length, null, &mHr, &commHr));
            Assert.Equal(VnErrFail, vn_audio_set_default_endpoint(pBogus, bogusId.Length, &cHr, &mHr, &commHr));
        }

        long volHandle = 0;
        int state = 0;
        uint pid = 0;
        byte sys = 0, muted = 0;
        float peak = 0f, vol = 0f;
        Assert.Equal(VnErrInvalidArg, vn_audio_sessions_open(null, &count, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_sessions_open_all(null, &count, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_sessions_close(0));
        Assert.Equal(VnErrInvalidArg, vn_audio_sessions_close(-5));
        Assert.Equal(VnErrInvalidArg, vn_audio_volume_close(0));
        Assert.Equal(VnErrInvalidArg, vn_audio_volume_close(-1));
        Assert.Equal(VnErrInvalidArg, vn_audio_session_get_state(999999999L, 0, &state));
        Assert.Equal(VnErrInvalidArg, vn_audio_session_get_info(999999999L, 0, &pid, &sys));
        Assert.Equal(VnErrInvalidArg, vn_audio_session_get_string(999999999L, 0, 0, null, 0, &textLen));
        Assert.Equal(VnErrInvalidArg, vn_audio_session_read_peak(999999999L, 0, &peak));
        Assert.Equal(VnErrInvalidArg, vn_audio_session_open_volume(999999999L, 0, &volHandle));
        Assert.Equal(VnErrInvalidArg, vn_audio_volume_get_state(999999999L, &state));
        Assert.Equal(VnErrInvalidArg, vn_audio_volume_get(999999999L, &vol, &muted, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_volume_set_volume(999999999L, 0.5f, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_volume_set_mute(999999999L, 1, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_set_session_volume(1234, float.NaN, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_set_session_volume(1234, 0.5f, null));
        Assert.Equal(VnErrFail, vn_audio_set_session_volume(999999999u, 0.5f, &hr));
        Assert.Equal(VnErrInvalidArg, vn_audio_toggle_session_mute(1234, null));
        Assert.Equal(VnErrFail, vn_audio_toggle_session_mute(999999999u, &muted));
        Assert.Equal(VnOk, vn_audio_invalidate_session_cache());

        VnAudioSessionState metaOut = default;
        int req = 0;
        var metaChars = new char[2048];
        string fallback = "CustomFallback";
        string indirectFallback = "@%SystemRoot%\\System32\\AudioSes.dll,-100";
        fixed (char* pMeta = metaChars, pFb = fallback, pInd = indirectFallback)
        {
            Assert.Equal(VnErrInvalidArg, vn_audio_resolve_session_metadata(1, null, 0, null, pMeta, 2048, &req));
            Assert.Equal(VnErrInvalidArg, vn_audio_resolve_session_metadata(1, null, -1, &metaOut, pMeta, 2048, &req));
            Assert.Equal(VnErrInvalidArg, vn_audio_resolve_session_metadata(1, null, 1, &metaOut, pMeta, 2048, &req));
            Assert.Equal(VnErrInvalidArg, vn_audio_resolve_session_metadata(1, null, 0, &metaOut, null, 10, &req));

            // Nonexistent PID with normal fallback uses fallback; '@' indirect resource fallback is suppressed.
            Assert.Equal(VnOk, vn_audio_resolve_session_metadata(uint.MaxValue, pFb, fallback.Length, &metaOut, pMeta, metaChars.Length, &req));
            Assert.Equal(fallback, new string(metaChars, 0, metaOut.NameLength));

            Assert.Equal(VnOk, vn_audio_resolve_session_metadata(uint.MaxValue, pInd, indirectFallback.Length, &metaOut, pMeta, metaChars.Length, &req));
            Assert.Equal(0, metaOut.NameLength);

            // Current process PID: capacity=0 returns VN_ERR_BUFFER_TOO_SMALL with required > 0, then succeeds.
            int rcSmall = vn_audio_resolve_session_metadata((uint)Environment.ProcessId, null, 0, &metaOut, null, 0, &req);
            if (rcSmall == VnErrBufferTooSmall)
            {
                Assert.True(req > 0);
                var exact = new char[req];
                fixed (char* pExact = exact)
                {
                    Assert.Equal(VnOk, vn_audio_resolve_session_metadata((uint)Environment.ProcessId, null, 0, &metaOut, pExact, exact.Length, &req));
                }
                Assert.True(metaOut.NameLength > 0);
            }
        }

        // CoreAudio volume source / endpoint invalid arg checks
        long srcHandle = 0, epHandle = 0;
        delegate* unmanaged[Stdcall]<long, void> cbDev = &NoOpDeviceChanged;
        Assert.Equal(VnErrInvalidArg, vn_volume_source_create(0, 0, &srcHandle, &hr));
        Assert.Equal(VnErrInvalidArg, vn_volume_source_create((nint)cbDev, 0, null, &hr));
        Assert.Equal(VnErrInvalidArg, vn_volume_source_create((nint)cbDev, 0, &srcHandle, null));
        Assert.Equal(VnErrInvalidArg, vn_volume_source_destroy(0));
        Assert.Equal(VnErrInvalidArg, vn_volume_source_destroy(999999999L));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_open(999999999L, &epHandle, &hr));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_open(0, null, &hr));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_close(0));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_close(999999999L));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_get(999999999L, &vol, &muted, &hr));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_set_volume(999999999L, 0.5f, &hr));
        Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_set_mute(999999999L, 1, &hr));

        // Loopback capture invalid arg checks
        VnLoopbackFormat lbFmt = default;
        long lbHandle = 0;
        delegate* unmanaged[Stdcall]<long, float*, float, void> cbLevels = &NoOpLoopbackLevels;
        delegate* unmanaged[Stdcall]<long, int, void> cbStopped = &NoOpLoopbackStopped;
        Assert.Equal(VnErrInvalidArg, vn_loopback_start(null, 0, 0, (nint)cbStopped, 0, &lbHandle, &lbFmt, &hr));
        Assert.Equal(VnErrInvalidArg, vn_loopback_start_levels(null, 0, 0, (nint)cbStopped, 0, &lbHandle, &lbFmt, &hr));
        Assert.Equal(VnErrInvalidArg, vn_loopback_start_levels((char*)1, 1025, (nint)cbLevels, (nint)cbStopped, 0, &lbHandle, &lbFmt, &hr));
        Assert.Equal(VnErrInvalidArg, vn_loopback_stop(0));
        Assert.Equal(VnOk, vn_loopback_stop(999999999L));
        Assert.Equal(VnErrInvalidArg, vn_loopback_get_device(999999999L, null, 0, &textLen, &muted));
        Assert.Equal(VnErrInvalidArg, vn_loopback_resolve_device_id(null, 0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_loopback_resolve_device_id(null, 1, null, 0, &textLen));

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
        // Dictionary reuses freed slot 0 on eviction, so 130 evicts 129 and leaves {2..128, 130}.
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
    public void VisualizerDsp_HugeBatchAnd4096Fft_ProcessesWithoutError()
    {
        const int Frames = 16384;
        var stereoPcm = new byte[Frames * 4];
        for (int i = 0; i < Frames; i++)
        {
            short v = (short)(Math.Sin(2.0 * Math.PI * 220.0 * i / 48000.0) * 20000.0);
            BitConverter.TryWriteBytes(stereoPcm.AsSpan(i * 4, 2), v);
            BitConverter.TryWriteBytes(stereoPcm.AsSpan(i * 4 + 2, 2), (short)-v);
        }

        var mono = new float[Frames];
        int written = MixFramesToMonoShim(stereoPcm, stereoPcm.Length, 2, 16, isFloat: false, mono);
        Assert.Equal(Frames, written);
        foreach (float s in mono)
        {
            Assert.True(float.IsFinite(s));
            Assert.True(Math.Abs(s) < 1e-4f); // L + (-L) cancels to near zero.
        }

        const int FftLen = 4096;
        var fftIn = new float[FftLen];
        for (int i = 0; i < FftLen; i++)
            fftIn[i] = (float)(0.6 * Math.Sin(2.0 * Math.PI * 1000.0 * i / 48000.0));

        var fftOut = new SpectrumComplex[FftLen];
        Assert.True(WindowedFftShim(fftIn, fftOut));

        double[] energies = ComputeSpectrumBandsShim(fftOut, 48000);
        Assert.Equal(11, energies.Length);
        foreach (double e in energies)
        {
            Assert.True(double.IsFinite(e) && e >= 0.0);
        }

        VisualizerDspState dsp = default;
        ResetDspStateShim(ref dsp);
        var targets = new float[5];
        var noAudio = new uint[5];
        var floor = new uint[5];
        ComputeHashesShim("stress-track", noAudio, floor);

        double opacity = 0.2;
        var heights = new[] { 0.08, 0.08, 0.08, 0.08, 0.08 };
        var smoothed = new[] { 0.08, 0.08, 0.08, 0.08, 0.08 };
        var sorted = new double[5];
        var draw = new double[5];

        for (int frame = 0; frame < 200; frame++)
        {
            ComputeDisplayTargetsShim(energies, 0.7f, ref dsp, targets);
            foreach (float t in targets)
            {
                Assert.True(float.IsFinite(t) && t >= 0.0f && t <= 1.0f);
            }
            _ = BarFrameShim(1, 0.016, frame * 0.016, true, dsp.BeatAccent, targets, noAudio, floor, ref opacity, heights, smoothed, sorted, draw);
            foreach (double h in draw)
            {
                Assert.True(double.IsFinite(h) && h >= 0.08 && h <= 1.0);
            }
        }
    }

    [Fact]
    public void AudioDsp_ConcurrentExecution_IsThreadSafe()
    {
        Parallel.For(0, 24, iter =>
        {
            int fftLen = (iter % 3) switch { 0 => 512, 1 => 2048, _ => 4096 };
            var samples = new float[fftLen];
            for (int i = 0; i < fftLen; i++)
                samples[i] = 0.5f * MathF.Sin(2f * MathF.PI * 440f * i / 44100f);

            var fft = new SpectrumComplex[fftLen];
            Assert.True(WindowedFftShim(samples, fft));

            double[] energies = ComputeSpectrumBandsShim(fft, 44100);

            VisualizerDspState dsp = default;
            ResetDspStateShim(ref dsp);
            var targets = new float[5];
            ComputeDisplayTargetsShim(energies, 0.5f, ref dsp, targets);
            Assert.All(targets, t => Assert.InRange(t, 0f, 1f));

            byte[] wave = InteractionSoundPlayer.CreateWave((InteractionCue)(iter % 10), iter % 6);
            Assert.True(wave.Length > 44);

            int cue = -1;
            string name = iter % 2 == 0 ? "SaveBtn" : "DeleteRow";
            fixed (char* pName = name)
            {
                Assert.Equal(VnOk, vn_interaction_sounds_classify_action(pName, name.Length, 0, &cue));
            }
            Assert.Equal(iter % 2 == 0 ? 7 : 8, cue);

            VnInteractionGateState gate = default;
            Assert.Equal(VnOk, vn_interaction_gate_reset(&gate));
            byte allow = 0;
            int variant = 0;
            int burst = 0;
            Assert.Equal(VnOk, vn_interaction_gate_evaluate(&gate, cue, 1000 + iter, 0, (uint)iter, &allow, &variant, &burst));
            Assert.Equal((byte)1, allow);

            int glyph = 0;
            Assert.Equal(VnOk, vn_audio_mixer_select_icon_glyph(0.5f, 0, &glyph));
            Assert.Equal(0xE994, glyph);

            float clamped = 0f;
            Assert.Equal(VnOk, vn_volume_service_clamp_scalar(iter - 10f, &clamped));
            Assert.InRange(clamped, 0f, 1f);
        });
    }

    [Fact]
    public void StatefulHandles_RepeatedCreateDestroyAndHeadlessGuards_AreSafe()
    {
        delegate* unmanaged[Stdcall]<long, void> cbDev = &NoOpDeviceChanged;
        delegate* unmanaged[Stdcall]<long, float*, float, void> cbLevels = &NoOpLoopbackLevels;
        delegate* unmanaged[Stdcall]<long, int, void> cbStopped = &NoOpLoopbackStopped;

        for (int i = 0; i < 16; i++)
        {
            long sourceHandle = 0;
            int hr = 0;
            int rc = vn_volume_source_create((nint)cbDev, i, &sourceHandle, &hr);
            if (rc == VnOk)
            {
                Assert.True(sourceHandle > 0);

                long epHandle = 0;
                int epHr = 0;
                int epRc = vn_volume_endpoint_open(sourceHandle, &epHandle, &epHr);
                if (epRc == VnOk)
                {
                    Assert.True(epHandle > 0);
                    float vol = -1f;
                    byte muted = 99;
                    int getHr = 0;
                    Assert.Equal(VnOk, vn_volume_endpoint_get(epHandle, &vol, &muted, &getHr));
                    Assert.InRange(vol, 0f, 1f);
                    Assert.Equal(VnOk, vn_volume_endpoint_close(epHandle));
                    Assert.Equal(VnErrInvalidArg, vn_volume_endpoint_close(epHandle));
                }
                else
                {
                    Assert.Equal(VnErrFail, epRc);
                    Assert.Equal(0L, epHandle);
                    Assert.NotEqual(0, epHr);
                }

                Assert.Equal(VnOk, vn_volume_source_destroy(sourceHandle));
                Assert.Equal(VnErrInvalidArg, vn_volume_source_destroy(sourceHandle));
            }
            else
            {
                Assert.Equal(VnErrFail, rc);
                Assert.Equal(0L, sourceHandle);
                Assert.NotEqual(0, hr);
            }
        }

        for (int i = 0; i < 10; i++)
        {
            long snap = 0;
            int count = -1, hr = 0;
            int rc = vn_audio_sessions_open(&snap, &count, &hr);
            if (rc == VnOk)
            {
                Assert.True(snap > 0);
                Assert.True(count >= 0);
                int state = 0;
                Assert.Equal(VnErrInvalidArg, vn_audio_session_get_state(snap, count, &state));
                Assert.Equal(VnOk, vn_audio_sessions_close(snap));
                Assert.Equal(VnErrInvalidArg, vn_audio_session_get_state(snap, 0, &state));
            }
            else
            {
                Assert.Equal(VnErrFail, rc);
                Assert.Equal(0L, snap);
                Assert.NotEqual(0, hr);
            }

            long snapAll = 0;
            int countAll = -1, hrAll = 0;
            int rcAll = vn_audio_sessions_open_all(&snapAll, &countAll, &hrAll);
            if (rcAll == VnOk)
            {
                Assert.True(snapAll > 0);
                Assert.Equal(VnOk, vn_audio_sessions_close(snapAll));
            }
            else
            {
                Assert.Equal(VnErrFail, rcAll);
                Assert.Equal(0L, snapAll);
            }
        }

        var idBuf = new char[512];
        for (int i = 0; i < 3; i++)
        {
            int idLen = 0;
            int resolveRc;
            fixed (char* pId = idBuf)
            {
                resolveRc = vn_loopback_resolve_device_id(null, 0, pId, idBuf.Length, &idLen);
            }
            if (resolveRc == VnOk)
            {
                Assert.True(idLen > 0);
                long lbHandle = 0;
                VnLoopbackFormat fmt = default;
                int lbHr = 0;
                int startRc = vn_loopback_start_levels(null, 0, (nint)cbLevels, (nint)cbStopped, i, &lbHandle, &fmt, &lbHr);
                if (startRc == VnOk)
                {
                    Assert.True(lbHandle > 0);
                    Assert.True(fmt.SampleRate > 0);
                    Assert.Equal(VnOk, vn_loopback_stop(lbHandle));
                }
                else
                {
                    Assert.Equal(VnErrFail, startRc);
                    Assert.Equal(0L, lbHandle);
                }
            }
            else
            {
                Assert.Equal(VnErrFail, resolveRc);
            }
        }

        VisualizerDspState dsp = default;
        for (int i = 0; i < 50; i++)
        {
            ResetDspStateShim(ref dsp);
            Assert.Equal(0.35, dsp.AgcPeak);
            Assert.Equal(0.0, dsp.BeatAccent);
        }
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

    [Fact]
    public void DualBackend_AudioDspAndSfxParity_MatchesCpp()
    {
        if (!NativeBackendRouter.IsDualBackendRequested)
        {
            return;
        }

        using var router = new NativeBackendRouter();
        var cppFft = (delegate* unmanaged[Stdcall]<float*, int, SpectrumComplex*, int>)
            router.GetExportPointer(router.CppModule, "vn_visualizer_windowed_fft");
        var rustFft = (delegate* unmanaged[Stdcall]<float*, int, SpectrumComplex*, int>)
            router.GetExportPointer(router.RustModule, "vn_visualizer_windowed_fft");

        var cppRanges = (delegate* unmanaged[Stdcall]<int, int, int, int*, int*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_visualizer_spectrum_update_ranges");
        var rustRanges = (delegate* unmanaged[Stdcall]<int, int, int, int*, int*, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_visualizer_spectrum_update_ranges");

        var cppBands = (delegate* unmanaged[Stdcall]<SpectrumComplex*, int, int*, int*, int, double, double*, double*, int>)
            router.GetExportPointer(router.CppModule, "vn_visualizer_spectrum_compute");
        var rustBands = (delegate* unmanaged[Stdcall]<SpectrumComplex*, int, int*, int*, int, double, double*, double*, int>)
            router.GetExportPointer(router.RustModule, "vn_visualizer_spectrum_compute");

        var cppWave = (delegate* unmanaged[Stdcall]<int, int, byte*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_interaction_sounds_create_wave");
        var rustWave = (delegate* unmanaged[Stdcall]<int, int, byte*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_interaction_sounds_create_wave");

        var cppGlyph = (delegate* unmanaged[Stdcall]<float, byte, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_audio_mixer_select_icon_glyph");

        float[] samples = BuildGoldenFftInput("sine_440", 512);
        var fftC = new SpectrumComplex[512];
        var fftR = new SpectrumComplex[512];
        fixed (float* pS = samples)
        fixed (SpectrumComplex* pC = fftC, pR = fftR)
        {
            NativeBackendRouter.CompareStatus("M07", "vn_visualizer_windowed_fft", cppFft(pS, 512, pC), rustFft(pS, 512, pR));
            NativeBackendRouter.CompareBuffer(
                "M07",
                "vn_visualizer_windowed_fft",
                MemoryMarshal.Cast<SpectrumComplex, float>(fftC),
                MemoryMarshal.Cast<SpectrumComplex, float>(fftR),
                1e-6f);

            var stC = new int[11];
            var enC = new int[11];
            var stR = new int[11];
            var enR = new int[11];
            int lastC = 0, lastR = 0;
            fixed (int* pStC = stC, pEnC = enC, pStR = stR, pEnR = enR)
            {
                NativeBackendRouter.CompareStatus("M07", "vn_visualizer_spectrum_update_ranges",
                    cppRanges(48000, 512, 256, pStC, pEnC, &lastC),
                    rustRanges(48000, 512, 256, pStR, pEnR, &lastR));
                Assert.Equal(lastC, lastR);
                NativeBackendRouter.CompareBuffer("M07", "starts", MemoryMarshal.AsBytes(stC.AsSpan()), MemoryMarshal.AsBytes(stR.AsSpan()));
                NativeBackendRouter.CompareBuffer("M07", "ends", MemoryMarshal.AsBytes(enC.AsSpan()), MemoryMarshal.AsBytes(enR.AsSpan()));

                var scrC = new double[256];
                var scrR = new double[256];
                var engC = new double[11];
                var engR = new double[11];
                double scale = (2.0 / 512.0) * (2.0 / 512.0);
                fixed (double* pScrC = scrC, pScrR = scrR, pEngC = engC, pEngR = engR)
                {
                    NativeBackendRouter.CompareStatus("M07", "vn_visualizer_spectrum_compute",
                        cppBands(pC, 512, pStC, pEnC, lastC, scale, pScrC, pEngC),
                        rustBands(pR, 512, pStR, pEnR, lastR, scale, pScrR, pEngR));
                }

                for (int b = 0; b < 11; b++)
                {
                    Assert.Equal(engC[b], engR[b], 10);
                }
            }
        }

        var waveC = new byte[16384];
        var waveR = new byte[16384];
        for (int cue = 0; cue < 10; cue++)
        {
            int lenC = 0, lenR = 0;
            fixed (byte* pWC = waveC, pWR = waveR)
            {
                NativeBackendRouter.CompareStatus("M07", "vn_interaction_sounds_create_wave",
                    cppWave(cue, 0, pWC, waveC.Length, &lenC),
                    rustWave(cue, 0, pWR, waveR.Length, &lenR));
            }

            Assert.Equal(lenC, lenR);
            NativeBackendRouter.CompareBuffer("M07", $"wave_{cue}", waveC.AsSpan(0, lenC), waveR.AsSpan(0, lenR));
        }

        foreach (float vol in new[] { 0f, 0.1f, 0.5f, 0.9f })
        {
            foreach (byte muted in new byte[] { 0, 1 })
            {
                int cppCode = 0;
                NativeBackendRouter.CompareStatus("M07", "vn_audio_mixer_select_icon_glyph",
                    cppGlyph(vol, muted, &cppCode), VnOk);
                Assert.Equal(char.ConvertFromUtf32(cppCode), M07Native.SelectMixerIconGlyph(vol, muted != 0));
            }
        }
    }
}
