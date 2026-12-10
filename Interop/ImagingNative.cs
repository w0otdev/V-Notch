using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// Stateless ABI 2.2 imaging, color, blur, artwork, and thumbnail P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class ImagingNative
{
    private const int Utf8StackThreshold = 256;

    internal const uint ColorOpExtractPalette = 0;
    internal const uint ColorOpClampCrop = 1;
    internal const uint ColorOpEnsureContrast = 2;
    internal const uint ColorOpEnsureTextOnDarkBg = 3;
    internal const uint ColorOpAdaptiveBlurOpacity = 4;
    internal const uint ColorOpBrightnessDim = 5;
    internal const uint ColorOpRelativeLuminance = 6;
    internal const uint ColorOpContrastRatio = 7;
    internal const uint ColorOpRgbToHsl = 8;
    internal const uint ColorOpHslToRgb = 9;
    internal const uint ColorOpLyricsBrightenInPlace = 10;

    internal const uint BlurModeFast = 0;
    internal const uint BlurModeSubject = 1;
    internal const uint BlurModeDarken = 2;
    internal const uint BlurModeBrighten = 3;
    internal const uint BlurModeBoxH = 4;
    internal const uint BlurModeBoxV = 5;
    internal const uint BlurModeComposite = 6;

    internal const uint ArtworkModeWhiteFrame = 0;
    internal const uint ArtworkModeAnyFrame = 1;
    internal const uint ArtworkModeIconCropBounds = 2;
    internal const uint ArtworkModeFingerprint = 3;

    internal const byte IconCropFlagHasOpaque = 1;
    internal const byte IconCropFlagShouldCrop = 2;

    internal const byte SmartCropModeCrop = 0;
    internal const byte SmartCropModeAnalyze = 1;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPaletteResult
    {
        internal byte PrimaryR;
        internal byte PrimaryG;
        internal byte PrimaryB;
        internal byte PrimaryA;
        internal byte SecondaryR;
        internal byte SecondaryG;
        internal byte SecondaryB;
        internal byte SecondaryA;
        internal byte AccentR;
        internal byte AccentG;
        internal byte AccentB;
        internal byte AccentA;
        internal byte IsMonotone;
        internal byte IsFlatBg;
        internal byte TextR;
        internal byte TextG;
        internal byte TextB;
        internal byte TextA;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCoreRect
    {
        internal int X;
        internal int Y;
        internal int Width;
        internal int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCoreDetection
    {
        internal float X1;
        internal float Y1;
        internal float X2;
        internal float Y2;
        internal float Confidence;
        internal int ClassId;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSubjectBounds
    {
        internal float CenterX;
        internal float CenterY;
        internal float Width;
        internal float Height;
        internal float Confidence;
        internal int ClassId;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSmtcThumbnailInputs
    {
        internal byte IsYouTubeLikeSource;
        internal byte IsSoundCloudSource;
        internal byte IsBrowserOrYouTubePlatform;
        internal byte IsBrowserSession;
        internal byte TrackChanged;
        internal byte BrowserSessionChanged;
        internal byte HasVerifiedYouTubeThumb;
        internal byte HasVerifiedSoundCloudThumb;
        internal byte LikelySoundCloudArtwork;
        internal byte RecentTrackChange;
        internal byte CachedThumbnailIsNull;
        internal byte Reserved;
        internal int PixelWidth;
        internal int PixelHeight;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSmartCropEngineConfig
    {
        internal nint ModelUtf8;
        internal uint ModelLen;
        internal uint Pad0;
        internal nint RuntimeDirUtf8;
        internal uint RuntimeDirLen;
        internal uint IdleTimeoutMs;
        internal uint MaxCacheEntries;
        internal byte PreferDml;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSmartCropSessionCreateReq
    {
        internal nint ModelUtf8;
        internal uint ModelLen;
        internal uint Pad0;
        internal nint DirectoryUtf8;
        internal uint DirectoryLen;
        internal byte PreferDml;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSmartCropInferReq
    {
        internal nint Pixels;
        internal int Length;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal nint Detections;
        internal int Capacity;
        internal int Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSmartCropAnalyzeReq
    {
        internal nint Pixels;
        internal uint ByteLen;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal ulong ArtworkFingerprint;
        internal ulong ParentFingerprint;
        internal int CropX;
        internal int CropY;
        internal int CropWidth;
        internal int CropHeight;
        internal byte HasParentCrop;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSmartCropRequest
    {
        internal VnSmartCropAnalyzeReq Analyze;
        internal int TargetSquareSize;
        internal byte UseObjectDetection;
        internal byte Mode;
        internal byte Reserved0;
        internal byte Reserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnColorRequest
    {
        internal uint Op;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal int ByteLen;
        internal int PixelCount;
        internal nint Pixels;
        internal nint MutPixels;
        internal double LeftOrH;
        internal double TopOrS;
        internal double RightOrL;
        internal double BottomOrRatio;
        internal uint Color1Rgba;
        internal uint Color2Rgba;
        internal byte IsEmpty;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnColorResult
    {
        internal double F0;
        internal double F1;
        internal double F2;
        internal byte R;
        internal byte G;
        internal byte B;
        internal byte A;
        internal byte Flag;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBlurRequest
    {
        internal nint Background;
        internal nint SubjectLayer;
        internal nint Scratch;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal int ByteLen;
        internal int BgRadius;
        internal int SubRadius;
        internal int Passes;
        internal uint Mode;
        internal float BgDarken;
        internal float SubBrighten;
        internal float CenterX;
        internal float CenterY;
        internal float SubWidth;
        internal float SubHeight;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnArtworkDetectRequest
    {
        internal nint Pixels;
        internal int ByteLen;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal int SampledWidth;
        internal int SampledHeight;
        internal uint Mode;
        internal byte AlphaThreshold;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnThumbnailEvalRequest
    {
        internal nint Pixels;
        internal int BufLen;
        internal int PixelCount;
        internal byte RejectSimpleColorIcons;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal VnSmtcThumbnailInputs Smtc;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnArtworkAnalyzeRequest
    {
        internal nint Pixels;
        internal int ByteLen;
        internal int Width;
        internal int Height;
        internal int Stride;
        internal uint Flags;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnUnifiedArtworkAnalysis
    {
        internal ulong Fingerprint;
        internal double BrightnessDim;
        internal VnPaletteResult Palette;
        internal byte ResolvedSubR;
        internal byte ResolvedSubG;
        internal byte ResolvedSubB;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDownscaleBlurRequest
    {
        internal nint SrcPixels;
        internal nint DstPixels;
        internal int SrcByteLen;
        internal int SrcWidth;
        internal int SrcHeight;
        internal int SrcStride;
        internal int DstByteLen;
        internal int DstWidth;
        internal int DstHeight;
        internal int BgRadius;
        internal int SubRadius;
        internal int Passes;
        internal float BgDarken;
        internal float SubBrighten;
        internal float CenterX;
        internal float CenterY;
        internal float SubWidth;
        internal float SubHeight;
        internal uint Mode;
        internal uint Pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_dicolor_extract_palette_v2(
        VnColorRequest* req,
        VnPaletteResult* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_dicolor_ensure_contrast_v2(
        VnColorRequest* req,
        VnColorResult* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_dicolor_eval_v2(
        VnColorRequest* req,
        VnColorResult* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_blur_process_bgra32_v2(VnBlurRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_imaging_analyze_artwork_v2(
        VnArtworkAnalyzeRequest* req,
        VnUnifiedArtworkAnalysis* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_imaging_downscale_blur_v2(
        VnDownscaleBlurRequest* req,
        byte* outModified);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_artwork_frame_detect_v2(
        VnArtworkDetectRequest* req,
        VnCoreRect* outRect,
        byte* outFound);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_artwork_icon_crop_v2(
        VnArtworkDetectRequest* req,
        VnCoreRect* outRect,
        byte* outFlags);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_artwork_fingerprint_v2(
        VnArtworkDetectRequest* req,
        ulong* outHash);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_smtc_thumbnail_crop_v2(
        VnThumbnailEvalRequest* req,
        int* outDecision,
        byte* outHasProfile);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_memory_trim_working_set();

    internal static uint PackRgba(byte r, byte g, byte b, byte a = 255) =>
        r | ((uint)g << 8) | ((uint)b << 16) | ((uint)a << 24);

    internal static ReadOnlySpan<byte> EncodeUtf8(string value, Span<byte> stackBuf, out byte[]? rented)
    {
        int maxBytes = Encoding.UTF8.GetMaxByteCount(value.Length);
        if (maxBytes <= stackBuf.Length)
        {
            rented = null;
            int written = Encoding.UTF8.GetBytes(value, stackBuf);
            return stackBuf[..written];
        }

        rented = ArrayPool<byte>.Shared.Rent(maxBytes);
        int len = Encoding.UTF8.GetBytes(value, rented);
        return rented.AsSpan(0, len);
    }

    internal static void ReturnBuffer(byte[]? rented)
    {
        if (rented is not null)
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static int TrimWorkingSet() => vn_memory_trim_working_set();

    internal static double GetAdaptiveBlurOpacity(double luminance, double brightnessBoost)
    {
        VnColorRequest req = new()
        {
            Op = ColorOpAdaptiveBlurOpacity,
            LeftOrH = luminance,
            TopOrS = brightnessBoost,
        };
        VnColorResult res = default;
        NativeResult.RequireSuccess(vn_dicolor_eval_v2(&req, &res), nameof(vn_dicolor_eval_v2));
        return res.F0;
    }

    internal static double ComputeBrightnessDim(ReadOnlySpan<byte> pixels, int pixelCount)
    {
        fixed (byte* pPixels = pixels)
        {
            VnColorRequest req = new()
            {
                Op = ColorOpBrightnessDim,
                Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                ByteLen = pixels.Length,
                PixelCount = pixelCount,
            };
            VnColorResult res = default;
            NativeResult.RequireSuccess(vn_dicolor_eval_v2(&req, &res), nameof(vn_dicolor_eval_v2));
            return res.F0;
        }
    }

    internal static VnPaletteResult ExtractPalette(ReadOnlySpan<byte> pixels, int width, int height, int stride)
    {
        fixed (byte* pPixels = pixels)
        {
            VnColorRequest req = new()
            {
                Op = ColorOpExtractPalette,
                Width = width,
                Height = height,
                Stride = stride,
                ByteLen = pixels.Length,
                Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
            };
            VnPaletteResult res = default;
            NativeResult.RequireSuccess(vn_dicolor_extract_palette_v2(&req, &res), nameof(vn_dicolor_extract_palette_v2));
            return res;
        }
    }

    internal static (byte R, byte G, byte B) EnsureTextOnDarkBg(
        byte cr, byte cg, byte cb, byte br, byte bg, byte bb, double minRatio)
    {
        VnColorRequest req = new()
        {
            Op = ColorOpEnsureTextOnDarkBg,
            Color1Rgba = PackRgba(cr, cg, cb),
            Color2Rgba = PackRgba(br, bg, bb),
            BottomOrRatio = minRatio,
        };
        VnColorResult res = default;
        NativeResult.RequireSuccess(vn_dicolor_ensure_contrast_v2(&req, &res), nameof(vn_dicolor_ensure_contrast_v2));
        return (res.R, res.G, res.B);
    }

    internal static bool LyricsBrightenInPlace(Span<byte> pixels)
    {
        fixed (byte* pPixels = pixels)
        {
            VnColorRequest req = new()
            {
                Op = ColorOpLyricsBrightenInPlace,
                MutPixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                ByteLen = pixels.Length,
            };
            VnColorResult res = default;
            NativeResult.RequireSuccess(vn_dicolor_eval_v2(&req, &res), nameof(vn_dicolor_eval_v2));
            return res.Flag != 0;
        }
    }

    internal static int FastBlurBgra32(
        Span<byte> pixels, Span<byte> scratch, int width, int height, int radius, int passes, float darkenFactor)
    {
        fixed (byte* pPixels = pixels)
        fixed (byte* pScratch = scratch)
        {
            VnBlurRequest req = new()
            {
                Background = pixels.IsEmpty ? 0 : (nint)pPixels,
                Scratch = scratch.IsEmpty ? 0 : (nint)pScratch,
                Width = width,
                Height = height,
                BgRadius = radius,
                Passes = passes,
                Mode = BlurModeFast,
                BgDarken = darkenFactor,
            };
            return vn_blur_process_bgra32_v2(&req);
        }
    }

    internal static int SubjectBlurBgra32(
        Span<byte> background,
        Span<byte> subjectLayer,
        Span<byte> scratch,
        int width,
        int height,
        int stride,
        VnSubjectBounds subject,
        int bgRadius,
        int subRadius,
        float bgDarken,
        float subBrighten)
    {
        fixed (byte* pBg = background)
        fixed (byte* pSub = subjectLayer)
        fixed (byte* pScr = scratch)
        {
            VnBlurRequest req = new()
            {
                Background = background.IsEmpty ? 0 : (nint)pBg,
                SubjectLayer = subjectLayer.IsEmpty ? 0 : (nint)pSub,
                Scratch = scratch.IsEmpty ? 0 : (nint)pScr,
                Width = width,
                Height = height,
                Stride = stride,
                BgRadius = bgRadius,
                SubRadius = subRadius,
                Mode = BlurModeSubject,
                BgDarken = bgDarken,
                SubBrighten = subBrighten,
                CenterX = subject.CenterX,
                CenterY = subject.CenterY,
                SubWidth = subject.Width,
                SubHeight = subject.Height,
            };
            return vn_blur_process_bgra32_v2(&req);
        }
    }

    internal static ulong ComputeArtworkFingerprint(
        ReadOnlySpan<byte> pixels, int sourceWidth, int sourceHeight, int sampledWidth, int sampledHeight)
    {
        fixed (byte* pPixels = pixels)
        {
            VnArtworkDetectRequest req = new()
            {
                Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                ByteLen = pixels.Length,
                Width = sourceWidth,
                Height = sourceHeight,
                SampledWidth = sampledWidth,
                SampledHeight = sampledHeight,
                Mode = ArtworkModeFingerprint,
            };
            ulong hash = 0;
            NativeResult.RequireSuccess(vn_artwork_fingerprint_v2(&req, &hash), nameof(vn_artwork_fingerprint_v2));
            return hash;
        }
    }

    internal static bool TryDetectFrame(
        ReadOnlySpan<byte> pixels, int sampledW, int sampledH, int width, int height, bool whiteOnly, out VnCoreRect rect)
    {
        rect = default;
        if (sampledW < 8 || sampledH < 8 || width <= 0 || height <= 0)
        {
            return false;
        }

        fixed (byte* pPixels = pixels)
        fixed (VnCoreRect* pRect = &rect)
        {
            VnArtworkDetectRequest req = new()
            {
                Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                ByteLen = pixels.Length,
                Width = width,
                Height = height,
                SampledWidth = sampledW,
                SampledHeight = sampledH,
                Mode = whiteOnly ? ArtworkModeWhiteFrame : ArtworkModeAnyFrame,
            };
            byte found = 0;
            int rc = vn_artwork_frame_detect_v2(&req, pRect, &found);
            return rc == (int)NativeStatus.Ok && found != 0;
        }
    }

    internal static bool TryComputeIconCropBounds(
        ReadOnlySpan<byte> bgra,
        int width,
        int height,
        int stride,
        byte alphaThreshold,
        out VnCoreRect crop,
        out bool shouldCrop)
    {
        crop = default;
        shouldCrop = false;
        fixed (byte* pBgra = bgra)
        fixed (VnCoreRect* pCrop = &crop)
        {
            VnArtworkDetectRequest req = new()
            {
                Pixels = bgra.IsEmpty ? 0 : (nint)pBgra,
                ByteLen = bgra.Length,
                Width = width,
                Height = height,
                Stride = stride,
                Mode = ArtworkModeIconCropBounds,
                AlphaThreshold = alphaThreshold,
            };
            byte flags = 0;
            if (vn_artwork_icon_crop_v2(&req, pCrop, &flags) != (int)NativeStatus.Ok ||
                (flags & IconCropFlagHasOpaque) == 0)
            {
                return false;
            }

            shouldCrop = (flags & IconCropFlagShouldCrop) != 0;
            return true;
        }
    }

    internal static bool HasPlaceholderProfile(ReadOnlySpan<byte> pixels, int pixelCount, bool rejectSimpleColorIcons)
    {
        fixed (byte* pPixels = pixels)
        {
            VnThumbnailEvalRequest req = new()
            {
                Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                BufLen = pixels.Length,
                PixelCount = pixelCount,
                RejectSimpleColorIcons = rejectSimpleColorIcons ? (byte)1 : (byte)0,
            };
            int decision = 0;
            byte hasProfile = 0;
            NativeResult.RequireSuccess(
                vn_smtc_thumbnail_crop_v2(&req, &decision, &hasProfile),
                nameof(vn_smtc_thumbnail_crop_v2));
            return hasProfile != 0;
        }
    }

    internal static bool IsBrowserPlaceholderThumbnail(
        ReadOnlySpan<byte> pixels,
        int pixelCount,
        int origWidth,
        int origHeight)
    {
        fixed (byte* pPixels = pixels)
        {
            VnThumbnailEvalRequest req = new()
            {
                Pixels = pixels.IsEmpty ? 0 : (nint)pPixels,
                BufLen = pixels.Length,
                PixelCount = pixelCount,
                RejectSimpleColorIcons = 2,
                Smtc = new VnSmtcThumbnailInputs
                {
                    PixelWidth = origWidth,
                    PixelHeight = origHeight,
                },
            };
            int decision = 0;
            byte hasProfile = 0;
            NativeResult.RequireSuccess(
                vn_smtc_thumbnail_crop_v2(&req, &decision, &hasProfile),
                nameof(vn_smtc_thumbnail_crop_v2));
            return hasProfile != 0;
        }
    }

    internal static int DecideSmtcThumbnail(in VnSmtcThumbnailInputs smtc)
    {
        VnThumbnailEvalRequest req = new()
        {
            Smtc = smtc,
        };
        int decision = 0;
        byte hasProfile = 0;
        NativeResult.RequireSuccess(
            vn_smtc_thumbnail_crop_v2(&req, &decision, &hasProfile),
            nameof(vn_smtc_thumbnail_crop_v2));
        return decision;
    }

    internal static bool TryAnalyzeArtworkUnified(
        ReadOnlySpan<byte> pixels,
        int width,
        int height,
        int stride,
        out VnUnifiedArtworkAnalysis result)
    {
        result = default;
        if (pixels.IsEmpty || width <= 0 || height <= 0 || stride < width * 4)
        {
            return false;
        }

        fixed (byte* pPixels = pixels)
        fixed (VnUnifiedArtworkAnalysis* pOut = &result)
        {
            VnArtworkAnalyzeRequest req = new()
            {
                Pixels = (nint)pPixels,
                ByteLen = pixels.Length,
                Width = width,
                Height = height,
                Stride = stride,
            };
            return vn_imaging_analyze_artwork_v2(&req, pOut) == (int)NativeStatus.Ok;
        }
    }

    internal static bool DownscaleFastBlurBgra32(
        ReadOnlySpan<byte> srcPixels,
        int srcWidth,
        int srcHeight,
        int srcStride,
        Span<byte> dstPixels,
        int dstWidth,
        int dstHeight,
        int radius,
        int passes,
        float darkenFactor)
    {
        fixed (byte* pSrc = srcPixels)
        fixed (byte* pDst = dstPixels)
        {
            VnDownscaleBlurRequest req = new()
            {
                SrcPixels = srcPixels.IsEmpty ? 0 : (nint)pSrc,
                DstPixels = dstPixels.IsEmpty ? 0 : (nint)pDst,
                SrcByteLen = srcPixels.Length,
                SrcWidth = srcWidth,
                SrcHeight = srcHeight,
                SrcStride = srcStride,
                DstByteLen = dstPixels.Length,
                DstWidth = dstWidth,
                DstHeight = dstHeight,
                BgRadius = radius,
                Passes = passes,
                BgDarken = darkenFactor,
                Mode = 0,
            };
            byte modified = 0;
            return vn_imaging_downscale_blur_v2(&req, &modified) == (int)NativeStatus.Ok;
        }
    }

    internal static bool DownscaleSubjectBlurBgra32(
        ReadOnlySpan<byte> srcPixels,
        int srcWidth,
        int srcHeight,
        int srcStride,
        Span<byte> dstPixels,
        int dstWidth,
        int dstHeight,
        VnSubjectBounds subject,
        int bgRadius,
        int subRadius,
        float bgDarken,
        float subBrighten)
    {
        fixed (byte* pSrc = srcPixels)
        fixed (byte* pDst = dstPixels)
        {
            VnDownscaleBlurRequest req = new()
            {
                SrcPixels = srcPixels.IsEmpty ? 0 : (nint)pSrc,
                DstPixels = dstPixels.IsEmpty ? 0 : (nint)pDst,
                SrcByteLen = srcPixels.Length,
                SrcWidth = srcWidth,
                SrcHeight = srcHeight,
                SrcStride = srcStride,
                DstByteLen = dstPixels.Length,
                DstWidth = dstWidth,
                DstHeight = dstHeight,
                BgRadius = bgRadius,
                SubRadius = subRadius,
                BgDarken = bgDarken,
                SubBrighten = subBrighten,
                CenterX = subject.CenterX,
                CenterY = subject.CenterY,
                SubWidth = subject.Width,
                SubHeight = subject.Height,
                Mode = 1,
            };
            byte modified = 0;
            return vn_imaging_downscale_blur_v2(&req, &modified) == (int)NativeStatus.Ok;
        }
    }

    internal static bool DownscaleLyricsBrightenBgra32(
        ReadOnlySpan<byte> srcPixels,
        int srcWidth,
        int srcHeight,
        int srcStride,
        Span<byte> dstPixels,
        int dstWidth,
        int dstHeight,
        out bool modified)
    {
        modified = false;
        fixed (byte* pSrc = srcPixels)
        fixed (byte* pDst = dstPixels)
        {
            VnDownscaleBlurRequest req = new()
            {
                SrcPixels = srcPixels.IsEmpty ? 0 : (nint)pSrc,
                DstPixels = dstPixels.IsEmpty ? 0 : (nint)pDst,
                SrcByteLen = srcPixels.Length,
                SrcWidth = srcWidth,
                SrcHeight = srcHeight,
                SrcStride = srcStride,
                DstByteLen = dstPixels.Length,
                DstWidth = dstWidth,
                DstHeight = dstHeight,
                Mode = 2,
            };
            byte modByte = 0;
            bool ok = vn_imaging_downscale_blur_v2(&req, &modByte) == (int)NativeStatus.Ok;
            modified = modByte != 0;
            return ok;
        }
    }

    internal static ReadOnlySpan<byte> EncodePathOrEmpty(string? value, Span<byte> stackBuf, out byte[]? rented)
    {
        if (string.IsNullOrEmpty(value))
        {
            rented = null;
            return ReadOnlySpan<byte>.Empty;
        }

        return EncodeUtf8(value, stackBuf, out rented);
    }
}
