using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an in-memory <c>SettingsEditSession</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class SettingsEditSessionSafeHandle : VNotchSafeHandle
{
    internal const uint OpPreview = 6;
    internal const uint OpCommit = 7;
    internal const uint OpRevert = 8;
    internal const uint OpReset = 9;
    internal const uint OpCommitInvisibleMode = 10;
    internal const uint OpCommitCpp26NoticeSeen = 11;
    internal const uint OpEnsureCustomGlass = 12;
    internal const uint OpGetBaseline = 14;
    internal const uint OpGetApplied = 15;

    private SettingsEditSessionSafeHandle()
    {
    }

    internal SettingsEditSessionSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_edit_session_create(
        byte* initialJsonUtf8,
        uint jsonLen,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_settings_edit_session_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_edit_session_command(
        long handle,
        SettingsStoreSafeHandle.VnSettingsCommandRequest* req,
        out VnOwnedBytes outRespJson);

    internal static unsafe SettingsEditSessionSafeHandle Create(string initialJson)
    {
        byte[] jsonUtf8 = string.IsNullOrEmpty(initialJson) ? [] : Encoding.UTF8.GetBytes(initialJson);
        fixed (byte* pJson = jsonUtf8)
        {
            byte* ptr = jsonUtf8.Length == 0 ? null : pJson;
            NativeResult.RequireSuccess(
                vn_settings_edit_session_create(ptr, (uint)jsonUtf8.Length, out long rawHandle),
                nameof(vn_settings_edit_session_create));
            return new SettingsEditSessionSafeHandle(checked((nint)rawHandle));
        }
    }

    internal static int DestroyRaw(long handle) => vn_settings_edit_session_destroy(handle);

    internal unsafe string ExecuteCommand(uint op, string payloadJson = "")
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] payloadUtf8 = string.IsNullOrEmpty(payloadJson) ? [] : Encoding.UTF8.GetBytes(payloadJson);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pReq = payloadUtf8)
            {
                var req = new SettingsStoreSafeHandle.VnSettingsCommandRequest
                {
                    ReqJson = payloadUtf8.Length == 0 ? 0 : (nint)pReq,
                    Op = op,
                    ReqLen = (uint)payloadUtf8.Length
                };
                int rc = vn_settings_edit_session_command((long)DangerousGetHandle(), &req, out owned);
                NativeResult.RequireSuccess(rc, nameof(vn_settings_edit_session_command));
                return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : string.Empty;
            }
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

    protected override bool ReleaseHandle() =>
        vn_settings_edit_session_destroy((long)handle) == (int)NativeStatus.Ok;
}
