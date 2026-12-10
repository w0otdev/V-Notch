using System;
using System.Collections.Generic;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

public sealed class ReleaseFeedIntegrationTests(ITestOutputHelper output)
{
    [Fact]
    public async Task MultiEntryAtomFeed_ParsesStableAndPrereleaseTagsReleaseNotesAndMatchesAssets()
    {
        const string atomXml = """
            <?xml version="1.0" encoding="UTF-8"?>
            <feed xmlns="http://www.w3.org/2005/Atom">
              <entry>
                <id>tag:github.com,2008:Repository/100/not-a-valid-version</id>
                <updated>2026-10-31T15:00:00Z</updated>
                <content type="html">&lt;p&gt;Invalid version tag&lt;/p&gt;</content>
              </entry>
              <entry>
                <id>tag:github.com,2008:Repository/100/v99.2.0-beta.14.1</id>
                <updated>2026-10-31T14:00:00Z</updated>
                <link rel="alternate" type="text/html" href="https://github.com/w0otdev/V-Notch/releases/tag/v99.2.0-beta.14.1"/>
                <content type="html">&lt;h2&gt;Beta Release&lt;/h2&gt;&lt;ul&gt;&lt;li&gt;Pre-release channel change&lt;/li&gt;&lt;/ul&gt;</content>
              </entry>
              <entry>
                <id>tag:github.com,2008:Repository/100/v99.1.0</id>
                <updated>2026-10-31T13:00:00Z</updated>
                <link rel="alternate" type="text/html" href="https://github.com/w0otdev/V-Notch/releases/tag/v99.1.0"/>
                <content type="html"><![CDATA[
                  <h2>Stable Release</h2>
                  <p>Open <strong>Settings</strong> &amp; choose <code>Translate</code>.</p>
                  <ol><li>Read <a href="https://example.com/notes">release notes</a></li></ol>
                  <ul><li><input type="checkbox" disabled checked>Ready</li><li><input type="checkbox" disabled>Pending</li></ul>
                  <blockquote><p>Keep this setting.</p></blockquote>
                  <pre><code>example()</code></pre>
                  <table><thead><tr><th>Version</th></tr></thead><tbody><tr><td>2.4</td></tr></tbody></table>
                ]]></content>
              </entry>
            </feed>
            """;

        using var ecdsa = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        string publicKeyPem = ecdsa.ExportSubjectPublicKeyInfoPem();

        var routes = new Dictionary<string, (byte[] Body, string ContentType)>(StringComparer.Ordinal)
        {
            ["https://github.com/w0otdev/V-Notch/releases.atom"] = (Encoding.UTF8.GetBytes(atomXml), "application/atom+xml")
        };

        AddSignedManifest(routes, ecdsa, "99.1.0", UpdateService.SetupName);
        AddSignedManifest(routes, ecdsa, "99.2.0-beta.14.1", UpdateService.SelfContainedSetupName);

        using var client = new HttpClient(newSyntheticFeedHandler(routes));
        using var updater = new UpdateService(client, new UpdateSecurityPolicy(), manifestPublicKey: publicKeyPem);

        var allReleases = await updater.GetAllReleasesAsync();
        Assert.Equal(3, allReleases.Count);
        Assert.Contains(allReleases, r => r.Version == "99.2.0-beta.14.1" && r.IsPrerelease && r.ReleaseNotes.Contains("Pre-release channel change"));
        var stableNotes = Assert.Single(allReleases, r => r.Version == "99.1.0" && !r.IsPrerelease).ReleaseNotes;
        Assert.Contains("Open **Settings** & choose `Translate`.", stableNotes);
        Assert.Contains("[release notes](https://example.com/notes)", stableNotes);
        Assert.Contains("[x] Ready", stableNotes);
        Assert.Contains("[ ] Pending", stableNotes);
        var ops = AiMarkdown.ParseIr(stableNotes);
        var topLevelBlocks = ExtractTopLevelBlockStarts(ops);
        Assert.Collection(topLevelBlocks,
            op => Assert.Equal((MarkdownIrOpKind.StartHeading, (byte)2), (op.Kind, op.Param)),
            op => Assert.Equal(MarkdownIrOpKind.StartParagraph, op.Kind),
            op => Assert.True(op.Kind == MarkdownIrOpKind.StartList && op.Param != 0),
            op => Assert.True(op.Kind == MarkdownIrOpKind.StartList && op.Param == 0),
            op => Assert.Equal(MarkdownIrOpKind.StartBlockQuote, op.Kind),
            op => Assert.Equal(MarkdownIrOpKind.StartCodeBlock, op.Kind),
            op => Assert.Equal(MarkdownIrOpKind.StartTable, op.Kind));

        var stableUpdate = await updater.CheckForUpdatesAsync(includePrereleases: false, forceRefresh: true);
        Assert.NotNull(stableUpdate);
        Assert.Equal("99.1.0", stableUpdate!.Version);
        Assert.False(stableUpdate.IsPrerelease);
        Assert.True(stableUpdate.IsNewerVersion);
        Assert.Equal(UpdateService.SetupName, stableUpdate.InstallerName);
        Assert.Equal("https://github.com/w0otdev/V-Notch/releases/download/v99.1.0/V-Notch-Setup.exe", stableUpdate.DownloadUrl);
        Assert.Equal("https://github.com/w0otdev/V-Notch/releases/download/v99.1.0/V-Notch-Setup.exe.manifest.json", stableUpdate.ManifestUrl);
        Assert.Equal("https://github.com/w0otdev/V-Notch/releases/download/v99.1.0/V-Notch-Setup.exe.manifest.sig", stableUpdate.ManifestSignatureUrl);

        var prereleaseUpdate = await updater.CheckForUpdatesAsync(includePrereleases: true, forceRefresh: true);
        Assert.NotNull(prereleaseUpdate);
        Assert.Equal("99.2.0-beta.14.1", prereleaseUpdate!.Version);
        Assert.True(prereleaseUpdate.IsPrerelease);
        Assert.True(prereleaseUpdate.IsNewerVersion);
        Assert.Equal(UpdateService.SelfContainedSetupName, prereleaseUpdate.InstallerName);
        Assert.Equal("https://github.com/w0otdev/V-Notch/releases/download/v99.2.0-beta.14.1/V-Notch-Setup-SelfContained.exe", prereleaseUpdate.DownloadUrl);
    }

