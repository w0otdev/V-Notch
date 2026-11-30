using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// Naturally aligned ABI 2.2 POD structs and stateless M13 webcam
/// <c>[LibraryImport]</c> wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M13Native
{
    internal const uint FrameKindNone = 0;
    internal const uint FrameKindPending = 1;
    internal const uint FrameKindGpuReady = 2;
    internal const uint FrameKindCpuReady = 3;
    internal const uint FrameKindFallback = 4;

    internal const uint PixelFormatBgra8 = 0;
    internal const uint PixelFormatRgba8 = 1;
    internal const uint PixelFormatGray8 = 2;
    internal const uint PixelFormatNv12 = 3;
    internal const uint PixelFormatYuy2 = 4;
    internal const uint PixelFormatRgb24 = 5;
    internal const uint PixelFormatBgr24 = 6;

    internal const uint StopModeImmediate = 0;
    internal const uint StopModeGraceful = 1;

    internal const uint DefaultPreviewMaxWidth = 640;
    internal const uint DefaultPreviewMaxHeight = 480;
    internal const uint DefaultTargetFps = 30;

    internal sealed record WebcamDeviceDto(
        [property: JsonPropertyName("id")] string Id,
        [property: JsonPropertyName("name")] string Name);

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamFramePod
    {
        internal ulong Generation;
        internal nint Surface9Ptr;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal uint Kind;
        internal int LastHresult;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamStatePod
    {
        internal ulong Generation;
        internal byte IsActive;
        internal byte IsStarting;
        internal byte IsStopping;
        internal byte HasReader;
        internal byte GpuEnabled;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamPlaneDesc
    {
        internal int Width;
        internal int Height;
        internal int StartIndex;
        internal int Stride;
        internal uint BufferCapacity;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamStartRequest
    {
        internal byte* DeviceIdUtf8;
        internal uint DeviceIdLen;
        internal uint MaxPreviewWidth;
        internal uint MaxPreviewHeight;
        internal uint TargetFps;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamAcquireRequest
    {
        internal long PresenterHandle;
        internal byte* CpuDst;
        internal uint CpuDstCap;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamGpuCreateRequest
    {
        internal nint Device9Ptr;
        internal int Width;
        internal int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWebcamPlaneCopyRequest
    {
        internal byte* Src;
        internal VnWebcamPlaneDesc Desc;
        internal uint SrcCap;
        internal uint Format;
        internal int AlphaMode;
        internal byte* Dst;
        internal int DstPitch;
        internal uint Reserved;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_enumerate_devices(VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_validate_and_copy_plane(VnWebcamPlaneCopyRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_convert_rgb_in_place(
        byte* pixels,
        int length,
        byte isRgba,
        int alphaMode);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_convert_gray8_to_bgra8(
        byte* src,
        int pixelCount,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_convert_nv12_to_bgra8(
        byte* src,
        int width,
        int height,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_convert_yuy2_to_bgra8(
        byte* src,
        int pixelCount,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_webcam_convert_rgb24_to_bgra8(
        byte* src,
        int pixelCount,
        byte isBgr,
        byte* dst);

    internal static IReadOnlyList<WebcamDeviceDto> EnumerateColorDevices()
    {
        VnOwnedBytes owned = default;
        try
        {
            NativeResult.RequireSuccess(
                vn_webcam_enumerate_devices(&owned),
                nameof(vn_webcam_enumerate_devices));
            if (owned.Len == 0)
            {
                return Array.Empty<WebcamDeviceDto>();
            }

            return JsonSerializer.Deserialize<WebcamDeviceDto[]>(owned.AsSpan())
                ?? Array.Empty<WebcamDeviceDto>();
        }
        finally
        {
            owned.Free();
        }
    }

    internal static int ValidateAndCopyPlane(in VnWebcamPlaneCopyRequest req)
    {
        VnWebcamPlaneCopyRequest local = req;
        return vn_webcam_validate_and_copy_plane(&local);
    }

    internal static int ConvertRgbInPlace(Span<byte> pixels, bool isRgba, int alphaMode)
    {
        fixed (byte* pPixels = pixels)
        {
            return vn_webcam_convert_rgb_in_place(
                pPixels,
                pixels.Length,
                isRgba ? (byte)1 : (byte)0,
                alphaMode);
        }
    }

    internal static int ConvertGray8ToBgra8(ReadOnlySpan<byte> src, int pixelCount, Span<byte> dst)
    {
        fixed (byte* pSrc = src)
        fixed (byte* pDst = dst)
        {
            return vn_webcam_convert_gray8_to_bgra8(pSrc, pixelCount, pDst);
        }
    }

    internal static int ConvertNv12ToBgra8(ReadOnlySpan<byte> src, int width, int height, Span<byte> dst)
    {
        fixed (byte* pSrc = src)
        fixed (byte* pDst = dst)
        {
            return vn_webcam_convert_nv12_to_bgra8(pSrc, width, height, pDst);
        }
    }

    internal static int ConvertYuy2ToBgra8(ReadOnlySpan<byte> src, int pixelCount, Span<byte> dst)
    {
        fixed (byte* pSrc = src)
        fixed (byte* pDst = dst)
        {
            return vn_webcam_convert_yuy2_to_bgra8(pSrc, pixelCount, pDst);
        }
    }

    internal static int ConvertRgb24ToBgra8(ReadOnlySpan<byte> src, int pixelCount, bool isBgr, Span<byte> dst)
    {
        fixed (byte* pSrc = src)
        fixed (byte* pDst = dst)
        {
            return vn_webcam_convert_rgb24_to_bgra8(pSrc, pixelCount, isBgr ? (byte)1 : (byte)0, pDst);
        }
    }
}
