using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using Xunit;

namespace VNotch.Tests;

public sealed partial class ClipboardNativePreviewTests
{
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;

    [StructLayout(LayoutKind.Sequential)]
    private struct PreviewInfo { public int Width, Height; public double DpiX, DpiY; }
    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_clipboard_image_preview_sized")]
    private static unsafe partial int DecodeRaw(char* path, int pathLength, byte* encoded, int encodedLength,
        byte* output, int capacity, int targetWidth, int targetHeight, out PreviewInfo info);

    private static unsafe int Decode(char* path, int pathLength, byte* encoded, int encodedLength,
        byte* output, int capacity, out PreviewInfo info) =>
        DecodeRaw(path, pathLength, encoded, encodedLength, output, capacity, 0, 0, out info);

    [Fact]
    public unsafe void InvalidNativePreviewArgumentsCannotWriteOutput()
    {
        byte[] buffer = Enumerable.Repeat((byte)0xcc, 16).ToArray();
        fixed (byte* output = buffer)
        {
            Assert.Equal(VnErrInvalidArg, Decode(null, 0, null, 0, output, buffer.Length, out var info));
            Assert.Equal(default, info);
            byte[] encoded = [1];
            fixed (byte* input = encoded)
            {
                Assert.Equal(VnErrInvalidArg, Decode(null, 0, input, -1, output, buffer.Length, out info));
                Assert.Equal(default, info);
            }
        }
        Assert.All(buffer, value => Assert.Equal(0xcc, value));
    }

    [Fact]
    public unsafe void UndersizedNativePreviewBufferRemainsUntouched()
    {
        var bitmap = BitmapSource.Create(1, 1, 96, 96, PixelFormats.Bgra32, null, new byte[] { 10, 20, 30, 128 }, 4);
        var encoder = new PngBitmapEncoder(); encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var stream = new MemoryStream(); encoder.Save(stream);
        byte[] png = stream.ToArray(), buffer = Enumerable.Repeat((byte)0xcc, 16).ToArray();
        fixed (byte* input = png)
        fixed (byte* output = buffer)
        {
            Assert.Equal(VnErrBufferTooSmall, Decode(null, 0, input, png.Length, output, 3, out var info));
            Assert.Equal(default, info);
        }
        Assert.All(buffer, value => Assert.Equal(0xcc, value));
    }
}
