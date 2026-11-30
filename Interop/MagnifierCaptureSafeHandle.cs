using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M12 <c>MagnifierSource</c> handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class MagnifierCaptureSafeHandle : VNotchSafeHandle
{
    private const int DebugStatusCapacity = 512;

    private MagnifierCaptureSafeHandle()
    {
    }

    internal MagnifierCaptureSafeHandle(nint handle)
        : base(handle)
    {
    }

    internal bool LastDestroyReleased { get; private set; }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_create(out long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_initialize(long handle, long excludeHwnd, out byte ready, out int stage);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_stop(long handle, out byte exited);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_destroy(long handle, out byte released);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_set_capture_enabled(long handle, byte enabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_get_state(long handle, out byte ready, out byte running);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_add_exclude(long handle, long hwnd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_remove_exclude(long handle, long hwnd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_capture_into(
        long handle,
        int x,
        int y,
        int width,
        int height,
        nint destination,
        out byte ok);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_has_usable_frame(
        long handle,
        int x,
        int y,
        int width,
        int height,
        out byte usable);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_debug_status(
        long handle,
        int x,
        int y,
        int width,
        int height,
        char* buffer,
        int capacity,
        out int length);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_test_install_frame(
        long handle,
        byte ready,
        byte running,
        int width,
        int height,
        byte* pixels,
        int pixelBytes,
        long frameAgeMs);

    internal static int DestroyRaw(long handle) => vn_magcap_destroy(handle, out _);

    internal static MagnifierCaptureSafeHandle? TryCreate()
    {
        if (vn_magcap_create(out long rawHandle) != (int)NativeStatus.Ok || rawHandle <= 0)
        {
            return null;
        }

        return new MagnifierCaptureSafeHandle(checked((nint)rawHandle));
    }

    internal bool Initialize(nint excludeHwnd, out int stage)
    {
        stage = 0;
        if (!TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return false;
        }

        try
        {
            return vn_magcap_initialize(rawHandle, excludeHwnd, out byte ready, out stage) == (int)NativeStatus.Ok
                && ready != 0;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal bool Stop()
    {
        if (!TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return true;
        }

        try
        {
            return vn_magcap_stop(rawHandle, out byte exited) == (int)NativeStatus.Ok && exited != 0;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal void SetCaptureEnabled(bool enabled)
    {
        if (!TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return;
        }

        try
        {
            _ = vn_magcap_set_capture_enabled(rawHandle, enabled ? (byte)1 : (byte)0);
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal (bool Ready, bool Running) GetState()
    {
        if (!TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return (false, false);
        }

        try
        {
            if (vn_magcap_get_state(rawHandle, out byte ready, out byte running) != (int)NativeStatus.Ok)
            {
                return (false, false);
            }

            return (ready != 0, running != 0);
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal void AddExclude(nint hwnd)
    {
        if (hwnd == 0 || !TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return;
        }

        try
        {
            _ = vn_magcap_add_exclude(rawHandle, hwnd);
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal void RemoveExclude(nint hwnd)
    {
        if (hwnd == 0 || !TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return;
        }

        try
        {
            _ = vn_magcap_remove_exclude(rawHandle, hwnd);
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal bool CaptureInto(int x, int y, int width, int height, nint destination)
    {
        if (destination == 0 || width <= 0 || height <= 0 || !TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return false;
        }

        try
        {
            return vn_magcap_capture_into(rawHandle, x, y, width, height, destination, out byte ok) == (int)NativeStatus.Ok
                && ok != 0;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal bool HasUsableFrame(int x, int y, int width, int height)
    {
        if (width <= 0 || height <= 0 || !TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return false;
        }

        try
        {
            return vn_magcap_has_usable_frame(rawHandle, x, y, width, height, out byte usable) == (int)NativeStatus.Ok
                && usable != 0;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal string GetDebugStatus(int x, int y, int width, int height)
    {
        if (!TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return "native source unavailable";
        }

        try
        {
            char* buffer = stackalloc char[DebugStatusCapacity];
            return vn_magcap_debug_status(rawHandle, x, y, width, height, buffer, DebugStatusCapacity, out int length)
                == (int)NativeStatus.Ok
                ? new string(buffer, 0, length)
                : "status unavailable";
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal void InstallTestFrame(
        bool ready,
        bool running,
        int width,
        int height,
        ReadOnlySpan<byte> pixels,
        long frameAgeMs)
    {
        if (!TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return;
        }

        try
        {
            fixed (byte* pPixels = pixels)
            {
                _ = vn_magcap_test_install_frame(
                    rawHandle,
                    ready ? (byte)1 : (byte)0,
                    running ? (byte)1 : (byte)0,
                    width,
                    height,
                    pPixels,
                    pixels.Length,
                    frameAgeMs);
            }
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    protected override bool ReleaseHandle()
    {
        int rc = vn_magcap_destroy((long)handle, out byte released);
        LastDestroyReleased = released != 0;
        return rc == (int)NativeStatus.Ok;
    }

    private bool TryAcquireRawHandle(out long rawHandle, out bool addedRef)
    {
        rawHandle = 0;
        addedRef = false;
        if (IsClosed || IsInvalid)
        {
            return false;
        }

        try
        {
            DangerousAddRef(ref addedRef);
            rawHandle = (long)DangerousGetHandle();
            return rawHandle > 0;
        }
        catch (ObjectDisposedException)
        {
            if (addedRef)
            {
                DangerousRelease();
                addedRef = false;
            }

            return false;
        }
    }

    private void ReleaseRawHandle(bool addedRef)
    {
        if (addedRef)
        {
            DangerousRelease();
        }
    }
}
