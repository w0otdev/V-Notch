using System.Collections;
using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ClipboardMemoryOptimizationTests
{
    [Fact]
    public async Task SerializedEncodingPreservesOriginalPixelsDpiAlphaAndFingerprint()
    {
        var image = Image(797, 613);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(image));
        using var expected = new MemoryStream();
        encoder.Save(expected);
        var captures = await Task.WhenAll(Enumerable.Range(0, 4).Select(i =>
            ClipboardHistoryController.EncodeImageAsync(new ClipboardCapture { Text = $"capture {i}" }, image)));
        for (int i = 0; i < captures.Length; i++)
        {
            Assert.Equal($"capture {i}", captures[i].Text);
            Assert.Equal(expected.ToArray(), captures[i].ImagePng);
        }
        // A failed encode must not hold the gate and block subsequent captures.
        await Assert.ThrowsAnyAsync<Exception>(() => ClipboardHistoryController.EncodeImageAsync(new(), null!));
        var next = await ClipboardHistoryController.EncodeImageAsync(new(), image).WaitAsync(TimeSpan.FromSeconds(10));
        Assert.Equal(expected.ToArray(), next.ImagePng);
    }

    [Fact]
    public async Task CacheTrimKeepsWarmTailAndReloadsEvictedImagesWithoutChangingPixels()
    {
        string root = Directory.CreateTempSubdirectory("vnotch-memory-test-").FullName;
        try
        {
            await using var store = new ClipboardHistoryStore(root);
            await store.InitializeAsync();
            var entries = new List<ClipboardEntry>();
            var previews = new List<BitmapSource>();
            for (int i = 0; i < 5; i++)
            {
                entries.Add((await store.ImportAsync(new ClipboardCapture { ImagePng = Png(Image(50 + i, 40)) })).Entry!);
                previews.Add((await store.GetImagePreviewAsync(entries[^1].Id))!);
            }
            using var cancelled = new CancellationTokenSource(); cancelled.Cancel();
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => store.TrimMemoryCachesAsync(cancelled.Token));
            await store.TrimMemoryCachesAsync();
            var reloaded = (await store.GetImagePreviewAsync(entries[0].Id))!;
            Assert.Equal(Pixels(previews[0]), Pixels(reloaded));
            Assert.Equal(5, store.Snapshot().Count);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    private static BitmapSource Image(int width, int height)
    {
        byte[] pixels = new byte[width * height * 4]; new Random(width).NextBytes(pixels);
        var image = BitmapSource.Create(width, height, 120, 144, PixelFormats.Bgra32, null, pixels, width * 4);
        image.Freeze(); return image;
    }

    private static byte[] Png(BitmapSource image)
    {
        var encoder = new PngBitmapEncoder(); encoder.Frames.Add(BitmapFrame.Create(image));
        using var stream = new MemoryStream(); encoder.Save(stream); return stream.ToArray();
    }

    private static byte[] Pixels(BitmapSource image)
    {
        var pixels = new byte[image.PixelWidth * image.PixelHeight * 4];
        image.CopyPixels(pixels, image.PixelWidth * 4, 0); return pixels;
    }

    private sealed class ChunkedInput(byte[] bytes, CancellationTokenSource? cancellation = null, int reportedExtraBytes = 0) : Stream
    {
        private readonly MemoryStream _inner = new(bytes);
        public int LargestRead { get; private set; }
        public override bool CanRead => _inner.CanRead;
        public override bool CanSeek => true;
        public override bool CanWrite => false;
        public override long Length => _inner.Length + reportedExtraBytes;
        public override long Position { get => _inner.Position; set => _inner.Position = value; }
        public override int Read(byte[] buffer, int offset, int count) => Read(buffer.AsSpan(offset, count));
        public override int Read(Span<byte> buffer)
        {
            LargestRead = Math.Max(LargestRead, buffer.Length);
            int read = _inner.Read(buffer[..Math.Min(buffer.Length, 4096)]);
            cancellation?.Cancel(); return read;
        }
        public override long Seek(long offset, SeekOrigin origin) => _inner.Seek(offset, origin);
        public override void Flush() { }
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
        protected override void Dispose(bool disposing) { if (disposing) _inner.Dispose(); base.Dispose(disposing); }
    }
}
