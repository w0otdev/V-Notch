using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M12 <c>D3D9Presenter</c> handle in <c>vnotch_rust.dll</c>.
/// Borrowed COM pointers (<see cref="Surface9Ptr"/>, <see cref="GetD3D9Device"/>) remain valid only
/// until <see cref="Recreate"/> or <see cref="SafeHandle.Dispose"/>.
/// </summary>
internal sealed unsafe partial class GlassPresenterSafeHandle : VNotchSafeHandle
{
    internal const uint FlagUltimateGpu = 1u << 0;
    internal const uint FlagIsWebcam = 1u << 1;
    private const int AdapterNameBufferCapacity = 256;

    private GlassPresenterSafeHandle()
    {
    }

    internal GlassPresenterSafeHandle(nint handle, nint surface9Ptr = 0)
        : base(handle) => Surface9Ptr = surface9Ptr;

    internal nint Surface9Ptr { get; private set; }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_create(
        M12Native.VnGlassPresenterCreateRequest* req,
        M12Native.VnGlassPresenterOpenResult* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_recreate(
        long handle,
        M12Native.VnGlassPresenterRecreateRequest* req,
        M12Native.VnGlassPresenterOpenResult* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_check_device(long handle, nint hwnd, byte* outHealthy);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_reset(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_set_interval(long handle, double intervalMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_presenter_get_d3d9_device(long handle, nint* outDevice9Ptr);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_render_v2(
        long handle,
        M12Native.VnGpuFrame* frame,
        int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_render_windows_v2(
        long handle,
        M12Native.VnGpuFrame* frame,
        int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_render_pixels_v2(
        long handle,
        M12Native.VnGpuFrame* frame,
        M12Native.VnPixelUploadSlice* upload,
        int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_wait_backdrop_v2(
        long handle,
        nint interruptEvent,
        uint timeoutMs,
        uint* outWaitResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_wait_ready_v2(long handle, uint timeoutMs, int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_present_ready_v2(long handle, int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_gpu_diagnostics(
        long handle,
        M12Native.VnGpuDiagnostics* outDiag);

    internal static int DestroyRaw(long handle) => vn_glass_presenter_destroy(handle);

    internal static GlassPresenterSafeHandle Create(
        nint hwnd,
        int surfaceWidth,
        int surfaceHeight,
        bool ultimateGpu,
        bool isWebcam,
        out nint surface9Ptr,
        out string adapterName)
    {
        Span<byte> nameBuf = stackalloc byte[AdapterNameBufferCapacity];
        M12Native.VnGlassPresenterOpenResult result = default;
        fixed (byte* pName = nameBuf)
        {
            var req = new M12Native.VnGlassPresenterCreateRequest
            {
                Hwnd = hwnd,
                AdapterNameUtf8 = pName,
                SurfaceWidth = surfaceWidth,
                SurfaceHeight = surfaceHeight,
                NameCap = (uint)nameBuf.Length,
                Flags = (ultimateGpu ? FlagUltimateGpu : 0u) | (isWebcam ? FlagIsWebcam : 0u),
            };
            NativeResult.RequireSuccess(
                vn_glass_presenter_create(&req, &result),
                nameof(vn_glass_presenter_create));
        }

        if (result.Handle <= 0 || result.Surface9Ptr == 0)
        {
            if (result.Handle > 0)
            {
                _ = vn_glass_presenter_destroy(result.Handle);
            }

            throw new InvalidOperationException("vn_glass_presenter_create returned an invalid handle or surface.");
        }

        int len = Math.Clamp((int)result.OutNameLen, 0, nameBuf.Length);
        adapterName = len == 0 ? "waiting" : Encoding.UTF8.GetString(nameBuf[..len]);
        surface9Ptr = result.Surface9Ptr;
        return new GlassPresenterSafeHandle(checked((nint)result.Handle), surface9Ptr);
    }

    internal void Recreate(nint hwnd, out nint surface9Ptr, out string adapterName)
    {
        Span<byte> nameBuf = stackalloc byte[AdapterNameBufferCapacity];
        M12Native.VnGlassPresenterOpenResult result = default;
        fixed (byte* pName = nameBuf)
        {
            var req = new M12Native.VnGlassPresenterRecreateRequest
            {
                Hwnd = hwnd,
                AdapterNameUtf8 = pName,
                NameCap = (uint)nameBuf.Length,
                Reserved = 0,
            };
            long rawHandle = AcquireRawHandle(out bool addedRef);
            try
            {
                NativeResult.RequireSuccess(
                    vn_glass_presenter_recreate(rawHandle, &req, &result),
                    nameof(vn_glass_presenter_recreate));
            }
            finally
            {
                ReleaseRawHandle(addedRef);
            }
        }

        if (result.Surface9Ptr == 0)
        {
            throw new InvalidOperationException("vn_glass_presenter_recreate returned a null render surface.");
        }

        int len = Math.Clamp((int)result.OutNameLen, 0, nameBuf.Length);
        adapterName = len == 0 ? "waiting" : Encoding.UTF8.GetString(nameBuf[..len]);
        surface9Ptr = result.Surface9Ptr;
        Surface9Ptr = surface9Ptr;
    }

    internal bool CheckDevice(nint hwnd)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            byte healthy = 0;
            NativeResult.RequireSuccess(
                vn_glass_presenter_check_device(rawHandle, hwnd, &healthy),
                nameof(vn_glass_presenter_check_device));
            return healthy != 0;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal void Reset()
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            NativeResult.RequireSuccess(
                vn_glass_presenter_reset(rawHandle),
                nameof(vn_glass_presenter_reset));
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal void SetInterval(double intervalMs)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            NativeResult.RequireSuccess(
                vn_glass_presenter_set_interval(rawHandle, intervalMs),
                nameof(vn_glass_presenter_set_interval));
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal nint GetD3D9Device()
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            nint devicePtr = 0;
            NativeResult.RequireSuccess(
                vn_glass_presenter_get_d3d9_device(rawHandle, &devicePtr),
                nameof(vn_glass_presenter_get_d3d9_device));
            return devicePtr;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal int RenderDesktop(in M12Native.VnGpuFrame frame)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            fixed (M12Native.VnGpuFrame* pFrame = &frame)
            {
                NativeResult.RequireSuccess(
                    vn_glass_gpu_render_v2(rawHandle, pFrame, &hr),
                    nameof(vn_glass_gpu_render_v2));
            }

            return hr;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal int RenderWindows(in M12Native.VnGpuFrame frame)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            fixed (M12Native.VnGpuFrame* pFrame = &frame)
            {
                NativeResult.RequireSuccess(
                    vn_glass_gpu_render_windows_v2(rawHandle, pFrame, &hr),
                    nameof(vn_glass_gpu_render_windows_v2));
            }

            return hr;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal int RenderPixels(in M12Native.VnGpuFrame frame, nint pixels, int length, int stride)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            var slice = new M12Native.VnPixelUploadSlice
            {
                Pixels = (byte*)pixels,
                Length = length,
                Stride = stride,
            };
            fixed (M12Native.VnGpuFrame* pFrame = &frame)
            {
                NativeResult.RequireSuccess(
                    vn_glass_gpu_render_pixels_v2(rawHandle, pFrame, &slice, &hr),
                    nameof(vn_glass_gpu_render_pixels_v2));
            }

            return hr;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal bool TryWaitBackdrop(SafeWaitHandle interrupt, uint timeoutMs, out bool arrived)
    {
        arrived = false;
        ArgumentNullException.ThrowIfNull(interrupt);
        bool addedHandleRef = false;
        bool addedInterruptRef = false;
        try
        {
            DangerousAddRef(ref addedHandleRef);
            interrupt.DangerousAddRef(ref addedInterruptRef);
            uint waitResult = uint.MaxValue;
            int status = vn_glass_gpu_wait_backdrop_v2(
                (long)DangerousGetHandle(),
                interrupt.DangerousGetHandle(),
                timeoutMs,
                &waitResult);
            arrived = waitResult == 1;
            return status == (int)NativeStatus.Ok && waitResult != uint.MaxValue;
        }
        catch (ObjectDisposedException)
        {
            return false;
        }
        finally
        {
            if (addedInterruptRef)
            {
                interrupt.DangerousRelease();
            }

            if (addedHandleRef)
            {
                DangerousRelease();
            }
        }
    }

    internal int WaitReady(uint timeoutMs)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            NativeResult.RequireSuccess(
                vn_glass_gpu_wait_ready_v2(rawHandle, timeoutMs, &hr),
                nameof(vn_glass_gpu_wait_ready_v2));
            return hr;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal int PresentReady()
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            NativeResult.RequireSuccess(
                vn_glass_gpu_present_ready_v2(rawHandle, &hr),
                nameof(vn_glass_gpu_present_ready_v2));
            return hr;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal M12Native.VnGpuDiagnostics GetDiagnostics()
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            M12Native.VnGpuDiagnostics diag = default;
            NativeResult.RequireSuccess(
                vn_glass_gpu_diagnostics(rawHandle, &diag),
                nameof(vn_glass_gpu_diagnostics));
            return diag;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    protected override bool ReleaseHandle()
    {
        Surface9Ptr = 0;
        return vn_glass_presenter_destroy((long)handle) == (int)NativeStatus.Ok;
    }

    private long AcquireRawHandle(out bool addedRef)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        addedRef = false;
        DangerousAddRef(ref addedRef);
        return (long)DangerousGetHandle();
    }

    private void ReleaseRawHandle(bool addedRef)
    {
        if (addedRef)
        {
            DangerousRelease();
        }
    }
}
