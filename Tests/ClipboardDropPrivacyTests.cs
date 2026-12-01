using System.IO;
using System.Windows.Media;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using VNotch.ViewModels;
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

    [Theory]
    [InlineData(@"\\.\NUL")]
    [InlineData("CON")]
    [InlineData(@"\\server\share\file.txt")]
    [InlineData("//server/share/file.txt")]
    [InlineData("file://server/share/file.txt")]
    public void DeviceAndUncPathsAreRejectedByDropCategoryEvaluation(string blockedPath)
    {
        Assert.False(ClipboardTray.CanDropCategory("Files", [], [blockedPath]));
        Assert.False(ClipboardTray.CanDropCategory("All", [], [blockedPath]));
        Assert.True(ClipboardTray.CanDropCategory("Files", [], [@"C:\docs\report.pdf"]));
    }

    [Theory]
    [InlineData("#112233", 255, 0x11, 0x22, 0x33)]
    [InlineData("rgb(10, 20, 30)", 255, 10, 20, 30)]
    [InlineData("rgba(10, 20, 30, 0.5)", 128, 10, 20, 30)]
    [InlineData("hsl(120, 100%, 50%)", 255, 0, 255, 0)]
    [InlineData("hsla(240, 100%, 50%, 0.5)", 128, 0, 0, 255)]
    public void CssColorFormatsRenderRealCardBrushesViaRustColorParser(string colorText, byte a, byte r, byte g, byte b)
        => SharedStaTestRunner.Run(() =>
        {
            var card = new ClipboardCardViewModel(new ClipboardEntry
            {
                Kind = ClipboardKind.Color,
                Preview = colorText,
                Title = colorText,
            });
            var brush = Assert.IsType<SolidColorBrush>(card.CardBrush);
            Assert.Equal(Color.FromArgb(a, r, g, b), brush.Color);
        });

    [Fact]
    public async Task ReleasePersonalExportsWithExplicitPublicPathReleasesLeaseWithoutDeletingPublicFile()
    {
        string source = Path.Combine(_root, "public-doc.txt");
        await File.WriteAllTextAsync(source, "public lease payload");
        await using var store = new ClipboardHistoryStore(Path.Combine(_root, "history"));
        await store.InitializeAsync();
        var entry = (await store.ImportAsync(new ClipboardCapture { FilePaths = [source] })).Entry!;
        string export = Assert.Single(await store.ExportFilesAsync(entry.Id));
        Directory.SetLastWriteTimeUtc(Path.GetDirectoryName(export)!, DateTime.UtcNow.AddHours(-3));

        await store.ReleasePersonalExportsAsync([export]);
        Assert.True(File.Exists(export));

        await store.PruneAsync(DateTime.UtcNow);
        Assert.False(File.Exists(export));
    }
}
