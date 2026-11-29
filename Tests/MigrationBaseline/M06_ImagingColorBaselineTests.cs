using System;
using System.Buffers;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M06_ImagingColorBaselineTests : IDisposable
{
    private const string NativeDll = "VNotch.Native.dll";
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    private readonly string _tempRoot;

    public M06_ImagingColorBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m06-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    #region ABI Structs and P/Invoke Declarations

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnPaletteResult
    {
        public byte PrimaryR, PrimaryG, PrimaryB, PrimaryA;
        public byte SecondaryR, SecondaryG, SecondaryB, SecondaryA;
        public byte AccentR, AccentG, AccentB, AccentA;
        public byte IsMonotone;
        public byte IsFlatBg;
        public byte TextR, TextG, TextB, TextA;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnCoreRect
    {
        public int X;
        public int Y;
        public int Width;
        public int Height;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnCoreDetection
    {
        public float X1;
        public float Y1;
        public float X2;
        public float Y2;
        public float Confidence;
        public int ClassId;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSubjectBounds
    {
        public float CenterX;
        public float CenterY;
        public float Width;
        public float Height;
        public float Confidence;
        public int ClassId;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSmtcThumbnailInputs
    {
        public byte IsYouTubeLikeSource;
        public byte IsSoundCloudSource;
        public byte IsBrowserOrYouTubePlatform;
        public byte IsBrowserSession;
        public byte TrackChanged;
        public byte BrowserSessionChanged;
        public byte HasVerifiedYouTubeThumb;
        public byte HasVerifiedSoundCloudThumb;
        public byte LikelySoundCloudArtwork;
        public byte RecentTrackChange;
        public byte CachedThumbnailIsNull;
        public int PixelWidth;
        public int PixelHeight;
    }

    // DynamicIslandColorExtractor (Native/Services/DynamicIslandColorExtractor.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_get_clamped_crop_rect(
        double left, double top, double right, double bottom, byte is_empty,
        int pixel_width, int pixel_height,
        int* out_x, int* out_y, int* out_w, int* out_h, byte* out_valid);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_get_adaptive_blur_opacity(
        double luminance, double brightness_boost, double* out_opacity);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_compute_brightness_dim(
        byte* pixels, int buf_len, int pixel_count, double* out_dim);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_extract_advanced_palette(
        byte* pixels, int width, int height, int stride, VnPaletteResult* out_res);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_to_hsl(
        byte r, byte g, byte b, double* out_h, double* out_s, double* out_l);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_hsl_to_color(
        double h, double s, double l, byte* out_r, byte* out_g, byte* out_b);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_get_relative_luminance(
        byte r, byte g, byte b, double* out_lum);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_get_contrast_ratio(
        byte r1, byte g1, byte b1, byte r2, byte g2, byte b2, double* out_ratio);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_ensure_text_on_dark_bg(
        byte cr, byte cg, byte cb, byte br, byte bg, byte bb, double min_ratio,
        byte* out_r, byte* out_g, byte* out_b);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_dicolor_ensure_contrast(
        byte sr, byte sg, byte sb, byte mr, byte mg, byte mb, double min_ratio,
        byte* out_r, byte* out_g, byte* out_b);

    // LyricsBackgroundBrightness (Native/Services/LyricsBackgroundBrightness.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_lyrics_brightness_apply(
        byte* pixels, int byte_count, byte* out_modified);

    // ArtworkFingerprint (Native/Services/ArtworkFingerprint.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_artwork_fingerprint_compute(
        byte* pixels, int byte_count,
        int source_width, int source_height, int sampled_width, int sampled_height,
        ulong* out_hash);

    // ArtworkFrameDetector (Native/Services/ArtworkFrameDetector.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_artwork_frame_detect_white(
        byte* pixels, int w, int h, int width, int height,
        int* out_x, int* out_y, int* out_w, int* out_h, byte* out_found);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_artwork_frame_detect_any(
        byte* pixels, int w, int h, int width, int height,
        int* out_x, int* out_y, int* out_w, int* out_h, byte* out_found);

    // ArtworkIconCrop (Native/Services/ArtworkIconCrop.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_appnotify_compute_icon_crop_bounds(
        byte* bgra, int width, int height, int stride, byte alpha_threshold,
        VnCoreRect* out_crop, byte* out_has_opaque, byte* out_should_crop);

    // FastBlurService (Native/Services/FastBlurService.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_fast_blur_get_window_reciprocal(
        int window, uint* out_reciprocal);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_fast_blur_darken_pixels(
        byte* pixels, int length, float factor);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_fast_blur_box_horizontal(
        byte* source, byte* target, int w, int h, int radius);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_fast_blur_box_vertical(
        byte* source, byte* target, int w, int h, int radius);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_fast_blur_process_bgra32(
        byte* pixels, byte* scratch, int w, int h, int radius, int passes, float darken_factor);

    // SubjectAwareBlurService (Native/Services/SubjectAwareBlurService.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_subject_blur_brighten(
        byte* pixels, int buf_len, float factor);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_subject_blur_composite(
        byte* background, byte* subject_layer,
        float center_x, float center_y, float sub_width, float sub_height,
        int width, int height, int stride);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_subject_blur_process_bgra32(
        byte* background, byte* subject_layer, byte* scratch,
        int w, int h, int stride,
        float center_x, float center_y, float sub_w, float sub_h,
        int bg_radius, int sub_radius, float bg_darken, float sub_brighten);

    // ThumbnailHeuristics (Native/Services/ThumbnailHeuristics.cpp)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_thumbnail_has_placeholder_profile(
        byte* pixels, int buf_len, int pixel_count, byte reject_simple_color_icons,
        byte* out_has_profile);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_thumbnail_decide_smtc(
        VnSmtcThumbnailInputs* inputs, int* out_decision);

    // SmartCrop (Preprocess, Policy, Inference, SmartThumbnailCropService)
    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_preprocess_bgra32(
        byte* pixels, int length, int width, int height, int stride,
        float* tensor, int capacity, float* out_scale);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_select_single_prominent_person(
        VnCoreDetection* detections, int count,
        VnCoreDetection* out_person, byte* out_found);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_translate_crop_detections(
        VnCoreDetection* src, int src_count,
        int crop_x, int crop_y, int crop_width, int crop_height,
        VnCoreDetection* out_dst, int dst_cap, int* out_written);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_partition_hybrid_candidates(
        VnCoreDetection* src, int src_count,
        VnCoreDetection* out_candidates, int cap,
        int* out_person_count, int* out_object_count,
        int* out_kept_count, byte* out_is_person_mode);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_select_portrait_face(
        VnCoreRect* face_boxes, int face_count, double scale,
        VnCoreDetection* person, VnCoreDetection* out_best_face, byte* out_found);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_apply_nms(
        VnCoreDetection* in_detections, int in_count,
        VnCoreDetection* out_detections, int out_cap, int* out_count);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_parse_yolox_and_nms(
        float* buffer, int img_width, int img_height, float scale,
        VnCoreDetection* out_detections, int out_cap,
        int* out_raw_count, int* out_nms_count);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_find_best_subject_bounds(
        VnCoreDetection* detections, int count, int img_width, int img_height,
        VnSubjectBounds* out_bounds, byte* out_found);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_get_portrait_crop_rect(
        VnCoreDetection* face, int width, int height, VnCoreRect* out_rect);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_get_single_person_crop_rect(
        VnCoreDetection* person, int img_width, int img_height, int target_size, VnCoreRect* out_rect);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_get_group_person_crop_rect(
        VnCoreDetection* persons, int count, int img_width, int img_height, int target_size, VnCoreRect* out_rect);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_get_best_object_crop_rect(
        VnCoreDetection* objects, int count, int img_width, int img_height, int target_size, VnCoreRect* out_rect);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_compute_saliency_crop_rect(
        byte* pixels, int w, int h, int stride, int img_width, int img_height, int target_size, VnCoreRect* out_rect);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_compute_saliency_subject_bounds(
        byte* pixels, int w, int h, int stride, VnSubjectBounds* out_bounds, byte* out_found);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_try_detect_text_crop_rect(
        byte* pixels, int w, int h, int stride, int img_width, int img_height, int crop_size,
        VnCoreRect* out_rect, byte* out_found);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_session_create(
        char* model, int model_length,
        char* directory, int directory_length,
        byte prefer_dml, long* out_handle, byte* out_dml);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_session_destroy(long handle);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_smartcrop_session_infer(
        long handle, byte* pixels, int length,
        int width, int height, int stride,
        VnCoreDetection* detections, int capacity,
        int* out_count, byte* out_dml);

    #endregion

    #region Helpers

    private static JsonDocument LoadGolden(string fileName)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir != null)
        {
            string candidate = Path.Combine(dir.FullName, "tests", "golden", "m06-imaging-color", fileName);
            if (File.Exists(candidate))
            {
                return JsonDocument.Parse(File.ReadAllText(candidate, Encoding.UTF8));
            }
            dir = dir.Parent;
        }
        throw new FileNotFoundException($"Could not locate tests/golden/m06-imaging-color/{fileName} from {AppContext.BaseDirectory}");
    }

    private static byte[] CreateSolidBgra(int w, int h, int stride, byte b, byte g, byte r, byte a)
    {
        byte[] buf = new byte[h * stride];
        for (int y = 0; y < h; y++)
        {
            int row = y * stride;
            for (int x = 0; x < w; x++)
            {
                int i = row + x * 4;
                buf[i] = b;
                buf[i + 1] = g;
                buf[i + 2] = r;
                buf[i + 3] = a;
            }
        }
        return buf;
    }

    private static BitmapSource CreateFrozenBitmap(int w, int h, byte[] bgraPixels, int stride)
    {
        var bmp = BitmapSource.Create(w, h, 96, 96, PixelFormats.Bgra32, null, bgraPixels, stride);
        bmp.Freeze();
        return bmp;
    }

    private static (byte b, byte g, byte r, byte a) ReadJsonBgra(JsonElement elem) =>
        (elem[0].GetByte(), elem[1].GetByte(), elem[2].GetByte(), elem[3].GetByte());

    private static ulong ComputeReferenceFnv1a(int srcW, int srcH, int sampW, int sampH, ReadOnlySpan<byte> bytes)
    {
        const ulong offsetBasis = 14695981039346656037UL;
        const ulong prime = 1099511628211UL;

        static ulong MixInt(ulong h, int v)
        {
            uint u = unchecked((uint)v);
            h ^= (byte)(u & 0xFFu); h *= prime;
            h ^= (byte)((u >> 8) & 0xFFu); h *= prime;
            h ^= (byte)((u >> 16) & 0xFFu); h *= prime;
            h ^= (byte)((u >> 24) & 0xFFu); h *= prime;
            return h;
        }

        ulong hash = offsetBasis;
        hash = MixInt(hash, srcW);
        hash = MixInt(hash, srcH);
        hash = MixInt(hash, sampW);
        hash = MixInt(hash, sampH);
        foreach (byte b in bytes)
        {
            hash ^= b;
            hash *= prime;
        }
        return hash;
    }

    private static VnCoreDetection ParseDetection(JsonElement elem) => new()
    {
        X1 = elem.GetProperty("x1").GetSingle(),
        Y1 = elem.GetProperty("y1").GetSingle(),
        X2 = elem.GetProperty("x2").GetSingle(),
        Y2 = elem.GetProperty("y2").GetSingle(),
        Confidence = elem.GetProperty("confidence").GetSingle(),
        ClassId = elem.GetProperty("classId").GetInt32(),
    };

    #endregion

    // =========================================================================
    // 1. Oklab & DynamicIslandColorExtractor & LyricsBackgroundBrightness
    // =========================================================================

    [Fact]
    public unsafe void DynamicIslandColor_GoldenMathAndPaletteExtraction_MatchBaseline()
    {
        using var doc = LoadGolden("color-and-palette-cases.json");

        foreach (var c in doc.RootElement.GetProperty("clampedCropRect").EnumerateArray())
        {
            double left = c.GetProperty("left").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("left").GetDouble();
            double top = c.GetProperty("top").GetDouble();
            double right = c.GetProperty("right").GetDouble();
            double bottom = c.GetProperty("bottom").GetDouble();
            byte isEmpty = c.GetProperty("isEmpty").GetBoolean() ? (byte)1 : (byte)0;
            int pw = c.GetProperty("pixelWidth").GetInt32();
            int ph = c.GetProperty("pixelHeight").GetInt32();

            int ox = -1, oy = -1, ow = -1, oh = -1;
            byte valid = 99;
            Assert.Equal(VnOk, vn_dicolor_get_clamped_crop_rect(left, top, right, bottom, isEmpty, pw, ph, &ox, &oy, &ow, &oh, &valid));
            Assert.Equal(c.GetProperty("expectedValid").GetBoolean() ? (byte)1 : (byte)0, valid);
            Assert.Equal(c.GetProperty("expectedX").GetInt32(), ox);
            Assert.Equal(c.GetProperty("expectedY").GetInt32(), oy);
            Assert.Equal(c.GetProperty("expectedW").GetInt32(), ow);
            Assert.Equal(c.GetProperty("expectedH").GetInt32(), oh);
        }

        foreach (var c in doc.RootElement.GetProperty("adaptiveBlurOpacity").EnumerateArray())
        {
            double lum = c.GetProperty("luminance").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("luminance").GetDouble();
            double boost = c.GetProperty("boost").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("boost").GetDouble();
            double opacity = -1;
            Assert.Equal(VnOk, vn_dicolor_get_adaptive_blur_opacity(lum, boost, &opacity));
            Assert.Equal(c.GetProperty("expected").GetDouble(), opacity, 10);
            Assert.Equal(opacity, DynamicIslandColorExtractor.GetAdaptiveBlurOpacity(lum, boost), 10);
        }

        foreach (var c in doc.RootElement.GetProperty("brightnessDim").EnumerateArray())
        {
            int count = c.GetProperty("pixels").GetInt32();
            byte[] px = CreateSolidBgra(count, 1, count * 4,
                c.GetProperty("b").GetByte(), c.GetProperty("g").GetByte(),
                c.GetProperty("r").GetByte(), c.GetProperty("a").GetByte());
            double dim = -1;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_dicolor_compute_brightness_dim(p, px.Length, count, &dim));
            }
            Assert.Equal(c.GetProperty("expected").GetDouble(), dim, 6);
        }

        foreach (var c in doc.RootElement.GetProperty("hslAndLuminance").EnumerateArray())
        {
            byte r = c.GetProperty("r").GetByte();
            byte g = c.GetProperty("g").GetByte();
            byte b = c.GetProperty("b").GetByte();
            double h = -1, s = -1, l = -1, lum = -1;
            Assert.Equal(VnOk, vn_dicolor_to_hsl(r, g, b, &h, &s, &l));
            Assert.Equal(VnOk, vn_dicolor_get_relative_luminance(r, g, b, &lum));
            Assert.Equal(c.GetProperty("expectedH").GetDouble(), h, 6);
            Assert.Equal(c.GetProperty("expectedS").GetDouble(), s, 6);
            Assert.Equal(c.GetProperty("expectedL").GetDouble(), l, 6);
            Assert.Equal(c.GetProperty("expectedLum").GetDouble(), lum, 8);

            byte rr = 0, rg = 0, rb = 0;
            Assert.Equal(VnOk, vn_dicolor_hsl_to_color(h, s, l, &rr, &rg, &rb));
            Assert.InRange(Math.Abs(rr - r), 0, 1);
            Assert.InRange(Math.Abs(rg - g), 0, 1);
            Assert.InRange(Math.Abs(rb - b), 0, 1);
        }

        double contrastWB = 0;
        Assert.Equal(VnOk, vn_dicolor_get_contrast_ratio(255, 255, 255, 0, 0, 0, &contrastWB));
        Assert.Equal(21.0, contrastWB, 6);

        byte tr = 0, tg = 0, tb = 0;
        Assert.Equal(VnOk, vn_dicolor_ensure_text_on_dark_bg(20, 20, 120, 0, 0, 0, 4.5, &tr, &tg, &tb));
        double ensuredRatio = 0, ensuredLum = 0;
        Assert.Equal(VnOk, vn_dicolor_get_contrast_ratio(tr, tg, tb, 0, 0, 0, &ensuredRatio));
        Assert.Equal(VnOk, vn_dicolor_get_relative_luminance(tr, tg, tb, &ensuredLum));
        Assert.True(ensuredRatio >= 4.5 && ensuredLum >= 0.18);
        Assert.Equal(Color.FromRgb(tr, tg, tb), DynamicIslandColorExtractor.EnsureTextOnDarkBackground(Color.FromRgb(20, 20, 120), Colors.Black, 4.5));

        byte cr = 0, cg = 0, cb = 0;
        Assert.Equal(VnOk, vn_dicolor_ensure_contrast(100, 100, 100, 110, 110, 110, 4.5, &cr, &cg, &cb));
        double contrastMid = 0;
        Assert.Equal(VnOk, vn_dicolor_get_contrast_ratio(cr, cg, cb, 110, 110, 110, &contrastMid));
        Assert.True(contrastMid >= 4.5);

        foreach (var c in doc.RootElement.GetProperty("paletteExtraction").EnumerateArray())
        {
            int w = c.GetProperty("width").GetInt32();
            int h = c.GetProperty("height").GetInt32();
            int stride = c.GetProperty("stride").GetInt32();
            string pattern = c.GetProperty("pattern").GetString()!;
            var (b1, g1, r1, a1) = ReadJsonBgra(c.GetProperty("bgra"));
            byte[] px = CreateSolidBgra(w, h, stride, b1, g1, r1, a1);
            if (pattern == "split_rows")
            {
                int topRows = c.GetProperty("topRows").GetInt32();
                var (b2, g2, r2, a2) = ReadJsonBgra(c.GetProperty("bgra2"));
                for (int y = topRows; y < h; y++)
                {
                    int row = y * stride;
                    for (int x = 0; x < w; x++)
                    {
                        int idx = row + x * 4;
                        px[idx] = b2; px[idx + 1] = g2; px[idx + 2] = r2; px[idx + 3] = a2;
                    }
                }
            }

            VnPaletteResult res = default;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_dicolor_extract_advanced_palette(p, w, h, stride, &res));
            }

            var expPrimary = c.GetProperty("expectedPrimary");
            Assert.Equal(expPrimary[0].GetByte(), res.PrimaryR);
            Assert.Equal(expPrimary[1].GetByte(), res.PrimaryG);
            Assert.Equal(expPrimary[2].GetByte(), res.PrimaryB);
            Assert.Equal(expPrimary[3].GetByte(), res.PrimaryA);
            Assert.Equal(c.GetProperty("expectedSecondaryA").GetByte(), res.SecondaryA);
            Assert.Equal(c.GetProperty("expectedIsMonotone").GetByte(), res.IsMonotone);
            Assert.Equal(c.GetProperty("expectedIsFlatBg").GetByte(), res.IsFlatBg);
            var expText = c.GetProperty("expectedText");
            Assert.Equal(expText[0].GetByte(), res.TextR);
            Assert.Equal(expText[1].GetByte(), res.TextG);
            Assert.Equal(expText[2].GetByte(), res.TextB);
            Assert.Equal(expText[3].GetByte(), res.TextA);

            if (c.TryGetProperty("expectedSecondary", out var expSec))
            {
                Assert.Equal(expSec[0].GetByte(), res.SecondaryR);
                Assert.Equal(expSec[1].GetByte(), res.SecondaryG);
                Assert.Equal(expSec[2].GetByte(), res.SecondaryB);
            }
            if (c.TryGetProperty("expectedAccent", out var expAcc))
            {
                Assert.Equal(expAcc[0].GetByte(), res.AccentR);
                Assert.Equal(expAcc[1].GetByte(), res.AccentG);
                Assert.Equal(expAcc[2].GetByte(), res.AccentB);
                Assert.Equal(expAcc[3].GetByte(), res.AccentA);
            }
        }
    }

    [Fact]
    public async Task DynamicIslandColor_ManagedWrapper_HandlesNullMonotoneAndColorfulBitmaps()
    {
        var defaultPalette = new DynamicIslandColorExtractor.Palette(
            Color.FromRgb(34, 34, 34), Color.FromRgb(180, 180, 180));

        Assert.Equal(defaultPalette, DynamicIslandColorExtractor.GetDynamicIslandPalette(null!));
        Assert.Equal(defaultPalette, await DynamicIslandColorExtractor.PreloadDynamicIslandPaletteAsync(null!));
        Assert.Equal(0.0, DynamicIslandColorExtractor.GetBrightnessDimOverlay(null!));

        var grayBmp = CreateFrozenBitmap(40, 40, CreateSolidBgra(40, 40, 160, 128, 128, 128, 255), 160);
        Assert.Equal(defaultPalette, DynamicIslandColorExtractor.GetDynamicIslandPalette(grayBmp));

        var redBmp = CreateFrozenBitmap(40, 40, CreateSolidBgra(40, 40, 160, 0, 0, 255, 255), 160);
        var redPalette = await DynamicIslandColorExtractor.PreloadDynamicIslandPaletteAsync(redBmp);
        Assert.Equal(Color.FromRgb(255, 0, 0), redPalette.Main);

        var whiteBmp = CreateFrozenBitmap(40, 40, CreateSolidBgra(40, 40, 160, 255, 255, 255, 255), 160);
        Assert.Equal(0.57, DynamicIslandColorExtractor.GetBrightnessDimOverlay(whiteBmp), 3);
    }

    [Fact]
    public unsafe void LyricsBackgroundBrightness_GoldenAndManagedBehavior_MatchBaseline()
    {
        using var doc = LoadGolden("lyrics-brightness-cases.json");
        foreach (var c in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            var (b, g, r, a) = ReadJsonBgra(c.GetProperty("inBgra"));
            byte[] px = CreateSolidBgra(8, 8, 32, b, g, r, a);
            byte modified = 99;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_lyrics_brightness_apply(p, px.Length, &modified));
            }
            Assert.Equal(c.GetProperty("expectedModified").GetByte(), modified);
            var (eb, eg, er, ea) = ReadJsonBgra(c.GetProperty("expectedBgra"));
            Assert.Equal(eb, px[0]);
            Assert.Equal(eg, px[1]);
            Assert.Equal(er, px[2]);
            Assert.Equal(ea, px[3]);
        }

        // Managed wrapper: disabled returns original reference; bright returns original; dark returns brightened copy
        var darkBmp = CreateFrozenBitmap(32, 32, CreateSolidBgra(32, 32, 128, 30, 60, 90, 255), 128);
        Assert.Same(darkBmp, LyricsBackgroundBrightness.Apply(darkBmp, enabled: false));
        Assert.Null(LyricsBackgroundBrightness.Apply(null, enabled: true));

        var brightened = Assert.IsAssignableFrom<BitmapSource>(LyricsBackgroundBrightness.Apply(darkBmp, enabled: true));
        Assert.NotSame(darkBmp, brightened);
        byte[] outPx = new byte[4];
        brightened.CopyPixels(new Int32Rect(0, 0, 1, 1), outPx, 4, 0);
        Assert.Equal((byte)97, outPx[0]);
        Assert.Equal((byte)133, outPx[1]);
        Assert.Equal((byte)160, outPx[2]);

        var brightBmp = CreateFrozenBitmap(32, 32, CreateSolidBgra(32, 32, 128, 200, 200, 200, 255), 128);
        Assert.Same(brightBmp, LyricsBackgroundBrightness.Apply(brightBmp, enabled: true));
    }

    // =========================================================================
    // 2. ArtworkFingerprint, ArtworkFrameDetector, ArtworkIconCrop
    // =========================================================================

    [Fact]
    public unsafe void ArtworkFingerprint_FrameDetector_And_IconCrop_MatchGoldenCases()
    {
        using var doc = LoadGolden("fingerprint-frame-icon-cases.json");

        // Fingerprint
        foreach (var c in doc.RootElement.GetProperty("fnv1a").GetProperty("cases").EnumerateArray())
        {
            int sw = c.GetProperty("sourceWidth").GetInt32();
            int sh = c.GetProperty("sourceHeight").GetInt32();
            int dw = c.GetProperty("sampledWidth").GetInt32();
            int dh = c.GetProperty("sampledHeight").GetInt32();
            var bytesElem = c.GetProperty("bytes");
            byte[] bytes = new byte[bytesElem.GetArrayLength()];
            for (int i = 0; i < bytes.Length; i++) bytes[i] = bytesElem[i].GetByte();

            ulong expected = ComputeReferenceFnv1a(sw, sh, dw, dh, bytes);
            ulong actual = 0;
            fixed (byte* p = bytes)
            {
                Assert.Equal(VnOk, vn_artwork_fingerprint_compute(bytes.Length == 0 ? null : p, bytes.Length, sw, sh, dw, dh, &actual));
            }
            Assert.Equal(expected, actual);
        }

        // Managed ArtworkFingerprint
        Assert.Throws<ArgumentNullException>(() => ArtworkFingerprint.Create(null!));
        var fpBmp1 = CreateFrozenBitmap(32, 32, CreateSolidBgra(32, 32, 128, 10, 20, 30, 255), 128);
        var fpBmp2 = CreateFrozenBitmap(32, 32, CreateSolidBgra(32, 32, 128, 10, 20, 31, 255), 128);
        var fp1a = ArtworkFingerprint.Create(fpBmp1);
        var fp1b = ArtworkFingerprint.Create(fpBmp1);
        var fp2 = ArtworkFingerprint.Create(fpBmp2);
        Assert.Equal(fp1a, fp1b);
        Assert.NotEqual(fp1a.ContentHash, fp2.ContentHash);

        // FrameDetector
        foreach (var c in doc.RootElement.GetProperty("frameDetection").EnumerateArray())
        {
            int w = c.GetProperty("w").GetInt32();
            int h = c.GetProperty("h").GetInt32();
            int width = c.GetProperty("width").GetInt32();
            int height = c.GetProperty("height").GetInt32();
            string pattern = c.GetProperty("pattern").GetString()!;
            byte[] px;

            if (pattern == "white_mat")
            {
                int margin = c.GetProperty("margin").GetInt32();
                px = CreateSolidBgra(w, h, w * 4, 255, 255, 255, 255);
                for (int y = margin; y < h - margin; y++)
                {
                    for (int x = margin; x < w - margin; x++)
                    {
                        int i = (y * w + x) * 4;
                        px[i] = 100; px[i + 1] = 50; px[i + 2] = 20; px[i + 3] = 255;
                    }
                }
            }
            else if (pattern == "dark_border")
            {
                int margin = c.GetProperty("margin").GetInt32();
                px = CreateSolidBgra(w, h, w * 4, 20, 20, 20, 255);
                for (int y = margin; y < h - margin; y++)
                {
                    for (int x = margin; x < w - margin; x++)
                    {
                        int i = (y * w + x) * 4;
                        px[i] = 200; px[i + 1] = 200; px[i + 2] = 200; px[i + 3] = 255;
                    }
                }
            }
            else
            {
                var (b, g, r, a) = ReadJsonBgra(c.GetProperty("bgra"));
                px = CreateSolidBgra(w, h, w * 4, b, g, r, a);
            }

            int wx = -1, wy = -1, ww = -1, wh = -1;
            byte wFound = 99;
            int ax = -1, ay = -1, aw = -1, ah = -1;
            byte aFound = 99;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_artwork_frame_detect_white(p, w, h, width, height, &wx, &wy, &ww, &wh, &wFound));
                Assert.Equal(VnOk, vn_artwork_frame_detect_any(p, w, h, width, height, &ax, &ay, &aw, &ah, &aFound));
            }

            var expWRect = c.GetProperty("expectedWhiteRect");
            Assert.Equal(c.GetProperty("expectedWhiteFound").GetByte(), wFound);
            Assert.Equal(expWRect[0].GetInt32(), wx);
            Assert.Equal(expWRect[1].GetInt32(), wy);
            Assert.Equal(expWRect[2].GetInt32(), ww);
            Assert.Equal(expWRect[3].GetInt32(), wh);

            var expARect = c.GetProperty("expectedAnyRect");
            Assert.Equal(c.GetProperty("expectedAnyFound").GetByte(), aFound);
            Assert.Equal(expARect[0].GetInt32(), ax);
            Assert.Equal(expARect[1].GetInt32(), ay);
            Assert.Equal(expARect[2].GetInt32(), aw);
            Assert.Equal(expARect[3].GetInt32(), ah);
        }

        // Managed ArtworkFrameDetector
        var smallBmp = CreateFrozenBitmap(48, 48, CreateSolidBgra(48, 48, 192, 255, 255, 255, 255), 192);
        Assert.Null(ArtworkFrameDetector.DetectFrame(smallBmp));
        Assert.Null(ArtworkFrameDetector.DetectWhiteFrame(smallBmp));
        Assert.False(ArtworkFrameDetector.RentDownscaledPixels(null!, out _, out _, out _, out _));

        byte[] mat100 = CreateSolidBgra(100, 100, 400, 255, 255, 255, 255);
        for (int y = 15; y < 85; y++)
            for (int x = 15; x < 85; x++)
            {
                int i = (y * 100 + x) * 4;
                mat100[i] = 100; mat100[i + 1] = 50; mat100[i + 2] = 20; mat100[i + 3] = 255;
            }
        var matBmp = CreateFrozenBitmap(100, 100, mat100, 400);
        var detectedWhite = ArtworkFrameDetector.DetectWhiteFrame(matBmp);
        Assert.NotNull(detectedWhite);
        Assert.True(detectedWhite.Value.Width > 0 && detectedWhite.Value.Height > 0);

        // IconCrop
        foreach (var c in doc.RootElement.GetProperty("iconCrop").EnumerateArray())
        {
            int width = c.GetProperty("width").GetInt32();
            int height = c.GetProperty("height").GetInt32();
            int stride = c.GetProperty("stride").GetInt32();
            byte threshold = c.GetProperty("alphaThreshold").GetByte();
            var opq = c.GetProperty("opaqueRect");
            int ox = opq[0].GetInt32(), oy = opq[1].GetInt32(), ow = opq[2].GetInt32(), oh = opq[3].GetInt32();

            byte[] px = CreateSolidBgra(width, height, stride, 50, 60, 70, threshold);
            for (int y = oy; y < oy + oh; y++)
            {
                for (int x = ox; x < ox + ow; x++)
                {
                    int i = y * stride + x * 4;
                    px[i] = 200; px[i + 1] = 210; px[i + 2] = 220; px[i + 3] = 255;
                }
            }

            VnCoreRect crop = default;
            byte hasOpaque = 99, shouldCrop = 99;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_appnotify_compute_icon_crop_bounds(p, width, height, stride, threshold, &crop, &hasOpaque, &shouldCrop));
            }
            Assert.Equal(c.GetProperty("expectedHasOpaque").GetByte(), hasOpaque);
            Assert.Equal(c.GetProperty("expectedShouldCrop").GetByte(), shouldCrop);
            var expCrop = c.GetProperty("expectedCrop");
            Assert.Equal(expCrop[0].GetInt32(), crop.X);
            Assert.Equal(expCrop[1].GetInt32(), crop.Y);
            Assert.Equal(expCrop[2].GetInt32(), crop.Width);
            Assert.Equal(expCrop[3].GetInt32(), crop.Height);
        }
    }

    // =========================================================================
    // 3. FastBlurService & SubjectAwareBlurService
    // =========================================================================

    [Fact]
    public unsafe void FastBlur_And_SubjectAwareBlur_MatchGoldenCases()
    {
        using var doc = LoadGolden("blur-cases.json");

        foreach (var c in doc.RootElement.GetProperty("windowReciprocals").EnumerateArray())
        {
            uint recip = 0;
            Assert.Equal(VnOk, vn_fast_blur_get_window_reciprocal(c.GetProperty("window").GetInt32(), &recip));
            Assert.Equal(c.GetProperty("expected").GetUInt32(), recip);
        }

        foreach (var c in doc.RootElement.GetProperty("darkenPixels").EnumerateArray())
        {
            int count = c.GetProperty("pixelCount").GetInt32();
            var (b, g, r, a) = ReadJsonBgra(c.GetProperty("inBgra"));
            byte[] px = CreateSolidBgra(count, 1, count * 4, b, g, r, a);
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_fast_blur_darken_pixels(p, px.Length, c.GetProperty("factor").GetSingle()));
            }
            var (eb, eg, er, ea) = ReadJsonBgra(c.GetProperty("expectedBgra"));
            for (int i = 0; i < count; i++)
            {
                Assert.Equal(eb, px[i * 4]);
                Assert.Equal(eg, px[i * 4 + 1]);
                Assert.Equal(er, px[i * 4 + 2]);
                Assert.Equal(ea, px[i * 4 + 3]);
            }
        }

        foreach (var c in doc.RootElement.GetProperty("fastBlur").EnumerateArray())
        {
            int w = c.GetProperty("w").GetInt32();
            int h = c.GetProperty("h").GetInt32();
            int radius = c.GetProperty("radius").GetInt32();
            int passes = c.GetProperty("passes").GetInt32();
            float darken = c.GetProperty("darken").GetSingle();
            string pattern = c.GetProperty("pattern").GetString()!;

            byte[] scratch = new byte[w * h * 4];
            byte[] px;
            if (pattern == "uniform")
            {
                var (b, g, r, a) = ReadJsonBgra(c.GetProperty("bgra"));
                px = CreateSolidBgra(w, h, w * 4, b, g, r, a);
                fixed (byte* pp = px, ps = scratch)
                {
                    Assert.Equal(VnOk, vn_fast_blur_process_bgra32(pp, ps, w, h, radius, passes, darken));
                }
                var (eb, eg, er, ea) = ReadJsonBgra(c.GetProperty("expectedBgra"));
                for (int i = 0; i < w * h; i++)
                {
                    Assert.Equal(eb, px[i * 4]);
                    Assert.Equal(eg, px[i * 4 + 1]);
                    Assert.Equal(er, px[i * 4 + 2]);
                    Assert.Equal(ea, px[i * 4 + 3]);
                }
            }
            else
            {
                byte lc = c.GetProperty("leftChannel").GetByte();
                byte rc = c.GetProperty("rightChannel").GetByte();
                px = new byte[w * h * 4];
                for (int y = 0; y < h; y++)
                {
                    for (int x = 0; x < w; x++)
                    {
                        byte v = x < w / 2 ? lc : rc;
                        int idx = (y * w + x) * 4;
                        px[idx] = v; px[idx + 1] = v; px[idx + 2] = v; px[idx + 3] = 255;
                    }
                }
                fixed (byte* pp = px, ps = scratch)
                {
                    Assert.Equal(VnOk, vn_fast_blur_process_bgra32(pp, ps, w, h, radius, passes, darken));
                }
                var expRow = c.GetProperty("expectedRowChannels");
                for (int y = 0; y < h; y++)
                {
                    for (int x = 0; x < w; x++)
                    {
                        byte expected = expRow[x].GetByte();
                        int idx = (y * w + x) * 4;
                        Assert.Equal(expected, px[idx]);
                        Assert.Equal(expected, px[idx + 1]);
                        Assert.Equal(expected, px[idx + 2]);
                        Assert.Equal((byte)255, px[idx + 3]);
                    }
                }
            }
        }

        // SubjectAwareBlur
        var sab = doc.RootElement.GetProperty("subjectAwareBlur");
        {
            var br = sab.GetProperty("brighten");
            var (b, g, r, a) = ReadJsonBgra(br.GetProperty("inBgra"));
            byte[] px = CreateSolidBgra(4, 1, 16, b, g, r, a);
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_subject_blur_brighten(p, px.Length, br.GetProperty("factor").GetSingle()));
            }
            var (eb, eg, er, ea) = ReadJsonBgra(br.GetProperty("expectedBgra"));
            Assert.Equal(eb, px[0]);
            Assert.Equal(eg, px[1]);
            Assert.Equal(er, px[2]);
            Assert.Equal(ea, px[3]);
        }
        {
            var comp = sab.GetProperty("composite");
            int w = comp.GetProperty("w").GetInt32();
            int h = comp.GetProperty("h").GetInt32();
            int stride = comp.GetProperty("stride").GetInt32();
            var (bb, bg, br, ba) = ReadJsonBgra(comp.GetProperty("bgBgra"));
            var (sb, sg, sr, sa) = ReadJsonBgra(comp.GetProperty("subBgra"));
            byte[] bgPx = CreateSolidBgra(w, h, stride, bb, bg, br, ba);
            byte[] subPx = CreateSolidBgra(w, h, stride, sb, sg, sr, sa);
            fixed (byte* pb = bgPx, ps = subPx)
            {
                Assert.Equal(VnOk, vn_subject_blur_composite(
                    pb, ps,
                    comp.GetProperty("centerX").GetSingle(),
                    comp.GetProperty("centerY").GetSingle(),
                    comp.GetProperty("subW").GetSingle(),
                    comp.GetProperty("subH").GetSingle(),
                    w, h, stride));
            }
            var (cb, cg, cr, ca) = ReadJsonBgra(comp.GetProperty("expectedCenterBgra"));
            int centerIdx = (h / 2) * stride + (w / 2) * 4;
            Assert.Equal((cb, cg, cr, ca), (bgPx[centerIdx], bgPx[centerIdx + 1], bgPx[centerIdx + 2], bgPx[centerIdx + 3]));

            var (kb, kg, kr, ka) = ReadJsonBgra(comp.GetProperty("expectedCornerBgra"));
            Assert.Equal((kb, kg, kr, ka), (bgPx[0], bgPx[1], bgPx[2], bgPx[3]));
        }
        {
            var proc = sab.GetProperty("processUniform");
            int w = proc.GetProperty("w").GetInt32();
            int h = proc.GetProperty("h").GetInt32();
            int stride = proc.GetProperty("stride").GetInt32();
            var (b, g, r, a) = ReadJsonBgra(proc.GetProperty("bgra"));
            byte[] bgPx = CreateSolidBgra(w, h, stride, b, g, r, a);
            // Sentinel in row padding to verify stride preservation
            bgPx[w * 4] = 0xAB;
            byte[] subPx = new byte[w * 4 * h];
            byte[] scratch = new byte[w * 4 * h];
            fixed (byte* pb = bgPx, ps = subPx, pt = scratch)
            {
                Assert.Equal(VnOk, vn_subject_blur_process_bgra32(
                    pb, ps, pt, w, h, stride,
                    proc.GetProperty("centerX").GetSingle(),
                    proc.GetProperty("centerY").GetSingle(),
                    proc.GetProperty("subW").GetSingle(),
                    proc.GetProperty("subH").GetSingle(),
                    proc.GetProperty("bgRadius").GetInt32(),
                    proc.GetProperty("subRadius").GetInt32(),
                    proc.GetProperty("bgDarken").GetSingle(),
                    proc.GetProperty("subBrighten").GetSingle()));
            }
            Assert.Equal((byte)0xAB, bgPx[w * 4]);
            var (cb, cg, cr, ca) = ReadJsonBgra(proc.GetProperty("expectedCenterBgra"));
            int centerIdx = (h / 2) * stride + (w / 2) * 4;
            Assert.Equal((cb, cg, cr, ca), (bgPx[centerIdx], bgPx[centerIdx + 1], bgPx[centerIdx + 2], bgPx[centerIdx + 3]));
            var (kb, kg, kr, ka) = ReadJsonBgra(proc.GetProperty("expectedCornerBgra"));
            Assert.Equal((kb, kg, kr, ka), (bgPx[0], bgPx[1], bgPx[2], bgPx[3]));
        }
    }

    [Fact]
    public async Task FastBlur_And_SubjectAwareBlur_ManagedWrappers_ProduceFrozenBitmaps()
    {
        Assert.Null(await FastBlurService.GetBlurredImageAsync(null!, 128, 8));
        Assert.Null(await SubjectAwareBlurService.GetSubjectBlurredAsync(null!, null));

        var src = CreateFrozenBitmap(128, 64, CreateSolidBgra(128, 64, 512, 100, 100, 100, 255), 512);
        var blurred = await FastBlurService.GetBlurredImageAsync(src, 128, 4);
        Assert.NotNull(blurred);
        Assert.True(blurred.IsFrozen);
        Assert.Equal(128, blurred.PixelWidth);
        Assert.Equal(64, blurred.PixelHeight);

        var subjectBlurred = await SubjectAwareBlurService.GetSubjectBlurredAsync(
            src, new SubjectBounds(0.5f, 0.5f, 0.3f, 0.4f, 0.9f, 0), 128, 8, 2);
        Assert.NotNull(subjectBlurred);
        Assert.True(subjectBlurred.IsFrozen);

        var fallbackBlurred = await SubjectAwareBlurService.GetSubjectBlurredAsync(src, null, 128, 4);
        Assert.NotNull(fallbackBlurred);
        Assert.True(fallbackBlurred.IsFrozen);
    }

    // =========================================================================
    // 4. ThumbnailHeuristics
    // =========================================================================

    [Fact]
    public unsafe void ThumbnailHeuristics_Profile24x24_And_SmtcDecisions_MatchGolden()
    {
        using var doc = LoadGolden("thumbnail-heuristics-cases.json");

        foreach (var c in doc.RootElement.GetProperty("profile24x24").EnumerateArray())
        {
            const int side = 24;
            const int total = side * side;
            string pattern = c.GetProperty("pattern").GetString()!;
            byte[] px;
            if (pattern == "solid")
            {
                var (b, g, r, a) = ReadJsonBgra(c.GetProperty("bgra"));
                px = CreateSolidBgra(side, side, side * 4, b, g, r, a);
            }
            else
            {
                int transparentCount = c.GetProperty("transparentCount").GetInt32();
                px = new byte[total * 4];
                for (int y = 0; y < side; y++)
                {
                    for (int x = 0; x < side; x++)
                    {
                        int pIdx = y * side + x;
                        int i = pIdx * 4;
                        px[i] = (byte)(((x + y) * 17) & 0xFF);
                        px[i + 1] = (byte)((y * 11) & 0xFF);
                        px[i + 2] = (byte)((x * 11) & 0xFF);
                        px[i + 3] = pIdx < transparentCount ? (byte)100 : (byte)255;
                    }
                }
            }

            byte r0 = 99, r1 = 99;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_thumbnail_has_placeholder_profile(p, px.Length, total, 0, &r0));
                Assert.Equal(VnOk, vn_thumbnail_has_placeholder_profile(p, px.Length, total, 1, &r1));
            }
            Assert.Equal(c.GetProperty("expectedRejectSimpleFalse").GetByte(), r0);
            Assert.Equal(c.GetProperty("expectedRejectSimpleTrue").GetByte(), r1);
        }

        foreach (var c in doc.RootElement.GetProperty("smtcDecisions").EnumerateArray())
        {
            var inputs = new VnSmtcThumbnailInputs
            {
                IsYouTubeLikeSource = c.GetProperty("isYouTubeLike").GetBoolean() ? (byte)1 : (byte)0,
                IsSoundCloudSource = c.GetProperty("isSoundCloud").GetBoolean() ? (byte)1 : (byte)0,
                IsBrowserOrYouTubePlatform = c.GetProperty("isBrowserOrYtPlatform").GetBoolean() ? (byte)1 : (byte)0,
                IsBrowserSession = c.GetProperty("isBrowserSession").GetBoolean() ? (byte)1 : (byte)0,
                TrackChanged = c.GetProperty("trackChanged").GetBoolean() ? (byte)1 : (byte)0,
                BrowserSessionChanged = c.GetProperty("browserSessionChanged").GetBoolean() ? (byte)1 : (byte)0,
                HasVerifiedYouTubeThumb = c.GetProperty("hasVerifiedYt").GetBoolean() ? (byte)1 : (byte)0,
                HasVerifiedSoundCloudThumb = c.GetProperty("hasVerifiedSc").GetBoolean() ? (byte)1 : (byte)0,
                LikelySoundCloudArtwork = c.GetProperty("likelyScArtwork").GetBoolean() ? (byte)1 : (byte)0,
                RecentTrackChange = c.GetProperty("recentTrackChange").GetBoolean() ? (byte)1 : (byte)0,
                CachedThumbnailIsNull = c.GetProperty("cachedNull").GetBoolean() ? (byte)1 : (byte)0,
                PixelWidth = c.GetProperty("w").GetInt32(),
                PixelHeight = c.GetProperty("h").GetInt32(),
            };
            int decision = -1;
            Assert.Equal(VnOk, vn_thumbnail_decide_smtc(&inputs, &decision));
            Assert.Equal(c.GetProperty("expected").GetInt32(), decision);

            var managedDecision = ThumbnailHeuristics.DecideSmtcThumbnail(new ThumbnailHeuristics.SmtcThumbnailInputs
            {
                IsYouTubeLikeSource = inputs.IsYouTubeLikeSource != 0,
                IsSoundCloudSource = inputs.IsSoundCloudSource != 0,
                IsBrowserOrYouTubePlatform = inputs.IsBrowserOrYouTubePlatform != 0,
                IsBrowserSession = inputs.IsBrowserSession != 0,
                TrackChanged = inputs.TrackChanged != 0,
                BrowserSessionChanged = inputs.BrowserSessionChanged != 0,
                HasVerifiedYouTubeThumb = inputs.HasVerifiedYouTubeThumb != 0,
                HasVerifiedSoundCloudThumb = inputs.HasVerifiedSoundCloudThumb != 0,
                LikelySoundCloudArtwork = inputs.LikelySoundCloudArtwork != 0,
                RecentTrackChange = inputs.RecentTrackChange != 0,
                CachedThumbnailIsNull = inputs.CachedThumbnailIsNull != 0,
                PixelWidth = inputs.PixelWidth,
                PixelHeight = inputs.PixelHeight,
            });
            Assert.Equal((ThumbnailHeuristics.SmtcThumbnailDecision)decision, managedDecision);
        }

        // Managed bitmap heuristics
        Assert.True(ThumbnailHeuristics.IsLikelyPlaceholderThumbnail(null));
        Assert.False(ThumbnailHeuristics.IsLikelyArtworkCandidate(null));
        var nonSquare = CreateFrozenBitmap(160, 90, CreateSolidBgra(160, 90, 640, 230, 230, 230, 255), 640);
        Assert.False(ThumbnailHeuristics.IsLikelyPlaceholderThumbnail(nonSquare));
        Assert.False(ThumbnailHeuristics.IsLikelyArtworkCandidate(nonSquare));
        var flatLightSquare = CreateFrozenBitmap(200, 200, CreateSolidBgra(200, 200, 800, 230, 230, 230, 255), 800);
        Assert.True(ThumbnailHeuristics.IsLikelyPlaceholderThumbnail(flatLightSquare));
        Assert.True(ThumbnailHeuristics.HasLowEntropyMonochromeProfile(flatLightSquare));
    }

    // =========================================================================
    // 5. SmartCrop Preprocess, YOLOX Decode+NMS, Policy, Saliency/Text
    // =========================================================================

    [Fact]
    public unsafe void SmartCrop_Preprocess_YoloxDecodeNms_Policy_And_Saliency_MatchGolden()
    {
        using var doc = LoadGolden("smartcrop-cases.json");
        const int Side = 416;
        const int Plane = Side * Side;
        float[] tensor = new float[3 * Plane];

        // Preprocess
        foreach (var c in doc.RootElement.GetProperty("preprocess").EnumerateArray())
        {
            int w = c.GetProperty("width").GetInt32();
            int h = c.GetProperty("height").GetInt32();
            int stride = c.GetProperty("stride").GetInt32();
            var (b, g, r, a) = ReadJsonBgra(c.GetProperty("bgra"));
            byte[] px = CreateSolidBgra(w, h, stride, b, g, r, a);

            float scale = 0;
            fixed (byte* pp = px)
            fixed (float* pt = tensor)
            {
                Assert.Equal(VnOk, vn_smartcrop_preprocess_bgra32(pp, px.Length, w, h, stride, pt, tensor.Length, &scale));
            }
            Assert.Equal((double)c.GetProperty("expectedScale").GetSingle(), (double)scale, 4);

            int actW = c.GetProperty("expectedActiveW").GetInt32();
            int actH = c.GetProperty("expectedActiveH").GetInt32();
            // Active top-left pixel across B, G, R planes
            Assert.Equal((double)b, (double)tensor[0], 2);
            Assert.Equal((double)g, (double)tensor[Plane], 2);
            Assert.Equal((double)r, (double)tensor[2 * Plane], 2);
            // Active bottom-right pixel
            int lastActive = (actH - 1) * Side + (actW - 1);
            Assert.Equal((double)b, (double)tensor[lastActive], 2);
            Assert.Equal((double)g, (double)tensor[Plane + lastActive], 2);
            Assert.Equal((double)r, (double)tensor[2 * Plane + lastActive], 2);
            // Letterbox padding is 114.0f
            if (actH < Side)
            {
                int padIdx = actH * Side;
                Assert.Equal(114.0f, tensor[padIdx]);
                Assert.Equal(114.0f, tensor[Plane + padIdx]);
                Assert.Equal(114.0f, tensor[2 * Plane + padIdx]);
            }
            if (actW < Side)
            {
                int padIdx = actW;
                Assert.Equal(114.0f, tensor[padIdx]);
                Assert.Equal(114.0f, tensor[Plane + padIdx]);
                Assert.Equal(114.0f, tensor[2 * Plane + padIdx]);
            }
        }

        // YOLOX Decode + NMS
        var yolox = doc.RootElement.GetProperty("yoloxDecodeAndNms");
        float[] rawOutput = new float[3549 * 85];
        foreach (var anchor in yolox.GetProperty("anchors").EnumerateArray())
        {
            int idx = anchor.GetProperty("index").GetInt32();
            int offset = idx * 85;
            rawOutput[offset + 0] = anchor.GetProperty("rawCx").GetSingle();
            rawOutput[offset + 1] = anchor.GetProperty("rawCy").GetSingle();
            rawOutput[offset + 2] = anchor.GetProperty("rawW").GetSingle();
            rawOutput[offset + 3] = anchor.GetProperty("rawH").GetSingle();
            rawOutput[offset + 4] = anchor.GetProperty("objectness").GetSingle();
            int classId = anchor.GetProperty("classId").GetInt32();
            rawOutput[offset + 5 + classId] = anchor.GetProperty("classScore").GetSingle();
        }

        VnCoreDetection[] decoded = new VnCoreDetection[16];
        int rawCount = -1, nmsCount = -1;
        int yImgW = yolox.GetProperty("imgWidth").GetInt32();
        int yImgH = yolox.GetProperty("imgHeight").GetInt32();
        float yScale = yolox.GetProperty("scale").GetSingle();
        fixed (float* pb = rawOutput)
        fixed (VnCoreDetection* pd = decoded)
        {
            Assert.Equal(VnOk, vn_smartcrop_parse_yolox_and_nms(pb, yImgW, yImgH, yScale, pd, decoded.Length, &rawCount, &nmsCount));
        }
        Assert.Equal(yolox.GetProperty("expectedRawCount").GetInt32(), rawCount);
        Assert.Equal(yolox.GetProperty("expectedNmsCount").GetInt32(), nmsCount);

        var exp0 = ParseDetection(yolox.GetProperty("expectedFirst"));
        Assert.Equal(exp0.ClassId, decoded[0].ClassId);
        Assert.Equal((double)exp0.Confidence, (double)decoded[0].Confidence, 4);
        Assert.Equal((double)exp0.X1, (double)decoded[0].X1, 3);
        Assert.Equal((double)exp0.Y1, (double)decoded[0].Y1, 3);
        Assert.Equal((double)exp0.X2, (double)decoded[0].X2, 3);
        Assert.Equal((double)exp0.Y2, (double)decoded[0].Y2, 3);

        var exp1 = ParseDetection(yolox.GetProperty("expectedSecond"));
        Assert.Equal(exp1.ClassId, decoded[1].ClassId);
        Assert.Equal((double)exp1.Confidence, (double)decoded[1].Confidence, 4);
        Assert.Equal((double)exp1.X1, (double)decoded[1].X1, 2);
        Assert.Equal((double)exp1.Y1, (double)decoded[1].Y1, 2);
        Assert.Equal((double)exp1.X2, (double)decoded[1].X2, 2);
        Assert.Equal((double)exp1.Y2, (double)decoded[1].Y2, 2);

        // Policy
        var policy = doc.RootElement.GetProperty("policy");
        {
            var sp = policy.GetProperty("singlePersonCrop");
            var person = ParseDetection(sp.GetProperty("person"));
            VnCoreRect rect = default;
            Assert.Equal(VnOk, vn_smartcrop_get_single_person_crop_rect(
                &person, sp.GetProperty("imgWidth").GetInt32(), sp.GetProperty("imgHeight").GetInt32(),
                sp.GetProperty("targetSize").GetInt32(), &rect));
            var exp = sp.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));
        }
        {
            var gp = policy.GetProperty("groupPersonCrop");
            var pArr = gp.GetProperty("persons");
            VnCoreDetection[] persons = [ParseDetection(pArr[0]), ParseDetection(pArr[1])];
            VnCoreRect rect = default;
            fixed (VnCoreDetection* pp = persons)
            {
                Assert.Equal(VnOk, vn_smartcrop_get_group_person_crop_rect(
                    pp, persons.Length, gp.GetProperty("imgWidth").GetInt32(), gp.GetProperty("imgHeight").GetInt32(),
                    gp.GetProperty("targetSize").GetInt32(), &rect));
            }
            var exp = gp.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));
        }
        {
            var pr = policy.GetProperty("portraitCrop");
            var face = ParseDetection(pr.GetProperty("face"));
            VnCoreRect rect = default;
            Assert.Equal(VnOk, vn_smartcrop_get_portrait_crop_rect(
                &face, pr.GetProperty("imgWidth").GetInt32(), pr.GetProperty("imgHeight").GetInt32(), &rect));
            var exp = pr.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));
        }
        {
            var bo = policy.GetProperty("bestObjectCrop");
            var oArr = bo.GetProperty("objects");
            VnCoreDetection[] objects = [ParseDetection(oArr[0]), ParseDetection(oArr[1])];
            VnCoreRect rect = default;
            fixed (VnCoreDetection* po = objects)
            {
                Assert.Equal(VnOk, vn_smartcrop_get_best_object_crop_rect(
                    po, objects.Length, bo.GetProperty("imgWidth").GetInt32(), bo.GetProperty("imgHeight").GetInt32(),
                    bo.GetProperty("targetSize").GetInt32(), &rect));
            }
            var exp = bo.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));
        }
        {
            var tr = policy.GetProperty("translateCrop");
            var sArr = tr.GetProperty("src");
            VnCoreDetection[] src = [ParseDetection(sArr[0]), ParseDetection(sArr[1])];
            VnCoreDetection[] dst = new VnCoreDetection[4];
            int written = -1;
            fixed (VnCoreDetection* ps = src, pd = dst)
            {
                Assert.Equal(VnOk, vn_smartcrop_translate_crop_detections(
                    ps, src.Length,
                    tr.GetProperty("cropX").GetInt32(), tr.GetProperty("cropY").GetInt32(),
                    tr.GetProperty("cropWidth").GetInt32(), tr.GetProperty("cropHeight").GetInt32(),
                    pd, dst.Length, &written));
            }
            Assert.Equal(tr.GetProperty("expectedWritten").GetInt32(), written);
            var expT = ParseDetection(tr.GetProperty("expectedFirst"));
            Assert.Equal((expT.X1, expT.Y1, expT.X2, expT.Y2, expT.ClassId),
                (dst[0].X1, dst[0].Y1, dst[0].X2, dst[0].Y2, dst[0].ClassId));
        }

        // SelectSingleProminentPerson, PartitionHybridCandidates, SelectPortraitFace, FindBestSubjectBounds
        VnCoreDetection[] mixed =
        [
            new() { X1 = 10, Y1 = 10, X2 = 60, Y2 = 120, Confidence = 0.8f, ClassId = 0 },
            new() { X1 = 200, Y1 = 20, X2 = 250, Y2 = 100, Confidence = 0.2f, ClassId = 0 },
            new() { X1 = 100, Y1 = 50, X2 = 150, Y2 = 110, Confidence = 0.9f, ClassId = 2 },
        ];
        VnCoreDetection prominent = default;
        byte foundProminent = 0;
        VnCoreDetection[] candidates = new VnCoreDetection[3];
        int pCnt = 0, oCnt = 0, kCnt = 0;
        byte isPersonMode = 0;
        VnSubjectBounds bestBounds = default;
        byte foundBounds = 0;
        fixed (VnCoreDetection* pm = mixed, pc = candidates)
        {
            Assert.Equal(VnOk, vn_smartcrop_select_single_prominent_person(pm, mixed.Length, &prominent, &foundProminent));
            Assert.Equal((byte)1, foundProminent);
            Assert.Equal(0.8f, prominent.Confidence);

            Assert.Equal(VnOk, vn_smartcrop_partition_hybrid_candidates(pm, mixed.Length, pc, candidates.Length, &pCnt, &oCnt, &kCnt, &isPersonMode));
            Assert.Equal(2, pCnt);
            Assert.Equal(1, oCnt);
            Assert.Equal(1, kCnt);
            Assert.Equal((byte)1, isPersonMode);

            Assert.Equal(VnOk, vn_smartcrop_find_best_subject_bounds(pm, mixed.Length, 400, 200, &bestBounds, &foundBounds));
            Assert.Equal((byte)1, foundBounds);
            Assert.Equal(0, bestBounds.ClassId);
        }

        VnCoreRect[] faces =
        [
            new() { X = 20, Y = 20, Width = 10, Height = 10 },
            new() { X = 12, Y = 12, Width = 12, Height = 12 }, // inside person [10..60, 10..120] at scale 0.5 -> [24..48, 24..48]
        ];
        VnCoreDetection bestFace = default;
        byte foundFace = 0;
        fixed (VnCoreRect* pf = faces)
        {
            Assert.Equal(VnOk, vn_smartcrop_select_portrait_face(pf, faces.Length, 0.5, &prominent, &bestFace, &foundFace));
        }
        Assert.Equal((byte)1, foundFace);
        Assert.Equal(24.0f, bestFace.X1);
        Assert.Equal(48.0f, bestFace.X2);

        // Saliency & Text Crop
        var sal = doc.RootElement.GetProperty("saliencyAndText");
        {
            var u = sal.GetProperty("uniformSaliencyCrop");
            int w = u.GetProperty("w").GetInt32(), h = u.GetProperty("h").GetInt32();
            byte[] px = CreateSolidBgra(w, h, w * 4, 128, 128, 128, 255);
            VnCoreRect rect = default;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_smartcrop_compute_saliency_crop_rect(
                    p, w, h, w * 4, u.GetProperty("imgWidth").GetInt32(), u.GetProperty("imgHeight").GetInt32(),
                    u.GetProperty("targetSize").GetInt32(), &rect));
            }
            var exp = u.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));

            VnSubjectBounds salBounds = default;
            byte salFound = 99;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_smartcrop_compute_saliency_subject_bounds(p, w, h, w * 4, &salBounds, &salFound));
            }
            Assert.Equal((byte)0, salFound);
        }
        {
            var ch = sal.GetProperty("centerHotspotSaliencyCrop");
            int w = ch.GetProperty("w").GetInt32(), h = ch.GetProperty("h").GetInt32();
            byte[] px = CreateSolidBgra(w, h, w * 4, 0, 0, 0, 255);
            for (int y = 12; y < 20; y++)
            {
                for (int x = 12; x < 20; x++)
                {
                    int i = (y * w + x) * 4;
                    if (((x + y) & 1) == 0)
                    {
                        px[i] = 0; px[i + 1] = 0; px[i + 2] = 255; px[i + 3] = 255;
                    }
                    else
                    {
                        px[i] = 0; px[i + 1] = 255; px[i + 2] = 0; px[i + 3] = 255;
                    }
                }
            }
            VnCoreRect rect = default;
            VnSubjectBounds salBounds = default;
            byte salFound = 0;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_smartcrop_compute_saliency_crop_rect(
                    p, w, h, w * 4, ch.GetProperty("imgWidth").GetInt32(), ch.GetProperty("imgHeight").GetInt32(),
                    ch.GetProperty("targetSize").GetInt32(), &rect));
                Assert.Equal(VnOk, vn_smartcrop_compute_saliency_subject_bounds(p, w, h, w * 4, &salBounds, &salFound));
            }
            var exp = ch.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));
            Assert.Equal((byte)1, salFound);
            Assert.InRange(salBounds.CenterX, 0.4f, 0.6f);
            Assert.InRange(salBounds.CenterY, 0.4f, 0.6f);
        }
        {
            var txt = sal.GetProperty("textStripRightTop");
            int w = txt.GetProperty("w").GetInt32(), h = txt.GetProperty("h").GetInt32();
            byte[] px = CreateSolidBgra(w, h, w * 4, 128, 128, 128, 255);
            for (int y = 16; y < 24; y++)
            {
                for (int x = 48; x < 64; x++)
                {
                    byte v = ((x + y) & 1) == 0 ? (byte)255 : (byte)0;
                    int i = (y * w + x) * 4;
                    px[i] = v; px[i + 1] = v; px[i + 2] = v; px[i + 3] = 255;
                }
            }
            VnCoreRect rect = default;
            byte found = 99;
            fixed (byte* p = px)
            {
                Assert.Equal(VnOk, vn_smartcrop_try_detect_text_crop_rect(
                    p, w, h, w * 4, txt.GetProperty("imgWidth").GetInt32(), txt.GetProperty("imgHeight").GetInt32(),
                    txt.GetProperty("cropSize").GetInt32(), &rect, &found));
            }
            Assert.Equal(txt.GetProperty("expectedFound").GetByte(), found);
            var exp = txt.GetProperty("expected");
            Assert.Equal((exp[0].GetInt32(), exp[1].GetInt32(), exp[2].GetInt32(), exp[3].GetInt32()),
                (rect.X, rect.Y, rect.Width, rect.Height));
        }

        // Managed SmartThumbnailCropService (saliency + static helpers, without requiring ONNX)
        using var svc = new SmartThumbnailCropService();
        var landscapeBmp = CreateFrozenBitmap(320, 180, CreateSolidBgra(320, 180, 1280, 120, 120, 120, 255), 1280);
        var managedCrop = svc.GetSmartCropRect(landscapeBmp, 120, useObjectDetection: false);
        Assert.NotNull(managedCrop);
        Assert.Equal(120, managedCrop.Value.Width);
        Assert.Equal(120, managedCrop.Value.Height);
        Assert.NotNull(SmartThumbnailCropService.Analyze(landscapeBmp, 120));
        svc.ClearCaches();
    }

    // =========================================================================
    // 6. Error / Invalid Args, VN_ERR_BUFFER_TOO_SMALL, Empty / Zero / Boundary
    // =========================================================================

    [Fact]
    public unsafe void InvalidArgs_And_BufferTooSmall_ReturnExpectedStatusCodes()
    {
        byte[] dummy16 = new byte[64];
        byte[] scratch16 = new byte[64];
        float[] tensor = new float[3 * 416 * 416];
        VnCoreDetection[] dets = [new() { X1 = 10, Y1 = 10, X2 = 50, Y2 = 50, Confidence = 0.9f, ClassId = 0 }];
        VnCoreRect rect = default;
        VnSubjectBounds bounds = default;
        VnPaletteResult palette = default;
        byte flag = 0;
        int iOut = 0;
        uint uOut = 0;
        ulong ulOut = 0;
        double dOut = 0;
        float fOut = 0;

        fixed (byte* p = dummy16, ps = scratch16)
        fixed (float* pt = tensor)
        fixed (VnCoreDetection* pd = dets)
        {
            // DynamicIslandColorExtractor null out pointers
            Assert.Equal(VnErrInvalidArg, vn_dicolor_get_clamped_crop_rect(0, 0, 10, 10, 0, 10, 10, null, &iOut, &iOut, &iOut, &flag));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_get_adaptive_blur_opacity(0.5, 1.0, null));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_compute_brightness_dim(p, 64, 16, null));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_extract_advanced_palette(p, 16, 16, 64, null));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_to_hsl(0, 0, 0, null, &dOut, &dOut));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_hsl_to_color(0, 0, 0, null, &flag, &flag));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_get_relative_luminance(0, 0, 0, null));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_get_contrast_ratio(0, 0, 0, 0, 0, 0, null));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_ensure_text_on_dark_bg(0, 0, 0, 0, 0, 0, 4.5, null, &flag, &flag));
            Assert.Equal(VnErrInvalidArg, vn_dicolor_ensure_contrast(0, 0, 0, 0, 0, 0, 4.5, null, &flag, &flag));

            // Null/empty brightness dim returns VN_OK with 0.0
            Assert.Equal(VnOk, vn_dicolor_compute_brightness_dim(null, 0, 0, &dOut));
            Assert.Equal(0.0, dOut);
            // Invalid palette dimensions return VN_OK with monotone default
            Assert.Equal(VnOk, vn_dicolor_extract_advanced_palette(null, 16, 16, 64, &palette));
            Assert.Equal((byte)1, palette.IsMonotone);

            // LyricsBackgroundBrightness
            Assert.Equal(VnErrInvalidArg, vn_lyrics_brightness_apply(null, 4, &flag));
            Assert.Equal(VnErrInvalidArg, vn_lyrics_brightness_apply(p, 4, null));
            Assert.Equal(VnErrInvalidArg, vn_lyrics_brightness_apply(p, -1, &flag));
            Assert.Equal(VnOk, vn_lyrics_brightness_apply(p, 0, &flag));
            Assert.Equal((byte)0, flag);

            // ArtworkFingerprint
            Assert.Equal(VnErrInvalidArg, vn_artwork_fingerprint_compute(p, 4, 1, 1, 1, 1, null));
            Assert.Equal(VnErrInvalidArg, vn_artwork_fingerprint_compute(null, 4, 1, 1, 1, 1, &ulOut));
            Assert.Equal(VnErrInvalidArg, vn_artwork_fingerprint_compute(p, -1, 1, 1, 1, 1, &ulOut));

            // ArtworkFrameDetector
            Assert.Equal(VnErrInvalidArg, vn_artwork_frame_detect_white(null, 8, 8, 8, 8, &iOut, &iOut, &iOut, &iOut, &flag));
            Assert.Equal(VnErrInvalidArg, vn_artwork_frame_detect_white(p, 7, 8, 8, 8, &iOut, &iOut, &iOut, &iOut, &flag));
            Assert.Equal(VnErrInvalidArg, vn_artwork_frame_detect_any(p, 8, 7, 8, 8, &iOut, &iOut, &iOut, &iOut, &flag));
            Assert.Equal(VnErrInvalidArg, vn_artwork_frame_detect_any(p, 8, 8, 0, 8, &iOut, &iOut, &iOut, &iOut, &flag));
            Assert.Equal(VnErrInvalidArg, vn_artwork_frame_detect_any(p, 8, 8, 8, 8, &iOut, &iOut, &iOut, &iOut, null));

            // ArtworkIconCrop
            Assert.Equal(VnErrInvalidArg, vn_appnotify_compute_icon_crop_bounds(null, 4, 4, 16, 0, &rect, &flag, &flag));
            Assert.Equal(VnErrInvalidArg, vn_appnotify_compute_icon_crop_bounds(p, 0, 4, 16, 0, &rect, &flag, &flag));
            Assert.Equal(VnErrInvalidArg, vn_appnotify_compute_icon_crop_bounds(p, 4, 4, 12, 0, &rect, &flag, &flag));
            Assert.Equal(VnErrInvalidArg, vn_appnotify_compute_icon_crop_bounds(p, 4, 4, 16, 0, null, &flag, &flag));

            // FastBlur
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_get_window_reciprocal(0, &uOut));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_get_window_reciprocal(514, &uOut));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_get_window_reciprocal(3, null));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_darken_pixels(null, 4, 0.5f));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_darken_pixels(p, -1, 0.5f));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_darken_pixels(p, 4, float.NaN));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_box_horizontal(null, ps, 4, 4, 1));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_box_horizontal(p, ps, 4, 4, 257));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_box_vertical(p, ps, 0, 4, 1));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_process_bgra32(p, ps, 4, 4, 1, -1, 0.5f));
            Assert.Equal(VnErrInvalidArg, vn_fast_blur_process_bgra32(p, ps, 4, 4, 1, 1, float.PositiveInfinity));

            // SubjectAwareBlur
            Assert.Equal(VnErrInvalidArg, vn_subject_blur_brighten(null, 4, 1.0f));
            Assert.Equal(VnErrInvalidArg, vn_subject_blur_brighten(p, -1, 1.0f));
            Assert.Equal(VnErrInvalidArg, vn_subject_blur_composite(null, ps, 0.5f, 0.5f, 0.3f, 0.3f, 4, 4, 16));
            Assert.Equal(VnErrInvalidArg, vn_subject_blur_composite(p, ps, 0.5f, 0.5f, 0.3f, 0.3f, 4, 4, 12));
            Assert.Equal(VnErrInvalidArg, vn_subject_blur_process_bgra32(p, ps, null, 4, 4, 16, 0.5f, 0.5f, 0.3f, 0.3f, 1, 1, 0.8f, 1.0f));
            Assert.Equal(VnErrInvalidArg, vn_subject_blur_process_bgra32(p, ps, ps, 4, 4, 16, 0.5f, 0.5f, 0.3f, 0.3f, 257, 1, 0.8f, 1.0f));

            // ThumbnailHeuristics
            Assert.Equal(VnErrInvalidArg, vn_thumbnail_has_placeholder_profile(p, 64, 16, 0, null));
            Assert.Equal(VnOk, vn_thumbnail_has_placeholder_profile(null, 0, 0, 0, &flag));
            Assert.Equal((byte)0, flag);
            Assert.Equal(VnErrInvalidArg, vn_thumbnail_decide_smtc(null, &iOut));

            // SmartCrop Preprocess & Policy
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_preprocess_bgra32(null, 64, 4, 4, 16, pt, tensor.Length, &fOut));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_preprocess_bgra32(p, 60, 4, 4, 16, pt, tensor.Length, &fOut));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_preprocess_bgra32(p, 64, 4, 4, 16, pt, tensor.Length - 1, &fOut));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_select_single_prominent_person(pd, 1, null, &flag));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_select_single_prominent_person(null, 1, pd, &flag));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_translate_crop_detections(pd, 1, 0, 0, 100, 100, pd, 1, null));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_partition_hybrid_candidates(pd, 1, pd, 1, null, &iOut, &iOut, &flag));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_select_portrait_face(null, 1, 1.0, pd, pd, &flag));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_apply_nms(pd, 1, pd, 1, null));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_parse_yolox_and_nms(null, 416, 416, 1.0f, pd, 1, &iOut, &iOut));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_parse_yolox_and_nms(pt, 416, 416, 0.0f, pd, 1, &iOut, &iOut));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_parse_yolox_and_nms(pt, 416, 416, float.NaN, pd, 1, &iOut, &iOut));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_find_best_subject_bounds(pd, 1, 100, 100, null, &flag));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_get_portrait_crop_rect(null, 100, 100, &rect));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_get_single_person_crop_rect(pd, 0, 100, 100, &rect));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_get_group_person_crop_rect(pd, 0, 100, 100, 100, &rect));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_get_best_object_crop_rect(pd, 0, 100, 100, 100, &rect));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_compute_saliency_crop_rect(p, 7, 8, 28, 100, 100, 80, &rect));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_compute_saliency_subject_bounds(p, 7, 8, 28, &bounds, &flag));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_try_detect_text_crop_rect(p, 7, 8, 28, 100, 100, 80, &rect, &flag));

            // VN_ERR_BUFFER_TOO_SMALL cases
            int count = -1;
            Assert.Equal(VnErrBufferTooSmall, vn_smartcrop_apply_nms(pd, 1, pd, 0, &count));
            Assert.Equal(1, count);
            Assert.Equal(VnErrBufferTooSmall, vn_smartcrop_apply_nms(pd, 1, null, 1, &count));

            int written = -1;
            Assert.Equal(VnErrBufferTooSmall, vn_smartcrop_translate_crop_detections(pd, 1, 0, 0, 100, 100, pd, 0, &written));
            Assert.Equal(0, written);

            int pCnt = 0, oCnt = 0, kCnt = 0;
            Assert.Equal(VnErrBufferTooSmall, vn_smartcrop_partition_hybrid_candidates(pd, 1, pd, 0, &pCnt, &oCnt, &kCnt, &flag));
        }

        // ParseYoloxAndNms VN_ERR_BUFFER_TOO_SMALL when out_cap < nms_count
        float[] yoloxBuf = new float[3549 * 85];
        yoloxBuf[3425 * 85 + 4] = 0.9f;
        yoloxBuf[3425 * 85 + 5] = 0.9f;
        int rawC = -1, nmsC = -1;
        fixed (float* py = yoloxBuf)
        {
            Assert.Equal(VnErrBufferTooSmall, vn_smartcrop_parse_yolox_and_nms(py, 416, 208, 1.0f, null, 0, &rawC, &nmsC));
        }
        Assert.Equal(1, rawC);
        Assert.Equal(1, nmsC);
    }

    // =========================================================================
    // 7. Huge / Boundary Inputs & Large Batches
    // =========================================================================

    [Fact]
    public unsafe void Huge1024x1024Image_And_LargeDetectionBatch_SucceedDeterministically()
    {
        const int Size = 1024;
        const int Stride = Size * 4;
        int byteCount = Size * Stride;

        byte[] img = ArrayPool<byte>.Shared.Rent(byteCount);
        byte[] scratch = ArrayPool<byte>.Shared.Rent(byteCount);
        byte[] subLayer = ArrayPool<byte>.Shared.Rent(byteCount);
        try
        {
            for (int i = 0; i < byteCount; i += 4)
            {
                img[i] = 0;
                img[i + 1] = 200;
                img[i + 2] = 40;
                img[i + 3] = 255;
            }

            VnPaletteResult pal = default;
            byte modified = 0;
            VnCoreRect iconCrop = default;
            byte hasOpaque = 0, shouldCrop = 0;
            float[] tensor = new float[3 * 416 * 416];
            float scale = 0;

            fixed (byte* pImg = img, pScr = scratch, pSub = subLayer)
            fixed (float* pTen = tensor)
            {
                Assert.Equal(VnOk, vn_dicolor_extract_advanced_palette(pImg, Size, Size, Stride, &pal));
                Assert.Equal((byte)0, pal.IsMonotone);

                Assert.Equal(VnOk, vn_appnotify_compute_icon_crop_bounds(pImg, Size, Size, Stride, 0, &iconCrop, &hasOpaque, &shouldCrop));
                Assert.Equal((byte)1, hasOpaque);
                Assert.Equal((byte)0, shouldCrop);
                Assert.Equal(Size, iconCrop.Width);

                Assert.Equal(VnOk, vn_smartcrop_preprocess_bgra32(pImg, byteCount, Size, Size, Stride, pTen, tensor.Length, &scale));
                Assert.Equal(416.0f / 1024.0f, scale, 6);

                // Boundary max radius = 256 for FastBlur and SubjectAwareBlur
                Assert.Equal(VnOk, vn_fast_blur_process_bgra32(pImg, pScr, Size, Size, 256, 1, 0.5f));
                Assert.Equal((byte)100, img[1]);
                Assert.Equal((byte)20, img[2]);

                Assert.Equal(VnOk, vn_subject_blur_process_bgra32(pImg, pSub, pScr, Size, Size, Stride, 0.5f, 0.5f, 0.4f, 0.4f, 256, 256, 0.5f, 1.5f));
                Assert.Equal((byte)255, img[3]);

                Assert.Equal(VnOk, vn_lyrics_brightness_apply(pImg, byteCount, &modified));
                Assert.Equal((byte)1, modified);
            }
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(img);
            ArrayPool<byte>.Shared.Return(scratch);
            ArrayPool<byte>.Shared.Return(subLayer);
        }

        // Large batch of 3549 detections through NMS and hybrid partition
        const int BatchSize = 3549;
        var batch = new VnCoreDetection[BatchSize];
        var nmsOut = new VnCoreDetection[BatchSize];
        var partOut = new VnCoreDetection[BatchSize];
        for (int i = 0; i < BatchSize; i++)
        {
            batch[i] = new VnCoreDetection
            {
                X1 = 10,
                Y1 = 10,
                X2 = 60,
                Y2 = 60,
                Confidence = 0.5f + (i % 40) * 0.01f,
                ClassId = i % 5,
            };
        }

        int nmsWritten = 0, pCnt = 0, oCnt = 0, kCnt = 0;
        byte isPerson = 0;
        fixed (VnCoreDetection* pb = batch, pn = nmsOut, pp = partOut)
        {
            Assert.Equal(VnOk, vn_smartcrop_apply_nms(pb, BatchSize, pn, BatchSize, &nmsWritten));
            Assert.Equal(5, nmsWritten);
            Assert.Equal(VnOk, vn_smartcrop_partition_hybrid_candidates(pb, BatchSize, pp, BatchSize, &pCnt, &oCnt, &kCnt, &isPerson));
            Assert.Equal((byte)1, isPerson);
            Assert.True(pCnt > 0 && oCnt > 0 && kCnt > 0);
        }
    }

    // =========================================================================
    // 8. Concurrent Parallel.For Execution
    // =========================================================================

    [Fact]
    public unsafe void ConcurrentCalls_AreThreadSafeAcrossImagingAndColorExports()
    {
        var previousCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            Parallel.For(0, 24, i =>
            {
                // Palette
                byte[] red = CreateSolidBgra(16, 16, 64, 0, 0, 255, 255);
                VnPaletteResult pal = default;
                fixed (byte* p = red)
                {
                    Assert.Equal(VnOk, vn_dicolor_extract_advanced_palette(p, 16, 16, 64, &pal));
                }
                Assert.Equal((byte)255, pal.PrimaryR);

                // Brightness
                byte[] dark = CreateSolidBgra(8, 8, 32, 30, 60, 90, 255);
                byte mod = 0;
                fixed (byte* p = dark)
                {
                    Assert.Equal(VnOk, vn_lyrics_brightness_apply(p, dark.Length, &mod));
                }
                Assert.Equal((byte)1, mod);
                Assert.Equal((byte)97, dark[0]);

                // Fingerprint
                ulong hash = 0;
                fixed (byte* p = red)
                {
                    Assert.Equal(VnOk, vn_artwork_fingerprint_compute(p, red.Length, 16, 16, 16, 16, &hash));
                }
                Assert.Equal(ComputeReferenceFnv1a(16, 16, 16, 16, red), hash);

                // Frame detector
                byte[] solid = CreateSolidBgra(24, 24, 96, 100, 120, 140, 255);
                int fx = 0, fy = 0, fw = 0, fh = 0;
                byte fFound = 99;
                fixed (byte* p = solid)
                {
                    Assert.Equal(VnOk, vn_artwork_frame_detect_any(p, 24, 24, 48, 48, &fx, &fy, &fw, &fh, &fFound));
                }
                Assert.Equal((byte)0, fFound);

                // Blur
                byte[] blurPx = CreateSolidBgra(16, 16, 64, 100, 120, 140, 255);
                byte[] blurScr = new byte[blurPx.Length];
                fixed (byte* p = blurPx, ps = blurScr)
                {
                    Assert.Equal(VnOk, vn_fast_blur_process_bgra32(p, ps, 16, 16, 2, 2, 0.5f));
                }
                Assert.Equal((byte)50, blurPx[0]);

                // ThumbnailHeuristics
                byte[] th = CreateSolidBgra(24, 24, 96, 230, 230, 230, 255);
                byte hasProf = 0;
                fixed (byte* p = th)
                {
                    Assert.Equal(VnOk, vn_thumbnail_has_placeholder_profile(p, th.Length, 576, 0, &hasProf));
                }
                Assert.Equal((byte)1, hasProf);

                // SmartCrop Preprocess + Saliency
                float[] tensor = new float[3 * 416 * 416];
                float scale = 0;
                VnCoreRect sRect = default;
                fixed (byte* p = red)
                fixed (float* pt = tensor)
                {
                    Assert.Equal(VnOk, vn_smartcrop_preprocess_bgra32(p, red.Length, 16, 16, 64, pt, tensor.Length, &scale));
                    Assert.Equal(VnOk, vn_smartcrop_compute_saliency_crop_rect(p, 16, 16, 64, 200, 100, 80, &sRect));
                }
                Assert.Equal(26.0, (double)scale, 4);
                Assert.Equal(80, sRect.Width);
            });
        }
        finally
        {
            CultureInfo.CurrentCulture = previousCulture;
        }
    }

    // =========================================================================
    // 9. SmartCrop Session Lifecycle (Create / Infer / Destroy)
    // =========================================================================

    [Fact]
    public unsafe void SmartCropSession_CreateDestroy_CharacterizesInvalidMissingAndAvailableModel()
    {
        long handle = 0;
        byte usedDml = 0;
        string validDir = AppContext.BaseDirectory;
        string missingModel = Path.Combine(_tempRoot, "missing_yolox_nano.onnx");
        string corruptModel = Path.Combine(_tempRoot, "corrupt.onnx");
        File.WriteAllBytes(corruptModel, [0x01, 0x02, 0x03, 0x04]);

        fixed (char* pDir = validDir, pMissing = missingModel, pCorrupt = corruptModel)
        {
            // Invalid args
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(null, 5, pDir, validDir.Length, 0, &handle, &usedDml));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(pMissing, 0, pDir, validDir.Length, 0, &handle, &usedDml));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(pMissing, missingModel.Length, null, 5, 0, &handle, &usedDml));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(pMissing, missingModel.Length, pDir, 0, 0, &handle, &usedDml));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(pMissing, missingModel.Length, pDir, validDir.Length, 0, null, &usedDml));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(pMissing, missingModel.Length, pDir, validDir.Length, 0, &handle, null));

            string embeddedNul = "bad\0path.onnx";
            fixed (char* pNul = embeddedNul)
            {
                Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_create(pNul, embeddedNul.Length, pDir, validDir.Length, 0, &handle, &usedDml));
            }

            // Missing and corrupt model paths gracefully fail with VN_ERR_FAIL
            Assert.Equal(VnErrFail, vn_smartcrop_session_create(pMissing, missingModel.Length, pDir, validDir.Length, 0, &handle, &usedDml));
            Assert.Equal(0L, handle);
            Assert.Equal(VnErrFail, vn_smartcrop_session_create(pCorrupt, corruptModel.Length, pDir, validDir.Length, 0, &handle, &usedDml));
            Assert.Equal(0L, handle);
        }

        // Destroy on invalid/zero handles is a safe VN_OK no-op; infer on invalid handle is VN_ERR_INVALID_ARG
        Assert.Equal(VnOk, vn_smartcrop_session_destroy(0));
        Assert.Equal(VnOk, vn_smartcrop_session_destroy(987654321L));

        byte[] sampleImg = CreateSolidBgra(320, 180, 1280, 100, 140, 180, 255);
        VnCoreDetection[] inferOut = new VnCoreDetection[3549];
        int inferCount = -1;
        fixed (byte* pImg = sampleImg)
        fixed (VnCoreDetection* pDet = inferOut)
        {
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_infer(0, pImg, sampleImg.Length, 320, 180, 1280, pDet, inferOut.Length, &inferCount, &usedDml));
            Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_infer(987654321L, pImg, sampleImg.Length, 320, 180, 1280, pDet, 100, &inferCount, &usedDml));
        }

        // Verify real ONNX session create/infer/destroy cycle when Models/yolox_nano.onnx + onnxruntime.dll exist in test output
        string modelPath = Path.Combine(validDir, "Models", "yolox_nano.onnx");
        bool hasOrt = File.Exists(Path.Combine(validDir, "onnxruntime.dll")) ||
                      File.Exists(Path.Combine(validDir, "runtimes", "win-x64", "native", "onnxruntime.dll"));
        if (File.Exists(modelPath) && hasOrt)
        {
            fixed (char* pModel = modelPath, pDir = validDir)
            fixed (byte* pImg = sampleImg)
            fixed (VnCoreDetection* pDet = inferOut)
            {
                for (int cycle = 0; cycle < 4; cycle++)
                {
                    long sessionHandle = 0;
                    byte dml = 99;
                    Assert.Equal(VnOk, vn_smartcrop_session_create(pModel, modelPath.Length, pDir, validDir.Length, 0, &sessionHandle, &dml));
                    Assert.NotEqual(0L, sessionHandle);
                    Assert.Equal((byte)0, dml);

                    int count = -1;
                    byte inferDml = 99;
                    Assert.Equal(VnOk, vn_smartcrop_session_infer(
                        sessionHandle, pImg, sampleImg.Length, 320, 180, 1280,
                        pDet, inferOut.Length, &count, &inferDml));
                    Assert.InRange(count, 0, 3549);
                    Assert.Equal((byte)0, inferDml);

                    Assert.Equal(VnOk, vn_smartcrop_session_destroy(sessionHandle));
                    // Handle is no longer valid after destroy
                    Assert.Equal(VnErrInvalidArg, vn_smartcrop_session_infer(
                        sessionHandle, pImg, sampleImg.Length, 320, 180, 1280,
                        pDet, inferOut.Length, &count, &inferDml));
                }
            }
        }
    }

    // =========================================================================
    // 10. ABI 2.2 POD Layout, SafeHandle Stress & DualBackendRouter Parity
    // =========================================================================

    [Fact]
    public unsafe void AbiV2_PodSizes_And_SafeHandles_And_ErrorPaths_Pass()
    {
        Assert.Equal(18, sizeof(ImagingNative.VnPaletteResult));
        Assert.Equal(18, Marshal.SizeOf<ImagingNative.VnPaletteResult>());
        Assert.Equal(16, sizeof(ImagingNative.VnCoreRect));
        Assert.Equal(16, Marshal.SizeOf<ImagingNative.VnCoreRect>());
        Assert.Equal(24, sizeof(ImagingNative.VnCoreDetection));
        Assert.Equal(24, Marshal.SizeOf<ImagingNative.VnCoreDetection>());
        Assert.Equal(24, sizeof(ImagingNative.VnSubjectBounds));
        Assert.Equal(24, Marshal.SizeOf<ImagingNative.VnSubjectBounds>());
        Assert.Equal(20, sizeof(ImagingNative.VnSmtcThumbnailInputs));
        Assert.Equal(20, Marshal.SizeOf<ImagingNative.VnSmtcThumbnailInputs>());
        Assert.Equal(40, sizeof(ImagingNative.VnSmartCropEngineConfig));
        Assert.Equal(40, Marshal.SizeOf<ImagingNative.VnSmartCropEngineConfig>());
        Assert.Equal(32, sizeof(ImagingNative.VnSmartCropSessionCreateReq));
        Assert.Equal(32, Marshal.SizeOf<ImagingNative.VnSmartCropSessionCreateReq>());
        Assert.Equal(40, sizeof(ImagingNative.VnSmartCropInferReq));
        Assert.Equal(40, Marshal.SizeOf<ImagingNative.VnSmartCropInferReq>());
        Assert.Equal(64, sizeof(ImagingNative.VnSmartCropAnalyzeReq));
        Assert.Equal(64, Marshal.SizeOf<ImagingNative.VnSmartCropAnalyzeReq>());
        Assert.Equal(72, sizeof(ImagingNative.VnSmartCropRequest));
        Assert.Equal(72, Marshal.SizeOf<ImagingNative.VnSmartCropRequest>());
        Assert.Equal(88, sizeof(ImagingNative.VnColorRequest));
        Assert.Equal(88, Marshal.SizeOf<ImagingNative.VnColorRequest>());
        Assert.Equal(32, sizeof(ImagingNative.VnColorResult));
        Assert.Equal(32, Marshal.SizeOf<ImagingNative.VnColorResult>());
        Assert.Equal(80, sizeof(ImagingNative.VnBlurRequest));
        Assert.Equal(80, Marshal.SizeOf<ImagingNative.VnBlurRequest>());
        Assert.Equal(40, sizeof(ImagingNative.VnArtworkDetectRequest));
        Assert.Equal(40, Marshal.SizeOf<ImagingNative.VnArtworkDetectRequest>());
        Assert.Equal(40, sizeof(ImagingNative.VnThumbnailEvalRequest));
        Assert.Equal(40, Marshal.SizeOf<ImagingNative.VnThumbnailEvalRequest>());

        // ABI 2.2 null/invalid-arg error paths
        ImagingNative.VnPaletteResult pal = default;
        ImagingNative.VnCoreRect rect = default;
        ImagingNative.VnColorResult col = default;
        ulong hash = 0;
        int dec = 0;
        byte flag = 0;
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_dicolor_extract_palette_v2(null, &pal));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_dicolor_clamp_crop_v2(null, &rect, &flag));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_dicolor_ensure_contrast_v2(null, &col));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_dicolor_eval_v2(null, &col));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_blur_process_bgra32_v2(null));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_artwork_frame_detect_v2(null, &rect, &flag));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_artwork_icon_crop_v2(null, &rect, &flag));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_artwork_fingerprint_v2(null, &hash));
        Assert.Equal(VnErrInvalidArg, ImagingNative.vn_smtc_thumbnail_crop_v2(null, &dec, &flag));
        Assert.Equal(VnOk, ImagingNative.vn_memory_trim_working_set());

        // Raw destroy error-path checks
        Assert.Equal(VnOk, SmartCropEngineSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, SmartCropEngineSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, SmartCropSessionSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, SmartCropSessionSafeHandle.DestroyRaw(-1));

        // Repeated SmartCropEngineSafeHandle create/use/dispose leak check
        string validDir = AppContext.BaseDirectory;
        string modelPath = Path.Combine(validDir, "Models", "yolox_nano.onnx");
        byte[] sampleImg = CreateSolidBgra(160, 96, 160 * 4, 90, 120, 150, 255);
        for (int i = 0; i < 64; i++)
        {
            using var engine = SmartCropEngineSafeHandle.Create(modelPath, validDir, 5000, 24, preferDml: false);
            Assert.False(engine.IsInvalid);
            fixed (byte* pImg = sampleImg)
            {
                var analyzeReq = new ImagingNative.VnSmartCropAnalyzeReq
                {
                    Pixels = (nint)pImg,
                    ByteLen = (uint)sampleImg.Length,
                    Width = 160,
                    Height = 96,
                    Stride = 160 * 4,
                    ArtworkFingerprint = (ulong)(i + 1),
                };
                Assert.False(engine.AnalyzeBgra32(in analyzeReq, out _));

                var cropReq = new ImagingNative.VnSmartCropRequest
                {
                    Analyze = analyzeReq,
                    TargetSquareSize = 96,
                    UseObjectDetection = 0,
                    Mode = ImagingNative.SmartCropModeCrop,
                };
                Assert.True(engine.CropBgra32(in cropReq, out ImagingNative.VnCoreRect outCrop));
                Assert.Equal(96, outCrop.Width);
                Assert.Equal(96, outCrop.Height);
            }

            engine.Unload(clearCaches: true);
        }

        // ObjectDisposedException checks after explicit disposal
        var disposedEngine = SmartCropEngineSafeHandle.Create(modelPath, validDir);
        disposedEngine.Dispose();
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.Unload(true));
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.AnalyzeBgra32(default, out _));
        Assert.Throws<ObjectDisposedException>(() => disposedEngine.CropBgra32(default, out _));

        // SmartCropSessionSafeHandle create/infer/cancel/dispose check when model + ORT exist
        bool hasOrt = File.Exists(Path.Combine(validDir, "onnxruntime.dll")) ||
                      File.Exists(Path.Combine(validDir, "runtimes", "win-x64", "native", "onnxruntime.dll"));
        if (File.Exists(modelPath) && hasOrt)
        {
            var dets = new ImagingNative.VnCoreDetection[SmartCropSessionSafeHandle.MinDetectionCapacity];
            for (int cycle = 0; cycle < 4; cycle++)
            {
                var (session, usedDml) = SmartCropSessionSafeHandle.Create(modelPath, validDir, preferDml: false);
                using (session)
                {
                    Assert.False(session.IsInvalid);
                    Assert.False(usedDml);
                    session.Cancel();
                    int count = session.Infer(sampleImg, 160, 96, 160 * 4, dets, out bool inferDml);
                    Assert.InRange(count, 0, dets.Length);
                    Assert.False(inferDml);
                }

                Assert.Throws<ObjectDisposedException>(() => session.Cancel());
                Assert.Throws<ObjectDisposedException>(() => session.Infer(sampleImg, 160, 96, 160 * 4, dets, out _));
            }
        }
    }

    [Fact]
    public unsafe void DualBackend_AbiV2_MatchesCppBaseline()
    {
        if (!NativeBackendRouter.IsDualBackendRequested)
        {
            return;
        }

        using var router = new NativeBackendRouter();
        var cppPalette = (delegate* unmanaged[Stdcall]<byte*, int, int, int, VnPaletteResult*, int>)
            router.GetExportPointer(router.CppModule, "vn_dicolor_extract_advanced_palette");
        var cppBlur = (delegate* unmanaged[Stdcall]<byte*, byte*, int, int, int, int, float, int>)
            router.GetExportPointer(router.CppModule, "vn_fast_blur_process_bgra32");
        var cppFingerprint = (delegate* unmanaged[Stdcall]<byte*, int, int, int, int, int, ulong*, int>)
            router.GetExportPointer(router.CppModule, "vn_artwork_fingerprint_compute");
        var cppBrighten = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_lyrics_brightness_apply");

        byte[] img = CreateSolidBgra(36, 36, 36 * 4, 40, 100, 180, 255);
        VnPaletteResult cppPal = default;
        fixed (byte* pImg = img)
        {
            NativeBackendRouter.CompareStatus("M06", "extract_palette", cppPalette(pImg, 36, 36, 36 * 4, &cppPal), VnOk);
        }

        ImagingNative.VnPaletteResult rustPal = ImagingNative.ExtractPalette(img, 36, 36, 36 * 4);
        Assert.Equal(cppPal.PrimaryR, rustPal.PrimaryR);
        Assert.Equal(cppPal.PrimaryG, rustPal.PrimaryG);
        Assert.Equal(cppPal.PrimaryB, rustPal.PrimaryB);
        Assert.Equal(cppPal.IsMonotone, rustPal.IsMonotone);

        byte[] cppBlurPx = CreateSolidBgra(32, 32, 128, 80, 120, 160, 255);
        byte[] cppScr = new byte[cppBlurPx.Length];
        byte[] rustBlurPx = (byte[])cppBlurPx.Clone();
        byte[] rustScr = new byte[rustBlurPx.Length];
        fixed (byte* pCpp = cppBlurPx, pCppScr = cppScr)
        {
            NativeBackendRouter.CompareStatus("M06", "fast_blur", cppBlur(pCpp, pCppScr, 32, 32, 4, 2, 0.96f), VnOk);
        }

        Assert.Equal(VnOk, ImagingNative.FastBlurBgra32(rustBlurPx, rustScr, 32, 32, 4, 2, 0.96f));
        NativeBackendRouter.CompareBuffer("M06", "fast_blur", cppBlurPx, rustBlurPx);

        ulong cppHash = 0;
        fixed (byte* pImg = img)
        {
            NativeBackendRouter.CompareStatus("M06", "fingerprint", cppFingerprint(pImg, img.Length, 128, 128, 36, 36, &cppHash), VnOk);
        }

        Assert.Equal(cppHash, ImagingNative.ComputeArtworkFingerprint(img, 128, 128, 36, 36));

        byte[] cppDark = CreateSolidBgra(16, 16, 64, 25, 45, 75, 255);
        byte[] rustDark = (byte[])cppDark.Clone();
        byte cppMod = 0;
        fixed (byte* pCppDark = cppDark)
        {
            NativeBackendRouter.CompareStatus("M06", "lyrics_brightness", cppBrighten(pCppDark, cppDark.Length, &cppMod), VnOk);
        }

        bool rustMod = ImagingNative.LyricsBrightenInPlace(rustDark);
        Assert.Equal(cppMod != 0, rustMod);
        NativeBackendRouter.CompareBuffer("M06", "lyrics_brightness", cppDark, rustDark);
    }
}
