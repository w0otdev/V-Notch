using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M09 <c>SpotlightAiClient</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SpotlightAiHandle : VNotchSafeHandle
{
    private SpotlightAiHandle()
    {
    }

    internal SpotlightAiHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_create(long session, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_start_stream(
        long handle,
        byte* reqJsonUtf8,
        uint reqLen,
        out ulong outRequestId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_cancel_stream(long handle, ulong requestId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_send_once(
        long handle,
        byte* reqJsonUtf8,
        uint reqLen,
        VnOwnedBytes* outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_get_balance(
        long handle,
        byte* apiKeyUtf8,
        uint keyLen,
        VnOwnedBytes* outBalanceUtf8);

    internal static SpotlightAiHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_spotlight_ai_create(session, out long rawHandle),
            nameof(vn_spotlight_ai_create));
        return new SpotlightAiHandle(checked((nint)rawHandle));
    }

    internal int TryStartStream(string reqJson, out ulong requestId)
    {
        ulong localId = 0;
        int status = WithHandle(rawHandle =>
            M05Native.WithUtf8(
                reqJson,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        return vn_spotlight_ai_start_stream(rawHandle, p, (uint)utf8.Length, out localId);
                    }
                }));
        requestId = localId;
        return status;
    }

    internal bool CancelStream(ulong requestId) =>
        WithHandle(rawHandle => vn_spotlight_ai_cancel_stream(rawHandle, requestId) == (int)NativeStatus.Ok);

    internal int TrySendOnce(string reqJson, out string responseJson)
    {
        string? localResp = null;
        int status = WithHandle(rawHandle =>
            M05Native.WithUtf8(
                reqJson,
                utf8 =>
                {
                    VnOwnedBytes owned = default;
                    int rc;
                    fixed (byte* p = utf8)
                    {
                        rc = vn_spotlight_ai_send_once(rawHandle, p, (uint)utf8.Length, &owned);
                    }

                    localResp = rc == (int)NativeStatus.Ok
                        ? M05Native.CopyOwnedUtf8AndFree(ref owned)
                        : string.Empty;
                    if (rc != (int)NativeStatus.Ok)
                    {
                        owned.Free();
                    }

                    return rc;
                }));
        responseJson = localResp ?? string.Empty;
        return status;
    }

    internal int TryGetBalance(string apiKey, out string balance)
    {
        string? localBalance = null;
        int status = WithHandle(rawHandle =>
            M05Native.WithUtf8(
                apiKey,
                utf8 =>
                {
                    VnOwnedBytes owned = default;
                    int rc;
                    fixed (byte* p = utf8)
                    {
                        rc = vn_spotlight_ai_get_balance(rawHandle, p, (uint)utf8.Length, &owned);
                    }

                    localBalance = rc == (int)NativeStatus.Ok
                        ? M05Native.CopyOwnedUtf8AndFree(ref owned)
                        : string.Empty;
                    if (rc != (int)NativeStatus.Ok)
                    {
                        owned.Free();
                    }

                    return rc;
                }));
        balance = localBalance ?? string.Empty;
        return status;
    }

    protected override bool ReleaseHandle() =>
        vn_spotlight_ai_destroy((long)handle) == (int)NativeStatus.Ok;

    private T WithHandle<T>(Func<long, T> action)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return action((long)DangerousGetHandle());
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
