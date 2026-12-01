using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M07 CoreAudio master volume &amp; notification source in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class VolumeSourceSafeHandle : VNotchSafeHandle
{
    private VolumeSourceSafeHandle()
    {
    }

    internal VolumeSourceSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_volume_create(long session, out long outHandle, out int outHResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_volume_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_volume_get_state(
        long handle,
        out float outScalar,
        out byte outMuted,
        out int outHResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_volume_set_state(
        long handle,
        float scalar,
        byte muted,
        out int outHResult);

    internal static int DestroyRaw(long handle) => vn_volume_destroy(handle);

    internal static bool TryCreate(long session, out VolumeSourceSafeHandle? handle, out int hresult)
    {
        int rc = vn_volume_create(session, out long rawHandle, out hresult);
        if (rc == (int)NativeStatus.Ok && rawHandle > 0)
        {
            handle = new VolumeSourceSafeHandle(checked((nint)rawHandle));
            return true;
        }

        handle = null;
        return false;
    }

    internal bool TryGetState(out float scalar, out bool muted, out int hresult)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_volume_get_state((long)DangerousGetHandle(), out scalar, out byte mutedByte, out hresult);
            muted = mutedByte != 0;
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

    internal bool TrySetState(float scalar, bool muted, out int hresult)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_volume_set_state(
                (long)DangerousGetHandle(),
                scalar,
                muted ? (byte)1 : (byte)0,
                out hresult);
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

    protected override bool ReleaseHandle() =>
        vn_volume_destroy((long)handle) == (int)NativeStatus.Ok;
}
