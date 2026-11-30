using System.Buffers.Binary;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using VNotch.Services;
using VNotch.ViewModels;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 POD structs, Postcard decoders, and M07 helper wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M07Native
{
    internal const int FlowRender = 0;
    internal const int FlowCapture = 1;
    internal const int EFail = unchecked((int)0x80004005);

    internal const uint MixerOpSetSessionVolume = 0;
    internal const uint MixerOpToggleSessionMute = 1;
    internal const uint MixerOpInvalidateSessions = 2;
    internal const uint MixerOpGetCaptureVolume = 3;
    internal const uint MixerOpSetCaptureVolume = 4;
    internal const uint MixerOpInvalidateCapture = 5;
    internal const uint MixerOpSelectIconGlyph = 6;

    internal const uint NoiseOpPlay = 0;
    internal const uint NoiseOpToggle = 1;
    internal const uint NoiseOpPause = 2;
    internal const uint NoiseOpSetVolume = 3;
    internal const uint NoiseOpSetMuted = 4;
    internal const uint NoiseOpSetSyncWithTimer = 5;
    internal const uint NoiseOpOnTimerCompleted = 6;
    internal const uint NoiseOpGetState = 7;

    private const int InteractionCueCount = 10;
    private const int VisualizerBarCount = 5;
    private const int MinWaveHeaderBytes = 44;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAudioLevelsPod
    {
        internal fixed float Levels[5];
        internal float BeatAccent;
        internal ulong TimestampMs;
        internal byte IsActive;
        internal byte HasFreshAudio;
        internal fixed byte Reserved[6];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLoopbackFormatPod
    {
        internal int SampleRate;
        internal int Channels;
        internal int BitsPerSample;
        internal byte IsFloat;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLoopbackCreateReq
    {
        internal byte* DeviceIdUtf8;
        internal uint DeviceIdLen;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLoopbackCreateResp
    {
        internal VnLoopbackFormatPod Format;
        internal int HResult;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSfxInteractionPlayReq
    {
        internal int Cue;
        internal float Volume;
        internal long NowMs;
        internal uint Random;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnEndpointRolesHr
    {
        internal int ConsoleHr;
        internal int MultimediaHr;
        internal int CommunicationsHr;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAudioMixerCommandPod
    {
        internal uint Op;
        internal uint ProcessId;
        internal float Scalar;
        internal byte Muted;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAudioMixerCommandResultPod
    {
        internal float Scalar;
        internal int HResult;
        internal uint GlyphCodepoint;
        internal byte Muted;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNoiseCommandPod
    {
        internal uint Op;
        internal int Kind;
        internal float ValueF32;
        internal byte Flag;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNoiseStatePod
    {
        internal int PlayingKind;
        internal int FailedKind;
        internal float Volume;
        internal byte Muted;
        internal byte SyncWithTimer;
        internal fixed byte Reserved[2];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnInteractionGateStateV2
    {
        internal long LastPlayed;
        internal fixed long LastCuePlayed[InteractionCueCount];
        internal fixed int LastVariants[InteractionCueCount];
        internal int RapidBurstCount;
        internal byte HasLast;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnInteractionGateEvalReq
    {
        internal long NowMs;
        internal int Cue;
        internal uint Random;
        internal byte HasOverride;
        internal fixed byte Reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnInteractionGateEvalResult
    {
        internal int Variant;
        internal int BurstCount;
        internal byte Allow;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCreateWaveReq
    {
        internal int Cue;
        internal int Variant;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVisualizerHashesPod
    {
        internal fixed uint NoAudioHash[VisualizerBarCount];
        internal fixed uint FloorHash[VisualizerBarCount];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVisualizerSpringReq
    {
        internal double Value;
        internal double Velocity;
        internal double Target;
        internal double Dt;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVisualizerSpringState
    {
        internal double Value;
        internal double Velocity;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVisualizerBarFrameReq
    {
        internal double Dt;
        internal double TotalSec;
        internal double BeatAccent;
        internal fixed uint NoAudioHash[VisualizerBarCount];
        internal fixed uint FloorHash[VisualizerBarCount];
        internal int State;
        internal uint LevelsLen;
        internal byte HasFreshAudio;
        internal fixed byte Reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVisualizerBarsPod
    {
        internal fixed double CurrentHeights[VisualizerBarCount];
        internal fixed double SmoothedHeights[VisualizerBarCount];
        internal fixed double SortedHeights[VisualizerBarCount];
        internal fixed double DrawHeights[VisualizerBarCount];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVisualizerFrameMetaPod
    {
        internal double CurrentOpacity;
        internal byte IsSettled;
        internal fixed byte Reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMixerIconGlyphReq
    {
        internal float Scalar;
        internal byte Muted;
        internal fixed byte Reserved[3];
    }

    internal readonly record struct DecodedSessionEntry(
        AudioSessionInfo Session,
        string? ExePath,
        string RawIdentifier);

    internal readonly record struct DecodedMixerSnapshot(
        List<AudioDeviceInfo> Output,
        List<AudioDeviceInfo> Input,
        List<DecodedSessionEntry> Sessions,
        float Master,
        float Capture);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_select_mixer_icon_glyph_v2(
        VnMixerIconGlyphReq* req,
        uint* outCodepoint);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_visualizer_compute_hashes_v2(
        byte* sidUtf8,
        uint sidLen,
        VnVisualizerHashesPod* outHashes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_visualizer_step_spring_v2(
        VnVisualizerSpringReq* req,
        VnVisualizerSpringState* outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_visualizer_bar_frame_v2(
        VnVisualizerBarFrameReq* req,
        float* levels,
        VnVisualizerBarsPod* outBars,
        VnVisualizerFrameMetaPod* outMeta);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_sounds_create_wave_v2(
        VnCreateWaveReq* req,
        VnOwnedBytes* outBytes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_sounds_classify_action_v2(
        byte* actionUtf8,
        uint actionLen,
        byte isTabItem,
        int* outKind);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_gate_reset_v2(VnInteractionGateStateV2* state);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_gate_evaluate_v2(
        VnInteractionGateStateV2* state,
        VnInteractionGateEvalReq* req,
        VnInteractionGateEvalResult* outResult);

    internal static string SelectMixerIconGlyph(float volume, bool muted)
    {
        var req = new VnMixerIconGlyphReq
        {
            Scalar = volume,
            Muted = muted ? (byte)1 : (byte)0,
        };
        uint codepoint = 0;
        NativeResult.RequireSuccess(
            vn_audio_select_mixer_icon_glyph_v2(&req, &codepoint),
            nameof(vn_audio_select_mixer_icon_glyph_v2));
        return char.ConvertFromUtf32(checked((int)codepoint));
    }

    internal static void ComputeVisualizerHashes(string? sid, Span<uint> noAudioHash, Span<uint> floorHash)
    {
        if (noAudioHash.Length < VisualizerBarCount || floorHash.Length < VisualizerBarCount)
        {
            return;
        }

        VnVisualizerHashesPod hashes = M05Native.WithUtf8(sid, static utf8 =>
        {
            VnVisualizerHashesPod local = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_visualizer_compute_hashes_v2(p, (uint)utf8.Length, &local),
                    nameof(vn_visualizer_compute_hashes_v2));
            }

            return local;
        });

        for (int i = 0; i < VisualizerBarCount; i++)
        {
            noAudioHash[i] = hashes.NoAudioHash[i];
            floorHash[i] = hashes.FloorHash[i];
        }
    }

    internal static void StepVisualizerSpring(ref double value, ref double velocity, double target, double dt)
    {
        var req = new VnVisualizerSpringReq
        {
            Value = value,
            Velocity = velocity,
            Target = target,
            Dt = dt,
        };
        VnVisualizerSpringState state = default;
        if (vn_visualizer_step_spring_v2(&req, &state) == (int)NativeStatus.Ok)
        {
            value = state.Value;
            velocity = state.Velocity;
        }
    }

    internal static bool StepVisualizerBarFrame(
        int state,
        double dt,
        double totalSec,
        bool hasFreshAudio,
        double beatAccent,
        ReadOnlySpan<float> levels,
        ReadOnlySpan<uint> noAudioHash,
        ReadOnlySpan<uint> floorHash,
        ref double currentOpacity,
        Span<double> currentHeights,
        Span<double> smoothed,
        Span<double> sorted,
        Span<double> draw)
    {
        if (levels.Length < VisualizerBarCount ||
            noAudioHash.Length < VisualizerBarCount ||
            floorHash.Length < VisualizerBarCount ||
            currentHeights.Length < VisualizerBarCount ||
            smoothed.Length < VisualizerBarCount ||
            sorted.Length < VisualizerBarCount ||
            draw.Length < VisualizerBarCount)
        {
            return true;
        }

        var req = new VnVisualizerBarFrameReq
        {
            Dt = dt,
            TotalSec = totalSec,
            BeatAccent = beatAccent,
            State = state,
            LevelsLen = VisualizerBarCount,
            HasFreshAudio = hasFreshAudio ? (byte)1 : (byte)0,
        };
        var bars = default(VnVisualizerBarsPod);
        for (int i = 0; i < VisualizerBarCount; i++)
        {
            req.NoAudioHash[i] = noAudioHash[i];
            req.FloorHash[i] = floorHash[i];
            bars.CurrentHeights[i] = currentHeights[i];
            bars.SmoothedHeights[i] = smoothed[i];
            bars.SortedHeights[i] = sorted[i];
            bars.DrawHeights[i] = draw[i];
        }

        var meta = new VnVisualizerFrameMetaPod { CurrentOpacity = currentOpacity };
        fixed (float* pLevels = levels)
        {
            if (vn_visualizer_bar_frame_v2(&req, pLevels, &bars, &meta) != (int)NativeStatus.Ok)
            {
                return true;
            }
        }

        currentOpacity = meta.CurrentOpacity;
        for (int i = 0; i < VisualizerBarCount; i++)
        {
            currentHeights[i] = bars.CurrentHeights[i];
            smoothed[i] = bars.SmoothedHeights[i];
            sorted[i] = bars.SortedHeights[i];
            draw[i] = bars.DrawHeights[i];
        }

        return meta.IsSettled != 0;
    }

    internal static byte[] CreateInteractionWave(int cue, int variant)
    {
        var req = new VnCreateWaveReq { Cue = cue, Variant = variant };
        VnOwnedBytes owned = default;
        try
        {
            NativeResult.RequireSuccess(
                vn_interaction_sounds_create_wave_v2(&req, &owned),
                nameof(vn_interaction_sounds_create_wave_v2));
            ReadOnlySpan<byte> bytes = owned.AsSpan();
            if (bytes.Length <= MinWaveHeaderBytes)
            {
                throw new InvalidOperationException("Failed to synthesize interaction wave.");
            }

            return bytes.ToArray();
        }
        finally
        {
            owned.Free();
        }
    }

    internal static int ClassifyInteractionAction(string? name, bool isTabItem) =>
        M05Native.WithUtf8(name, utf8 =>
        {
            int kind = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_interaction_sounds_classify_action_v2(p, (uint)utf8.Length, isTabItem ? (byte)1 : (byte)0, &kind),
                    nameof(vn_interaction_sounds_classify_action_v2));
            }

            return kind;
        });

    internal static void ResetInteractionGate(ref VnInteractionGateStateV2 state)
    {
        fixed (VnInteractionGateStateV2* pState = &state)
        {
            NativeResult.RequireSuccess(
                vn_interaction_gate_reset_v2(pState),
                nameof(vn_interaction_gate_reset_v2));
        }
    }

    internal static bool EvaluateInteractionGate(
        ref VnInteractionGateStateV2 state,
        int cue,
        long nowMs,
        bool hasOverride,
        uint random,
        out int variant,
        out int burstCount)
    {
        var req = new VnInteractionGateEvalReq
        {
            NowMs = nowMs,
            Cue = cue,
            Random = random,
            HasOverride = hasOverride ? (byte)1 : (byte)0,
        };
        VnInteractionGateEvalResult result = default;
        int status;
        fixed (VnInteractionGateStateV2* pState = &state)
        {
            status = vn_interaction_gate_evaluate_v2(pState, &req, &result);
        }

        variant = result.Variant;
        burstCount = result.BurstCount;
        return status == (int)NativeStatus.Ok && result.Allow != 0;
    }

    internal static List<AudioDeviceInfo> DecodeDevicesPostcard(ReadOnlySpan<byte> data)
    {
        int pos = 0;
        List<AudioDeviceInfo> devices = ReadDeviceList(data, ref pos);
        if (pos != data.Length)
        {
            throw new InvalidDataException($"Trailing {data.Length - pos} bytes in postcard device list.");
        }

        return devices;
    }

    internal static DecodedMixerSnapshot DecodeMixerSnapshotPostcard(ReadOnlySpan<byte> data)
    {
        int pos = 0;
        List<AudioDeviceInfo> output = ReadDeviceList(data, ref pos);
        List<AudioDeviceInfo> input = ReadDeviceList(data, ref pos);
        List<DecodedSessionEntry> sessions = ReadSessionList(data, ref pos);
        float master = ReadF32(data, ref pos);
        float capture = ReadF32(data, ref pos);
        if (pos != data.Length)
        {
            throw new InvalidDataException($"Trailing {data.Length - pos} bytes in postcard audio mixer snapshot.");
        }

        return new DecodedMixerSnapshot(output, input, sessions, master, capture);
    }

    private static List<AudioDeviceInfo> ReadDeviceList(ReadOnlySpan<byte> data, ref int pos)
    {
        int count = ReadBoundedCount(data, ref pos);
        var list = new List<AudioDeviceInfo>(count);
        for (int i = 0; i < count; i++)
        {
            string id = ReadString(data, ref pos);
            string friendlyName = ReadString(data, ref pos);
            bool isDefault = ReadBool(data, ref pos);
            list.Add(new AudioDeviceInfo
            {
                Id = id,
                FriendlyName = friendlyName,
                IsDefault = isDefault,
            });
        }

        return list;
    }

    private static List<DecodedSessionEntry> ReadSessionList(ReadOnlySpan<byte> data, ref int pos)
    {
        int count = ReadBoundedCount(data, ref pos);
        var list = new List<DecodedSessionEntry>(count);
        for (int i = 0; i < count; i++)
        {
            ulong rawPid = ReadVarint(data, ref pos);
            uint pid = rawPid <= uint.MaxValue
                ? (uint)rawPid
                : throw new InvalidDataException($"Postcard session PID {rawPid} exceeds u32.");
            string displayName = ReadString(data, ref pos);
            string? exePath = ReadOptionString(data, ref pos);
            string rawId = ReadString(data, ref pos);
            float volume = ReadF32(data, ref pos);
            bool isMuted = ReadBool(data, ref pos);
            bool isSystem = ReadBool(data, ref pos);
            var session = new AudioSessionInfo
            {
                ProcessId = pid,
                DisplayName = displayName,
                Volume = volume,
                IsMuted = isMuted,
                IsSystemSounds = isSystem,
            };
            list.Add(new DecodedSessionEntry(session, exePath, rawId));
        }

        return list;
    }

    private static int ReadBoundedCount(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong raw = ReadVarint(data, ref pos);
        if (raw > (ulong)(data.Length - pos))
        {
            throw new InvalidDataException($"Postcard list count {raw} exceeds remaining bytes.");
        }

        return (int)raw;
    }

    private static ulong ReadVarint(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong value = 0;
        int shift = 0;
        while (pos < data.Length)
        {
            byte b = data[pos++];
            if (shift == 63 && b > 1)
            {
                throw new InvalidDataException("Malformed postcard varint overflow.");
            }

            value |= (ulong)(b & 0x7F) << shift;
            if ((b & 0x80) == 0)
            {
                return value;
            }

            shift += 7;
        }

        throw new InvalidDataException("Truncated postcard varint.");
    }

    private static bool ReadBool(ReadOnlySpan<byte> data, ref int pos)
    {
        if (pos >= data.Length)
        {
            throw new InvalidDataException("Truncated postcard bool.");
        }

        return data[pos++] != 0;
    }

    private static float ReadF32(ReadOnlySpan<byte> data, ref int pos)
    {
        if (pos + sizeof(float) > data.Length)
        {
            throw new InvalidDataException("Truncated postcard f32.");
        }

        float value = BinaryPrimitives.ReadSingleLittleEndian(data.Slice(pos, sizeof(float)));
        pos += sizeof(float);
        return value;
    }

    private static string? ReadOptionString(ReadOnlySpan<byte> data, ref int pos)
    {
        if (pos >= data.Length)
        {
            throw new InvalidDataException("Truncated postcard Option tag.");
        }

        byte tag = data[pos++];
        return tag switch
        {
            0 => null,
            1 => ReadString(data, ref pos),
            _ => throw new InvalidDataException($"Invalid postcard Option tag {tag}."),
        };
    }

    private static string ReadString(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong rawLen = ReadVarint(data, ref pos);
        if (rawLen > (ulong)(data.Length - pos))
        {
            throw new InvalidDataException($"Postcard string length {rawLen} exceeds remaining bytes.");
        }

        int len = (int)rawLen;
        string text = len == 0 ? string.Empty : Encoding.UTF8.GetString(data.Slice(pos, len));
        pos += len;
        return text;
    }
}
