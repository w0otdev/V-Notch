using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M05 <c>CountdownHandle</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class CountdownHandle : VNotchSafeHandle
{
    private CountdownHandle()
    {
    }

    internal CountdownHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_countdown_create(long session, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_countdown_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_countdown_command(
        long handle,
        uint op,
        long arg,
        M05Native.VnCountdownSnapshotPod* outSnapshot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_calendar_set_day_tick_enabled(long countdownHandle, byte enabled);

    internal static int DestroyRaw(long handle) => vn_countdown_destroy(handle);

    internal static CountdownHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_countdown_create(session, out long rawHandle),
            nameof(vn_countdown_create));
        return new CountdownHandle(checked((nint)rawHandle));
    }

    internal M05Native.VnCountdownSnapshotPod Command(uint op, long arg = 0)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            M05Native.VnCountdownSnapshotPod snap = default;
            NativeResult.RequireSuccess(
                vn_countdown_command((long)DangerousGetHandle(), op, arg, &snap),
                nameof(vn_countdown_command));
            return snap;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void SetCalendarDayTickEnabled(bool enabled)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_calendar_set_day_tick_enabled((long)DangerousGetHandle(), enabled ? (byte)1 : (byte)0),
                nameof(vn_calendar_set_day_tick_enabled));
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
        vn_countdown_destroy((long)handle) == (int)NativeStatus.Ok;
}
