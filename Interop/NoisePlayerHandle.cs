using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M07 procedural white-noise player session in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class NoisePlayerHandle : VNotchSafeHandle
{
    private NoisePlayerHandle()
    {
    }

    internal NoisePlayerHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_noise_create(
        long session,
        byte* prefsDirUtf8,
        uint prefsDirLen,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_noise_handle_command(
        long handle,
        M07Native.VnNoiseCommandPod* cmd,
        M07Native.VnNoiseStatePod* outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_noise_destroy(long handle);

    internal static int DestroyRaw(long handle) => vn_noise_destroy(handle);

    internal static NoisePlayerHandle Create(long session = 0, string? prefsDir = null)
    {
        long rawHandle = M05Native.WithUtf8(
            prefsDir,
            utf8 =>
            {
                fixed (byte* pDir = utf8)
                {
                    NativeResult.RequireSuccess(
                        vn_noise_create(session, pDir, (uint)utf8.Length, out long h),
                        nameof(vn_noise_create));
                    return h;
                }
            });
        return new NoisePlayerHandle(checked((nint)rawHandle));
    }

    internal M07Native.VnNoiseStatePod SendCommand(
        uint op,
        int kind = 0,
        float value = 0f,
        bool flag = false)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            var cmd = new M07Native.VnNoiseCommandPod
            {
                Op = op,
                Kind = kind,
                ValueF32 = value,
                Flag = flag ? (byte)1 : (byte)0,
            };
            M07Native.VnNoiseStatePod state = default;
            NativeResult.RequireSuccess(
                vn_noise_handle_command((long)DangerousGetHandle(), &cmd, &state),
                nameof(vn_noise_handle_command));
            return state;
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
        vn_noise_destroy((long)handle) == (int)NativeStatus.Ok;
}
