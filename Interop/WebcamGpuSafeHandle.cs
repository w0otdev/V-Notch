using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a standalone M13 GPU <c>SurfaceCopy</c> handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class WebcamGpuSafeHandle : VNotchSafeHandle
{
    private WebcamGpuSafeHandle()
    {
    }

    internal WebcamGpuSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_gpu_create_v2(
        M13Native.VnWebcamGpuCreateRequest* req,
        long* outHandle,
        int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_gpu_submit_v2(
        long handle,
        nint surfaceUnknown,
        nint ownerUnknown,
        int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_gpu_present_v2(
        long handle,
        nint destinationSurface9,
        int* outHresult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_gpu_destroy_v2(long handle);

    internal static int DestroyRaw(long handle) => vn_webcam_gpu_destroy_v2(handle);

    internal static bool TryCreate(
        nint device9Ptr,
        int width,
        int height,
        out WebcamGpuSafeHandle? handle,
        out int status,
        out int hresult)
    {
        handle = null;
        long rawHandle = 0;
        int hr = 0;
        var req = new M13Native.VnWebcamGpuCreateRequest
        {
            Device9Ptr = device9Ptr,
            Width = width,
            Height = height,
        };
        status = vn_webcam_gpu_create_v2(&req, &rawHandle, &hr);
        hresult = hr;
        if (status != (int)NativeStatus.Ok || rawHandle <= 0)
        {
            if (rawHandle > 0)
            {
                _ = vn_webcam_gpu_destroy_v2(rawHandle);
            }

            return false;
        }

        handle = new WebcamGpuSafeHandle(checked((nint)rawHandle));
        return true;
    }

    internal int Submit(nint surfaceUnknown, nint ownerUnknown, out int hresult)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            int status = vn_webcam_gpu_submit_v2(rawHandle, surfaceUnknown, ownerUnknown, &hr);
            hresult = hr;
            return status;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    internal int Present(nint destinationSurface9, out int hresult)
    {
        long rawHandle = AcquireRawHandle(out bool addedRef);
        try
        {
            int hr = 0;
            int status = vn_webcam_gpu_present_v2(rawHandle, destinationSurface9, &hr);
            hresult = hr;
            return status;
        }
        finally
        {
            ReleaseRawHandle(addedRef);
        }
    }

    protected override bool ReleaseHandle() =>
        vn_webcam_gpu_destroy_v2((long)handle) == (int)NativeStatus.Ok;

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
