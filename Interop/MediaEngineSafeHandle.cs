using System.Runtime.InteropServices;
using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M10 <c>MediaEngine</c> coordinator handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class MediaEngineSafeHandle : VNotchSafeHandle
{
    private MediaEngineSafeHandle()
    {
    }

    internal MediaEngineSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_create(
        long sessionHandle,
        byte* configJson,
        uint configLen,
        out long outEngine);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_destroy(long engine);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_start(long engine);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_stop(long engine);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_snapshot(long engine, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_transport(
        long engine,
        int action,
        long posTicks,
        byte* outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_set_keep_pinned(MediaEngineSafeHandle engine, byte enabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_toggle_pin(
        long engine,
        M10Native.VnTogglePinRequest* req,
        byte* outPinned);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_browser_tab_action(
        long engine,
        uint action,
        byte* outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_progress_tick(
        long engine,
        long nowUtcTicks,
        M10Native.VnProgressTickPod* outFrame);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_seek_notify(
        long engine,
        long targetTicks,
        long nowUtcTicks);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_set_browser_url_inspection(
        long engine,
        byte enabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_engine_resolve_artwork_url(
        long engine,
        byte* reqJson,
        uint reqLen,
        VnOwnedBytes* outUrl);

    internal static int DestroyRaw(long engine) => vn_media_engine_destroy(engine);

    internal static MediaEngineSafeHandle Create(
        long sessionHandle,
        nint targetHwnd = 0,
        bool enableBrowserUrlInspection = true)
    {
        byte[] configBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            targetHwnd = (long)targetHwnd,
            enableBrowserUrlInspection,
        });

        fixed (byte* pConfig = configBytes)
        {
            NativeResult.RequireSuccess(
                vn_media_engine_create(sessionHandle, pConfig, (uint)configBytes.Length, out long rawHandle),
                nameof(vn_media_engine_create));
            return new MediaEngineSafeHandle(checked((nint)rawHandle));
        }
    }

    internal void SetKeepPinned(bool enabled) =>
        NativeResult.RequireSuccess(vn_media_engine_set_keep_pinned(this, enabled ? (byte)1 : (byte)0),
            nameof(vn_media_engine_set_keep_pinned));

    internal void SetBrowserUrlInspection(bool enabled)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_media_engine_set_browser_url_inspection((long)DangerousGetHandle(), enabled ? (byte)1 : (byte)0),
                nameof(vn_media_engine_set_browser_url_inspection));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void Start()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_media_engine_start((long)DangerousGetHandle()),
                nameof(vn_media_engine_start));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void Stop()
    {
        if (IsClosed || IsInvalid)
        {
            return;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            _ = vn_media_engine_stop((long)DangerousGetHandle());
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string GetSnapshotJson()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_media_engine_snapshot((long)DangerousGetHandle(), &owned),
                nameof(vn_media_engine_snapshot));
            return M10Native.CopyOwnedUtf8AndFree(ref owned);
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

    internal bool Transport(int action, long posTicks = 0)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            byte ok = 0;
            NativeResult.RequireSuccess(
                vn_media_engine_transport((long)DangerousGetHandle(), action, posTicks, &ok),
                nameof(vn_media_engine_transport));
            return ok != 0;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal bool TogglePin(string? sessionKey, bool keepOnChange)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        return M10Native.WithUtf8(sessionKey, utf8 =>
        {
            bool addedRef = false;
            try
            {
                DangerousAddRef(ref addedRef);
                byte pinned = 0;
                fixed (byte* pKey = utf8)
                {
                    var req = new M10Native.VnTogglePinRequest
                    {
                        SessionKeyUtf8 = pKey,
                        KeyLen = (uint)utf8.Length,
                        KeepOnChange = keepOnChange ? (byte)1 : (byte)0,
                    };
                    NativeResult.RequireSuccess(
                        vn_media_engine_toggle_pin((long)DangerousGetHandle(), &req, &pinned),
                        nameof(vn_media_engine_toggle_pin));
                }

                return pinned != 0;
            }
            finally
            {
                if (addedRef)
                {
                    DangerousRelease();
                }
            }
        });
    }

    internal bool BrowserTabAction(uint action)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            byte ok = 0;
            NativeResult.RequireSuccess(
                vn_media_engine_browser_tab_action((long)DangerousGetHandle(), action, &ok),
                nameof(vn_media_engine_browser_tab_action));
            return ok != 0;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal M10Native.VnProgressTickPod ProgressTick(long nowUtcTicks)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            M10Native.VnProgressTickPod frame = default;
            NativeResult.RequireSuccess(
                vn_media_engine_progress_tick((long)DangerousGetHandle(), nowUtcTicks, &frame),
                nameof(vn_media_engine_progress_tick));
            return frame;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void SeekNotify(long targetTicks, long nowUtcTicks)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_media_engine_seek_notify((long)DangerousGetHandle(), targetTicks, nowUtcTicks),
                nameof(vn_media_engine_seek_notify));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string ResolveFallbackArtworkUrl(string track, string artist, string? youtubeVideoId,
        string sourceAppId, string mediaSource, bool enableYoutubeApi, string youtubeApiKey)
    {
        if (IsClosed || IsInvalid)
        {
            return string.Empty;
        }

        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            track,
            artist,
            youtubeVideoId = youtubeVideoId ?? string.Empty,
            sourceAppId,
            mediaSource,
            enableYoutubeApi,
            youtubeApiKey,
        });

        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pReq = reqBytes)
            {
                int rc = vn_media_engine_resolve_artwork_url(
                    (long)DangerousGetHandle(),
                    pReq,
                    (uint)reqBytes.Length,
                    &owned);
                return rc == (int)NativeStatus.Ok ? M10Native.CopyOwnedUtf8AndFree(ref owned) : string.Empty;
            }
        }
        finally
        {
            System.Security.Cryptography.CryptographicOperations.ZeroMemory(reqBytes);
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() => vn_media_engine_destroy((long)handle) == (int)NativeStatus.Ok;
}
