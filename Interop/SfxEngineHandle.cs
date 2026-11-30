using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a unified M07 interaction and Spotlight SFX engine in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SfxEngineHandle : VNotchSafeHandle
{
    private SfxEngineHandle()
    {
    }

    internal SfxEngineHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_create(out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_interaction_play(
        long handle,
        M07Native.VnSfxInteractionPlayReq* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_interaction_stop(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_spotlight_load_utf8(
        long handle,
        byte* pathUtf8,
        uint pathLen,
        out int outHResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_spotlight_play(long handle, float volume);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sfx_spotlight_stop(long handle);

    internal static int DestroyRaw(long handle) => vn_sfx_destroy(handle);

    internal static SfxEngineHandle Create()
    {
        NativeResult.RequireSuccess(
            vn_sfx_create(out long rawHandle),
            nameof(vn_sfx_create));
        return new SfxEngineHandle(checked((nint)rawHandle));
    }

    internal int PlayInteraction(int cue, float volume, long nowMs, uint random)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            var req = new M07Native.VnSfxInteractionPlayReq
            {
                Cue = cue,
                Volume = volume,
                NowMs = nowMs,
                Random = random,
            };
            return vn_sfx_interaction_play((long)DangerousGetHandle(), &req);
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal int StopInteraction()
    {
        if (IsClosed || IsInvalid)
        {
            return (int)NativeStatus.Ok;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return vn_sfx_interaction_stop((long)DangerousGetHandle());
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal int LoadSpotlight(string path, out int hresult)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            (int rc, int hr) = M05Native.WithUtf8(
                path,
                utf8 =>
                {
                    fixed (byte* pPath = utf8)
                    {
                        int status = vn_sfx_spotlight_load_utf8(rawHandle, pPath, (uint)utf8.Length, out int localHr);
                        return (status, localHr);
                    }
                });
            hresult = hr;
            return rc;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal int PlaySpotlight(float volume)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return vn_sfx_spotlight_play((long)DangerousGetHandle(), volume);
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal int StopSpotlight()
    {
        if (IsClosed || IsInvalid)
        {
            return (int)NativeStatus.Ok;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return vn_sfx_spotlight_stop((long)DangerousGetHandle());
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
        vn_sfx_destroy((long)handle) == (int)NativeStatus.Ok;
}
