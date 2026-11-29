using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M05 <c>PrivacyMonitorHandle</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class PrivacyMonitorHandle : VNotchSafeHandle
{
    private PrivacyMonitorHandle()
    {
    }

    internal PrivacyMonitorHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_privacy_create(long session, uint activePollMs, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_privacy_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_privacy_set_enabled(long handle, byte enabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_privacy_snapshot_state(long handle, VnOwnedBytes* outJson);

    internal static int DestroyRaw(long handle) => vn_privacy_destroy(handle);

    internal static PrivacyMonitorHandle Create(long session = 0, uint activePollMs = 1000)
    {
        NativeResult.RequireSuccess(
            vn_privacy_create(session, activePollMs, out long rawHandle),
            nameof(vn_privacy_create));
        return new PrivacyMonitorHandle(checked((nint)rawHandle));
    }

    internal void SetEnabled(bool enabled)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_privacy_set_enabled((long)DangerousGetHandle(), enabled ? (byte)1 : (byte)0),
                nameof(vn_privacy_set_enabled));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string SnapshotStateJson()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            NativeResult.RequireSuccess(
                vn_privacy_snapshot_state((long)DangerousGetHandle(), &owned),
                nameof(vn_privacy_snapshot_state));
            return M05Native.CopyOwnedUtf8AndFree(ref owned);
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
        vn_privacy_destroy((long)handle) == (int)NativeStatus.Ok;
}
