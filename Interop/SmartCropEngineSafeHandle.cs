using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M06 <c>SmartCropEngine</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SmartCropEngineSafeHandle : VNotchSafeHandle
{
    private const int PathStackThreshold = 256;

    private SmartCropEngineSafeHandle()
    {
    }

    internal SmartCropEngineSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_engine_create(
        long sessionHandle,
        ImagingNative.VnSmartCropEngineConfig* req,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_engine_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_engine_unload(long handle, byte clearCaches);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_engine_analyze_bgra32(
        long handle,
        ImagingNative.VnSmartCropAnalyzeReq* req,
        ImagingNative.VnSubjectBounds* outBounds,
        out byte outFound);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_smartcrop_engine_crop_bgra32(
        long handle,
        ImagingNative.VnSmartCropRequest* req,
        ImagingNative.VnCoreRect* outRect,
        out byte outFound);

    internal static int DestroyRaw(long handle) => vn_smartcrop_engine_destroy(handle);

    internal static SmartCropEngineSafeHandle Create(
        string modelPath,
        string? runtimeDir = null,
        uint idleTimeoutMs = 5000,
        uint maxCacheEntries = 24,
        bool preferDml = false,
        long sessionHandle = 0)
    {
        ArgumentException.ThrowIfNullOrEmpty(modelPath);
        byte[]? rentedModel = null;
        byte[]? rentedDir = null;
        try
        {
            ReadOnlySpan<byte> modelUtf8 = ImagingNative.EncodeUtf8(modelPath, stackalloc byte[PathStackThreshold], out rentedModel);
            ReadOnlySpan<byte> dirUtf8 = ImagingNative.EncodePathOrEmpty(runtimeDir, stackalloc byte[PathStackThreshold], out rentedDir);
            fixed (byte* pModel = modelUtf8)
            fixed (byte* pDir = dirUtf8)
            {
                ImagingNative.VnSmartCropEngineConfig cfg = new()
                {
                    ModelUtf8 = (nint)pModel,
                    ModelLen = checked((uint)modelUtf8.Length),
                    RuntimeDirUtf8 = dirUtf8.IsEmpty ? 0 : (nint)pDir,
                    RuntimeDirLen = checked((uint)dirUtf8.Length),
                    IdleTimeoutMs = idleTimeoutMs,
                    MaxCacheEntries = maxCacheEntries,
                    PreferDml = preferDml ? (byte)1 : (byte)0,
                };
                int rc = vn_smartcrop_engine_create(sessionHandle, &cfg, out long rawHandle);
                NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_engine_create));
                return new SmartCropEngineSafeHandle(checked((nint)rawHandle));
            }
        }
        finally
        {
            ImagingNative.ReturnBuffer(rentedModel);
            ImagingNative.ReturnBuffer(rentedDir);
        }
    }

    internal void Unload(bool clearCaches)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_smartcrop_engine_unload((long)DangerousGetHandle(), clearCaches ? (byte)1 : (byte)0);
            NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_engine_unload));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal bool AnalyzeBgra32(
        in ImagingNative.VnSmartCropAnalyzeReq req,
        out ImagingNative.VnSubjectBounds bounds)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bounds = default;
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (ImagingNative.VnSmartCropAnalyzeReq* pReq = &req)
            fixed (ImagingNative.VnSubjectBounds* pBounds = &bounds)
            {
                int rc = vn_smartcrop_engine_analyze_bgra32(
                    (long)DangerousGetHandle(),
                    pReq,
                    pBounds,
                    out byte found);
                NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_engine_analyze_bgra32));
                return found != 0;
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

    internal bool CropBgra32(
        in ImagingNative.VnSmartCropRequest req,
        out ImagingNative.VnCoreRect rect)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        rect = default;
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (ImagingNative.VnSmartCropRequest* pReq = &req)
            fixed (ImagingNative.VnCoreRect* pRect = &rect)
            {
                int rc = vn_smartcrop_engine_crop_bgra32(
                    (long)DangerousGetHandle(),
                    pReq,
                    pRect,
                    out byte found);
                NativeResult.RequireSuccess(rc, nameof(vn_smartcrop_engine_crop_bgra32));
                return found != 0;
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
        vn_smartcrop_engine_destroy((long)handle) == (int)NativeStatus.Ok;
}
