using System.Runtime.InteropServices;
using VNotch.Benchmarks;
using VNotch.Controllers;
using VNotch.Interop;
using Xunit;

namespace VNotch.Tests;

public sealed partial class GlassBoxBlurTests
{
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_glass_frame_fingerprint_compute_v2(
        ReadOnlySpan<byte> pixels,
        int width,
        int height,
        out ulong outHash);

    [Theory]
    [InlineData(1, 1, 1)]
    [InlineData(2, 3, 1)]
    [InlineData(63, 17, 8)]
    [InlineData(64, 19, 9)]
    [InlineData(65, 21, 10)]
    [InlineData(127, 67, 20)]
    [InlineData(515, 280, 20)]
    [InlineData(1120, 1020, 8)]
    [InlineData(65, 3, 2050)]
    public void ThreePassesMatchOriginalByteForByteIncludingPartitionBoundaries(int w, int h, int radius)
    {
        byte[] expected = new byte[w * h * 4];
        new Random(42).NextBytes(expected);
        byte[] actual = (byte[])expected.Clone();
        byte[] oldScratch = new byte[expected.Length], newScratch = new byte[expected.Length];
        for (int pass = 0; pass < 3; pass++)
        {
            BaselineBoxBlur.BoxBlurHorizontal(expected, oldScratch, w, radius, 0, h);
            GlassBoxBlur.Horizontal(actual, newScratch, w, h, radius);
            Assert.True(oldScratch.AsSpan().SequenceEqual(newScratch), "Horizontal pixels differ");
            BaselineBoxBlur.BoxBlurVertical(oldScratch, expected, w, h, radius, 0, w);
            GlassBoxBlur.Vertical(newScratch, actual, w, h, radius);
            Assert.True(expected.AsSpan().SequenceEqual(actual), "Vertical pixels differ");
        }
    }

    [Theory]
    [InlineData(0)]
    [InlineData(255)]
    public void BlurPreservesConstantChannelsAtAllEdges(byte value)
    {
        const int w = 131, h = 79;
        byte[] pixels = Enumerable.Repeat(value, w * h * 4).ToArray();
        byte[] scratch = new byte[pixels.Length], output = new byte[pixels.Length];
        GlassBoxBlur.Horizontal(pixels, scratch, w, h, 20);
        GlassBoxBlur.Vertical(scratch, output, w, h, 20);
        Assert.True(pixels.AsSpan().SequenceEqual(output));
    }

    [Fact]
    public void GlassFrameFingerprint_HandlesOddWidthAndUnalignedSliceIdentically()
    {
        const int width = 7;
        const int height = 5;
        byte[] buffer = new byte[width * height * 4 + 1];
        for (int i = 0; i < width * height * 4; i++)
            buffer[i] = (byte)((i * 31 + 17) & 0xFF);

        Assert.Equal(0, vn_glass_frame_fingerprint_compute_v2(buffer.AsSpan(0, width * height * 4), width, height, out ulong alignedHash));
        Assert.NotEqual(0UL, alignedHash);

        Buffer.BlockCopy(buffer, 0, buffer, 1, width * height * 4);
        Assert.Equal(0, vn_glass_frame_fingerprint_compute_v2(buffer.AsSpan(1, width * height * 4), width, height, out ulong unalignedHash));
        Assert.Equal(alignedHash, unalignedHash);
    }
}
