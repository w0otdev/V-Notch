using System.IO;
using System.Text;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class ClipboardSensitiveDataTests
{
    [Fact]
    public void MasksCardTitleAndPreview() => SharedStaTestRunner.Run(() =>
    {
        var card = new ClipboardCardViewModel(new ClipboardEntry { IsSensitive = true, Title = "password: secret", Preview = "password: secret" });
        Assert.Equal(M08Native.SensitiveMask, card.Title);
        Assert.Equal(M08Native.SensitiveMask, card.Preview);
    });

    [Fact]
    public void DustOverlayUsesFixedMaskWithoutLockIcon() => SharedStaTestRunner.Run(() =>
    {
        using var tray = new VNotch.Controls.ClipboardTray();
        var list = (System.Windows.Controls.ListBox)tray.FindName("Cards");
        var visual = (System.Windows.FrameworkElement)list.ItemTemplate.LoadContent();

        var shortSecret = new ClipboardCardViewModel(new ClipboardEntry
        {
            Kind = ClipboardKind.Text,
            IsSensitive = true,
            Title = M08Native.SensitiveMask,
            Preview = M08Native.SensitiveMask,
            MaskedPreview = M08Native.SensitiveMask
        }, isMasked: true);

        visual.DataContext = shortSecret;
        visual.Measure(new System.Windows.Size(210, 138));
        visual.Arrange(new System.Windows.Rect(0, 0, 210, 138));
        visual.UpdateLayout();

        var buttons = Descendants(visual).OfType<System.Windows.Controls.Button>().ToArray();
        Assert.DoesNotContain(buttons, b => Equals(b.Tag, "toggleReveal"));

        var previewText = Descendants(visual).OfType<System.Windows.Controls.TextBlock>().First(tb => tb.Name == "CardPreviewText");
        var dustOverlay = Descendants(visual).OfType<VNotch.Controls.DustParticleOverlay>().Single();

        double shortWidth = dustOverlay.ActualWidth;
        Assert.Equal(previewText.ActualWidth, shortWidth, 1);
        Assert.InRange(shortWidth, 25, 70);

        var mediumSecret = new ClipboardCardViewModel(new ClipboardEntry
        {
            Kind = ClipboardKind.Text,
            IsSensitive = true,
            Title = M08Native.SensitiveMask,
            Preview = M08Native.SensitiveMask,
            MaskedPreview = M08Native.SensitiveMask
        }, isMasked: true);

        visual.DataContext = mediumSecret;
        visual.Measure(new System.Windows.Size(210, 138));
        visual.Arrange(new System.Windows.Rect(0, 0, 210, 138));
        visual.UpdateLayout();

        double mediumWidth = dustOverlay.ActualWidth;
        Assert.Equal(previewText.ActualWidth, mediumWidth, 1);
        Assert.Equal(shortWidth, mediumWidth, 1);
    });

    [Fact]
    public async Task SensitiveSearchDoesNotMatchSecretAndMaskPersists()
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        try
        {
            Guid id;
            await using (var store = new ClipboardHistoryStore(root))
            {
                await store.InitializeAsync();
                var entry = (await store.ImportAsync(new ClipboardCapture { Text = "password: hidden-needle", SourceApp = "Test Editor" })).Entry!;
                id = entry.Id;
                Assert.Empty(await store.SearchAsync("hidden-needle", "All"));
                Assert.Single(await store.SearchAsync("Test Editor", "All"));
                Assert.Equal(M08Native.SensitiveMask, entry.MaskedPreview);
            }
            await using var reopened = new ClipboardHistoryStore(root);
            await reopened.InitializeAsync();
            Assert.Empty(await reopened.SearchAsync("hidden-needle", "All"));
            Assert.Equal(M08Native.SensitiveMask, reopened.GetEntry(id)!.MaskedPreview);
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    }

    [Fact]
    public void FailedRevealCanRetryAndHideCancelsPendingReveal() => SharedStaTestRunner.RunAsync(async () =>
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        try
        {
            await using var store = new ClipboardHistoryStore(root);
            await store.InitializeAsync();
            var entry = (await store.ImportAsync(new ClipboardCapture { Text = "password: hidden-needle" })).Entry!;
            var card = new ClipboardCardViewModel(entry);
            string path = Path.Combine(root, "items", entry.Id.ToString("N"), "content.json");
            byte[] content = await File.ReadAllBytesAsync(path);
            File.Delete(path);
            await Assert.ThrowsAnyAsync<IOException>(() => card.RevealAsync(store));
            Assert.False(card.IsRevealed);
            await File.WriteAllBytesAsync(path, content);
            await card.RevealAsync(store);
            Assert.True(card.IsRevealed);
            Assert.Equal("password: hidden-needle", card.Title);
            card.Hide();
            Task pending = card.RevealAsync(store);
            card.Hide();
            await pending;
            Assert.False(card.IsRevealed);
            await card.RevealAsync(store);
            card.UpdateEntry(entry with { Fingerprint = "changed" });
            Assert.False(card.IsRevealed);
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    });

    [Fact]
    public void SensitiveFileCanRevealItsName() => SharedStaTestRunner.RunAsync(async () =>
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            string file = Path.Combine(root, "document.txt");
            await File.WriteAllTextAsync(file, "example");
            await using var store = new ClipboardHistoryStore(Path.Combine(root, "history"));
            await store.InitializeAsync();
            var entry = (await store.ImportAsync(new ClipboardCapture { FilePaths = [file], Text = "password: hidden" })).Entry!;
            var card = new ClipboardCardViewModel(entry);
            Assert.True(card.IsMasked);
            Assert.Equal(System.Windows.Visibility.Visible, card.MaskActionVisibility);
            await card.RevealAsync(store);
            Assert.Equal("document.txt", card.Title);
            card.Hide();
            Assert.Equal(M08Native.SensitiveMask, card.Title);
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    });

    [Fact]
    public void DustBoundsMatchRenderedSecretWithoutPersistingLayout() => SharedStaTestRunner.RunAsync(async () =>
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        try
        {
            await using var store = new ClipboardHistoryStore(root);
            await store.InitializeAsync();
            var entry = (await store.ImportAsync(new ClipboardCapture { Text = "Example2005@", SourceApp = "Bitwarden" })).Entry!;
            var card = new ClipboardCardViewModel(entry);
            await card.PrepareMaskedPreviewAsync(store, CancellationToken.None);
            Assert.False(card.IsRevealed);
            Assert.Equal(M08Native.SensitiveMask, card.DisplayPreview);
            Assert.Equal(M08Native.SensitiveMask, store.GetEntry(entry.Id)!.MaskedPreview);
            using var tray = new VNotch.Controls.ClipboardTray();
            var list = (System.Windows.Controls.ListBox)tray.FindName("Cards");
            var visual = (System.Windows.FrameworkElement)list.ItemTemplate.LoadContent();
            visual.DataContext = card;
            void Layout()
            {
                visual.Measure(new System.Windows.Size(210, 138));
                visual.Arrange(new System.Windows.Rect(0, 0, 210, 138));
                visual.UpdateLayout();
            }
            Layout();
            var overlay = Descendants(visual).OfType<VNotch.Controls.DustParticleOverlay>().Single();
            double maskedWidth = overlay.ActualWidth;
            await card.RevealAsync(store);
            Layout();
            var text = Descendants(visual).OfType<System.Windows.Controls.TextBlock>().Single(t => t.Name == "CardPreviewText");
            Assert.Equal(text.ActualWidth, maskedWidth, 1);
            Assert.Contains(Descendants(visual), child => child is VNotch.Controls.CardActionBackdrop);
            card.Hide();
            Layout();
            Assert.Equal(maskedWidth, overlay.ActualWidth, 1);
            card.ReleaseMaskedPreviewSize();
            Assert.True(double.IsNaN(card.MaskedPreviewWidth));
            int redundantNotifications = 0;
            card.PropertyChanged += (_, _) => redundantNotifications++;
            card.ReleaseMaskedPreviewSize();
            card.ReleaseMaskedPreviewSize();
            Assert.Equal(0, redundantNotifications);
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    });

    private static IEnumerable<System.Windows.DependencyObject> Descendants(System.Windows.DependencyObject root)
    {
        for (int i = 0; i < System.Windows.Media.VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = System.Windows.Media.VisualTreeHelper.GetChild(root, i);
            yield return child;
            foreach (var d in Descendants(child)) yield return d;
        }
    }

    [Fact]
    public async Task ExpiryRespectsOptionBoundaryAndRecopyAndRemovesDiskContent()
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        try
        {
            await using var store = new ClipboardHistoryStore(root);
            await store.InitializeAsync();
            var now = DateTime.UtcNow;
            var capture = new ClipboardCapture { Text = "password: secret", CopiedUtc = now };
            var entry = (await store.ImportAsync(capture)).Entry!;
            Assert.True(entry.IsSensitive);
            Assert.Equal(capture.Text, (await store.GetContentAsync(entry.Id)).Text);
            await store.UpdateAsync(entry.Id, pinned: true, archived: true);
            await store.ExpireSensitiveAsync(now.AddSeconds(61));
            Assert.NotNull(store.GetEntry(entry.Id));
            store.AutoDeleteSensitive = true;
            await store.ExpireSensitiveAsync(now.AddSeconds(61));
            Assert.NotNull(store.GetEntry(entry.Id));
            await store.UpdateAsync(entry.Id, pinned: false, archived: false);
            await store.ImportAsync(capture with { CopiedUtc = now.AddSeconds(30) });
            await store.ExpireSensitiveAsync(now.AddSeconds(60));
            Assert.NotNull(store.GetEntry(entry.Id));
            await store.ExpireSensitiveAsync(now.AddSeconds(90));
            Assert.Null(store.GetEntry(entry.Id));
            Assert.False(Directory.Exists(Path.Combine(root, "items", entry.Id.ToString("N"))));
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    }

    [Fact]
    public async Task LockedPersonalIsPreservedAcrossSensitiveExpiryAfterRestart()
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        using var pin = new System.Security.SecureString();
        foreach (char c in "123456") pin.AppendChar(c);
        var now = DateTime.UtcNow;
        Guid id;
        try
        {
            await using (var store = new ClipboardHistoryStore(root))
            {
                await store.InitializeAsync();
                Assert.True(await store.UnlockPersonalAsync(pin, create: true));
                id = (await store.ImportAsync(new ClipboardCapture { Text = "password: secret", TargetCategory = "Personal", CopiedUtc = now })).Entry!.Id;
                await store.LockPersonalAsync();
            }
            await using var reopened = new ClipboardHistoryStore(root) { AutoDeleteSensitive = true };
            await reopened.InitializeAsync();
            await reopened.ExpireSensitiveAsync(now.AddSeconds(60));
            Assert.True(Directory.Exists(Path.Combine(root, "personal", id.ToString("N"))));
            Assert.False(File.Exists(Path.Combine(root, "sensitive-expiry", id.ToString("N"))));
            Assert.True(await reopened.UnlockPersonalAsync(pin));
            Assert.Single(reopened.Snapshot(personal: true));
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    }

    [Fact]
    public async Task ScansBeyondPreviewAndRichText()
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        try
        {
            Guid id;
            await using (var store = new ClipboardHistoryStore(root))
            {
                await store.InitializeAsync();
                var entry = (await store.ImportAsync(new ClipboardCapture { Text = new string('x', 2000) + " password: secret" })).Entry!;
                id = entry.Id;
                Assert.True(entry.IsSensitive);
                Assert.Equal(M08Native.SensitiveMask, entry.Title);
                Assert.Equal(M08Native.SensitiveMask, entry.Preview);
                var rich = (await store.ImportAsync(new ClipboardCapture { Text = "rich text", Html = "<span>password: secret</span>" })).Entry!;
                Assert.True(rich.IsSensitive);
            }
            await using var reopened = new ClipboardHistoryStore(root);
            await reopened.InitializeAsync();
            Assert.True(reopened.GetEntry(id)!.IsSensitive);
            Assert.Equal(M08Native.SensitiveMask, reopened.GetEntry(id)!.Preview);
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    }

    [Fact]
    public async Task MovingToPersonalClearsExpiryMarkerAndPreservesVaultAndOrdinaryItems()
    {
        string root = Path.Combine(Path.GetTempPath(), Guid.NewGuid().ToString("N"));
        using var pin = new System.Security.SecureString();
        foreach (char c in "123456") pin.AppendChar(c);
        try
        {
            await using var store = new ClipboardHistoryStore(root) { AutoDeleteSensitive = true };
            await store.InitializeAsync();
            var now = DateTime.UtcNow;
            var secret = (await store.ImportAsync(new ClipboardCapture { Text = "password: secret", CopiedUtc = now })).Entry!;
            var ordinary = (await store.ImportAsync(new ClipboardCapture { Text = "ordinary note", CopiedUtc = now })).Entry!;
            Assert.True(await store.UnlockPersonalAsync(pin, create: true));
            await store.MovePersonalAsync(secret.Id, true);
            Assert.False(File.Exists(Path.Combine(root, "sensitive-expiry", secret.Id.ToString("N"))));
            await store.LockPersonalAsync();
            await store.ExpireSensitiveAsync(now.AddSeconds(60));
            Assert.NotNull(store.GetEntry(ordinary.Id));
            Assert.True(Directory.Exists(Path.Combine(root, "personal", secret.Id.ToString("N"))));
        }
        finally { if (Directory.Exists(root)) Directory.Delete(root, true); }
    }

    [Fact]
    public void ScrubberRedactsAwsGitHubAndPrefixedSessionFields()
    {
        string awsKey = string.Concat("AKIA", "IOSFODNN7EXAMPLE");
        string ghPat = string.Concat("ghp_", "1234567890abcdefghijklmnopqrstuvwxyz");
        string jsonToken = "{ \"my_access_token\": \"secret123456\" }";

        string scrubbedAws = SecurityNative.ScrubSensitiveText(awsKey);
        Assert.DoesNotContain("IOSFODNN7EXAMPLE", scrubbedAws);
        Assert.Contains("[REDACTED]", scrubbedAws);

        string scrubbedGh = SecurityNative.ScrubSensitiveText(ghPat);
        Assert.DoesNotContain("1234567890abcdefghijklmnopqrstuvwxyz", scrubbedGh);
        Assert.Contains("[REDACTED]", scrubbedGh);

        string scrubbedJson = SecurityNative.ScrubSensitiveText(jsonToken);
        Assert.DoesNotContain("secret123456", scrubbedJson);
        Assert.Contains("[REDACTED]", scrubbedJson);
    }
}