    private static void AddSignedManifest(Dictionary<string, (byte[] Body, string ContentType)> routes, ECDsa signer, string version, string installerName)
    {
        string baseUrl = $"https://github.com/w0otdev/V-Notch/releases/download/v{version}/{installerName}";
        byte[] manifestBytes = JsonSerializer.SerializeToUtf8Bytes(new SignedUpdateManifest(
            SchemaVersion: 1,
            Version: version,
            InstallerName: installerName,
            Size: 1048576,
            Sha256: new string('a', 64)));
        byte[] signatureBytes = signer.SignData(manifestBytes, HashAlgorithmName.SHA256, DSASignatureFormat.IeeeP1363FixedFieldConcatenation);
        routes[baseUrl + SignedUpdateManifest.ManifestSuffix] = (manifestBytes, "application/json");
        routes[baseUrl + SignedUpdateManifest.SignatureSuffix] = (signatureBytes, "application/octet-stream");
    }

    private static HttpMessageHandler newSyntheticFeedHandler(IReadOnlyDictionary<string, (byte[] Body, string ContentType)> routes) =>
        new SyntheticFeedHandler(routes);

    private sealed class SyntheticFeedHandler(IReadOnlyDictionary<string, (byte[] Body, string ContentType)> routes) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            if (request.RequestUri != null && routes.TryGetValue(request.RequestUri.AbsoluteUri, out var entry))
            {
                var response = new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new ByteArrayContent(entry.Body)
                };
                response.Content.Headers.ContentType = new System.Net.Http.Headers.MediaTypeHeaderValue(entry.ContentType);
                return Task.FromResult(response);
            }

            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.NotFound));
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    [Trait("Category", "DesktopIntegration")]
    public async Task PublicReleaseHistoryLoadsWhenOneEndpointIsUnavailable(bool atomUnavailable)
    {
        var privacy = new NetworkPrivacy();
        privacy.Apply(new() { EnableLocalOnlyMode = false });
        using var client = new HttpClient(privacy.CreateHandler(NetworkFeature.Updates, new SingleEndpointOutage(
            atomUnavailable, output, Environment.GetEnvironmentVariable("VNOTCH_TEST_GITHUB_TOKEN"))
        {
            InnerHandler = NetworkPrivacy.CreateHttpHandler()
        }))
        { Timeout = TimeSpan.FromSeconds(30) };
        using var updater = new UpdateService(client, new UpdateSecurityPolicy());
        var releases = await updater.GetAllReleasesAsync();
        Assert.NotEmpty(releases);
        Assert.Contains(releases, release => !string.IsNullOrWhiteSpace(release.ReleaseNotes));
        Assert.All(releases, release =>
        {
            Assert.False(string.IsNullOrWhiteSpace(release.ReleaseTag));
            Assert.False(release.IsNewerVersion);
            Assert.Empty(release.DownloadUrl);
        });
        var latest = await updater.CheckForUpdatesAsync(forceRefresh: true);
        Assert.NotNull(latest);
        output.WriteLine($"Loaded {releases.Count} live releases. Installed {updater.CurrentVersion}, checked {latest.Version}.");
    }

    [Fact]
    public async Task CiTokenAllowsReleaseRequestsWhenAnonymousApiIsRateLimited()
    {
        using var client = new HttpClient(new SingleEndpointOutage(true, output, "fixture-github-token")
        {
            InnerHandler = new Handler(request => request.Headers.Authorization?.ToString() == "Bearer fixture-github-token"
                ? new(HttpStatusCode.OK)
                : new(HttpStatusCode.Forbidden))
        });
        using var response = await client.GetAsync("https://api.github.com/repos/w0otdev/V-Notch/releases?per_page=12&page=1");
        Assert.Equal(HttpStatusCode.OK, response.StatusCode);
    }

    [Theory]
    [InlineData("https://github.com/w0otdev/V-Notch/releases/download/v99.1.0/V-Notch-Setup.exe.manifest.json", "fixture-github-token")]
    [InlineData("https://api.github.com.example.invalid/repos/w0otdev/V-Notch/releases", "fixture-github-token")]
    [InlineData("https://api.github.com/repos/other/project/releases", "fixture-github-token")]
    [InlineData("http://api.github.com/repos/w0otdev/V-Notch/releases", "fixture-github-token")]
    [InlineData("https://api.github.com/repos/w0otdev/V-Notch/releases", null)]
    public async Task CiApiTokenIsScopedToOfficialReleaseRequests(string url, string? token)
    {
        using var client = new HttpClient(new SingleEndpointOutage(true, output, token)
        {
            InnerHandler = new Handler(request =>
            {
                Assert.Null(request.Headers.Authorization);
                return new(HttpStatusCode.OK);
            })
        });
        using var response = await client.GetAsync(url);
        Assert.Equal(HttpStatusCode.OK, response.StatusCode);
    }

    private static List<MarkdownIrOp> ExtractTopLevelBlockStarts(List<MarkdownIrOp> ops)
    {
        var blocks = new List<MarkdownIrOp>();
        int depth = 0;
        foreach (MarkdownIrOp op in ops)
        {
            if (op.Kind <= MarkdownIrOpKind.EndLink)
            {
                bool isStart = ((byte)op.Kind & 1) == 0;
                if (isStart)
                {
                    if (depth == 0) blocks.Add(op);
                    depth++;
                }
                else
                {
                    depth--;
                }
            }
            else if (depth == 0 && op.Kind == MarkdownIrOpKind.Rule)
            {
                blocks.Add(op);
            }
        }
        return blocks;
    }

    private sealed class Handler(Func<HttpRequestMessage, HttpResponseMessage> reply) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            Task.FromResult(reply(request));
    }

    private sealed class SingleEndpointOutage(bool atomUnavailable, ITestOutputHelper output, string? githubToken = null) : DelegatingHandler
    {
        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            if (atomUnavailable && request.RequestUri!.AbsolutePath.EndsWith("/releases.atom", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.ServiceUnavailable);
            if (!atomUnavailable && request.RequestUri!.Host == "api.github.com")
                return new HttpResponseMessage(HttpStatusCode.Forbidden);

            // Keep the workflow token on the release API, including when the updater follows redirects.
            if (request.RequestUri!.Scheme == Uri.UriSchemeHttps
                && request.RequestUri.Host == "api.github.com"
                && request.RequestUri.AbsolutePath == "/repos/w0otdev/V-Notch/releases"
                && !string.IsNullOrWhiteSpace(githubToken))
                request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", githubToken);

            var response = await base.SendAsync(request, cancellationToken);
            output.WriteLine($"{request.Method} {request.RequestUri} returned {(int)response.StatusCode} ({response.StatusCode}).");
            foreach (string header in new[] { "X-RateLimit-Remaining", "X-RateLimit-Reset", "Retry-After" })
                if (response.Headers.TryGetValues(header, out var values))
                    output.WriteLine($"{header} = {string.Join(", ", values)}");
            return response;
        }
    }
}
