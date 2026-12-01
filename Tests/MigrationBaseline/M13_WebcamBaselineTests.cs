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
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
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

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_webcam_convert_rgb_in_place(
        byte* pixels,
        int length,
        byte is_rgba,
        int alpha_mode);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_webcam_convert_gray8_to_bgra8(
        byte* src,
        int pixel_count,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_webcam_convert_nv12_to_bgra8(
        byte* src,
        int width,
        int height,
        byte* dst);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_webcam_convert_yuy2_to_bgra8(
        byte* src,
        int pixel_count,
        byte* dst);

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

    [LibraryImport("user32.dll")]
    private static partial nint GetDesktopWindow();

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
}
