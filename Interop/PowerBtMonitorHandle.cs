using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M05 <c>PowerBtMonitorHandle</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class PowerBtMonitorHandle : VNotchSafeHandle
{
    private PowerBtMonitorHandle()
    {
    }

    internal PowerBtMonitorHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_create(long session, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_query_battery(
        long handle,
        M05Native.VnBtBatteryQueryRequest* req,
        M05Native.VnBatterySnapshotPod* outBattery,
        VnOwnedBytes* outDeviceNameUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_refresh_devices(long handle, byte forceRefresh);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_snapshot_devices(long handle, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_wireless_snapshot_devices(long handle, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_notification_command(
        long handle,
        M05Native.VnBtNotifyCommandRequest* req,
        out byte outShown);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_bt_watcher_command(
        long handle,
        M05Native.VnBtWatcherCommandRequest* req,
        out long outValue);

    internal static int DestroyRaw(long handle) => vn_power_bt_destroy(handle);

    internal static PowerBtMonitorHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_power_bt_create(session, out long rawHandle),
            nameof(vn_power_bt_create));
        return new PowerBtMonitorHandle(checked((nint)rawHandle));
    }

    internal M05Native.VnBatterySnapshotPod QueryBattery(string? deviceId, out string deviceName)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            (M05Native.VnBatterySnapshotPod pod, string name) = M05Native.WithUtf8(
                deviceId,
                utf8 =>
                {
                    M05Native.VnBatterySnapshotPod snap = default;
                    VnOwnedBytes ownedName = default;
                    fixed (byte* pId = utf8)
                    {
                        var req = new M05Native.VnBtBatteryQueryRequest
                        {
                            DeviceIdUtf8 = (nint)pId,
                            IdLen = (uint)utf8.Length,
                        };
                        NativeResult.RequireSuccess(
                            vn_power_bt_query_battery(rawHandle, &req, &snap, &ownedName),
                            nameof(vn_power_bt_query_battery));
                    }

                    return (snap, M05Native.CopyOwnedUtf8AndFree(ref ownedName));
                });

            deviceName = name;
            return pod;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal bool TryRefreshDevices(bool forceRefresh, out int status)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            status = vn_power_bt_refresh_devices((long)DangerousGetHandle(), forceRefresh ? (byte)1 : (byte)0);
            return status == (int)NativeStatus.Ok;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string SnapshotDevicesJson(bool includeWirelessReceivers = false)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            long rawHandle = (long)DangerousGetHandle();
            if (includeWirelessReceivers)
                NativeResult.RequireSuccess(vn_power_wireless_snapshot_devices(rawHandle, &owned), nameof(vn_power_wireless_snapshot_devices));
            else
                NativeResult.RequireSuccess(vn_power_bt_snapshot_devices(rawHandle, &owned), nameof(vn_power_bt_snapshot_devices));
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

    internal bool NotificationCommand(uint op, uint flags, uint autoDismissMs, string? deviceJson = null)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            return M05Native.WithUtf8(
                deviceJson,
                utf8 =>
                {
                    byte shown = 0;
                    fixed (byte* pJson = utf8)
                    {
                        var req = new M05Native.VnBtNotifyCommandRequest
                        {
                            DeviceJson = (nint)pJson,
                            JsonLen = (uint)utf8.Length,
                            Op = op,
                            Flags = flags,
                            AutoDismissMs = autoDismissMs,
                        };
                        NativeResult.RequireSuccess(
                            vn_power_bt_notification_command(rawHandle, &req, out shown),
                            nameof(vn_power_bt_notification_command));
                    }

                    return shown != 0;
                });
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
        vn_power_bt_destroy((long)handle) == (int)NativeStatus.Ok;

    internal long WatcherCommand(uint op, string? id = null, string? name = null)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            return M05Native.WithUtf8Pair(
                id,
                name,
                (idUtf8, nameUtf8) =>
                {
                    long outVal = 0;
                    fixed (byte* pId = idUtf8)
                    fixed (byte* pName = nameUtf8)
                    {
                        var req = new M05Native.VnBtWatcherCommandRequest
                        {
                            IdUtf8 = (nint)pId,
                            NameUtf8 = (nint)pName,
                            IdLen = (uint)idUtf8.Length,
                            NameLen = (uint)nameUtf8.Length,
                            Op = op,
                        };
                        NativeResult.RequireSuccess(
                            vn_power_bt_watcher_command(rawHandle, &req, out outVal),
                            nameof(vn_power_bt_watcher_command));
                    }

                    return outVal;
                });
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }
}
