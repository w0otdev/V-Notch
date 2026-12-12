using System.Runtime.InteropServices;
using System.IO;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M09 <c>SpotlightSearchEngine</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SpotlightEngineHandle : VNotchSafeHandle
{
    private SpotlightEngineHandle()
    {
    }

    internal SpotlightEngineHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_create(
        long session,
        byte* prefsJsonUtf8,
        uint prefsLen,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_warmup(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_update_prefs(
        long handle,
        byte* prefsJsonUtf8,
        uint prefsLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_prefs_command(
        long handle,
        M09Native.VnSpotlightPrefsCmdReq* req,
        VnOwnedBytes* outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_usage_command(
        long handle,
        M09Native.VnSpotlightUsageCmdReq* req,
        VnOwnedBytes* outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_submit_query(
        long handle,
        M09Native.VnSpotlightQueryReq* req,
        out ulong outGeneration);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_cancel_query(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_cancel_query_generation(long handle, ulong generation);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_record_launch(
        long handle,
        byte* launchJsonUtf8,
        uint jsonLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_execute_target(
        long handle,
        M09Native.VnSpotlightExecuteReq* req,
        out int outActionCode);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_engine_status(
        long handle,
        out byte outWsearchAvailable,
        out byte outEverythingAvailable);

    internal static SpotlightEngineHandle Create(long session, string? prefsJson = null)
    {
        long rawHandle = M05Native.WithUtf8(
            prefsJson,
            utf8 =>
            {
                long handleOut = 0;
                fixed (byte* p = utf8)
                {
                    NativeResult.RequireSuccess(
                        vn_spotlight_engine_create(session, p, (uint)utf8.Length, out handleOut),
                        nameof(vn_spotlight_engine_create));
                }

                return handleOut;
            });

        return new SpotlightEngineHandle(checked((nint)rawHandle));
    }

    internal void Warmup()
    {
        WithHandle(static rawHandle =>
            NativeResult.RequireSuccess(vn_spotlight_engine_warmup(rawHandle), nameof(vn_spotlight_engine_warmup)));
    }

    internal void UpdatePrefs(string prefsJson)
    {
        ArgumentNullException.ThrowIfNull(prefsJson);
        WithHandle(rawHandle =>
        {
            _ = M05Native.WithUtf8(
                prefsJson,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        NativeResult.RequireSuccess(
                            vn_spotlight_engine_update_prefs(rawHandle, p, (uint)utf8.Length),
                            nameof(vn_spotlight_engine_update_prefs));
                    }

                    return 0;
                });
        });
    }

    internal int TryPrefsCommand(uint op, string? payloadJson, out string responseJson)
    {
        string? localResp = null;
        int status = WithHandle(rawHandle =>
            M05Native.WithUtf8(
                payloadJson,
                utf8 =>
                {
                    VnOwnedBytes owned = default;
                    int rc;
                    fixed (byte* p = utf8)
                    {
                        var req = new M09Native.VnSpotlightPrefsCmdReq
                        {
                            Op = op,
                            PayloadLen = (uint)utf8.Length,
                            PayloadJsonUtf8 = utf8.Length == 0 ? null : p,
                        };
                        rc = vn_spotlight_engine_prefs_command(rawHandle, &req, &owned);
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

    internal string UsageCommand(uint op, bool enabled = false) =>
        WithHandle(rawHandle =>
        {
            VnOwnedBytes owned = default;
            var req = new M09Native.VnSpotlightUsageCmdReq
            {
                Op = op,
                Enabled = enabled ? (byte)1 : (byte)0,
            };
            int status = vn_spotlight_engine_usage_command(rawHandle, &req, &owned);
            if (status != (int)NativeStatus.Ok)
            {
                owned.Free();
                if (op == M09Native.UsageOpClearHistory && status == (int)NativeStatus.Failure)
                    throw new IOException("Could not delete Spotlight usage history.");
                NativeResult.RequireSuccess(status, nameof(vn_spotlight_engine_usage_command));
            }
            return M05Native.CopyOwnedUtf8AndFree(ref owned);
        });

    internal ulong SubmitQuery(string query, int limit) =>
        WithHandle(rawHandle =>
            M05Native.WithUtf8(
                query,
                utf8 =>
                {
                    ulong gen = 0;
                    fixed (byte* p = utf8)
                    {
                        var req = new M09Native.VnSpotlightQueryReq
                        {
                            QueryUtf8 = p,
                            QueryLen = (uint)utf8.Length,
                            Limit = limit,
                        };
                        NativeResult.RequireSuccess(
                            vn_spotlight_engine_submit_query(rawHandle, &req, out gen),
                            nameof(vn_spotlight_engine_submit_query));
                    }

                    return gen;
                }));

    internal void CancelQuery()
    {
        WithHandle(static rawHandle =>
            NativeResult.RequireSuccess(
                vn_spotlight_engine_cancel_query(rawHandle),
                nameof(vn_spotlight_engine_cancel_query)));
    }

    internal void CancelQuery(ulong generation)
    {
        WithHandle(rawHandle =>
            NativeResult.RequireSuccess(
                vn_spotlight_engine_cancel_query_generation(rawHandle, generation),
                nameof(vn_spotlight_engine_cancel_query_generation)));
    }

    internal void RecordLaunch(string launchJson)
    {
        ArgumentNullException.ThrowIfNull(launchJson);
        WithHandle(rawHandle =>
        {
            _ = M05Native.WithUtf8(
                launchJson,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        NativeResult.RequireSuccess(
                            vn_spotlight_engine_record_launch(rawHandle, p, (uint)utf8.Length),
                            nameof(vn_spotlight_engine_record_launch));
                    }

                    return 0;
                });
        });
    }

    internal int TryExecuteTarget(string target, bool revealInExplorer, out int actionCode)
    {
        int localCode = 0;
        int rc = WithHandle(rawHandle =>
            M05Native.WithUtf8(
                target,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        var req = new M09Native.VnSpotlightExecuteReq
                        {
                            TargetUtf8 = p,
                            TargetLen = (uint)utf8.Length,
                            RevealInExplorer = revealInExplorer ? (byte)1 : (byte)0,
                        };
                        return vn_spotlight_engine_execute_target(rawHandle, &req, out localCode);
                    }
                }));
        actionCode = localCode;
        return rc;
    }

    internal (bool WindowsSearchAvailable, bool EverythingAvailable) GetStatus() =>
        WithHandle(static rawHandle =>
        {
            NativeResult.RequireSuccess(
                vn_spotlight_engine_status(rawHandle, out byte ws, out byte ev),
                nameof(vn_spotlight_engine_status));
            return (ws != 0, ev != 0);
        });

    protected override bool ReleaseHandle() =>
        vn_spotlight_engine_destroy((long)handle) == (int)NativeStatus.Ok;
}
