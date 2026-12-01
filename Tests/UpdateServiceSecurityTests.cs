using System.IO;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class UpdateServiceSecurityTests
{
    private const string ReleaseRoot = "https://github.com/w0otdev/V-Notch/releases/download/v99.0.0/";
    [Fact]
    public void SelectReleaseAssets_PrefersSelfContained_AndNeverSelectsOtherExe()
    {
        using var doc = JsonDocument.Parse("{\"assets\":[{\"name\":\"malware.exe\",\"browser_download_url\":\"https://example.test/malware.exe\"},{\"name\":\"V-Notch-Setup.exe\",\"browser_download_url\":\"https://example.test/setup\"},{\"name\":\"V-Notch-Setup.exe.sha256\",\"browser_download_url\":\"https://example.test/setup.sha\"},{\"name\":\"V-Notch-Setup-SelfContained.exe\",\"browser_download_url\":\"https://example.test/sc\"},{\"name\":\"V-Notch-Setup-SelfContained.exe.sha256\",\"browser_download_url\":\"https://example.test/sc.sha\"}]}");
        var selected = UpdateService.SelectReleaseAssets(doc.RootElement);
        Assert.Equal("V-Notch-Setup-SelfContained.exe", selected.Installer?.Name);
        Assert.Equal("V-Notch-Setup-SelfContained.exe.sha256", selected.Checksum?.Name);
    }

    [Fact]
    public void SelectReleaseAssets_ReturnsNoInstaller_WhenExactNameMissing()
    {
        using var doc = JsonDocument.Parse("{\"assets\":[{\"name\":\"V-Notch-Setup-evil.exe\",\"browser_download_url\":\"https://example.test/a\"}]}");
        Assert.Null(UpdateService.SelectReleaseAssets(doc.RootElement).Installer);
    }

    [Fact]
    public void HashesMatch_AcceptsExactHash_AndRejectsOneByteChange()
    {
        const string good = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        const string changed = "BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        Assert.True(UpdateService.HashesMatch(good, good.ToLowerInvariant()));
        Assert.False(UpdateService.HashesMatch(good, changed));
    }

    [Fact]
    public async Task DownloadInstaller_RejectsHttpRedirect()
    {
        var service = CreateService(_ => new HttpResponseMessage(HttpStatusCode.Redirect) { Headers = { Location = new Uri("http://evil.test/setup") } });
        await using var temp = new TempFile();
        await Assert.ThrowsAsync<InvalidOperationException>(() => service.DownloadInstallerAsync(ReleaseRoot + "setup", temp.Path, null, default));
    }

    [Fact]
    public async Task DownloadInstaller_RejectsContentOverLimit()
    {
        var response = new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent([]) };
        response.Content.Headers.ContentLength = UpdateSecurityPolicy.MaximumInstallerBytes + 1;
        var service = CreateService(_ => response);
        await using var temp = new TempFile();
        await Assert.ThrowsAsync<InvalidDataException>(() => service.DownloadInstallerAsync(ReleaseRoot + "setup", temp.Path, null, default));
    }

    [Fact]
    public async Task DownloadInstaller_HonorsCancellation()
    {
        var service = CreateService(_ => new HttpResponseMessage(HttpStatusCode.OK) { Content = new StreamContent(new BlockingStream()) });
        using var cts = new CancellationTokenSource();
        await cts.CancelAsync();
        await using var temp = new TempFile();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => service.DownloadInstallerAsync(ReleaseRoot + "setup", temp.Path, null, cts.Token));
    }

    [Theory]
    [InlineData("https://attackergithubusercontent.com/setup")]
    [InlineData("https://github-production-release-asset-attacker.s3.amazonaws.com/setup")]
    [InlineData("https://example.test/setup")]
    [InlineData("https://github.com/w0otdev/V-Notch-evil/releases/download/v99.0.0/setup")]
    [InlineData("https://raw.githubusercontent.com/w0otdev/V-Notch/main/setup")]
    public async Task DownloadInstaller_RejectsUnapprovedOriginWithoutMakingRequest(string url)
    {
        bool requested = false;
        var service = CreateService(_ => { requested = true; return new(HttpStatusCode.OK); });
        await using var temp = new TempFile();
        await Assert.ThrowsAsync<InvalidOperationException>(() => service.DownloadInstallerAsync(url, temp.Path, null, default));
        Assert.False(requested);
        Assert.False(File.Exists(temp.Path));
    }

    [Fact]
    public async Task DownloadInstaller_RejectsUntrustedHttpsRedirectBeforeContactingTarget()
    {
        int requests = 0;
        var service = CreateService(_ =>
        {
            requests++;
            return new(HttpStatusCode.Redirect) { Headers = { Location = new Uri("https://evil.example/setup") } };
        });
        await using var temp = new TempFile();
        await Assert.ThrowsAsync<InvalidOperationException>(() => service.DownloadInstallerAsync(ReleaseRoot + "setup", temp.Path, null, default));
        Assert.Equal(1, requests);
        Assert.False(File.Exists(temp.Path));
    }

    [Theory]
    [InlineData("objects.githubusercontent.com")]
    [InlineData("release-assets.githubusercontent.com")]
    public async Task DownloadInstaller_AcceptsGitHubReleaseCdnRedirect(string host)
    {
        int requests = 0;
        var service = CreateService(request =>
        {
            requests++;
            return request.RequestUri!.Host == "github.com"
                ? new(HttpStatusCode.Redirect) { Headers = { Location = new Uri($"https://{host}/asset") } }
                : new(HttpStatusCode.OK) { Content = new ByteArrayContent([1, 2, 3]) };
        });
        await using var temp = new TempFile();
        await service.DownloadInstallerAsync(ReleaseRoot + "setup", temp.Path, null, default);
        Assert.Equal(2, requests);
        Assert.Equal(new byte[] { 1, 2, 3 }, await File.ReadAllBytesAsync(temp.Path));
    }

    [Fact]
    public async Task RedirectsPreserveRepresentationHeadersWithoutForwardingCredentials()
    {
        int requests = 0;
        var service = CreateService(request =>
        {
            requests++;
            Assert.Equal("application/vnd.github+json", Assert.Single(request.Headers.GetValues("Accept")));
            Assert.Equal("\"release-etag\"", Assert.Single(request.Headers.GetValues("If-None-Match")));
            Assert.Equal(requests == 1, request.Headers.Contains("Authorization"));
            Assert.Equal(requests == 1, request.Headers.Contains("Cookie"));
            Assert.Equal(requests == 1, request.Headers.Host != null);
            return requests switch
            {
                1 => new(HttpStatusCode.Redirect) { Headers = { Location = new Uri("/moved", UriKind.Relative) } },
                2 => new(HttpStatusCode.TemporaryRedirect) { Headers = { Location = new Uri("https://release-assets.githubusercontent.com/asset") } },
                _ => new(HttpStatusCode.OK)
            };
        });
        using var request = new HttpRequestMessage(HttpMethod.Get, "https://api.github.com/releases");
        request.Headers.TryAddWithoutValidation("Accept", "application/vnd.github+json");
        request.Headers.TryAddWithoutValidation("If-None-Match", "\"release-etag\"");
        request.Headers.TryAddWithoutValidation("Authorization", "Bearer test-only");
        request.Headers.TryAddWithoutValidation("Cookie", "test-only=value");
        request.Headers.Host = "api.github.com";
        using var response = await service.SendHttpsAsync(request, default);
        Assert.Equal(HttpStatusCode.OK, response.StatusCode);
        Assert.Equal(3, requests);
    }

    [Fact]
    public async Task ReleaseEndpointsParseStreamsWithoutBufferingContentAsAString()
    {
        const string feed = "<feed xmlns=\"http://www.w3.org/2005/Atom\"><entry><id>tag:github.com,2008:Repository/123/v1.0.0</id><updated>2026-10-04T00:00:00Z</updated><content>notes</content></entry></feed>";
        var service = CreateService(_ => new(HttpStatusCode.OK)
        {
            Content = new StreamOnlyContent(feed)
        });
        Assert.Equal("1.0.0", (await service.CheckForUpdatesAsync())?.Version);
        Assert.Equal("1.0.0", Assert.Single(await service.GetAllReleasesAsync()).Version);
    }

    [Fact]
    public async Task CheckForUpdates_InvalidReleaseJson_ReturnsNull()
    {
        var service = CreateService(_ => new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("not xml") });
        Assert.Null(await service.CheckForUpdatesAsync());
    }

    [Theory]
    [InlineData("1.8.0", "1.7.9", 1)]
    [InlineData("1.7.0", "1.7.0", 0)]
    [InlineData("1.7.0", "1.7.1", -1)]
    [InlineData("invalid", "1.7.0", 0)]
    public void CompareVersions_HandlesValidAndInvalidValues(string left, string right, int expectedSign)
    {
        var result = UpdateService.CompareVersions(left, right);
        Assert.Equal(expectedSign, Math.Sign(result));
    }

    [Fact]
    public async Task CheckForUpdates_DisposeCancelsInFlightRequest()
    {
        var requestStarted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var service = new UpdateService(
            new HttpClient(new AsyncStubHandler(async (_, ct) =>
            {
                requestStarted.TrySetResult();
                await Task.Delay(Timeout.InfiniteTimeSpan, ct);
                return new HttpResponseMessage(HttpStatusCode.OK);
            })),
            new UpdateSecurityPolicy(),
            _ => (true, string.Empty));

        Task<UpdateInfo?> checkTask = service.CheckForUpdatesAsync(forceRefresh: true);
        await requestStarted.Task.WaitAsync(TimeSpan.FromSeconds(1));
        service.Dispose();

        UpdateInfo? result = await checkTask.WaitAsync(TimeSpan.FromSeconds(1));
        Assert.Null(result);
    }

    [Fact]
    public async Task OverlappingConcurrentChecksAndChangelogPages_RouteEventsWithoutDroppingSiblingJobs()
    {
        var checkEntered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var changelogEntered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var releaseChangelogFirst = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var releaseCheckSecond = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

        const string atomXml = "<feed xmlns=\"http://www.w3.org/2005/Atom\"><entry><id>tag:github.com,2008:Repository/123/v1.0.0</id><updated>2026-10-04T00:00:00Z</updated><content>atom-notes</content></entry></feed>";
        const string apiJson = "[{\"tag_name\":\"v2.0.0\",\"body\":\"api-notes\",\"draft\":false,\"published_at\":\"2026-11-01T00:00:00Z\"}]";

        using var service = new UpdateService(
            new HttpClient(new AsyncStubHandler(async (request, ct) =>
            {
                if (request.RequestUri!.AbsolutePath.EndsWith("/releases.atom", StringComparison.Ordinal))
                {
                    checkEntered.TrySetResult();
                    await releaseCheckSecond.Task.WaitAsync(ct);
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(atomXml) };
                }

                changelogEntered.TrySetResult();
                await releaseChangelogFirst.Task.WaitAsync(ct);
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(apiJson) };
            })),
            new UpdateSecurityPolicy(),
            _ => (true, string.Empty));

        Task<UpdateInfo?> checkTask = service.CheckForUpdatesAsync(forceRefresh: true);
        Task<ReleaseHistoryPage> pageTask = service.GetChangelogPageAsync(1, CancellationToken.None);

        await Task.WhenAll(checkEntered.Task, changelogEntered.Task).WaitAsync(TimeSpan.FromSeconds(5));
        releaseChangelogFirst.TrySetResult();
        ReleaseHistoryPage page = await pageTask.WaitAsync(TimeSpan.FromSeconds(5));
        releaseCheckSecond.TrySetResult();
        UpdateInfo? check = await checkTask.WaitAsync(TimeSpan.FromSeconds(5));

        Assert.Single(page.Releases);
        Assert.Equal("2.0.0", page.Releases[0].Version);
        Assert.NotNull(check);
        Assert.Equal("1.0.0", check!.Version);
    }

    private static UpdateService CreateService(Func<HttpRequestMessage, HttpResponseMessage> reply) =>
        new(new HttpClient(new StubHandler(reply)), new UpdateSecurityPolicy(), _ => (true, string.Empty));

    private sealed class StubHandler(Func<HttpRequestMessage, HttpResponseMessage> reply) : HttpMessageHandler
    { protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) => Task.FromResult(reply(request)); }
    private sealed class AsyncStubHandler(Func<HttpRequestMessage, CancellationToken, Task<HttpResponseMessage>> reply) : HttpMessageHandler
    { protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) => reply(request, cancellationToken); }
    private sealed class BlockingStream : MemoryStream
    { public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default) => ValueTask.FromCanceled<int>(cancellationToken); }
    private sealed class StreamOnlyContent(string json) : HttpContent
    {
        protected override Task<Stream> CreateContentReadStreamAsync() =>
            Task.FromResult<Stream>(new MemoryStream(Encoding.UTF8.GetBytes(json)));
        protected override Task SerializeToStreamAsync(Stream stream, TransportContext? context) =>
            throw new InvalidOperationException("Content must be consumed as a stream.");
        protected override bool TryComputeLength(out long length) { length = 0; return false; }
    }
    private sealed class TempFile : IAsyncDisposable
    {
        public string Path { get; } = System.IO.Path.Combine(System.IO.Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        public ValueTask DisposeAsync()
        {
            if (File.Exists(Path)) File.Delete(Path);
            return ValueTask.CompletedTask;
        }
    }
}
