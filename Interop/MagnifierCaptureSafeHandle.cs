using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M12 <c>MagnifierSource</c> handle in <c>vnotch_rust.dll</c> (ABI 2.2).
/// </summary>
internal sealed unsafe partial class MagnifierCaptureSafeHandle : VNotchSafeHandle
{
    private const int MaxDebugStatusBytes = 4096;

    private MagnifierCaptureSafeHandle()
    {
    }

    internal MagnifierCaptureSafeHandle(nint handle)
        : base(handle)
    {
    }

    internal bool LastDestroyReleased { get; private set; }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_create_v2(out long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_initialize_v2(long handle, long excludeHwnd, out byte ready, out int stage);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_stop_v2(long handle, out byte exited);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_destroy_v2(long handle, out byte released);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_set_capture_enabled_v2(long handle, byte enabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_get_state_v2(long handle, out byte ready, out byte running);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_add_exclude_v2(long handle, long hwnd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_remove_exclude_v2(long handle, long hwnd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_capture_into_v2(
        long handle,
        M12Native.VnMagcapCaptureReq* req,
        byte* destination,
        byte* outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_has_usable_frame_v2(
        long handle,
        M12Native.VnMagcapRect* rect,
        byte* outUsable);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_debug_status_utf8_v2(
        long handle,
        M12Native.VnMagcapRect* rect,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_magcap_test_install_frame_v2(
        long handle,
        M12Native.VnMagcapInstallFrameReq* req);

    internal static int DestroyRaw(long handle) => vn_magcap_destroy_v2(handle, out _);

    internal static MagnifierCaptureSafeHandle? TryCreate()
    {
        if (vn_magcap_create_v2(out long rawHandle) != (int)NativeStatus.Ok || rawHandle <= 0)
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
            return vn_magcap_initialize_v2(rawHandle, excludeHwnd, out byte ready, out stage) == (int)NativeStatus.Ok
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
            return vn_magcap_stop_v2(rawHandle, out byte exited) == (int)NativeStatus.Ok && exited != 0;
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
            _ = vn_magcap_set_capture_enabled_v2(rawHandle, enabled ? (byte)1 : (byte)0);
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
            if (vn_magcap_get_state_v2(rawHandle, out byte ready, out byte running) != (int)NativeStatus.Ok)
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
            _ = vn_magcap_add_exclude_v2(rawHandle, hwnd);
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
            _ = vn_magcap_remove_exclude_v2(rawHandle, hwnd);
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal bool CaptureInto(int x, int y, int width, int height, nint destination)
    {
        long requiredBytes = (long)width * height * 4;
        if (destination == 0 || width <= 0 || height <= 0 || requiredBytes > int.MaxValue ||
            !TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return false;
        }

        try
        {
            var req = new M12Native.VnMagcapCaptureReq
            {
                X = x,
                Y = y,
                Width = width,
                Height = height,
                DstCap = (int)requiredBytes
            };
            byte ok = 0;
            return vn_magcap_capture_into_v2(rawHandle, &req, (byte*)destination, &ok) == (int)NativeStatus.Ok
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
            var rect = new M12Native.VnMagcapRect
            {
                X = x,
                Y = y,
                Width = width,
                Height = height
            };
            byte usable = 0;
            return vn_magcap_has_usable_frame_v2(rawHandle, &rect, &usable) == (int)NativeStatus.Ok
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

        VnOwnedBytes owned = default;
        try
        {
            var rect = new M12Native.VnMagcapRect
            {
                X = x,
                Y = y,
                Width = width,
                Height = height
            };
            if (vn_magcap_debug_status_utf8_v2(rawHandle, &rect, &owned) != (int)NativeStatus.Ok)
            {
                return "status unavailable";
            }

            if (owned.Ptr == 0 || owned.Len == 0)
            {
                return string.Empty;
            }

            int safeLen = Math.Clamp(unchecked((int)Math.Min(owned.Len, int.MaxValue)), 0, MaxDebugStatusBytes);
            return Encoding.UTF8.GetString(new ReadOnlySpan<byte>((void*)owned.Ptr, safeLen));
        }
        finally
        {
            owned.Free();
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
        const int maxDim = 16_384;
        if (frameAgeMs < 0 ||
            width < 0 || width > maxDim ||
            height < 0 || height > maxDim ||
            ((width == 0 || height == 0) && (width != 0 || height != 0 || !pixels.IsEmpty)) ||
            (width > 0 && height > 0 && (long)pixels.Length < (long)width * height * 4) ||
            !TryAcquireRawHandle(out long rawHandle, out bool addedRef))
        {
            return;
        }

        try
        {
            fixed (byte* pPixels = pixels)
            {
                var req = new M12Native.VnMagcapInstallFrameReq
                {
                    Pixels = pPixels,
                    FrameAgeMs = frameAgeMs,
                    Width = width,
                    Height = height,
                    PixelBytes = pixels.Length,
                    Ready = ready ? (byte)1 : (byte)0,
                    Running = running ? (byte)1 : (byte)0
                };
                _ = vn_magcap_test_install_frame_v2(rawHandle, &req);
            }
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    protected override bool ReleaseHandle()
    {
        long rawHandle = handle;
        if (rawHandle <= 0)
        {
            LastDestroyReleased = true;
            return true;
        }

        byte released = 0;
        bool ok = vn_magcap_destroy_v2(rawHandle, out released) == (int)NativeStatus.Ok;
        LastDestroyReleased = ok && released != 0;
        return ok;
    }

    private bool TryAcquireRawHandle(out long rawHandle, out bool addedRef)
    {
        addedRef = false;
        if (IsInvalid || IsClosed)
        {
            rawHandle = 0;
            return false;
        }

        try
        {
            DangerousAddRef(ref addedRef);
            rawHandle = handle;
            return rawHandle > 0;
        }
        catch (ObjectDisposedException)
        {
            if (addedRef)
            {
                DangerousRelease();
                addedRef = false;
            }

            rawHandle = 0;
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
