using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M07 polled WASAPI loopback session in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class LoopbackHandle : VNotchSafeHandle
{
    private LoopbackHandle()
    {
    }

    internal LoopbackHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_loopback_create(
        long session,
        M07Native.VnLoopbackCreateReq* req,
        out long outHandle,
        M07Native.VnLoopbackCreateResp* outResp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_poll_spectrum(
        long handle,
        M07Native.VnAudioLevelsPod* outLevels);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_loopback_destroy(long handle);

    internal static int DestroyRaw(long handle) => vn_loopback_destroy(handle);

    internal static bool TryCreate(
        long session,
        string? deviceId,
        out LoopbackHandle? handle,
        out M07Native.VnLoopbackFormatPod format,
        out int hresult)
    {
        (int rc, long rawHandle, M07Native.VnLoopbackCreateResp resp) = M05Native.WithUtf8(
            deviceId,
            utf8 =>
            {
                M07Native.VnLoopbackCreateResp localResp = default;
                long localHandle = 0;
                int status;
                fixed (byte* pId = utf8)
                {
                    var req = new M07Native.VnLoopbackCreateReq
                    {
                        DeviceIdUtf8 = pId,
                        DeviceIdLen = (uint)utf8.Length,
                    };
                    status = vn_loopback_create(session, &req, out localHandle, &localResp);
                }

                return (status, localHandle, localResp);
            });

        format = resp.Format;
        hresult = resp.HResult;
        if (rc == (int)NativeStatus.Ok && rawHandle > 0)
        {
            handle = new LoopbackHandle(checked((nint)rawHandle));
            return true;
        }

        handle = null;
        return false;
    }

    internal bool TryPollLevels(
        Span<float> outLevels,
        ulong freshAudioTimeoutMs,
        out bool hasFreshAudio,
        out double beatAccent,
        out bool isActive)
    {
        if (outLevels.Length < 5 || !TryPollSpectrum(out M07Native.VnAudioLevelsPod pod))
        {
            hasFreshAudio = false;
            beatAccent = 0;
            isActive = false;
            return false;
        }

        for (int i = 0; i < 5; i++)
        {
            outLevels[i] = pod.Levels[i];
        }

        ulong nowMs = (ulong)Environment.TickCount64;
        hasFreshAudio = pod.HasFreshAudio != 0 &&
            pod.TimestampMs != 0 &&
            (nowMs < pod.TimestampMs || nowMs - pod.TimestampMs <= freshAudioTimeoutMs);
        beatAccent = pod.BeatAccent;
        isActive = pod.IsActive != 0;
        return true;
    }

    internal bool TryPollSpectrum(out M07Native.VnAudioLevelsPod levels)
    {
        levels = default;
        if (IsClosed || IsInvalid)
        {
            return false;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            M07Native.VnAudioLevelsPod local = default;
            int rc = vn_audio_poll_spectrum((long)DangerousGetHandle(), &local);
            if (rc != (int)NativeStatus.Ok)
            {
                return false;
            }

            levels = local;
            return true;
        }
        catch (ObjectDisposedException)
        {
            return false;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() =>
        vn_loopback_destroy((long)handle) == (int)NativeStatus.Ok;
}
