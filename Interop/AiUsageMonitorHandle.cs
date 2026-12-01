using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M05 <c>AiUsageMonitorHandle</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class AiUsageMonitorHandle : VNotchSafeHandle
{
    private AiUsageMonitorHandle()
    {
    }

    internal AiUsageMonitorHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_create(long session, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_apply_settings(long handle, byte* settingsJson, uint jsonLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_refresh(long handle, byte forceCodex);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_snapshot(long handle, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_claude_bridge_op(long handle, uint op, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ai_usage_preview_send(
        long handle,
        uint thresholdPct,
        byte* providerUtf8,
        uint providerLen);

    internal static int DestroyRaw(long handle) => vn_ai_usage_destroy(handle);

    internal static AiUsageMonitorHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_ai_usage_create(session, out long rawHandle),
            nameof(vn_ai_usage_create));
        return new AiUsageMonitorHandle(checked((nint)rawHandle));
    }

    internal void ApplySettingsJson(string settingsJson)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            _ = M05Native.WithUtf8(
                settingsJson,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        NativeResult.RequireSuccess(
                            vn_ai_usage_apply_settings(rawHandle, p, (uint)utf8.Length),
                            nameof(vn_ai_usage_apply_settings));
                    }

                    return 0;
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

    internal void Refresh(bool forceCodex)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_ai_usage_refresh((long)DangerousGetHandle(), forceCodex ? (byte)1 : (byte)0),
                nameof(vn_ai_usage_refresh));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string SnapshotJson()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            NativeResult.RequireSuccess(
                vn_ai_usage_snapshot((long)DangerousGetHandle(), &owned),
                nameof(vn_ai_usage_snapshot));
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

    internal string ClaudeBridgeOpJson(uint op)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            NativeResult.RequireSuccess(
                vn_ai_usage_claude_bridge_op((long)DangerousGetHandle(), op, &owned),
                nameof(vn_ai_usage_claude_bridge_op));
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

    internal int SendPreviewRaw(uint thresholdPct, string? provider)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            return M05Native.WithUtf8(
                provider,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        return vn_ai_usage_preview_send(rawHandle, thresholdPct, p, (uint)utf8.Length);
                    }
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
        vn_ai_usage_destroy((long)handle) == (int)NativeStatus.Ok;
}
