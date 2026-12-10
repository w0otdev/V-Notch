using System.Runtime.InteropServices;
using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M09 <c>SpotlightEvent</c> session queue in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SpotlightEventSessionHandle : VNotchSafeHandle
{
    private SpotlightEventSessionHandle()
    {
    }

    internal SpotlightEventSessionHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_event_session_create(nint targetHwnd, out long outSession);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_event_session_poll(
        long session,
        uint maxItems,
        VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_event_session_destroy(long session);

    internal static SpotlightEventSessionHandle Create(nint targetHwnd = 0)
    {
        NativeResult.RequireSuccess(
            vn_spotlight_event_session_create(targetHwnd, out long session),
            nameof(vn_spotlight_event_session_create));
        return new SpotlightEventSessionHandle(checked((nint)session));
    }

    internal long SessionId => IsClosed || IsInvalid ? 0 : (long)handle;

    internal JsonDocument? PollEventsDoc(uint maxItems = 256)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            NativeResult.RequireSuccess(
                vn_spotlight_event_session_poll((long)DangerousGetHandle(), maxItems, &owned),
                nameof(vn_spotlight_event_session_poll));
            return M05Native.ParseOwnedJsonDocAndFree(ref owned);
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string PollEventsJson(uint maxItems = 256)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            NativeResult.RequireSuccess(
                vn_spotlight_event_session_poll((long)DangerousGetHandle(), maxItems, &owned),
                nameof(vn_spotlight_event_session_poll));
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
        vn_spotlight_event_session_destroy((long)handle) == (int)NativeStatus.Ok;
}
