using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using VNotch.Models;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native <c>PerfMonitorHost</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class PerfMonitorSafeHandle : VNotchSafeHandle
{
    internal const uint LogKindDiagnostic = 0;
    internal const uint LogKindService = 1;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPerfSampleInputPod
    {
        internal double Fps;
        internal double FrameTimeMs;
        internal double DispatcherLatencyMs;
        internal double NetDownBytesPerSec;
        internal double NetUpBytesPerSec;
        internal long ManagedHeapBytes;
        internal long TotalAllocatedBytes;
        internal int Hz;
        internal int GcGen0;
        internal int GcGen1;
        internal int GcGen2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPerfSampleInputsPod
    {
        internal double Fps;
        internal double FrameTimeMs;
        internal double DispatcherLatencyMs;
        internal double ProcessCpuPercent;
        internal double GlobalCpuPercent;
        internal double GlobalRamPercent;
        internal double AllocBytesPerSec;
        internal double NetDownBytesPerSec;
        internal double NetUpBytesPerSec;
        internal ulong ProcessWorkingSetBytes;
        internal ulong ProcessPrivateBytes;
        internal long ManagedHeapBytes;
        internal long TotalAllocatedBytes;
        internal ulong GlobalRamUsedBytes;
        internal ulong GlobalRamTotalBytes;
        internal ulong GlobalRamAvailBytes;
        internal ulong MonoMs;
        internal long UtcTicks;
        internal int Hz;
        internal int ProcessThreadCount;
        internal int ProcessHandleCount;
        internal int GcGen0;
        internal int GcGen1;
        internal int GcGen2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPerfSnapshotPod
    {
        internal double Fps;
        internal double FrameTimeMs;
        internal double DispatcherLatencyMs;
        internal double ProcessCpuPercent;
        internal double GlobalCpuPercent;
        internal double ProcessGpuPercent;
        internal double GlobalGpuPercent;
        internal double GlobalRamPercent;
        internal double AllocBytesPerSec;
        internal double NetDownBytesPerSec;
        internal double NetUpBytesPerSec;
        internal double MemorySurgeMbPerSec;
        internal ulong DedicatedVramBytes;
        internal ulong ProcessWorkingSetBytes;
        internal ulong ProcessPrivateBytes;
        internal long ManagedHeapBytes;
        internal ulong GlobalRamUsedBytes;
        internal ulong GlobalRamTotalBytes;
        internal ulong GlobalRamAvailBytes;
        internal int RefreshRateHz;
        internal int ProcessThreadCount;
        internal int ProcessHandleCount;
        internal int GcGen0Count;
        internal int GcGen1Count;
        internal int GcGen2Count;
        internal int HealthLevel;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPerfLogPushRequest
    {
        internal nint CatUtf8;
        internal nint MsgUtf8;
        internal uint Severity;
        internal uint CatLen;
        internal uint MsgLen;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPerformancePresetStateV2
    {
        internal byte AutoAnimationFps;
        internal byte Pad0;
        internal byte Pad1;
        internal byte Pad2;
        internal int AnimationFps;
        internal byte EnableBlurEffects;
        internal byte EnableSubjectBlur;
        internal byte EnableSmartCrop;
        internal byte ShowMediaArtBackground;
        internal byte EnableShadow;
        internal byte IsLiquidGlass;
        internal byte UseGpuRefraction;
        internal byte UseUltimateGpu;
        internal int GlassTargetFps;
        internal int GpuPreference;
        internal int ProcessPriority;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPresetSelectionRequest
    {
        internal nint Current;
        internal int PreferredSelection;
        internal uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPresetSelectionOut
    {
        internal int ActiveItem;
        internal byte ShouldBackup;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    private PerfMonitorSafeHandle()
    {
    }

    internal PerfMonitorSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_create(long session, out long outPerf);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_destroy(long perf);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_set_gpu_sampling(long perf, byte enable);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_monitor_sample_snapshot(
        long perf,
        VnPerfSampleInputPod* input,
        VnPerfSnapshotPod* outSnapshot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_monitor_sample_snapshot_with_inputs(
        long perf,
        VnPerfSampleInputsPod* req,
        VnPerfSnapshotPod* outSnap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_get_logs(
        long perf,
        uint logKind,
        out VnOwnedBytes outPostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_clear_logs(long perf, uint logKind);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_set_verbose_capture(long perf, byte enable);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_monitor_push_runtime_log(
        long perf,
        VnPerfLogPushRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_monitor_push_direct_log(
        long perf,
        uint logKind,
        VnPerfLogPushRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_monitor_get_gpu_usage(
        long perf,
        out double outProcessPercent,
        out double outGlobalPercent);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_gpu_monitor_find_best_adapter_utf8(
        out VnOwnedBytes outNameUtf8,
        out ulong outDedicatedVram);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_preset_apply_v2(
        int presetId,
        VnPerformancePresetStateV2* current,
        VnPerformancePresetStateV2* outNext);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_preset_match_v2(
        VnPerformancePresetStateV2* state,
        out int outPresetId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_perf_preset_decide_selection_v2(
        VnPresetSelectionRequest* req,
        VnPresetSelectionOut* outResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_preset_recommend_hardware_tier(out int outPresetId);

    internal static PerfMonitorSafeHandle Create()
    {
        NativeResult.RequireSuccess(vn_perf_monitor_create(0, out long rawHandle), nameof(vn_perf_monitor_create));
        return new PerfMonitorSafeHandle(checked((nint)rawHandle));
    }

    internal static int DestroyRaw(long handle) => vn_perf_monitor_destroy(handle);

    internal void SetGpuSampling(bool enable)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_perf_monitor_set_gpu_sampling((long)DangerousGetHandle(), enable ? (byte)1 : (byte)0),
                nameof(vn_perf_monitor_set_gpu_sampling));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe VnPerfSnapshotPod SampleSnapshot(in VnPerfSampleInputPod input)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnPerfSampleInputPod copy = input;
            VnPerfSnapshotPod snapshot = default;
            NativeResult.RequireSuccess(
                vn_perf_monitor_sample_snapshot((long)DangerousGetHandle(), &copy, &snapshot),
                nameof(vn_perf_monitor_sample_snapshot));
            return snapshot;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe VnPerfSnapshotPod SampleSnapshotWithInputs(in VnPerfSampleInputsPod inputs)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnPerfSampleInputsPod copy = inputs;
            VnPerfSnapshotPod snapshot = default;
            NativeResult.RequireSuccess(
                vn_perf_monitor_sample_snapshot_with_inputs((long)DangerousGetHandle(), &copy, &snapshot),
                nameof(vn_perf_monitor_sample_snapshot_with_inputs));
            return snapshot;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal IReadOnlyList<DiagnosticLogEntry> GetLogs(uint logKind)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_perf_monitor_get_logs((long)DangerousGetHandle(), logKind, out owned),
                nameof(vn_perf_monitor_get_logs));
            return DecodeLogsPostcard(owned.AsSpan());
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void ClearLogs(uint logKind)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_perf_monitor_clear_logs((long)DangerousGetHandle(), logKind),
                nameof(vn_perf_monitor_clear_logs));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void SetVerboseCapture(bool enable)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_perf_monitor_set_verbose_capture((long)DangerousGetHandle(), enable ? (byte)1 : (byte)0),
                nameof(vn_perf_monitor_set_verbose_capture));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void PushRuntimeLog(PerformanceHealthLevel severity, string category, string message) =>
        PushLogCore(directLogKind: null, severity, category, message);

    internal void PushDirectLog(uint logKind, PerformanceHealthLevel severity, string category, string message) =>
        PushLogCore(directLogKind: logKind, severity, category, message);

    private unsafe void PushLogCore(uint? directLogKind, PerformanceHealthLevel severity, string category, string message)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] catUtf8 = string.IsNullOrEmpty(category) ? [] : Encoding.UTF8.GetBytes(category);
        byte[] msgUtf8 = string.IsNullOrEmpty(message) ? [] : Encoding.UTF8.GetBytes(message);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pCat = catUtf8)
            fixed (byte* pMsg = msgUtf8)
            {
                var req = new VnPerfLogPushRequest
                {
                    CatUtf8 = catUtf8.Length == 0 ? 0 : (nint)pCat,
                    MsgUtf8 = msgUtf8.Length == 0 ? 0 : (nint)pMsg,
                    Severity = (uint)severity,
                    CatLen = (uint)catUtf8.Length,
                    MsgLen = (uint)msgUtf8.Length,
                    Pad0 = 0
                };
                long handleVal = (long)DangerousGetHandle();
                if (directLogKind is { } kind)
                {
                    NativeResult.RequireSuccess(
                        vn_perf_monitor_push_direct_log(handleVal, kind, &req),
                        nameof(vn_perf_monitor_push_direct_log));
                }
                else
                {
                    NativeResult.RequireSuccess(
                        vn_perf_monitor_push_runtime_log(handleVal, &req),
                        nameof(vn_perf_monitor_push_runtime_log));
                }
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal (double ProcessPercent, double GlobalPercent) GetGpuUsage()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_perf_monitor_get_gpu_usage((long)DangerousGetHandle(), out double proc, out double glob),
                nameof(vn_perf_monitor_get_gpu_usage));
            return (proc, glob);
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal static (string Name, ulong DedicatedVramBytes) FindBestGpuAdapter()
    {
        VnOwnedBytes nameBytes = default;
        try
        {
            int rc = vn_gpu_monitor_find_best_adapter_utf8(out nameBytes, out ulong dedicatedVram);
            if (rc != (int)NativeStatus.Ok)
            {
                return (string.Empty, 0);
            }

            string name = nameBytes.Len > 0 ? Encoding.UTF8.GetString(nameBytes.AsSpan()) : string.Empty;
            return (name, dedicatedVram);
        }
        finally
        {
            nameBytes.Free();
        }
    }

    internal static unsafe int ApplyPresetV2(int presetId, in VnPerformancePresetStateV2 current, out VnPerformancePresetStateV2 next)
    {
        VnPerformancePresetStateV2 cur = current;
        VnPerformancePresetStateV2 dst = default;
        int rc = vn_perf_preset_apply_v2(presetId, &cur, &dst);
        next = dst;
        return rc;
    }

    internal static unsafe int MatchPresetV2(in VnPerformancePresetStateV2 state, out int presetId)
    {
        VnPerformancePresetStateV2 copy = state;
        return vn_perf_preset_match_v2(&copy, out presetId);
    }

    internal static unsafe int DecideSelectionV2(
        in VnPerformancePresetStateV2 current,
        uint flags,
        int preferredSelection,
        out int activeItem,
        out bool shouldBackup)
    {
        VnPerformancePresetStateV2 cur = current;
        var req = new VnPresetSelectionRequest
        {
            Current = (nint)(&cur),
            PreferredSelection = preferredSelection,
            Flags = flags
        };
        VnPresetSelectionOut output = default;
        int rc = vn_perf_preset_decide_selection_v2(&req, &output);
        activeItem = output.ActiveItem;
        shouldBackup = output.ShouldBackup != 0;
        return rc;
    }

    internal static int RecommendHardwareTier(out int presetId) =>
        vn_perf_preset_recommend_hardware_tier(out presetId);

    protected override bool ReleaseHandle() =>
        vn_perf_monitor_destroy((long)handle) == (int)NativeStatus.Ok;

    private static IReadOnlyList<DiagnosticLogEntry> DecodeLogsPostcard(ReadOnlySpan<byte> data)
    {
        if (data.IsEmpty)
        {
            return Array.Empty<DiagnosticLogEntry>();
        }

        int pos = 0;
        ulong rawCount = ReadVarint(data, ref pos);
        if (rawCount > (ulong)(data.Length - pos))
        {
            throw new InvalidDataException($"Postcard log count {rawCount} exceeds remaining bytes.");
        }

        int count = (int)rawCount;
        var entries = new DiagnosticLogEntry[count];
        for (int i = 0; i < count; i++)
        {
            long utcTicks = ReadZigZagVarint(data, ref pos);
            ulong rawSeverity = ReadVarint(data, ref pos);
            var severity = rawSeverity <= (ulong)PerformanceHealthLevel.Critical
                ? (PerformanceHealthLevel)(int)rawSeverity
                : PerformanceHealthLevel.Nominal;
            string category = ReadString(data, ref pos);
            string message = ReadString(data, ref pos);
            DateTime timestamp = utcTicks > 0 && utcTicks <= DateTime.MaxValue.Ticks
                ? new DateTime(utcTicks, DateTimeKind.Utc).ToLocalTime()
                : DateTime.Now;
            entries[i] = new DiagnosticLogEntry(timestamp, severity, category, message);
        }

        if (pos != data.Length)
        {
            throw new InvalidDataException($"Trailing {data.Length - pos} bytes in postcard log payload.");
        }

        return entries;
    }

    private static long ReadZigZagVarint(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong raw = ReadVarint(data, ref pos);
        return (long)(raw >> 1) ^ -(long)(raw & 1);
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
