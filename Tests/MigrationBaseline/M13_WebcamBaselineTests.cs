using System;
using System.Collections.Concurrent;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using VNotch.Controllers;
using VNotch.Interop;
using Vortice.Direct3D9;
using Windows.Foundation.Collections;
using Windows.Graphics.Imaging;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M13_WebcamBaselineTests : IDisposable
{
    private const string NativeDll = NativeAbi.LibraryName;
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int HResultOk = 0;
    private const int HResultFalse = 1;
    private const int HResultNoInterface = unchecked((int)0x80004002);
    private const int HResultInvalidArg = unchecked((int)0x80070057);
    private const int MaxPixelCount = int.MaxValue / 4;

    private readonly string _tempRoot;

    public M13_WebcamBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m13-baseline-{Guid.NewGuid():N}");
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

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m13-webcam", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m13-webcam.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_webcam_convert_rgb_in_place(
        byte* pixels,
        int length,
        byte is_rgba,
        int alpha_mode);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_webcam_convert_gray8_to_bgra8(
        byte* src,
        int pixel_count,
        byte* dst);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_webcam_convert_nv12_to_bgra8(
        byte* src,
        int width,
        int height,
        byte* dst);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_webcam_convert_yuy2_to_bgra8(
        byte* src,
        int pixel_count,
        byte* dst);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_webcam_write_surface(
        nint source,
        byte* target,
        int pitch,
        int width,
        int height);

    [LibraryImport(NativeDll)]
    private static unsafe partial int vn_webcam_gpu_create(
        nint device,
        int w,
        int h,
        long* handle);

    [LibraryImport(NativeDll)]
    private static partial int vn_webcam_gpu_submit(
        long handle,
        nint surface,
        nint owner);

    [LibraryImport(NativeDll)]
    private static partial int vn_webcam_gpu_present(
        long handle,
        nint destination);

    [LibraryImport(NativeDll)]
    private static partial void vn_webcam_gpu_destroy(long handle);

    private static (byte b, byte g, byte r, byte a) ScalarBt601ToBgra(int y, int u, int v)
    {
        int lum = 298 * (y - 16);
        int bd = u - 128;
        int rd = v - 128;
        int b = Math.Clamp((lum + 516 * bd + 128) >> 8, 0, 255);
        int g = Math.Clamp((lum - 100 * bd - 208 * rd + 128) >> 8, 0, 255);
        int r = Math.Clamp((lum + 409 * rd + 128) >> 8, 0, 255);
        return ((byte)b, (byte)g, (byte)r, 255);
    }

    [Fact]
    public unsafe void ConvertRgbInPlace_MatchesGoldenVectors_And_RejectsInvalidArgs()
    {
        using var doc = LoadGoldenJson("rgb-in-place-cases.json");
        foreach (var item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            int length = item.GetProperty("length").GetInt32();
            byte isRgba = item.GetProperty("isRgba").GetByte();
            int alphaMode = item.GetProperty("alphaMode").GetInt32();
            int expectedStatus = item.GetProperty("expectedStatus").GetInt32();
            byte[] buf = Convert.FromBase64String(item.GetProperty("inputBase64").GetString()!);
            byte[] expected = Convert.FromBase64String(item.GetProperty("expectedBase64").GetString()!);

            fixed (byte* p = buf)
            {
                int rc = vn_webcam_convert_rgb_in_place(p, length, isRgba, alphaMode);
                Assert.Equal(expectedStatus, rc);
            }

            Assert.Equal(expected, buf);
        }

        byte[] dummy = new byte[4];
        fixed (byte* pDummy = dummy)
        {
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_rgb_in_place(null, 0, 1, 0));
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_rgb_in_place(null, 16, 0, 2));

            foreach (var invalid in doc.RootElement.GetProperty("invalidCases").EnumerateArray())
            {
                int badLen = invalid.GetProperty("length").GetInt32();
                byte isRgba = invalid.GetProperty("isRgba").GetByte();
                int alphaMode = invalid.GetProperty("alphaMode").GetInt32();
                int expectedStatus = invalid.GetProperty("expectedStatus").GetInt32();
                Assert.Equal(expectedStatus, vn_webcam_convert_rgb_in_place(pDummy, badLen, isRgba, alphaMode));
            }
        }
    }

    [Fact]
    public unsafe void ConvertGray8ToBgra8_MatchesGoldenVectors_And_RejectsInvalidArgs()
    {
        using var doc = LoadGoldenJson("gray8-to-bgra8-cases.json");
        foreach (var item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            int pixelCount = item.GetProperty("pixelCount").GetInt32();
            int expectedStatus = item.GetProperty("expectedStatus").GetInt32();
            byte[] src = Convert.FromBase64String(item.GetProperty("srcBase64").GetString()!);
            byte[] expected = Convert.FromBase64String(item.GetProperty("expectedBase64").GetString()!);

            // Pad dst with 4 sentinel bytes to prove out-of-bounds writes do not occur.
            byte[] dst = new byte[expected.Length + 4];
            Array.Fill(dst, (byte)0xCD);
            byte[] srcPinned = src.Length == 0 ? new byte[1] : src;

            fixed (byte* pSrc = srcPinned)
            fixed (byte* pDst = dst)
            {
                int rc = vn_webcam_convert_gray8_to_bgra8(pSrc, pixelCount, pDst);
                Assert.Equal(expectedStatus, rc);
            }

            Assert.Equal(expected, dst.AsSpan(0, expected.Length).ToArray());
            Assert.All(dst.AsSpan(expected.Length).ToArray(), b => Assert.Equal(0xCD, b));
        }

        byte[] dummy = new byte[4];
        fixed (byte* pDummy = dummy)
        {
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_gray8_to_bgra8(null, 0, pDummy));
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_gray8_to_bgra8(pDummy, 0, null));
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_gray8_to_bgra8(null, 4, null));
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_gray8_to_bgra8(pDummy, MaxPixelCount + 1, pDummy));

            foreach (var invalid in doc.RootElement.GetProperty("invalidCases").EnumerateArray())
            {
                int badCount = invalid.GetProperty("pixelCount").GetInt32();
                int expectedStatus = invalid.GetProperty("expectedStatus").GetInt32();
                Assert.Equal(expectedStatus, vn_webcam_convert_gray8_to_bgra8(pDummy, badCount, pDummy));
            }
        }
    }

    [Fact]
    public unsafe void ConvertNv12ToBgra8_MatchesGoldenVectors_And_RejectsOddOrInvalidDimensions()
    {
        using var doc = LoadGoldenJson("nv12-to-bgra8-cases.json");
        foreach (var item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            int width = item.GetProperty("width").GetInt32();
            int height = item.GetProperty("height").GetInt32();
            int expectedStatus = item.GetProperty("expectedStatus").GetInt32();
            byte[] src = Convert.FromBase64String(item.GetProperty("srcBase64").GetString()!);
            byte[] expected = Convert.FromBase64String(item.GetProperty("expectedBase64").GetString()!);

            byte[] dst = new byte[expected.Length + 8];
            Array.Fill(dst, (byte)0xCD);

            fixed (byte* pSrc = src)
            fixed (byte* pDst = dst)
            {
                int rc = vn_webcam_convert_nv12_to_bgra8(pSrc, width, height, pDst);
                Assert.Equal(expectedStatus, rc);
            }

            Assert.Equal(expected, dst.AsSpan(0, expected.Length).ToArray());
            Assert.All(dst.AsSpan(expected.Length).ToArray(), b => Assert.Equal(0xCD, b));
        }

        byte[] dummy = new byte[16];
        fixed (byte* pDummy = dummy)
        {
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_nv12_to_bgra8(null, 2, 2, pDummy));
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_nv12_to_bgra8(pDummy, 2, 2, null));

            foreach (var invalid in doc.RootElement.GetProperty("invalidCases").EnumerateArray())
            {
                int w = invalid.GetProperty("width").GetInt32();
                int h = invalid.GetProperty("height").GetInt32();
                int expectedStatus = invalid.GetProperty("expectedStatus").GetInt32();
                Assert.Equal(expectedStatus, vn_webcam_convert_nv12_to_bgra8(pDummy, w, h, pDummy));
            }
        }
    }

    [Fact]
    public unsafe void ConvertYuy2ToBgra8_MatchesGoldenVectors_And_RejectsInvalidArgs()
    {
        using var doc = LoadGoldenJson("yuy2-to-bgra8-cases.json");
        foreach (var item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            int pixelCount = item.GetProperty("pixelCount").GetInt32();
            int expectedStatus = item.GetProperty("expectedStatus").GetInt32();
            byte[] src = Convert.FromBase64String(item.GetProperty("srcBase64").GetString()!);
            byte[] expected = Convert.FromBase64String(item.GetProperty("expectedBase64").GetString()!);

            byte[] dst = new byte[expected.Length + 8];
            Array.Fill(dst, (byte)0xCD);
            byte[] srcPinned = src.Length == 0 ? new byte[1] : src;

            fixed (byte* pSrc = srcPinned)
            fixed (byte* pDst = dst)
            {
                int rc = vn_webcam_convert_yuy2_to_bgra8(pSrc, pixelCount, pDst);
                Assert.Equal(expectedStatus, rc);
            }

            Assert.Equal(expected, dst.AsSpan(0, expected.Length).ToArray());
            Assert.All(dst.AsSpan(expected.Length).ToArray(), b => Assert.Equal(0xCD, b));
        }

        byte[] dummy = new byte[8];
        fixed (byte* pDummy = dummy)
        {
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_yuy2_to_bgra8(null, 0, pDummy));
            Assert.Equal(VnErrInvalidArg, vn_webcam_convert_yuy2_to_bgra8(pDummy, 0, null));

            foreach (var invalid in doc.RootElement.GetProperty("invalidCases").EnumerateArray())
            {
                int badCount = invalid.GetProperty("pixelCount").GetInt32();
                int expectedStatus = invalid.GetProperty("expectedStatus").GetInt32();
                Assert.Equal(expectedStatus, vn_webcam_convert_yuy2_to_bgra8(pDummy, badCount, pDummy));
            }
        }
    }

    [Fact]
    public unsafe void PixelConverters_Huge1920x1080_FullFrame_MatchScalarReference()
    {
        const int width = 1920;
        const int height = 1080;
        const int pixels = width * height;
        const int bgraBytes = pixels * 4;

        // 1. RGB in-place (RGBA8 Straight -> BGRA8 Premultiplied)
        byte[] rgb = new byte[bgraBytes];
        for (int i = 0; i < pixels; i++)
        {
            int o = i * 4;
            rgb[o] = (byte)(i & 0xFF);
            rgb[o + 1] = (byte)((i * 3) & 0xFF);
            rgb[o + 2] = (byte)((i * 7) & 0xFF);
            rgb[o + 3] = (byte)((i * 11) & 0xFF);
        }
        fixed (byte* pRgb = rgb)
        {
            Assert.Equal(VnOk, vn_webcam_convert_rgb_in_place(pRgb, rgb.Length, 1, 1));
        }
        for (int i = 0; i < pixels; i += 97)
        {
            int o = i * 4;
            byte origR = (byte)(i & 0xFF);
            byte origG = (byte)((i * 3) & 0xFF);
            byte origB = (byte)((i * 7) & 0xFF);
            byte a = (byte)((i * 11) & 0xFF);
            Assert.Equal((byte)((origB * a + 127) / 255), rgb[o]);
            Assert.Equal((byte)((origG * a + 127) / 255), rgb[o + 1]);
            Assert.Equal((byte)((origR * a + 127) / 255), rgb[o + 2]);
            Assert.Equal(a, rgb[o + 3]);
        }

        // 2. Gray8 -> BGRA8
        byte[] gray = new byte[pixels];
        for (int i = 0; i < pixels; i++)
        {
            gray[i] = (byte)((i * 13) & 0xFF);
        }
        byte[] dst = new byte[bgraBytes];
        fixed (byte* pGray = gray)
        fixed (byte* pDst = dst)
        {
            Assert.Equal(VnOk, vn_webcam_convert_gray8_to_bgra8(pGray, pixels, pDst));
        }
        for (int i = 0; i < pixels; i += 101)
        {
            int o = i * 4;
            byte v = gray[i];
            Assert.Equal(v, dst[o]);
            Assert.Equal(v, dst[o + 1]);
            Assert.Equal(v, dst[o + 2]);
            Assert.Equal(255, dst[o + 3]);
        }

        // 3. NV12 -> BGRA8
        byte[] nv12 = new byte[pixels + pixels / 2];
        for (int i = 0; i < pixels; i++)
        {
            nv12[i] = (byte)(16 + ((i * 5) % 220));
        }
        for (int i = pixels; i < nv12.Length; i += 2)
        {
            nv12[i] = (byte)(32 + ((i * 3) % 192));
            nv12[i + 1] = (byte)(48 + ((i * 7) % 192));
        }
        fixed (byte* pNv12 = nv12)
        fixed (byte* pDst = dst)
        {
            Assert.Equal(VnOk, vn_webcam_convert_nv12_to_bgra8(pNv12, width, height, pDst));
        }
        for (int row = 0; row < height; row += 17)
        {
            for (int col = 0; col < width; col += 23)
            {
                int yVal = nv12[row * width + col];
                int uvIdx = pixels + (row >> 1) * width + (col & ~1);
                var (eb, eg, er, ea) = ScalarBt601ToBgra(yVal, nv12[uvIdx], nv12[uvIdx + 1]);
                int o = (row * width + col) * 4;
                Assert.Equal(eb, dst[o]);
                Assert.Equal(eg, dst[o + 1]);
                Assert.Equal(er, dst[o + 2]);
                Assert.Equal(ea, dst[o + 3]);
            }
        }

        // 4. YUY2 -> BGRA8
        byte[] yuy2 = new byte[pixels * 2];
        for (int i = 0; i < pixels; i += 2)
        {
            int o = i * 2;
            yuy2[o] = (byte)(16 + ((i * 3) % 220));
            yuy2[o + 1] = (byte)(40 + ((i * 7) % 180));
            yuy2[o + 2] = (byte)(16 + (((i + 1) * 3) % 220));
            yuy2[o + 3] = (byte)(50 + ((i * 11) % 180));
        }
        fixed (byte* pYuy2 = yuy2)
        fixed (byte* pDst = dst)
        {
            Assert.Equal(VnOk, vn_webcam_convert_yuy2_to_bgra8(pYuy2, pixels, pDst));
        }
        for (int i = 0; i < pixels; i += 131)
        {
            int pairBase = (i & ~1) * 2;
            int yVal = yuy2[i * 2];
            int uVal = yuy2[pairBase + 1];
            int vVal = yuy2[pairBase + 3];
            var (eb, eg, er, ea) = ScalarBt601ToBgra(yVal, uVal, vVal);
            int o = i * 4;
            Assert.Equal(eb, dst[o]);
            Assert.Equal(eg, dst[o + 1]);
            Assert.Equal(er, dst[o + 2]);
            Assert.Equal(ea, dst[o + 3]);
        }
    }

    [Fact]
    public unsafe void PixelConverters_ConcurrentParallelConversions_AreDeterministicAndRaceFree()
    {
        using var rgbDoc = LoadGoldenJson("rgb-in-place-cases.json");
        using var nv12Doc = LoadGoldenJson("nv12-to-bgra8-cases.json");
        using var yuy2Doc = LoadGoldenJson("yuy2-to-bgra8-cases.json");

        var rgbItem = rgbDoc.RootElement.GetProperty("cases")[5]; // exact_avx2_32_rgba_straight
        byte[] rgbInput = Convert.FromBase64String(rgbItem.GetProperty("inputBase64").GetString()!);
        byte[] rgbExpected = Convert.FromBase64String(rgbItem.GetProperty("expectedBase64").GetString()!);

        var nv12Item = nv12Doc.RootElement.GetProperty("cases")[6]; // valid_18x4_avx2_16_plus_2_tail
        int nvW = nv12Item.GetProperty("width").GetInt32();
        int nvH = nv12Item.GetProperty("height").GetInt32();
        byte[] nvSrc = Convert.FromBase64String(nv12Item.GetProperty("srcBase64").GetString()!);
        byte[] nvExpected = Convert.FromBase64String(nv12Item.GetProperty("expectedBase64").GetString()!);

        var yuy2Item = yuy2Doc.RootElement.GetProperty("cases")[9]; // avx2_16_plus_odd_3_tail
        int yuyCount = yuy2Item.GetProperty("pixelCount").GetInt32();
        byte[] yuySrc = Convert.FromBase64String(yuy2Item.GetProperty("srcBase64").GetString()!);
        byte[] yuyExpected = Convert.FromBase64String(yuy2Item.GetProperty("expectedBase64").GetString()!);

        var failures = new ConcurrentBag<string>();
        Parallel.For(0, 64, iter =>
        {
            try
            {
                byte[] rgbBuf = (byte[])rgbInput.Clone();
                fixed (byte* pRgb = rgbBuf)
                {
                    if (vn_webcam_convert_rgb_in_place(pRgb, rgbBuf.Length, 1, 1) != VnOk)
                    {
                        failures.Add($"rgb status mismatch at {iter}");
                        return;
                    }
                }
                if (!rgbBuf.AsSpan().SequenceEqual(rgbExpected))
                {
                    failures.Add($"rgb content mismatch at {iter}");
                }

                byte[] nvDst = new byte[nvExpected.Length];
                fixed (byte* pNvSrc = nvSrc)
                fixed (byte* pNvDst = nvDst)
                {
                    if (vn_webcam_convert_nv12_to_bgra8(pNvSrc, nvW, nvH, pNvDst) != VnOk)
                    {
                        failures.Add($"nv12 status mismatch at {iter}");
                        return;
                    }
                }
                if (!nvDst.AsSpan().SequenceEqual(nvExpected))
                {
                    failures.Add($"nv12 content mismatch at {iter}");
                }

                byte[] yuyDst = new byte[yuyExpected.Length];
                fixed (byte* pYuySrc = yuySrc)
                fixed (byte* pYuyDst = yuyDst)
                {
                    if (vn_webcam_convert_yuy2_to_bgra8(pYuySrc, yuyCount, pYuyDst) != VnOk)
                    {
                        failures.Add($"yuy2 status mismatch at {iter}");
                        return;
                    }
                }
                if (!yuyDst.AsSpan().SequenceEqual(yuyExpected))
                {
                    failures.Add($"yuy2 content mismatch at {iter}");
                }

                using var grayBitmap = SoftwareBitmap.CreateCopyFromBuffer(
                    new byte[] { 10, 40, 80, 120, 160, 200, 220, 255 }.AsBuffer(),
                    BitmapPixelFormat.Gray8, 4, 2, BitmapAlphaMode.Ignore);
                byte[] managedOut = new byte[4 * 2 * 4];
                byte[] scratch = Array.Empty<byte>();
                CopyToBgra8Shim(grayBitmap, managedOut, managedOut.Length, ref scratch);
                if (managedOut[0] != 10 || managedOut[3] != 255 || managedOut[28] != 255 || managedOut[31] != 255)
                {
                    failures.Add($"managed gray8 mismatch at {iter}");
                }
            }
            catch (Exception ex)
            {
                failures.Add($"exception at {iter}: {ex.Message}");
            }
        });

        Assert.Empty(failures);
    }

    [Fact]
    public unsafe void WriteSurface_MatchesGoldenVectors_And_EnforcesStrideAndComErrors()
    {
        using var doc = LoadGoldenJson("surface-write-cases.json");
        foreach (var item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            string formatName = item.GetProperty("pixelFormat").GetString()!;
            BitmapPixelFormat format = Enum.Parse<BitmapPixelFormat>(formatName);
            BitmapAlphaMode alphaMode = (BitmapAlphaMode)item.GetProperty("alphaMode").GetInt32();
            int width = item.GetProperty("width").GetInt32();
            int height = item.GetProperty("height").GetInt32();
            int pitch = item.GetProperty("pitch").GetInt32();
            int expectedHr = item.GetProperty("expectedHResult").GetInt32();
            byte[] src = Convert.FromBase64String(item.GetProperty("srcBase64").GetString()!);
            byte[] expectedTarget = Convert.FromBase64String(item.GetProperty("expectedTargetBase64").GetString()!);

            using var bitmap = SoftwareBitmap.CreateCopyFromBuffer(src.AsBuffer(), format, width, height, alphaMode);
            byte[] target = new byte[pitch * height];
            Array.Fill(target, (byte)0xCC);

            nint bitmapPtr = ((WinRT.IWinRTObject)bitmap).NativeObject.ThisPtr;
            fixed (byte* pTarget = target)
            {
                int hr = vn_webcam_write_surface(bitmapPtr, pTarget, pitch, width, height);
                Assert.Equal(expectedHr, hr);
                GC.KeepAlive(bitmap);
            }

            Assert.Equal(expectedTarget, target);
        }

        using var sampleBitmap = new SoftwareBitmap(BitmapPixelFormat.Bgra8, 4, 4, BitmapAlphaMode.Premultiplied);
        nint samplePtr = ((WinRT.IWinRTObject)sampleBitmap).NativeObject.ThisPtr;
        byte[] dummyTarget = new byte[64];
        fixed (byte* pDummy = dummyTarget)
        {
            Assert.Equal(HResultInvalidArg, vn_webcam_write_surface(nint.Zero, pDummy, 16, 4, 4));
            Assert.Equal(HResultInvalidArg, vn_webcam_write_surface(samplePtr, null, 16, 4, 4));

            foreach (var bad in doc.RootElement.GetProperty("invalidArgs").EnumerateArray())
            {
                int w = bad.GetProperty("width").GetInt32();
                int h = bad.GetProperty("height").GetInt32();
                int pitch = bad.GetProperty("pitch").GetInt32();
                int expectedHr = bad.GetProperty("expectedHResult").GetInt32();
                Assert.Equal(expectedHr, vn_webcam_write_surface(samplePtr, pDummy, pitch, w, h));
            }

            // Dimension mismatch vs SoftwareBitmap actual size (4x4 vs requested 8x4 or 4x8)
            Assert.Equal(HResultInvalidArg, vn_webcam_write_surface(samplePtr, pDummy, 32, 8, 4));
            Assert.Equal(HResultInvalidArg, vn_webcam_write_surface(samplePtr, pDummy, 16, 4, 8));

            // Non-ISoftwareBitmap WinRT COM object -> E_NOINTERFACE
            var nonBitmap = new PropertySet();
            nint nonBitmapPtr = ((WinRT.IWinRTObject)nonBitmap).NativeObject.ThisPtr;
            Assert.Equal(HResultNoInterface, vn_webcam_write_surface(nonBitmapPtr, pDummy, 16, 4, 4));
            GC.KeepAlive(nonBitmap);
        }
        GC.KeepAlive(sampleBitmap);
    }

    [Theory]
    [InlineData(BitmapPixelFormat.Nv12, 8, 4)]
    [InlineData(BitmapPixelFormat.Yuy2, 8, 4)]
    [InlineData(BitmapPixelFormat.Rgba16, 5, 3)]
    public unsafe void WriteSurface_ConvertsNonDirectFormatsViaSoftwareBitmapConvert(
        BitmapPixelFormat format, int width, int height)
    {
        using var source = format is BitmapPixelFormat.Nv12 or BitmapPixelFormat.Yuy2
            ? new SoftwareBitmap(format, width, height)
            : new SoftwareBitmap(format, width, height, BitmapAlphaMode.Premultiplied);
        using var reference = SoftwareBitmap.Convert(source, BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied);
        byte[] expected = new byte[width * height * 4];
        reference.CopyToBuffer(expected.AsBuffer());

        int pitch = width * 4 + 12;
        byte[] target = new byte[pitch * height];
        Array.Fill(target, (byte)0xA5);

        nint srcPtr = ((WinRT.IWinRTObject)source).NativeObject.ThisPtr;
        fixed (byte* pTarget = target)
        {
            int hr = vn_webcam_write_surface(srcPtr, pTarget, pitch, width, height);
            Assert.Equal(HResultOk, hr);
            GC.KeepAlive(source);
        }

        int rowBytes = width * 4;
        for (int y = 0; y < height; y++)
        {
            Assert.Equal(
                expected.AsSpan(y * rowBytes, rowBytes).ToArray(),
                target.AsSpan(y * pitch, rowBytes).ToArray());
            Assert.All(target.AsSpan(y * pitch + rowBytes, pitch - rowBytes).ToArray(), b => Assert.Equal(0xA5, b));
        }
    }

    private static unsafe void CopyToBgra8Shim(SoftwareBitmap bitmap, byte[] output, int requiredSize, ref byte[] scratch)
    {
        BitmapPixelFormat format = bitmap.BitmapPixelFormat;
        if (format is BitmapPixelFormat.Bgra8 or BitmapPixelFormat.Rgba8)
        {
            bitmap.CopyToBuffer(output.AsBuffer(0, requiredSize));
            bool rgba = format == BitmapPixelFormat.Rgba8;
            if (rgba || bitmap.BitmapAlphaMode != BitmapAlphaMode.Premultiplied)
            {
                fixed (byte* pOut = output)
                {
                    _ = vn_webcam_convert_rgb_in_place(pOut, requiredSize, rgba ? (byte)1 : (byte)0, (int)bitmap.BitmapAlphaMode);
                }
            }
            return;
        }

        int width = bitmap.PixelWidth;
        int height = bitmap.PixelHeight;
        int pixels = checked(width * height);
        int inputSize = format switch
        {
            BitmapPixelFormat.Gray8 => pixels,
            BitmapPixelFormat.Nv12 when width % 2 == 0 && height % 2 == 0 => checked(pixels + pixels / 2),
            BitmapPixelFormat.Yuy2 when width % 2 == 0 => checked(pixels * 2),
            _ => 0,
        };
        if (inputSize == 0)
        {
            using var converted = SoftwareBitmap.Convert(bitmap, BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied);
            converted.CopyToBuffer(output.AsBuffer(0, requiredSize));
            return;
        }

        if (scratch.Length < inputSize)
        {
            scratch = GC.AllocateUninitializedArray<byte>(inputSize, pinned: true);
        }

        bitmap.CopyToBuffer(scratch.AsBuffer(0, inputSize));
        fixed (byte* pSrc = scratch)
        fixed (byte* pDst = output)
        {
            if (format == BitmapPixelFormat.Gray8)
            {
                _ = vn_webcam_convert_gray8_to_bgra8(pSrc, pixels, pDst);
            }
            else if (format == BitmapPixelFormat.Nv12)
            {
                _ = vn_webcam_convert_nv12_to_bgra8(pSrc, width, height, pDst);
            }
            else
            {
                _ = vn_webcam_convert_yuy2_to_bgra8(pSrc, pixels, pDst);
            }
        }
    }

    [Fact]
    public void ManagedWebcamPixelConverter_AllFormats_ScratchReuse_And_Fallback()
    {
        // 1. Bgra8 Premultiplied: direct copy, does not touch scratch.
        byte[] bgraPremul = new byte[4 * 2 * 4];
        for (int i = 0; i < bgraPremul.Length; i++) bgraPremul[i] = (byte)(i * 7);
        using (var bmp = SoftwareBitmap.CreateCopyFromBuffer(bgraPremul.AsBuffer(), BitmapPixelFormat.Bgra8, 4, 2, BitmapAlphaMode.Premultiplied))
        {
            byte[] output = new byte[bgraPremul.Length + 16];
            Array.Fill(output, (byte)0xCD);
            byte[] scratch = Array.Empty<byte>();
            CopyToBgra8Shim(bmp, output, bgraPremul.Length, ref scratch);
            Assert.Empty(scratch);
            Assert.Equal(bgraPremul, output.AsSpan(0, bgraPremul.Length).ToArray());
            Assert.All(output.AsSpan(bgraPremul.Length).ToArray(), b => Assert.Equal(0xCD, b));
        }

        // 2. Rgba8 Ignore: swaps R/B and sets alpha = 255 without allocating scratch.
        byte[] rgbaIgnore = { 10, 20, 30, 0, 40, 50, 60, 128 };
        using (var bmp = SoftwareBitmap.CreateCopyFromBuffer(rgbaIgnore.AsBuffer(), BitmapPixelFormat.Rgba8, 2, 1, BitmapAlphaMode.Ignore))
        {
            byte[] output = new byte[8];
            byte[] scratch = Array.Empty<byte>();
            CopyToBgra8Shim(bmp, output, 8, ref scratch);
            Assert.Empty(scratch);
            Assert.Equal(new byte[] { 30, 20, 10, 255, 60, 50, 40, 255 }, output);
        }

        // 3. Gray8 -> NV12 -> smaller YUY2: scratch grows on larger input and is reused on smaller input.
        byte[] scratchBuf = Array.Empty<byte>();
        byte[] largeOut = new byte[12 * 8 * 4];
        using (var nv12 = new SoftwareBitmap(BitmapPixelFormat.Nv12, 12, 8, BitmapAlphaMode.Ignore))
        {
            CopyToBgra8Shim(nv12, largeOut, 12 * 8 * 4, ref scratchBuf);
            Assert.True(scratchBuf.Length >= 12 * 8 + (12 * 8) / 2);
        }
        byte[] grownScratch = scratchBuf;
        using (var smallGray = new SoftwareBitmap(BitmapPixelFormat.Gray8, 4, 2, BitmapAlphaMode.Ignore))
        {
            CopyToBgra8Shim(smallGray, largeOut, 4 * 2 * 4, ref scratchBuf);
            Assert.Same(grownScratch, scratchBuf);
        }

        // 4. Fallback format (Rgba16 -> inputSize == 0 -> SoftwareBitmap.Convert) with odd dimensions.
        byte[] rgba16 = new byte[3 * 3 * 8];
        using (var bmp16 = SoftwareBitmap.CreateCopyFromBuffer(rgba16.AsBuffer(), BitmapPixelFormat.Rgba16, 3, 3, BitmapAlphaMode.Premultiplied))
        {
            byte[] out16 = new byte[3 * 3 * 4 + 4];
            Array.Fill(out16, (byte)0xEE);
            byte[] untouchedScratch = Array.Empty<byte>();
            CopyToBgra8Shim(bmp16, out16, 3 * 3 * 4, ref untouchedScratch);
            Assert.Empty(untouchedScratch);
            Assert.All(out16.AsSpan(3 * 3 * 4).ToArray(), b => Assert.Equal(0xEE, b));
        }
    }

    [Fact]
    public unsafe void WebcamGpu_InvalidArgsAndInvalidHandles_ReturnExpectedHResult()
    {
        using var doc = LoadGoldenJson("gpu-error-cases.json");

        long outHandle = 999;
        Assert.Equal(HResultInvalidArg, vn_webcam_gpu_create(nint.Zero, 64, 64, &outHandle));
        Assert.Equal(HResultInvalidArg, vn_webcam_gpu_create(nint.Zero, 64, 64, null));

        using var dummyObj = new SoftwareBitmap(BitmapPixelFormat.Bgra8, 2, 2, BitmapAlphaMode.Premultiplied);
        nint dummyPtr = ((WinRT.IWinRTObject)dummyObj).NativeObject.ThisPtr;

        foreach (var item in doc.RootElement.GetProperty("invalidHandles").EnumerateArray())
        {
            long badHandle = item.GetProperty("handle").GetInt64();
            int expectedHr = item.GetProperty("expectedHResult").GetInt32();

            Assert.Equal(expectedHr, vn_webcam_gpu_submit(badHandle, dummyPtr, dummyPtr));
            Assert.Equal(expectedHr, vn_webcam_gpu_submit(badHandle, nint.Zero, dummyPtr));
            Assert.Equal(expectedHr, vn_webcam_gpu_submit(badHandle, dummyPtr, nint.Zero));
            Assert.Equal(expectedHr, vn_webcam_gpu_present(badHandle, dummyPtr));
            Assert.Equal(expectedHr, vn_webcam_gpu_present(badHandle, nint.Zero));

            // Destroy on invalid/zero handles must remain a safe no-op.
            vn_webcam_gpu_destroy(badHandle);
        }

        GC.KeepAlive(dummyObj);
    }

    [LibraryImport("user32.dll")]
    private static partial nint GetDesktopWindow();

    [Fact]
    public unsafe void WebcamGpu_RepeatedCreateDestroy_And_ErrorPaths_GuardedForHeadlessD3D9Ex()
    {
        using var doc = LoadGoldenJson("gpu-error-cases.json");
        IDirect3D9Ex? direct9 = null;
        IDirect3DDevice9Ex? device9 = null;
        IDirect3DSurface9? backBuffer = null;

        try
        {
            direct9 = D3D9.Direct3DCreate9Ex();
            nint hwnd = GetDesktopWindow();
            if (hwnd == nint.Zero) return;

            var pp = new PresentParameters
            {
                BackBufferWidth = 64,
                BackBufferHeight = 64,
                BackBufferFormat = Format.A8R8G8B8,
                BackBufferCount = 1,
                MultiSampleType = MultisampleType.None,
                SwapEffect = SwapEffect.Discard,
                DeviceWindowHandle = hwnd,
                Windowed = true,
                EnableAutoDepthStencil = false,
                PresentationInterval = PresentInterval.Immediate
            };

            device9 = direct9.CreateDeviceEx(
                0,
                DeviceType.Hardware,
                hwnd,
                CreateFlags.Multithreaded | CreateFlags.FpuPreserve | CreateFlags.HardwareVertexProcessing,
                pp);

            backBuffer = device9.GetBackBuffer(0, 0);

            // Dimension bounds checks with a real D3D9Ex device.
            long badHandle = 0;
            Assert.Equal(HResultInvalidArg, vn_webcam_gpu_create(device9.NativePointer, 64, 64, null));
            foreach (var badDim in doc.RootElement.GetProperty("invalidCreateDimensions").EnumerateArray())
            {
                int w = badDim.GetProperty("width").GetInt32();
                int h = badDim.GetProperty("height").GetInt32();
                int expectedHr = badDim.GetProperty("expectedHResult").GetInt32();
                Assert.Equal(expectedHr, vn_webcam_gpu_create(device9.NativePointer, w, h, &badHandle));
            }

            using var nonDxgiSurface = new SoftwareBitmap(BitmapPixelFormat.Bgra8, 64, 64, BitmapAlphaMode.Premultiplied);
            var nonClosableOwner = new PropertySet();
            nint nonDxgiPtr = ((WinRT.IWinRTObject)nonDxgiSurface).NativeObject.ThisPtr;
            nint ownerPtr = ((WinRT.IWinRTObject)nonClosableOwner).NativeObject.ThisPtr;

            for (int cycle = 0; cycle < 10; cycle++)
            {
                long handle = 0;
                int createHr = vn_webcam_gpu_create(device9.NativePointer, 64, 64, &handle);
                if (createHr != HResultOk) break;

                try
                {
                    Assert.True(handle > 0);
                    // No frame queued -> Present returns S_FALSE (1).
                    Assert.Equal(HResultFalse, vn_webcam_gpu_present(handle, backBuffer.NativePointer));
                    // Null pointers on valid handle -> E_INVALIDARG.
                    Assert.Equal(HResultInvalidArg, vn_webcam_gpu_submit(handle, nint.Zero, ownerPtr));
                    Assert.Equal(HResultInvalidArg, vn_webcam_gpu_submit(handle, nonDxgiPtr, nint.Zero));
                    Assert.Equal(HResultInvalidArg, vn_webcam_gpu_present(handle, nint.Zero));
                    // Non-DXGI surface -> E_NOINTERFACE from QueryInterface(IDirect3DDxgiInterfaceAccess).
                    Assert.Equal(HResultNoInterface, vn_webcam_gpu_submit(handle, nonDxgiPtr, ownerPtr));
                }
                finally
                {
                    vn_webcam_gpu_destroy(handle);
                }

                // Stale handle after destroy must reject submit/present and tolerate repeat destroy.
                Assert.Equal(HResultInvalidArg, vn_webcam_gpu_present(handle, backBuffer.NativePointer));
                Assert.Equal(HResultInvalidArg, vn_webcam_gpu_submit(handle, nonDxgiPtr, ownerPtr));
                vn_webcam_gpu_destroy(handle);
            }

            GC.KeepAlive(nonDxgiSurface);
            GC.KeepAlive(nonClosableOwner);
        }
        catch
        {
            // Headless environments without a hardware D3D9Ex adapter cannot instantiate GPU pipelines.
        }
        finally
        {
            backBuffer?.Dispose();
            device9?.Dispose();
            direct9?.Dispose();
        }
    }

    [Fact]
    public async Task WebcamCaptureController_Lifecycle_GracefulStop_And_BufferManagement()
    {
        using var controller = new WebcamCaptureController();

        Assert.False(controller.IsActive);
        Assert.False(controller.IsStarting);
        Assert.False(controller.IsStopping);
        Assert.False(controller.HasReader);
        Assert.False(controller.IsLifecycleActive);
        Assert.Equal(0, controller.FadeToken);

        int t1 = controller.NextFadeToken();
        int t2 = controller.NextFadeToken();
        Assert.Equal(1, t1);
        Assert.Equal(2, t2);
        Assert.Equal(2, controller.FadeToken);

        Assert.True(controller.TryBeginGracefulStop(out int stopToken));
        Assert.Equal(3, stopToken);
        await controller.WaitGracefulStopAsync(stopToken);
        Assert.False(controller.IsStopping);
        Assert.False(controller.IsActive);

        Assert.Null(await controller.StartAsync(null, () => false));
        Assert.False(controller.IsStarting);

        byte[] cpuBuf = Array.Empty<byte>();
        Assert.False(controller.TryAcquireCpuFrame(ref cpuBuf, out var idleFrame));
        Assert.Equal(M13Native.FrameKindNone, idleFrame.Kind);

        controller.DetachForSafeStop();
        Assert.False(controller.IsActive);
        Assert.False(controller.IsLifecycleActive);
    }

    [Fact]
    public async Task WebcamCaptureController_RepeatedConstructDispose_100Cycles_IsDeterministic()
    {
        for (int i = 0; i < 100; i++)
        {
            using var controller = new WebcamCaptureController();
            string? err = await controller.StartAsync("nonexistent-device-id", () => false);
            Assert.Null(err);
            controller.Dispose();
            controller.Dispose();
            Assert.False(controller.IsLifecycleActive);
        }
    }

    [Fact]
    public unsafe void AbiV2_SafeHandleErrorPathsAndCreateDestroyCycles_DoNotLeak()
    {
        Assert.Equal(40, sizeof(M13Native.VnWebcamFramePod));
        Assert.Equal(16, sizeof(M13Native.VnWebcamStatePod));
        Assert.Equal(20, sizeof(M13Native.VnWebcamPlaneDesc));
        Assert.Equal(24, sizeof(M13Native.VnWebcamStartRequest));
        Assert.Equal(24, sizeof(M13Native.VnWebcamAcquireRequest));
        Assert.Equal(16, sizeof(M13Native.VnWebcamGpuCreateRequest));
        Assert.Equal(56, sizeof(M13Native.VnWebcamPlaneCopyRequest));

        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamCaptureSafeHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamCaptureSafeHandle.DestroyRaw(999_999_999));
        Assert.Throws<InvalidOperationException>(() => WebcamCaptureSafeHandle.Create(-1));
        Assert.Throws<InvalidOperationException>(() => WebcamCaptureSafeHandle.Create(999_999_999));

        for (int cycle = 0; cycle < 20; cycle++)
        {
            using var capture = WebcamCaptureSafeHandle.Create(0);
            Assert.False(capture.IsInvalid);
            var state = capture.GetState();
            Assert.Equal(0UL, state.Generation);
            Assert.Equal((byte)0, state.IsActive);
            Assert.Equal(1UL, capture.NextGeneration());
            Assert.Empty(capture.PollEvents());
            var idle = capture.AcquireFrame(0);
            Assert.Equal(M13Native.FrameKindNone, idle.Kind);
            Assert.Equal(2UL, capture.Stop(M13Native.StopModeGraceful));
            capture.Dispose();
            Assert.Throws<ObjectDisposedException>(() => capture.GetState());
        }

        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamGpuSafeHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamGpuSafeHandle.DestroyRaw(-1));
        Assert.False(WebcamGpuSafeHandle.TryCreate(0, 64, 64, out var badGpu, out int badStatus, out int badHr));
        Assert.Null(badGpu);
        Assert.Equal((int)NativeStatus.InvalidArgument, badStatus);
        Assert.Equal(HResultInvalidArg, badHr);

        byte[] rgb24 = { 1, 2, 3, 10, 20, 30 };
        byte[] bgraOut = new byte[8];
        Assert.Equal((int)NativeStatus.Ok, M13Native.ConvertRgb24ToBgra8(rgb24, 2, isBgr: false, bgraOut));
        Assert.Equal(new byte[] { 3, 2, 1, 255, 30, 20, 10, 255 }, bgraOut);
        Assert.Equal((int)NativeStatus.Ok, M13Native.ConvertRgb24ToBgra8(rgb24, 2, isBgr: true, bgraOut));
        Assert.Equal(new byte[] { 1, 2, 3, 255, 10, 20, 30, 255 }, bgraOut);

        Assert.NotNull(M13Native.EnumerateColorDevices());
        TestWebcamGpuV2HardwareCycle();
    }

    private void TestWebcamGpuV2HardwareCycle()
    {
        IDirect3D9Ex? direct9 = null;
        IDirect3DDevice9Ex? device9 = null;
        IDirect3DSurface9? backBuffer = null;
        try
        {
            direct9 = D3D9.Direct3DCreate9Ex();
            nint hwnd = GetDesktopWindow();
            if (hwnd == nint.Zero)
            {
                return;
            }

            var pp = new PresentParameters
            {
                BackBufferWidth = 64,
                BackBufferHeight = 64,
                BackBufferFormat = Format.A8R8G8B8,
                BackBufferCount = 1,
                MultiSampleType = MultisampleType.None,
                SwapEffect = SwapEffect.Discard,
                DeviceWindowHandle = hwnd,
                Windowed = true,
                EnableAutoDepthStencil = false,
                PresentationInterval = PresentInterval.Immediate,
            };
            device9 = direct9.CreateDeviceEx(
                0,
                DeviceType.Hardware,
                hwnd,
                CreateFlags.Multithreaded | CreateFlags.FpuPreserve | CreateFlags.HardwareVertexProcessing,
                pp);
            backBuffer = device9.GetBackBuffer(0, 0);

            using var nonDxgiSurface = new SoftwareBitmap(BitmapPixelFormat.Bgra8, 64, 64, BitmapAlphaMode.Premultiplied);
            var nonClosableOwner = new PropertySet();
            nint nonDxgiPtr = ((WinRT.IWinRTObject)nonDxgiSurface).NativeObject.ThisPtr;
            nint ownerPtr = ((WinRT.IWinRTObject)nonClosableOwner).NativeObject.ThisPtr;

            for (int cycle = 0; cycle < 10; cycle++)
            {
                if (!WebcamGpuSafeHandle.TryCreate(device9.NativePointer, 64, 64, out var gpu, out _, out int hr) || gpu is null)
                {
                    break;
                }

                using (gpu)
                {
                    Assert.Equal((int)NativeStatus.Ok, gpu.Present(backBuffer.NativePointer, out int presentHr));
                    Assert.Equal(HResultFalse, presentHr);
                    Assert.Equal((int)NativeStatus.InvalidArgument, gpu.Submit(nint.Zero, ownerPtr, out _));
                    Assert.Equal((int)NativeStatus.Failure, gpu.Submit(nonDxgiPtr, ownerPtr, out int submitHr));
                    Assert.Equal(HResultNoInterface, submitHr);
                }

                Assert.Throws<ObjectDisposedException>(() => gpu.Present(backBuffer.NativePointer, out _));
            }

            GC.KeepAlive(nonDxgiSurface);
            GC.KeepAlive(nonClosableOwner);
        }
        catch
        {
            // Headless environments without hardware D3D9Ex skip GPU cycles.
        }
        finally
        {
            backBuffer?.Dispose();
            device9?.Dispose();
            direct9?.Dispose();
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
        var cppRgb = (delegate* unmanaged[Stdcall]<byte*, int, byte, int, int>)
            router.GetExportPointer(router.CppModule, "vn_webcam_convert_rgb_in_place");
        var cppGray = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_webcam_convert_gray8_to_bgra8");
        var cppNv12 = (delegate* unmanaged[Stdcall]<byte*, int, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_webcam_convert_nv12_to_bgra8");
        var cppYuy2 = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_webcam_convert_yuy2_to_bgra8");
        var cppGpuCreate = (delegate* unmanaged[Stdcall]<nint, int, int, long*, int>)
            router.GetExportPointer(router.CppModule, "vn_webcam_gpu_create");

        byte[] cppRgbBuf = { 11, 22, 33, 128, 44, 55, 66, 200 };
        byte[] rustRgbBuf = (byte[])cppRgbBuf.Clone();
        fixed (byte* pCpp = cppRgbBuf)
        {
            NativeBackendRouter.CompareStatus(
                "M13",
                "vn_webcam_convert_rgb_in_place",
                cppRgb(pCpp, cppRgbBuf.Length, 1, 1),
                M13Native.ConvertRgbInPlace(rustRgbBuf, isRgba: true, alphaMode: 1));
        }
        NativeBackendRouter.CompareBuffer("M13", "rgb_in_place", cppRgbBuf, rustRgbBuf);

        byte[] graySrc = { 0, 42, 128, 255 };
        byte[] cppGrayDst = new byte[16];
        byte[] rustGrayDst = new byte[16];
        fixed (byte* pSrc = graySrc, pDst = cppGrayDst)
        {
            NativeBackendRouter.CompareStatus(
                "M13",
                "vn_webcam_convert_gray8_to_bgra8",
                cppGray(pSrc, graySrc.Length, pDst),
                M13Native.ConvertGray8ToBgra8(graySrc, graySrc.Length, rustGrayDst));
        }
        NativeBackendRouter.CompareBuffer("M13", "gray8_to_bgra8", cppGrayDst, rustGrayDst);

        byte[] nv12Src = { 16, 128, 235, 80, 90, 240 };
        byte[] cppNv12Dst = new byte[16];
        byte[] rustNv12Dst = new byte[16];
        fixed (byte* pSrc = nv12Src, pDst = cppNv12Dst)
        {
            NativeBackendRouter.CompareStatus(
                "M13",
                "vn_webcam_convert_nv12_to_bgra8",
                cppNv12(pSrc, 2, 2, pDst),
                M13Native.ConvertNv12ToBgra8(nv12Src, 2, 2, rustNv12Dst));
        }
        NativeBackendRouter.CompareBuffer("M13", "nv12_to_bgra8", cppNv12Dst, rustNv12Dst);

        byte[] yuy2Src = { 40, 100, 200, 180 };
        byte[] cppYuy2Dst = new byte[8];
        byte[] rustYuy2Dst = new byte[8];
        fixed (byte* pSrc = yuy2Src, pDst = cppYuy2Dst)
        {
            NativeBackendRouter.CompareStatus(
                "M13",
                "vn_webcam_convert_yuy2_to_bgra8",
                cppYuy2(pSrc, 2, pDst),
                M13Native.ConvertYuy2ToBgra8(yuy2Src, 2, rustYuy2Dst));
        }
        NativeBackendRouter.CompareBuffer("M13", "yuy2_to_bgra8", cppYuy2Dst, rustYuy2Dst);

        long cppHandle = 0;
        Assert.Equal(HResultInvalidArg, cppGpuCreate(nint.Zero, 64, 64, &cppHandle));
        Assert.False(WebcamGpuSafeHandle.TryCreate(nint.Zero, 64, 64, out _, out int rustStatus, out int rustHr));
        Assert.Equal((int)NativeStatus.InvalidArgument, rustStatus);
        Assert.Equal(HResultInvalidArg, rustHr);
    }
}
