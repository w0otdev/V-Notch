using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M05 <c>NotificationMonitorHandle</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class NotificationMonitorHandle : VNotchSafeHandle
{
    private NotificationMonitorHandle()
    {
    }

    internal NotificationMonitorHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_create(long session, byte enabled, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_set_enabled(long handle, byte enabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_activate_app(
        long handle,
        M05Native.VnNotifyActivateRequest* req,
        out byte outActivated);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_control(
        long handle,
        uint op,
        uint notificationId,
        long creationUnixMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_evaluate_and_format_v2(
        long handle,
        byte* reqJson,
        uint reqLen,
        VnOwnedBytes* outResJson);

    internal static int DestroyRaw(long handle) => vn_notify_destroy(handle);

    internal static NotificationMonitorHandle Create(long session = 0, bool enabled = false)
    {
        NativeResult.RequireSuccess(
            vn_notify_create(session, enabled ? (byte)1 : (byte)0, out long rawHandle),
            nameof(vn_notify_create));
        return new NotificationMonitorHandle(checked((nint)rawHandle));
    }

    internal void SetEnabled(bool enabled)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_notify_set_enabled((long)DangerousGetHandle(), enabled ? (byte)1 : (byte)0),
                nameof(vn_notify_set_enabled));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal bool ActivateApp(string? appId, string? appName)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            return M05Native.WithUtf8Pair(
                appId,
                appName,
                (idUtf8, nameUtf8) =>
                {
                    byte activated = 0;
                    fixed (byte* pId = idUtf8, pName = nameUtf8)
                    {
                        var req = new M05Native.VnNotifyActivateRequest
                        {
                            AppIdUtf8 = (nint)pId,
                            AppNameUtf8 = (nint)pName,
                            IdLen = (uint)idUtf8.Length,
                            NameLen = (uint)nameUtf8.Length,
                        };
                        NativeResult.RequireSuccess(
                            vn_notify_activate_app(rawHandle, &req, out activated),
                            nameof(vn_notify_activate_app));
                    }

                    return activated != 0;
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

    internal void ResetState()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_notify_control((long)DangerousGetHandle(), M05Native.NotifyControlOpReset, 0, 0),
                nameof(vn_notify_control));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void SeedExistingId(uint notificationId, long creationUnixMs)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_notify_control(
                    (long)DangerousGetHandle(),
                    M05Native.NotifyControlOpSeedId,
                    notificationId,
                    creationUnixMs),
                nameof(vn_notify_control));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string EvaluateAndFormatJson(string requestJson)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            return M05Native.WithUtf8(
                requestJson,
                utf8 =>
                {
                    VnOwnedBytes owned = default;
                    fixed (byte* p = utf8)
                    {
                        NativeResult.RequireSuccess(
                            vn_notify_evaluate_and_format_v2(rawHandle, p, (uint)utf8.Length, &owned),
                            nameof(vn_notify_evaluate_and_format_v2));
                    }

                    return M05Native.CopyOwnedUtf8AndFree(ref owned);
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
        vn_notify_destroy((long)handle) == (int)NativeStatus.Ok;
}
