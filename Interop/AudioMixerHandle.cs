using System.Runtime.InteropServices;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M07 coarse audio mixer handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class AudioMixerHandle : VNotchSafeHandle
{
    private AudioMixerHandle()
    {
    }

    internal AudioMixerHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_mixer_create(long session, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_mixer_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_mixer_snapshot_postcard(
        long mixerHandle,
        VnOwnedBytes* outBytes,
        out int outHResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_enumerate_devices_postcard(
        long mixerHandle,
        int flow,
        VnOwnedBytes* outBytes,
        out int outHResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_set_default_endpoint_utf8(
        long mixerHandle,
        byte* deviceIdUtf8,
        uint deviceIdLen,
        M07Native.VnEndpointRolesHr* outRolesHr);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_audio_mixer_command(
        long mixerHandle,
        M07Native.VnAudioMixerCommandPod* cmd,
        M07Native.VnAudioMixerCommandResultPod* outResult);

    internal static int DestroyRaw(long handle) => vn_audio_mixer_destroy(handle);

    internal static AudioMixerHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_audio_mixer_create(session, out long rawHandle),
            nameof(vn_audio_mixer_create));
        return new AudioMixerHandle(checked((nint)rawHandle));
    }

    internal bool TryGetSnapshot(out M07Native.DecodedMixerSnapshot snapshot, out int hresult)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_audio_mixer_snapshot_postcard((long)DangerousGetHandle(), &owned, out hresult);
            if (rc != (int)NativeStatus.Ok)
            {
                snapshot = default;
                return false;
            }

            snapshot = M07Native.DecodeMixerSnapshotPostcard(owned.AsSpan());
            return true;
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

    internal bool TryEnumerateDevices(int flow, out List<AudioDeviceInfo> devices, out int hresult)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_audio_enumerate_devices_postcard((long)DangerousGetHandle(), flow, &owned, out hresult);
            if (rc != (int)NativeStatus.Ok)
            {
                devices = [];
                return false;
            }

            devices = M07Native.DecodeDevicesPostcard(owned.AsSpan());
            return true;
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

    internal bool SetDefaultEndpoint(string deviceId, out M07Native.VnEndpointRolesHr rolesHr)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            (int rc, M07Native.VnEndpointRolesHr hr) = M05Native.WithUtf8(
                deviceId,
                utf8 =>
                {
                    M07Native.VnEndpointRolesHr localHr = default;
                    fixed (byte* pId = utf8)
                    {
                        int status = vn_audio_set_default_endpoint_utf8(rawHandle, pId, (uint)utf8.Length, &localHr);
                        return (status, localHr);
                    }
                });

            rolesHr = hr;
            return rc == (int)NativeStatus.Ok;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal M07Native.VnAudioMixerCommandResultPod ExecuteCommand(in M07Native.VnAudioMixerCommandPod cmd)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            M07Native.VnAudioMixerCommandPod copy = cmd;
            M07Native.VnAudioMixerCommandResultPod result = default;
            NativeResult.RequireSuccess(
                vn_audio_mixer_command((long)DangerousGetHandle(), &copy, &result),
                nameof(vn_audio_mixer_command));
            return result;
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
        vn_audio_mixer_destroy((long)handle) == (int)NativeStatus.Ok;
}
