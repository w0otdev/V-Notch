using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class CanvasMemoryStreamTests
{
    [Fact]
    public async Task LoopbackSourceServesVideoAndByteRangesFromMemory()
    {
        byte[] video = [0, 1, 2, 3, 4, 5];
        using var source = new CanvasMemoryStream(video);
        using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(3) };

        Assert.True(source.Source.IsLoopback);
        Assert.Equal(video, await client.GetByteArrayAsync(source.Source));

        using var request = new HttpRequestMessage(HttpMethod.Get, source.Source);
        request.Headers.Range = new RangeHeaderValue(2, 4);
        using var response = await client.SendAsync(request);
        Assert.Equal(HttpStatusCode.PartialContent, response.StatusCode);
        Assert.Equal("video/mp4", response.Content.Headers.ContentType?.MediaType);
        Assert.Equal("bytes 2-4/6", response.Content.Headers.ContentRange?.ToString());
        Assert.Equal(new byte[] { 2, 3, 4 }, await response.Content.ReadAsByteArrayAsync());
    }

    [Theory]
    [InlineData("bytes=-2", HttpStatusCode.PartialContent, "bytes 4-5/6")]
    [InlineData("bytes=99-", HttpStatusCode.RequestedRangeNotSatisfiable, "bytes */6")]
    [InlineData("bytes=0-1,4-5", HttpStatusCode.RequestedRangeNotSatisfiable, "bytes */6")]
    public async Task RangeRequestsRespectVideoBounds(string range, HttpStatusCode status, string expectedRange)
    {
        using var source = new CanvasMemoryStream([0, 1, 2, 3, 4, 5]);
        using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(3) };
        using var request = new HttpRequestMessage(HttpMethod.Get, source.Source);
        request.Headers.TryAddWithoutValidation("Range", range);

        using var response = await client.SendAsync(request);

        Assert.Equal(status, response.StatusCode);
        Assert.Equal(expectedRange, response.Content.Headers.ContentRange?.ToString());
    }

    [Fact]
    public async Task HeadHasNoBodyAndOtherPathsCannotReadVideo()
    {
        using var source = new CanvasMemoryStream([0, 1, 2]);
        using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(3) };
        using var head = new HttpRequestMessage(HttpMethod.Head, source.Source);
        using var response = await client.SendAsync(head);
        Assert.Equal(3L, response.Content.Headers.ContentLength);
        Assert.Empty(await response.Content.ReadAsByteArrayAsync());

        using var missing = await client.GetAsync(new Uri(source.Source, "/other.mp4"));
        Assert.Equal(HttpStatusCode.NotFound, missing.StatusCode);
    }

    [Fact]
    public async Task DisposalStopsPlaybackAccess()
    {
        var source = new CanvasMemoryStream([0, 1, 2]);
        using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(3) };
        Assert.Equal(new byte[] { 0, 1, 2 }, await client.GetByteArrayAsync(source.Source));

        source.Dispose();
        source.Dispose();

        await Assert.ThrowsAsync<HttpRequestException>(() => client.GetAsync(source.Source));
    }
}
