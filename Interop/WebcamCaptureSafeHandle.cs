using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M13 <c>WebcamCaptureEngine</c> handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class WebcamCaptureSafeHandle : VNotchSafeHandle
{
    private const int Utf8StackThreshold = 256;
    private const uint DefaultMaxEvents = 64;

    internal sealed record WebcamSessionEventDto(
        [property: JsonPropertyName("kind")] string Kind,
        [property: JsonPropertyName("generation")] ulong? Generation = null,
        [property: JsonPropertyName("message")] string? Message = null);

    private WebcamCaptureSafeHandle()
    {
    }

    internal WebcamCaptureSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_create(long session, long* outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_poll_events(
        long handle,
        uint maxEvents,
        VnOwnedBytes* outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_start(
        long handle,
        M13Native.VnWebcamStartRequest* req,
        ulong* outGeneration);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_stop(
        long handle,
        uint stopMode,
        ulong* outGeneration);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_next_generation(
        long handle,
        ulong* outGeneration);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_capture_get_state(
        long handle,
        M13Native.VnWebcamStatePod* outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_acquire_frame(
        long handle,
        M13Native.VnWebcamAcquireRequest* req,
        M13Native.VnWebcamFramePod* outFrame);

    internal static int DestroyRaw(long handle) => vn_webcam_capture_destroy(handle);

    internal static WebcamCaptureSafeHandle Create(long session = 0)
    {
        long rawHandle = 0;
        NativeResult.RequireSuccess(
            vn_webcam_capture_create(session, &rawHandle),
            nameof(vn_webcam_capture_create));
        if (rawHandle <= 0)
        {
            throw new InvalidOperationException("vn_webcam_capture_create returned an invalid handle.");
        }

        return new WebcamCaptureSafeHandle(checked((nint)rawHandle));
    }

    internal ulong Start(
        string? deviceId,
        uint maxPreviewWidth = M13Native.DefaultPreviewMaxWidth,
        uint maxPreviewHeight = M13Native.DefaultPreviewMaxHeight,
        uint targetFps = M13Native.DefaultTargetFps)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        byte[]? rented = null;
        try
        {
            byte* idPtr = null;
            int idLen = 0;
            Span<byte> stackBuf = stackalloc byte[Utf8StackThreshold];
            if (!string.IsNullOrEmpty(deviceId))
            {
                int maxBytes = Encoding.UTF8.GetMaxByteCount(deviceId.Length);
                Span<byte> buf = maxBytes > Utf8StackThreshold
                    ? (rented = ArrayPool<byte>.Shared.Rent(maxBytes))
                    : stackBuf;
                idLen = Encoding.UTF8.GetBytes(deviceId, buf);
                fixed (byte* pId = buf)
                {
                    return StartCore(rawHandle, pId, (uint)idLen, maxPreviewWidth, maxPreviewHeight, targetFps);
                }
            }

            return StartCore(rawHandle, idPtr, (uint)idLen, maxPreviewWidth, maxPreviewHeight, targetFps);
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }

            ReleaseRawHandle(addedRef);
        }
    }

    internal ulong Stop(uint stopMode)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            ulong generation = 0;
            NativeResult.RequireSuccess(
                vn_webcam_capture_stop(rawHandle, stopMode, &generation),
                nameof(vn_webcam_capture_stop));
            return generation;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal ulong NextGeneration()
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            ulong generation = 0;
            NativeResult.RequireSuccess(
                vn_webcam_capture_next_generation(rawHandle, &generation),
                nameof(vn_webcam_capture_next_generation));
            return generation;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal M13Native.VnWebcamStatePod GetState()
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            M13Native.VnWebcamStatePod state = default;
            NativeResult.RequireSuccess(
                vn_webcam_capture_get_state(rawHandle, &state),
                nameof(vn_webcam_capture_get_state));
            return state;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal IReadOnlyList<WebcamSessionEventDto> PollEvents(uint maxEvents = DefaultMaxEvents)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        VnOwnedBytes owned = default;
        try
        {
            NativeResult.RequireSuccess(
                vn_webcam_capture_poll_events(rawHandle, maxEvents, &owned),
                nameof(vn_webcam_capture_poll_events));
            if (owned.Len == 0)
            {
                return Array.Empty<WebcamSessionEventDto>();
            }

            return JsonSerializer.Deserialize<WebcamSessionEventDto[]>(owned.AsSpan())
                ?? Array.Empty<WebcamSessionEventDto>();
        }
        finally
        {
            owned.Free();
            ReleaseRawHandle(addedRef);
        }
    }

    internal M13Native.VnWebcamFramePod AcquireFrame(long presenterHandle)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            var req = new M13Native.VnWebcamAcquireRequest
            {
                PresenterHandle = presenterHandle,
                CpuDst = null,
                CpuDstCap = 0,
                Reserved = 0,
            };
            M13Native.VnWebcamFramePod frame = default;
            NativeResult.RequireSuccess(
                vn_webcam_acquire_frame(rawHandle, &req, &frame),
                nameof(vn_webcam_acquire_frame));
            return frame;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal int TryAcquireCpuFrame(
        Span<byte> cpuDst,
        out M13Native.VnWebcamFramePod frame)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            M13Native.VnWebcamFramePod localFrame = default;
            fixed (byte* pDst = cpuDst)
            {
                var req = new M13Native.VnWebcamAcquireRequest
                {
                    PresenterHandle = 0,
                    CpuDst = pDst,
                    CpuDstCap = (uint)cpuDst.Length,
                    Reserved = 0,
                };
                int status = vn_webcam_acquire_frame(rawHandle, &req, &localFrame);
                frame = localFrame;
                return status;
            }
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    protected override bool ReleaseHandle() =>
        vn_webcam_capture_destroy((long)handle) == (int)NativeStatus.Ok;

    private static ulong StartCore(
        long rawHandle,
        byte* deviceIdUtf8,
        uint deviceIdLen,
        uint maxPreviewWidth,
        uint maxPreviewHeight,
        uint targetFps)
    {
        var req = new M13Native.VnWebcamStartRequest
        {
            DeviceIdUtf8 = deviceIdUtf8,
            DeviceIdLen = deviceIdLen,
            MaxPreviewWidth = maxPreviewWidth,
            MaxPreviewHeight = maxPreviewHeight,
            TargetFps = targetFps,
        };
        ulong generation = 0;
        NativeResult.RequireSuccess(
            vn_webcam_capture_start(rawHandle, &req, &generation),
            nameof(vn_webcam_capture_start));
        return generation;
    }

    private long AcquireRawHandle(out bool addedRef)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        addedRef = false;
        DangerousAddRef(ref addedRef);
        return (long)DangerousGetHandle();
    }

    private void ReleaseRawHandle(bool addedRef)
    {
        if (addedRef)
        {
            DangerousRelease();
        }
    }
}
