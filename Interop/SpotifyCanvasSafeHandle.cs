using System.Runtime.InteropServices;
using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M10 <c>SpotifyCanvas</c> coordinator handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SpotifyCanvasSafeHandle : VNotchSafeHandle
{
    private SpotifyCanvasSafeHandle()
    {
    }

    internal SpotifyCanvasSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotify_canvas_create(
        long sessionHandle,
        byte* cacheDirUtf8,
        uint dirLen,
        out long outCanvas);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotify_canvas_destroy(long canvas);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotify_canvas_fetch_async(
        long canvas,
        byte* reqJson,
        uint reqLen,
        out ulong outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotify_canvas_clear_cache(long canvas);

    internal static int DestroyRaw(long canvas) => vn_spotify_canvas_destroy(canvas);

    internal static SpotifyCanvasSafeHandle Create(long sessionHandle, string? cacheDir) =>
        M10Native.WithUtf8(cacheDir, utf8 =>
        {
            fixed (byte* pDir = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_spotify_canvas_create(sessionHandle, pDir, (uint)utf8.Length, out long rawHandle),
                    nameof(vn_spotify_canvas_create));
                return new SpotifyCanvasSafeHandle(checked((nint)rawHandle));
            }
        });

    internal ulong FetchAsync(
        string title,
        string artist,
        string? trackIdOrUri,
        long durationMs,
        bool consentGranted,
        bool featureEnabled,
        string? bearerToken,
        string? sessionCookie)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] jsonBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            title = title ?? string.Empty,
            artist = artist ?? string.Empty,
            trackIdOrUri = trackIdOrUri ?? string.Empty,
            durationMs,
            consentGranted,
            featureEnabled,
            bearerToken = bearerToken ?? string.Empty,
            sessionCookie = sessionCookie ?? string.Empty,
        });

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pJson = jsonBytes)
            {
                NativeResult.RequireSuccess(
                    vn_spotify_canvas_fetch_async((long)DangerousGetHandle(), pJson, (uint)jsonBytes.Length, out ulong jobId),
                    nameof(vn_spotify_canvas_fetch_async));
                return jobId;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void ClearCache()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_spotify_canvas_clear_cache((long)DangerousGetHandle()),
                nameof(vn_spotify_canvas_clear_cache));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() => vn_spotify_canvas_destroy((long)handle) == (int)NativeStatus.Ok;
}
