using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M10 <c>MediaSessionVolumeHost</c> WASAPI per-application volume router.
/// </summary>
internal sealed unsafe partial class MediaVolumeHandle : VNotchSafeHandle
{
    internal const uint OpGet = 0;
    internal const uint OpSetVolume = 1;
    internal const uint OpToggleMute = 2;
    internal const uint OpInvalidate = 3;

    private MediaVolumeHandle()
    {
    }

    internal MediaVolumeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_volume_create(out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_volume_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_volume_command_v2(
        long handle,
        M10Native.VnMediaVolumeCommandReq* req,
        out M10Native.VnMediaVolumeResultPod outRes);

    internal static MediaVolumeHandle Create()
    {
        NativeResult.RequireSuccess(
            vn_media_volume_create(out long raw),
            nameof(vn_media_volume_create));
        return new MediaVolumeHandle(checked((nint)raw));
    }

    internal M10Native.VnMediaVolumeResultPod Command(
        uint op,
        string? sourceAppId,
        float targetVolume = 0f,
        ReadOnlySpan<uint> overridePids = default)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long raw = (long)DangerousGetHandle();
            uint[] pidCopy = overridePids.IsEmpty ? [] : overridePids.ToArray();
            return M10Native.WithUtf8(
                sourceAppId,
                utf8 =>
                {
                    M10Native.VnMediaVolumeResultPod res = default;
                    fixed (byte* pSrc = utf8)
                    fixed (uint* pPids = pidCopy)
                    {
                        var req = new M10Native.VnMediaVolumeCommandReq
                        {
                            SourceAppUtf8 = pSrc,
                            OverridePidsPtr = pidCopy.Length == 0 ? null : pPids,
                            SourceAppLen = (uint)utf8.Length,
                            OverridePidCount = (uint)pidCopy.Length,
                            Op = op,
                            TargetVolume = targetVolume,
                        };
                        NativeResult.RequireSuccess(
                            vn_media_volume_command_v2(raw, &req, out res),
                            nameof(vn_media_volume_command_v2));
                    }

                    return res;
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
        vn_media_volume_destroy((long)handle) == (int)NativeStatus.Ok;
}
