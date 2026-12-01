using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M06 ONNX Runtime <c>SmartCropSession</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SmartCropSessionSafeHandle : VNotchSafeHandle
{
    private const int PathStackThreshold = 256;
    internal const int MinDetectionCapacity = 3549;

    private SmartCropSessionSafeHandle()
    {
    }

    internal SmartCropSessionSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_session_create_req(
        ImagingNative.VnSmartCropSessionCreateReq* req,
        out long outHandle,
        out byte outDml);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_session_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_session_cancel(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_session_infer_req(
        long handle,
        ImagingNative.VnSmartCropInferReq* req,
        out int outCount,
        out byte outDml);

    internal static int DestroyRaw(long handle) => vn_smartcrop_session_destroy(handle);

    internal static (SmartCropSessionSafeHandle Handle, bool UsedDml) Create(
        string modelPath,
        string directory,
        bool preferDml = false)
    {
        ArgumentException.ThrowIfNullOrEmpty(modelPath);
        ArgumentException.ThrowIfNullOrEmpty(directory);
        byte[]? rentedModel = null;
        byte[]? rentedDir = null;
        try
        {
            ReadOnlySpan<byte> modelUtf8 = ImagingNative.EncodeUtf8(modelPath, stackalloc byte[PathStackThreshold], out rentedModel);
            ReadOnlySpan<byte> dirUtf8 = ImagingNative.EncodeUtf8(directory, stackalloc byte[PathStackThreshold], out rentedDir);
            fixed (byte* pModel = modelUtf8)
            fixed (byte* pDir = dirUtf8)
            {
                ImagingNative.VnSmartCropSessionCreateReq req = new()
                {
                    ModelUtf8 = (nint)pModel,
                    ModelLen = checked((uint)modelUtf8.Length),
                    DirectoryUtf8 = (nint)pDir,
                    DirectoryLen = checked((uint)dirUtf8.Length),
                    PreferDml = preferDml ? (byte)1 : (byte)0,
                };
                int rc = vn_smartcrop_session_create_req(&req, out long rawHandle, out byte usedDml);
                NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_session_create_req));
                return (new SmartCropSessionSafeHandle(checked((nint)rawHandle)), usedDml != 0);
            }
        }
        finally
        {
            ImagingNative.ReturnBuffer(rentedModel);
            ImagingNative.ReturnBuffer(rentedDir);
        }
    }

    internal void Cancel()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_smartcrop_session_cancel((long)DangerousGetHandle());
            NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_session_cancel));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal int Infer(
        ReadOnlySpan<byte> pixels,
        int width,
        int height,
        int stride,
        Span<ImagingNative.VnCoreDetection> detections,
        out bool usedDml)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pPixels = pixels)
            fixed (ImagingNative.VnCoreDetection* pDet = detections)
            {
                ImagingNative.VnSmartCropInferReq req = new()
                {
                    Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                    Length = pixels.Length,
                    Width = width,
                    Height = height,
                    Stride = stride,
                    Detections = detections.IsEmpty ? 0 : (nint)pDet,
                    Capacity = detections.Length,
                };
                int rc = vn_smartcrop_session_infer_req(
                    (long)DangerousGetHandle(),
                    &req,
                    out int count,
                    out byte dml);
                NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_session_infer_req));
                usedDml = dml != 0;
                return count;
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

    protected override bool ReleaseHandle() =>
        vn_smartcrop_session_destroy((long)handle) == (int)NativeStatus.Ok;
}
