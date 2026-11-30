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

    private static readonly Lazy<AudioMixerHandle> SharedCommandMixer = new(
        static () => AudioMixerHandle.Create(0),
        LazyThreadSafetyMode.ExecutionAndPublication);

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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct VnInteractionGateState
    {
        internal long LastPlayed;
        internal byte HasLast;
        internal fixed long LastCuePlayed[InteractionCueCount];
        internal fixed int LastVariants[InteractionCueCount];
        internal int RapidBurstCount;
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

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_visualizer_compute_hashes(
        ReadOnlySpan<char> sid,
        int sidLen,
        uint* outNoAudioHash,
        uint* outFloorHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_visualizer_step_spring(
        ref double value,
        ref double velocity,
        double target,
        double dt);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_visualizer_bar_frame(
        int state,
        double dt,
        double totalSec,
        byte hasFreshAudio,
        double beatAccent,
        float* levels,
        uint* noAudioHash,
        uint* floorHash,
        ref double currentOpacity,
        double* currentHeights,
        double* smoothed,
        double* sorted,
        double* draw,
        out byte isSettled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_sounds_create_wave(
        int cue,
        int variant,
        Span<byte> outBuf,
        int outCap,
        out int outLen);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_interaction_sounds_classify_action(
        ReadOnlySpan<char> namePtr,
        int nameLen,
        byte isTabItem,
        out int outCue);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_gate_reset(ref VnInteractionGateState state);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_interaction_gate_evaluate(
        ref VnInteractionGateState state,
        int cue,
        long nowMs,
        byte hasOverride,
        uint random,
        out byte allow,
        out int variant,
        out int burstCount);

    internal static int SelectMixerIconGlyph(float volume, bool muted)
    {
        VnAudioMixerCommandResultPod res = SharedCommandMixer.Value.ExecuteCommand(new VnAudioMixerCommandPod
        {
            Op = MixerOpSelectIconGlyph,
            Scalar = volume,
            Muted = muted ? (byte)1 : (byte)0,
        });
        return unchecked((int)res.GlyphCodepoint);
    }

    internal static void ComputeVisualizerHashes(string? sid, Span<uint> noAudioHash, Span<uint> floorHash)
    {
        if (noAudioHash.Length < 5 || floorHash.Length < 5)
        {
            return;
        }

        ReadOnlySpan<char> span = (sid ?? string.Empty).AsSpan();
        fixed (uint* pNoAudio = noAudioHash, pFloor = floorHash)
        {
            _ = vn_visualizer_compute_hashes(span, span.Length, pNoAudio, pFloor);
        }
    }

    internal static void StepVisualizerSpring(ref double value, ref double velocity, double target, double dt) =>
        _ = vn_visualizer_step_spring(ref value, ref velocity, target, dt);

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
        if (levels.Length < 5 || noAudioHash.Length < 5 || floorHash.Length < 5 ||
            currentHeights.Length < 5 || smoothed.Length < 5 || sorted.Length < 5 || draw.Length < 5)
        {
            return true;
        }

        fixed (float* pLevels = levels)
        fixed (uint* pNoAudio = noAudioHash, pFloor = floorHash)
        fixed (double* pHeights = currentHeights, pSmoothed = smoothed, pSorted = sorted, pDraw = draw)
        {
            _ = vn_visualizer_bar_frame(
                state,
                dt,
                totalSec,
                hasFreshAudio ? (byte)1 : (byte)0,
                beatAccent,
                pLevels,
                pNoAudio,
                pFloor,
                ref currentOpacity,
                pHeights,
                pSmoothed,
                pSorted,
                pDraw,
                out byte isSettled);
            return isSettled != 0;
        }
    }

    internal static byte[] CreateInteractionWave(int cue, int variant)
    {
        Span<byte> buf = stackalloc byte[16384];
        if (vn_interaction_sounds_create_wave(cue, variant, buf, buf.Length, out int len) != 0 || len <= 44)
        {
            throw new InvalidOperationException("Failed to synthesize interaction wave.");
        }

        return buf[..len].ToArray();
    }

    internal static int ClassifyInteractionAction(string? name, bool isTabItem)
    {
        ReadOnlySpan<char> span = (name ?? string.Empty).AsSpan();
        _ = vn_interaction_sounds_classify_action(span, span.Length, isTabItem ? (byte)1 : (byte)0, out int cue);
        return cue;
    }

    internal static void ResetInteractionGate(ref VnInteractionGateState state) =>
        _ = vn_interaction_gate_reset(ref state);

    internal static bool EvaluateInteractionGate(
        ref VnInteractionGateState state,
        int cue,
        long nowMs,
        bool hasOverride,
        uint random,
        out int variant,
        out int burstCount)
    {
        int status = vn_interaction_gate_evaluate(
            ref state,
            cue,
            nowMs,
            hasOverride ? (byte)1 : (byte)0,
            random,
            out byte allow,
            out variant,
            out burstCount);
        return status == (int)NativeStatus.Ok && allow != 0;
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
