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

public sealed class M06_ImagingColorBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;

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

    [Fact]
    public unsafe void DynamicIslandColor_GoldenMathAndPaletteExtraction_MatchBaseline()
    {
        using var doc = LoadGolden("color-and-palette-cases.json");

        foreach (var c in doc.RootElement.GetProperty("clampedCropRect").EnumerateArray())
        {
            var req = new ImagingNative.VnColorRequest
            {
                Op = ImagingNative.ColorOpClampCrop,
                LeftOrH = c.GetProperty("left").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("left").GetDouble(),
                TopOrS = c.GetProperty("top").GetDouble(),
                RightOrL = c.GetProperty("right").GetDouble(),
                BottomOrRatio = c.GetProperty("bottom").GetDouble(),
                IsEmpty = c.GetProperty("isEmpty").GetBoolean() ? (byte)1 : (byte)0,
                Width = c.GetProperty("pixelWidth").GetInt32(),
                Height = c.GetProperty("pixelHeight").GetInt32(),
            };

            ImagingNative.VnCoreRect outRect = default;
            byte valid = 99;
            Assert.Equal(VnOk, ImagingNative.vn_dicolor_clamp_crop_v2(&req, &outRect, &valid));
            Assert.Equal(c.GetProperty("expectedValid").GetBoolean() ? (byte)1 : (byte)0, valid);
            Assert.Equal(c.GetProperty("expectedX").GetInt32(), outRect.X);
            Assert.Equal(c.GetProperty("expectedY").GetInt32(), outRect.Y);
            Assert.Equal(c.GetProperty("expectedW").GetInt32(), outRect.Width);
            Assert.Equal(c.GetProperty("expectedH").GetInt32(), outRect.Height);
        }

        foreach (var c in doc.RootElement.GetProperty("adaptiveBlurOpacity").EnumerateArray())
        {
            double lum = c.GetProperty("luminance").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("luminance").GetDouble();
            double boost = c.GetProperty("boost").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("boost").GetDouble();
            double opacity = ImagingNative.GetAdaptiveBlurOpacity(lum, boost);
            Assert.Equal(c.GetProperty("expected").GetDouble(), opacity, 10);
            Assert.Equal(opacity, DynamicIslandColorExtractor.GetAdaptiveBlurOpacity(lum, boost), 10);
        }

        foreach (var c in doc.RootElement.GetProperty("brightnessDim").EnumerateArray())
        {
            int count = c.GetProperty("pixels").GetInt32();
            byte[] px = CreateSolidBgra(count, 1, count * 4,
                c.GetProperty("b").GetByte(), c.GetProperty("g").GetByte(),
                c.GetProperty("r").GetByte(), c.GetProperty("a").GetByte());
            double dim = ImagingNative.ComputeBrightnessDim(px, count);
            Assert.Equal(c.GetProperty("expected").GetDouble(), dim, 6);
        }

        foreach (var c in doc.RootElement.GetProperty("hslAndLuminance").EnumerateArray())
        {
            byte r = c.GetProperty("r").GetByte();
            byte g = c.GetProperty("g").GetByte();
            byte b = c.GetProperty("b").GetByte();
            uint packed = ImagingNative.PackRgba(r, g, b);

            var hslReq = new ImagingNative.VnColorRequest { Op = ImagingNative.ColorOpRgbToHsl, Color1Rgba = packed };
            ImagingNative.VnColorResult hslRes = default;
            Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&hslReq, &hslRes));

            var lumReq = new ImagingNative.VnColorRequest { Op = ImagingNative.ColorOpRelativeLuminance, Color1Rgba = packed };
            ImagingNative.VnColorResult lumRes = default;
            Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&lumReq, &lumRes));

            Assert.Equal(c.GetProperty("expectedH").GetDouble(), hslRes.F0, 6);
            Assert.Equal(c.GetProperty("expectedS").GetDouble(), hslRes.F1, 6);
            Assert.Equal(c.GetProperty("expectedL").GetDouble(), hslRes.F2, 6);
            Assert.Equal(c.GetProperty("expectedLum").GetDouble(), lumRes.F0, 8);

            var rgbReq = new ImagingNative.VnColorRequest
            {
                Op = ImagingNative.ColorOpHslToRgb,
                LeftOrH = hslRes.F0,
                TopOrS = hslRes.F1,
                RightOrL = hslRes.F2,
            };
            ImagingNative.VnColorResult rgbRes = default;
            Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&rgbReq, &rgbRes));
            Assert.InRange(Math.Abs(rgbRes.R - r), 0, 1);
            Assert.InRange(Math.Abs(rgbRes.G - g), 0, 1);
            Assert.InRange(Math.Abs(rgbRes.B - b), 0, 1);
        }

        var ratioReq = new ImagingNative.VnColorRequest
        {
            Op = ImagingNative.ColorOpContrastRatio,
            Color1Rgba = ImagingNative.PackRgba(255, 255, 255),
            Color2Rgba = ImagingNative.PackRgba(0, 0, 0),
        };
        ImagingNative.VnColorResult ratioRes = default;
        Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&ratioReq, &ratioRes));
        Assert.Equal(21.0, ratioRes.F0, 6);

        (byte tr, byte tg, byte tb) = ImagingNative.EnsureTextOnDarkBg(20, 20, 120, 0, 0, 0, 4.5);
        var ensuredRatioReq = new ImagingNative.VnColorRequest
        {
            Op = ImagingNative.ColorOpContrastRatio,
            Color1Rgba = ImagingNative.PackRgba(tr, tg, tb),
            Color2Rgba = ImagingNative.PackRgba(0, 0, 0),
        };
        ImagingNative.VnColorResult ensuredRatioRes = default;
        Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&ensuredRatioReq, &ensuredRatioRes));
        var ensuredLumReq = new ImagingNative.VnColorRequest
        {
            Op = ImagingNative.ColorOpRelativeLuminance,
            Color1Rgba = ImagingNative.PackRgba(tr, tg, tb),
        };
        ImagingNative.VnColorResult ensuredLumRes = default;
        Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&ensuredLumReq, &ensuredLumRes));
        Assert.True(ensuredRatioRes.F0 >= 4.5 && ensuredLumRes.F0 >= 0.18);
        Assert.Equal(Color.FromRgb(tr, tg, tb), DynamicIslandColorExtractor.EnsureTextOnDarkBackground(Color.FromRgb(20, 20, 120), Colors.Black, 4.5));

        var contrastReq = new ImagingNative.VnColorRequest
        {
            Op = ImagingNative.ColorOpEnsureContrast,
            Color1Rgba = ImagingNative.PackRgba(100, 100, 100),
            Color2Rgba = ImagingNative.PackRgba(110, 110, 110),
            BottomOrRatio = 4.5,
        };
        ImagingNative.VnColorResult contrastRes = default;
        Assert.Equal(VnOk, ImagingNative.vn_dicolor_ensure_contrast_v2(&contrastReq, &contrastRes));
        var checkReq = new ImagingNative.VnColorRequest
        {
            Op = ImagingNative.ColorOpContrastRatio,
            Color1Rgba = ImagingNative.PackRgba(contrastRes.R, contrastRes.G, contrastRes.B),
            Color2Rgba = ImagingNative.PackRgba(110, 110, 110),
        };
        ImagingNative.VnColorResult checkRes = default;
        Assert.Equal(VnOk, ImagingNative.vn_dicolor_eval_v2(&checkReq, &checkRes));
        Assert.True(checkRes.F0 >= 4.5);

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

            ImagingNative.VnPaletteResult res = ImagingNative.ExtractPalette(px, w, h, stride);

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
    public void LyricsBackgroundBrightness_GoldenAndManagedBehavior_MatchBaseline()
    {
        using var doc = LoadGolden("lyrics-brightness-cases.json");
        foreach (var c in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            var (b, g, r, a) = ReadJsonBgra(c.GetProperty("inBgra"));
            byte[] px = CreateSolidBgra(8, 8, 32, b, g, r, a);
            bool modified = ImagingNative.LyricsBrightenInPlace(px);
            Assert.Equal(c.GetProperty("expectedModified").GetByte() != 0, modified);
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

    [Fact]
    public void ArtworkFingerprint_FrameDetector_And_IconCrop_MatchGoldenCases()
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
            ulong actual = ImagingNative.ComputeArtworkFingerprint(bytes, sw, sh, dw, dh);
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

            bool wFound = ImagingNative.TryDetectFrame(px, w, h, width, height, whiteOnly: true, out var wRect);
            bool aFound = ImagingNative.TryDetectFrame(px, w, h, width, height, whiteOnly: false, out var aRect);

            var expWRect = c.GetProperty("expectedWhiteRect");
            Assert.Equal(c.GetProperty("expectedWhiteFound").GetByte() != 0, wFound);
            Assert.Equal(expWRect[0].GetInt32(), wRect.X);
            Assert.Equal(expWRect[1].GetInt32(), wRect.Y);
            Assert.Equal(expWRect[2].GetInt32(), wRect.Width);
            Assert.Equal(expWRect[3].GetInt32(), wRect.Height);

            var expARect = c.GetProperty("expectedAnyRect");
            Assert.Equal(c.GetProperty("expectedAnyFound").GetByte() != 0, aFound);
            Assert.Equal(expARect[0].GetInt32(), aRect.X);
            Assert.Equal(expARect[1].GetInt32(), aRect.Y);
            Assert.Equal(expARect[2].GetInt32(), aRect.Width);
            Assert.Equal(expARect[3].GetInt32(), aRect.Height);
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

            bool hasOpaque = ImagingNative.TryComputeIconCropBounds(px, width, height, stride, threshold, out var crop, out bool shouldCrop);
            Assert.Equal(c.GetProperty("expectedHasOpaque").GetByte() != 0, hasOpaque);
            Assert.Equal(c.GetProperty("expectedShouldCrop").GetByte() != 0, shouldCrop);
            var expCrop = c.GetProperty("expectedCrop");
            Assert.Equal(expCrop[0].GetInt32(), crop.X);
            Assert.Equal(expCrop[1].GetInt32(), crop.Y);
            Assert.Equal(expCrop[2].GetInt32(), crop.Width);
            Assert.Equal(expCrop[3].GetInt32(), crop.Height);
        }
    }

    [Fact]
    public unsafe void FastBlur_And_SubjectAwareBlur_MatchGoldenCases()
    {
        using var doc = LoadGolden("blur-cases.json");

        foreach (var c in doc.RootElement.GetProperty("darkenPixels").EnumerateArray())
        {
            int count = c.GetProperty("pixelCount").GetInt32();
            var (b, g, r, a) = ReadJsonBgra(c.GetProperty("inBgra"));
            byte[] px = CreateSolidBgra(count, 1, count * 4, b, g, r, a);
            fixed (byte* p = px)
            {
                var req = new ImagingNative.VnBlurRequest
                {
                    Background = (nint)p,
                    ByteLen = px.Length,
                    Mode = ImagingNative.BlurModeDarken,
                    BgDarken = c.GetProperty("factor").GetSingle(),
                };
                Assert.Equal(VnOk, ImagingNative.vn_blur_process_bgra32_v2(&req));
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
                Assert.Equal(VnOk, ImagingNative.FastBlurBgra32(px, scratch, w, h, radius, passes, darken));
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
                Assert.Equal(VnOk, ImagingNative.FastBlurBgra32(px, scratch, w, h, radius, passes, darken));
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
                var req = new ImagingNative.VnBlurRequest
                {
                    Background = (nint)p,
                    ByteLen = px.Length,
                    Mode = ImagingNative.BlurModeBrighten,
                    SubBrighten = br.GetProperty("factor").GetSingle(),
                };
                Assert.Equal(VnOk, ImagingNative.vn_blur_process_bgra32_v2(&req));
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
                var req = new ImagingNative.VnBlurRequest
                {
                    Background = (nint)pb,
                    SubjectLayer = (nint)ps,
                    Width = w,
                    Height = h,
                    Stride = stride,
                    Mode = ImagingNative.BlurModeComposite,
                    CenterX = comp.GetProperty("centerX").GetSingle(),
                    CenterY = comp.GetProperty("centerY").GetSingle(),
                    SubWidth = comp.GetProperty("subW").GetSingle(),
                    SubHeight = comp.GetProperty("subH").GetSingle(),
                };
                Assert.Equal(VnOk, ImagingNative.vn_blur_process_bgra32_v2(&req));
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
            bgPx[w * 4] = 0xAB;
            byte[] subPx = new byte[w * 4 * h];
            byte[] scratch = new byte[w * 4 * h];
            var subject = new ImagingNative.VnSubjectBounds
            {
                CenterX = proc.GetProperty("centerX").GetSingle(),
                CenterY = proc.GetProperty("centerY").GetSingle(),
                Width = proc.GetProperty("subW").GetSingle(),
                Height = proc.GetProperty("subH").GetSingle(),
            };
            Assert.Equal(VnOk, ImagingNative.SubjectBlurBgra32(
                bgPx, subPx, scratch, w, h, stride, subject,
                proc.GetProperty("bgRadius").GetInt32(),
                proc.GetProperty("subRadius").GetInt32(),
                proc.GetProperty("bgDarken").GetSingle(),
                proc.GetProperty("subBrighten").GetSingle()));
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

    [Fact]
    public void ThumbnailHeuristics_Profile24x24_And_SmtcDecisions_MatchGolden()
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

            bool r0 = ImagingNative.HasPlaceholderProfile(px, total, rejectSimpleColorIcons: false);
            bool r1 = ImagingNative.HasPlaceholderProfile(px, total, rejectSimpleColorIcons: true);
            Assert.Equal(c.GetProperty("expectedRejectSimpleFalse").GetByte() != 0, r0);
            Assert.Equal(c.GetProperty("expectedRejectSimpleTrue").GetByte() != 0, r1);
        }

        foreach (var c in doc.RootElement.GetProperty("smtcDecisions").EnumerateArray())
        {
            var inputs = new ImagingNative.VnSmtcThumbnailInputs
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
            int decision = ImagingNative.DecideSmtcThumbnail(in inputs);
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

    [Fact]
    public unsafe void SmartCrop_EngineAndManagedService_MatchSaliencyGoldenAndLifecycle()
    {
        using var doc = LoadGolden("smartcrop-cases.json");
        var sal = doc.RootElement.GetProperty("saliencyAndText");
        string validDir = AppContext.BaseDirectory;
        string modelPath = Path.Combine(validDir, "Models", "yolox_nano.onnx");
        using var engine = SmartCropEngineSafeHandle.Create(modelPath, validDir, 5000, 24, preferDml: false);

        {
            var u = sal.GetProperty("uniformSaliencyCrop");
            int w = u.GetProperty("imgWidth").GetInt32(), h = u.GetProperty("imgHeight").GetInt32();
            byte[] px = CreateSolidBgra(w, h, w * 4, 128, 128, 128, 255);
            fixed (byte* p = px)
            {
                var req = new ImagingNative.VnSmartCropRequest
                {
                    Analyze = new ImagingNative.VnSmartCropAnalyzeReq
                    {
                        Pixels = (nint)p,
                        ByteLen = (uint)px.Length,
                        Width = w,
                        Height = h,
                        Stride = w * 4,
                    },
                    TargetSquareSize = u.GetProperty("targetSize").GetInt32(),
                    Mode = ImagingNative.SmartCropModeCrop,
                };
                Assert.True(engine.CropBgra32(in req, out ImagingNative.VnCoreRect rect));
                Assert.Equal(u.GetProperty("targetSize").GetInt32(), rect.Width);
                Assert.Equal(u.GetProperty("targetSize").GetInt32(), rect.Height);
            }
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

    [Fact]
    public unsafe void Huge1024x1024Image_SucceedsDeterministically()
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

            ImagingNative.VnPaletteResult pal = ImagingNative.ExtractPalette(img.AsSpan(0, byteCount), Size, Size, Stride);
            Assert.Equal((byte)0, pal.IsMonotone);

            Assert.True(ImagingNative.TryComputeIconCropBounds(img.AsSpan(0, byteCount), Size, Size, Stride, 0, out var iconCrop, out bool shouldCrop));
            Assert.False(shouldCrop);
            Assert.Equal(Size, iconCrop.Width);

            // Boundary max radius = 256 for FastBlur and SubjectAwareBlur
            Assert.Equal(VnOk, ImagingNative.FastBlurBgra32(img.AsSpan(0, byteCount), scratch.AsSpan(0, byteCount), Size, Size, 256, 1, 0.5f));
            Assert.Equal((byte)100, img[1]);
            Assert.Equal((byte)20, img[2]);

            var subject = new ImagingNative.VnSubjectBounds { CenterX = 0.5f, CenterY = 0.5f, Width = 0.4f, Height = 0.4f };
            Assert.Equal(VnOk, ImagingNative.SubjectBlurBgra32(img.AsSpan(0, byteCount), subLayer.AsSpan(0, byteCount), scratch.AsSpan(0, byteCount), Size, Size, Stride, subject, 256, 256, 0.5f, 1.5f));
            Assert.Equal((byte)255, img[3]);

            Assert.True(ImagingNative.LyricsBrightenInPlace(img.AsSpan(0, byteCount)));
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(img);
            ArrayPool<byte>.Shared.Return(scratch);
            ArrayPool<byte>.Shared.Return(subLayer);
        }
    }

    [Fact]
    public void ConcurrentCalls_AreThreadSafeAcrossImagingAndColorExports()
    {
        var previousCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            Parallel.For(0, 24, _ =>
            {
                byte[] red = CreateSolidBgra(16, 16, 64, 0, 0, 255, 255);
                var pal = ImagingNative.ExtractPalette(red, 16, 16, 64);
                Assert.Equal((byte)255, pal.PrimaryR);

                byte[] dark = CreateSolidBgra(8, 8, 32, 30, 60, 90, 255);
                Assert.True(ImagingNative.LyricsBrightenInPlace(dark));
                Assert.Equal((byte)97, dark[0]);

                ulong hash = ImagingNative.ComputeArtworkFingerprint(red, 16, 16, 16, 16);
                Assert.Equal(ComputeReferenceFnv1a(16, 16, 16, 16, red), hash);

                byte[] solid = CreateSolidBgra(24, 24, 96, 100, 120, 140, 255);
                Assert.False(ImagingNative.TryDetectFrame(solid, 24, 24, 48, 48, whiteOnly: false, out ImagingNative.VnCoreRect _));

                byte[] blurPx = CreateSolidBgra(16, 16, 64, 100, 120, 140, 255);
                byte[] blurScr = new byte[blurPx.Length];
                Assert.Equal(VnOk, ImagingNative.FastBlurBgra32(blurPx, blurScr, 16, 16, 2, 2, 0.5f));
                Assert.Equal((byte)50, blurPx[0]);

                byte[] th = CreateSolidBgra(24, 24, 96, 230, 230, 230, 255);
                Assert.True(ImagingNative.HasPlaceholderProfile(th, 576, rejectSimpleColorIcons: false));
            });
        }
        finally
        {
            CultureInfo.CurrentCulture = previousCulture;
        }
    }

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
}
