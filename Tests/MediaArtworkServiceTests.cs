using System;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Media.Imaging;
using VNotch.Services;
using Windows.Foundation;
using Windows.Storage.Streams;
using Xunit;

namespace VNotch.Tests;

public sealed class MediaArtworkServiceTests : IDisposable
{
    private sealed class MockHttpMessageHandler : HttpMessageHandler
    {
        public Func<HttpRequestMessage, HttpResponseMessage>? Handler { get; set; }

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            if (Handler == null)
            {
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.NotFound));
            }

            return Task.FromResult(Handler(request));
        }
    }

    private sealed class FakeOversizedStream : IRandomAccessStreamWithContentType
    {
        public ulong Size { get; set; } = 9 * 1024 * 1024; // 9 MiB
        public string ContentType => "image/png";
        public bool CanRead => true;
        public bool CanWrite => false;
        public ulong Position => 0;

        public IInputStream GetInputStreamAt(ulong position) => throw new NotImplementedException();
        public IOutputStream GetOutputStreamAt(ulong position) => throw new NotImplementedException();
        public void Seek(ulong position) => throw new NotImplementedException();
        public IRandomAccessStream CloneStream() => throw new NotImplementedException();
        public void Dispose() { }
        public IAsyncOperationWithProgress<IBuffer, uint> ReadAsync(IBuffer buffer, uint count, InputStreamOptions options) => throw new NotImplementedException();
        public IAsyncOperationWithProgress<uint, uint> WriteAsync(IBuffer buffer) => throw new NotImplementedException();
        public IAsyncOperation<bool> FlushAsync() => throw new NotImplementedException();
    }

    private static byte[] CreateTestPngBytes(int width, int height)
    {
        var pixelFormat = System.Windows.Media.PixelFormats.Bgra32;
        int stride = width * 4;
        byte[] pixels = new byte[stride * height];
        for (int i = 0; i < pixels.Length; i += 4)
        {
            pixels[i] = 255;     // B
            pixels[i + 1] = 128; // G
            pixels[i + 2] = 64;  // R
            pixels[i + 3] = 255; // A
        }

        var source = BitmapSource.Create(width, height, 96, 96, pixelFormat, null, pixels, stride);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(source));
        using var ms = new MemoryStream();
        encoder.Save(ms);
        return ms.ToArray();
    }

    [Fact]
    public async Task DownloadImageAsync_WhenContentLengthExceedsLimit_RejectsImmediately()
    {
        var handler = new MockHttpMessageHandler
        {
            Handler = _ =>
            {
                var response = new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new ByteArrayContent(new byte[10])
                };
                response.Content.Headers.ContentLength = 9 * 1024 * 1024; // 9 MiB declared
                return response;
            }
        };

        using var client = new HttpClient(handler);
        using var service = new MediaArtworkService(ArtworkTestDownload.FromClient(client));

        var result = await service.DownloadImageAsync("https://example.com/huge.png");

        Assert.Null(result);
    }

    [Fact]
    public async Task DownloadImageAsync_WhenStreamExceedsLimit_AbortsDownload()
    {
        var handler = new MockHttpMessageHandler
        {
            Handler = _ =>
            {
                // Generate a stream exceeding 8 MiB without Content-Length
                byte[] chunk = new byte[9 * 1024 * 1024]; // 9 MiB
                var response = new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new ByteArrayContent(chunk)
                };
                response.Content.Headers.ContentLength = null; // chunked / no content length
                return response;
            }
        };

        using var client = new HttpClient(handler);
        using var service = new MediaArtworkService(ArtworkTestDownload.FromClient(client));

        var result = await service.DownloadImageAsync("https://example.com/stream-huge.png");

        Assert.Null(result);
    }

    [Fact]
    public async Task DownloadImageAsync_ValidImage_DecodesAndFreezesOffUiThread()
    {
        byte[] pngBytes = CreateTestPngBytes(1600, 1200);

        var handler = new MockHttpMessageHandler
        {
            Handler = _ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(pngBytes)
            }
        };

        using var client = new HttpClient(handler);
        using var service = new MediaArtworkService(ArtworkTestDownload.FromClient(client));

        var bitmap = await service.DownloadImageAsync("https://example.com/artwork.png");

        Assert.NotNull(bitmap);
        Assert.True(bitmap.IsFrozen);
        Assert.Equal(512, bitmap.DecodePixelWidth);
        Assert.Equal(512, bitmap.PixelWidth);
        Assert.Equal(384, bitmap.PixelHeight);
    }

    [Theory]
    [InlineData(1024, 8192, 64, 512)]
    [InlineData(800, 7500, 54, 512)]
    [InlineData(8192, 1024, 512, 64)]
    [InlineData(800, 900, 455, 512)]
    public async Task DownloadImageAsync_BoundsLongestDecodedEdge(int width, int height, int expectedWidth, int expectedHeight)
    {
        byte[] bytes = CreateTestPngBytes(width, height);
        var handler = new MockHttpMessageHandler
        {
            Handler = _ => new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(bytes) }
        };
        using var client = new HttpClient(handler);
        using var service = new MediaArtworkService(ArtworkTestDownload.FromClient(client));

        var image = await service.DownloadImageAsync("https://example.com/portrait.png");

        Assert.NotNull(image);
        Assert.True(image.IsFrozen);
        Assert.InRange(image.PixelWidth, 1, 1024);
        Assert.InRange(image.PixelHeight, 1, 1024);
        Assert.Equal(expectedWidth, image.PixelWidth);
        Assert.Equal(expectedHeight, image.PixelHeight);
    }

    [Fact]
    public async Task DownloadImageAsync_InvalidImageBytes_ReturnsNullSafely()
    {
        var handler = new MockHttpMessageHandler
        {
            Handler = _ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(new byte[] { 1, 2, 3, 4, 5 })
            }
        };

        using var client = new HttpClient(handler);
        using var service = new MediaArtworkService(ArtworkTestDownload.FromClient(client));

        var bitmap = await service.DownloadImageAsync("https://example.com/corrupt.png");

        Assert.Null(bitmap);
    }

    [Fact]
    public async Task ConvertToWpfBitmapAsync_WhenStreamExceedsLimit_ReturnsNull()
    {
        using var service = new MediaArtworkService();
        var fakeStream = new FakeOversizedStream { Size = 10 * 1024 * 1024 };

        var result = await service.ConvertToWpfBitmapAsync(fakeStream);

        Assert.Null(result);
    }

    [Theory]
    [InlineData("SoundCloud")]
    [InlineData("Apple Music")]
    [InlineData("TIDAL")]
    [InlineData("Deezer")]
    [InlineData("Bandcamp")]
    public void MusicServicesKeepOriginalArtwork(string platform)
    {
        using var service = new MediaArtworkService();
        var card = CreateSpotifySmtcCardBitmap([92, 86, 85, 255]);
        var landscape = new CroppedBitmap(card, new System.Windows.Int32Rect(0, 0, 300, 200));
        landscape.Freeze();
        foreach (bool smartCrop in new[] { false, true })
        {
            service.EnableSmartCrop = smartCrop;
            Assert.Same(card, service.CropToSquare(card, platform));
            Assert.Same(card, service.CropToSquare(card, platform, forceCenterCrop: true));
            Assert.Same(landscape, service.CropToSquare(landscape, platform));
            Assert.Same(landscape, service.CropToSquare(landscape, platform, forceCenterCrop: true));
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void SpotifyRemovesOnlyTheLogoCardAndPreservesCleanCovers(bool smartCrop)
    {
        using var service = new MediaArtworkService { EnableSmartCrop = smartCrop };
        foreach (byte[] backdrop in new[] { new byte[] { 92, 86, 85, 255 }, new byte[] { 6, 6, 6, 255 } })
        {
            var card = CreateSpotifySmtcCardBitmap(backdrop);
            var cropped = service.CropToSquare(card, "Spotify", forceCenterCrop: true);
            Assert.NotNull(cropped);
            Assert.Equal(198, cropped.PixelWidth);
            Assert.Equal(198, cropped.PixelHeight);
            var expected = new CroppedBitmap(card, new System.Windows.Int32Rect(51, 30, 198, 198));
            byte[] expectedPixels = new byte[198 * 198 * 4];
            byte[] actualPixels = new byte[expectedPixels.Length];
            expected.CopyPixels(expectedPixels, 198 * 4, 0);
            cropped.CopyPixels(actualPixels, 198 * 4, 0);
            Assert.Equal(expectedPixels, actualPixels);
            Assert.Equal(actualPixels, Pixels(service.CropToSquare(card, "spotify")!));
            Assert.Same(cropped, service.CropToSquare(cropped, "Spotify"));
        }
        byte[] coverPixels = new byte[300 * 300 * 4];
        for (int i = 0; i < coverPixels.Length; i += 4)
        {
            coverPixels[i] = 200;
            coverPixels[i + 1] = 100;
            coverPixels[i + 2] = 40;
            coverPixels[i + 3] = 255;
        }
        var clean = BitmapSource.Create(300, 300, 96, 96, System.Windows.Media.PixelFormats.Bgra32, null, coverPixels, 300 * 4);
        clean.Freeze();
        Assert.Same(clean, service.CropToSquare(clean, "Spotify", forceCenterCrop: true));
        var landscape = new CroppedBitmap(clean, new System.Windows.Int32Rect(0, 0, 300, 200));
        landscape.Freeze();
        Assert.Same(landscape, service.CropToSquare(landscape, "Spotify"));
    }

    private static byte[] Pixels(BitmapSource source)
    {
        byte[] pixels = new byte[source.PixelWidth * source.PixelHeight * 4];
        source.CopyPixels(pixels, source.PixelWidth * 4, 0);
        return pixels;
    }

    private static BitmapSource CreateSpotifySmtcCardBitmap(byte[] backdropBgra)
    {
        const int size = 300;
        const int stride = size * 4;
        byte[] pixels = new byte[size * stride];
        for (int y = 0; y < size; y++)
        {
            for (int x = 0; x < size; x++)
            {
                int off = y * stride + x * 4;
                if (y >= 26 && y < 230 && x >= 48 && x < 252)
                {
                    pixels[off] = 20;
                    pixels[off + 1] = 20;
                    pixels[off + 2] = 220;
                    pixels[off + 3] = 255;
                }
                else if (y >= 246 && y < 276 && x >= 90 && x < 210)
                {
                    pixels[off] = 245;
                    pixels[off + 1] = 245;
                    pixels[off + 2] = 245;
                    pixels[off + 3] = 255;
                }
                else
                {
                    pixels[off] = backdropBgra[0];
                    pixels[off + 1] = backdropBgra[1];
                    pixels[off + 2] = backdropBgra[2];
                    pixels[off + 3] = backdropBgra[3];
                }
            }
        }
        var bmp = BitmapSource.Create(
            size, size, 96, 96, System.Windows.Media.PixelFormats.Bgra32, null, pixels, stride);
        bmp.Freeze();
        return bmp;
    }

    public void Dispose()
    {
    }
}
