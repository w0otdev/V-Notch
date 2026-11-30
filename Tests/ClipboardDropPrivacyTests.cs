using System.IO;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ClipboardDropPrivacyTests : IDisposable
{
    private const int MaxDropBytes = 20 * 1024 * 1024;
    private const string TinyPngBase64 =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    private readonly string _root;

    public ClipboardDropPrivacyTests()
    {
        _root = Path.Combine(Path.GetTempPath(), "vnotch-drop-privacy-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_root);
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
    }

    public void Dispose()
    {
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        if (Directory.Exists(_root)) Directory.Delete(_root, true);
    }

    [Fact]
    public async Task RemoteImageUrlIsRejectedWithoutNetworkWhenPrivacyDeniesArtwork()
    {
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        await using var store = new ClipboardHistoryStore(_root);
        await store.InitializeAsync();

        var payload = new ClipboardDropReader.Payload { ImageUrl = "https://93.184.216.34/pic.png" };
        await Assert.ThrowsAsync<UnauthorizedAccessException>(() => store.ResolveDropAsync(payload, allowNetwork: false));
        await Assert.ThrowsAsync<UnauthorizedAccessException>(() => store.ResolveDropAsync(payload, allowNetwork: true));
    }

    [Fact]
    public async Task LocalDataUriImageSucceedsEvenWhenNetworkIsDisabled()
    {
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        await using var store = new ClipboardHistoryStore(_root);
        await store.InitializeAsync();

        var payload = new ClipboardDropReader.Payload { ImageUrl = $"data:image/png;base64,{TinyPngBase64}" };
        ClipboardCapture capture = await store.ResolveDropAsync(payload, allowNetwork: false);

        Assert.NotNull(capture.ImagePng);
        Assert.NotEmpty(capture.ImagePng);
    }

    [Theory]
    [InlineData("http://127.0.0.1/image.png")]
    [InlineData("https://169.254.169.254/latest/meta-data/")]
    [InlineData("http://10.0.0.1/secret.png")]
    [InlineData("http://[::1]/image.png")]
    [InlineData("http://[::ffff:192.168.1.1]/image.png")]
    [InlineData("http://localhost/image.png")]
    [InlineData("file:///C:/Windows/win.ini")]
    public async Task SsrfAndNonPublicImageUrlsAreRejectedEvenWhenNetworkIsAllowed(string blockedUrl)
    {
        NetworkPrivacy.Current.Apply(new NotchSettings
        {
            EnableLocalOnlyMode = false,
            EnableOnlineArtworkLookup = true
        });
        await using var store = new ClipboardHistoryStore(_root);
        await store.InitializeAsync();

        var payload = new ClipboardDropReader.Payload { ImageUrl = blockedUrl };
        await Assert.ThrowsAnyAsync<Exception>(() => store.ResolveDropAsync(payload, allowNetwork: true));
    }

    [Fact]
    public async Task OversizedRawDropImageAndOversizedDataUriAreRejected()
    {
        await using var store = new ClipboardHistoryStore(_root);
        await store.InitializeAsync();

        var oversizedRaw = new ClipboardDropReader.Payload
        {
            RawImageBytes = new byte[MaxDropBytes + 1],
            RawWidth = 1,
            RawHeight = 1,
            RawStride = 4
        };
        await Assert.ThrowsAsync<IOException>(() => store.ResolveDropAsync(oversizedRaw, allowNetwork: false));

        string oversizedBase64 = new('A', (MaxDropBytes + 1024) * 4 / 3);
        var oversizedDataUri = new ClipboardDropReader.Payload
        {
            ImageUrl = $"data:image/png;base64,{oversizedBase64}"
        };
        await Assert.ThrowsAnyAsync<Exception>(() => store.ResolveDropAsync(oversizedDataUri, allowNetwork: false));
    }

    [Fact]
    public async Task CanceledTokenStopsDropResolutionBeforeNativeCall()
    {
        NetworkPrivacy.Current.Apply(new NotchSettings
        {
            EnableLocalOnlyMode = false,
            EnableOnlineArtworkLookup = true
        });
        await using var store = new ClipboardHistoryStore(_root);
        await store.InitializeAsync();

        using var cts = new CancellationTokenSource();
        cts.Cancel();

        var payload = new ClipboardDropReader.Payload { ImageUrl = "https://93.184.216.34/pic.png" };
        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => store.ResolveDropAsync(payload, allowNetwork: true, cts.Token));
    }

    [Fact]
    public async Task DynamicNetworkPrivacyToggleSyncsPolicyOnOpenStore()
    {
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        await using var store = new ClipboardHistoryStore(_root);
        await store.InitializeAsync();

        var loopbackUrl = new ClipboardDropReader.Payload { ImageUrl = "http://127.0.0.1/pic.png" };
        await Assert.ThrowsAsync<UnauthorizedAccessException>(() => store.ResolveDropAsync(loopbackUrl, allowNetwork: true));

        NetworkPrivacy.Current.Apply(new NotchSettings
        {
            EnableLocalOnlyMode = false,
            EnableOnlineArtworkLookup = true
        });
        Exception ssrfError = await Assert.ThrowsAnyAsync<Exception>(() => store.ResolveDropAsync(loopbackUrl, allowNetwork: true));
        Assert.False(ssrfError is UnauthorizedAccessException);

        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        await Assert.ThrowsAsync<UnauthorizedAccessException>(() => store.ResolveDropAsync(loopbackUrl, allowNetwork: true));
    }
}
