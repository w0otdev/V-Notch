using System.IO;
using System.Security;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Models;
using VNotch.Services.Clipboard;
using Xunit;

namespace VNotch.Tests;

public sealed class ClipboardImportSecurityTests
{
    [Theory]
    [InlineData(@"\\attacker\share\file.txt")]
    [InlineData("//attacker/share/file.txt")]
    [InlineData("file://attacker/share/file.txt")]
    [InlineData(@"\\?\UNC\attacker\share\file.txt")]
    public async Task NetworkPathsAreRejectedWithoutEnteringTheDiskQueue(string path)
    {
        using var fixture = new Fixture();
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        Task<ClipboardImportResult> import = store.ImportAsync(new ClipboardCapture { FilePaths = [path] }, true);
        Assert.True(import.IsCompleted);
        await Assert.ThrowsAsync<IOException>(() => import);
        Assert.False(Directory.Exists(Path.Combine(fixture.History, "staging")));
        Assert.NotNull((await store.ImportAsync(new ClipboardCapture { Text = "queue remains usable" })).Entry);
    }

    [Theory]
    [InlineData(@"..\secret.txt")]
    [InlineData(@"C:secret.txt")]
    [InlineData(@"\rooted\secret.txt")]
    public async Task NonQualifiedPathsAreRejectedWithoutEnteringTheDiskQueue(string path)
    {
        using var fixture = new Fixture();
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        Task<ClipboardImportResult> import = store.ImportAsync(new ClipboardCapture { FilePaths = [path] }, true);
        Assert.True(import.IsCompleted);
        await Assert.ThrowsAsync<IOException>(() => import);
        Assert.False(Directory.Exists(Path.Combine(fixture.History, "staging")));
    }

    [Fact]
    public async Task LowDiskSpaceRejectsAnApprovedCopyBeforeCreatingStaging()
    {
        using var fixture = new Fixture();
        string source = Path.Combine(fixture.Root, "file.txt");
        await File.WriteAllTextAsync(source, "bytes");
        using var store = new ClipboardHistoryStore(fixture.History, () => 0);
        await store.InitializeAsync();
        await Assert.ThrowsAsync<IOException>(() => store.ImportAsync(new ClipboardCapture { FilePaths = [source] }, true));
        Assert.Empty(store.Snapshot());
        Assert.False(Directory.Exists(Path.Combine(fixture.History, "staging")));
        Assert.Equal("bytes", await File.ReadAllTextAsync(source));
    }

    [Fact]
    public async Task FolderAboveTheOldLimitKeepsEveryFileAndDeduplicatesAnIdenticalRecopy()
    {
        using var fixture = new Fixture();
        string source = Path.Combine(fixture.Root, "folder"); Directory.CreateDirectory(source);
        for (int i = 0; i < 600; i++) await File.WriteAllTextAsync(Path.Combine(source, i + ".txt"), i.ToString());
        var modified = new DateTime(2024, 1, 2, 3, 4, 6, DateTimeKind.Local);
        File.SetLastWriteTime(Path.Combine(source, "599.txt"), modified);
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        var first = (await store.ImportAsync(new ClipboardCapture { FilePaths = [source] })).Entry!;
        var second = (await store.ImportAsync(new ClipboardCapture { FilePaths = [source] })).Entry!;
        Assert.Equal(first.Id, second.Id);
        string export = Assert.Single(await store.ExportFilesAsync(first.Id));
        Assert.Equal(600, Directory.GetFiles(export).Length);
        Assert.Equal("599", await File.ReadAllTextAsync(Path.Combine(export, "599.txt")));
        Assert.Equal(modified, File.GetLastWriteTime(Path.Combine(export, "599.txt")));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task RecopyAfterSameLengthEditExportsTheNewBytes(bool directory)
    {
        using var fixture = new Fixture();
        string folder = Directory.CreateDirectory(Path.Combine(fixture.Root, "source")).FullName;
        string file = Path.Combine(folder, "note.bin");
        var capture = new ClipboardCapture { FilePaths = [directory ? folder : file] };
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        await File.WriteAllBytesAsync(file, [1, 2, 3]);
        var first = (await store.ImportAsync(capture)).Entry!;
        var timestamp = File.GetLastWriteTimeUtc(file);
        await File.WriteAllBytesAsync(file, [4, 5, 6]);
        File.SetLastWriteTimeUtc(file, timestamp);
        var second = (await store.ImportAsync(capture)).Entry!;
        Assert.NotEqual(first.Id, second.Id);
        string export = Assert.Single(await store.ExportFilesAsync(second.Id));
        Assert.Equal(new byte[] { 4, 5, 6 }, await File.ReadAllBytesAsync(directory ? Path.Combine(export, "note.bin") : export));
        Assert.Equal(second.Id, (await store.ImportAsync(capture)).Entry!.Id);
        if (directory)
        {
            File.Move(file, Path.Combine(folder, "renamed.bin"));
            var renamed = (await store.ImportAsync(capture)).Entry!;
            export = Assert.Single(await store.ExportFilesAsync(renamed.Id));
            Assert.Equal("renamed.bin", Path.GetFileName(Assert.Single(Directory.GetFiles(export))));
        }
    }

    [Fact]
    public async Task ImportingAParentFolderExcludesHistoryAndItsGrowingStagingArea()
    {
        using var fixture = new Fixture();
        await File.WriteAllTextAsync(Path.Combine(fixture.Root, "file.txt"), "source");
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        var entry = (await store.ImportAsync(new ClipboardCapture { FilePaths = [fixture.Root] })).Entry!;
        string export = Assert.Single(await store.ExportFilesAsync(entry.Id));
        Assert.Equal("source", await File.ReadAllTextAsync(Path.Combine(export, "file.txt")));
        Assert.False(Directory.Exists(Path.Combine(export, "history")));
    }

    [Fact]
    public async Task ScreenshotsThatDifferByOnePixelWithinTwoSecondsAreBothKept()
    {
        using var fixture = new Fixture();
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        byte[] pixels = new byte[64 * 64 * 4]; new Random(42).NextBytes(pixels);
        for (int i = 3; i < pixels.Length; i += 4) pixels[i] = 255;
        var firstCapture = new ClipboardCapture { ImagePng = Encode(pixels), SourceApp = "SnippingTool" };
        var first = (await store.ImportAsync(firstCapture)).Entry!;
        pixels[33 * 64 * 4 + 17 * 4] ^= 1;
        var second = (await store.ImportAsync(firstCapture with { ImagePng = Encode(pixels), CopiedUtc = firstCapture.CopiedUtc.AddMilliseconds(100) })).Entry!;
        Assert.NotEqual(first.Id, second.Id);
        Assert.Equal(2, store.Snapshot().Count);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PrivateExportsDeleteAfterTheLastExternalReaderCloses(bool directory)
    {
        using var fixture = new Fixture();
        string source = Path.Combine(fixture.Root, directory ? "folder" : "secret.txt");
        if (directory) Directory.CreateDirectory(source);
        string sourceFile = directory ? Path.Combine(source, "secret.txt") : source;
        await File.WriteAllTextAsync(sourceFile, "private bytes");
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        var entry = (await store.ImportAsync(new ClipboardCapture { FilePaths = [source] })).Entry!;
        using var pin = Pin(); Assert.True(await store.UnlockPersonalAsync(pin, true));
        await store.MovePersonalAsync(entry.Id, true);
        string export = Assert.Single(await store.ExportFilesAsync(entry.Id));
        string file = directory ? Path.Combine(export, "secret.txt") : export;
        using (var external = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete))
        {
            // A recipient that prevents deletion cannot take an indefinite plaintext lease.
            Assert.Throws<IOException>(() => File.OpenRead(file));
            await store.ReleasePersonalExportsAsync([export]);
            using var reader = new StreamReader(external, leaveOpen: true);
            Assert.Equal("private bytes", await reader.ReadToEndAsync());
        }
        Assert.False(File.Exists(file));
        await store.LockPersonalAsync();
        Assert.False(Directory.Exists(Path.Combine(fixture.History, "exports", "personal")));
    }

    [Fact]
    public async Task PersonalImportsPublishOnlyEncryptedRecordsAndRejectALockedVault()
    {
        using var fixture = new Fixture();
        string source = Path.Combine(fixture.Root, "secret.txt");
        await File.WriteAllTextAsync(source, "private bytes");
        using var store = new ClipboardHistoryStore(fixture.History);
        await store.InitializeAsync();
        var capture = new ClipboardCapture { FilePaths = [source], TargetCategory = "Personal" };
        await Assert.ThrowsAsync<InvalidOperationException>(() => store.ImportAsync(capture));
        using var pin = Pin(); Assert.True(await store.UnlockPersonalAsync(pin, true));
        var entry = (await store.ImportAsync(capture)).Entry!;
        Assert.True(entry.IsPersonal);
        Assert.Empty(store.Snapshot());
        Assert.Empty(Directory.GetDirectories(Path.Combine(fixture.History, "items")));
        Assert.All(Directory.GetFiles(Path.Combine(fixture.History, "personal", entry.Id.ToString("N"))), path => Assert.EndsWith(".enc", path));
        string stagingDir = Path.Combine(fixture.History, "staging");
        if (Directory.Exists(stagingDir)) Assert.Empty(Directory.GetFileSystemEntries(stagingDir));
        Assert.Single(store.Snapshot(true));
    }

    [Fact]
    public async Task UnapprovedImportGrowingPastApprovalThresholdAbortsAndCleansStaging()
    {
        using var fixture = new Fixture();
        string source = Path.Combine(fixture.Root, "growing.bin");
        await File.WriteAllBytesAsync(source, [1, 2, 3, 4]);

        bool grew = false;
        using var store = new ClipboardHistoryStore(fixture.History, () =>
        {
            if (!grew)
            {
                grew = true;
                using var fs = new FileStream(source, FileMode.Open, FileAccess.Write, FileShare.ReadWrite);
                fs.SetLength(ClipboardHistoryStore.ApprovalThreshold + 4096);
            }
            return long.MaxValue;
        });
        await store.InitializeAsync();

        var res = await store.ImportAsync(new ClipboardCapture { FilePaths = [source] }, approved: false);
        Assert.True(res.NeedsApproval || res.Entry == null);

        Assert.Empty(store.Snapshot());
        string stagingRoot = Path.Combine(fixture.History, "staging");
        if (Directory.Exists(stagingRoot))
            Assert.Empty(Directory.GetFileSystemEntries(stagingRoot));
    }

    private static byte[] Encode(byte[] pixels)
    {
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(BitmapSource.Create(64, 64, 96, 96, PixelFormats.Bgra32, null, pixels, 64 * 4)));
        using var output = new MemoryStream(); encoder.Save(output); return output.ToArray();
    }
    private static SecureString Pin()
    {
        var pin = new SecureString();
        foreach (char c in "123456") pin.AppendChar(c);
        pin.MakeReadOnly();
        return pin;
    }
    private sealed class Fixture : IDisposable
    {
        internal string Root { get; } = Path.Combine(Path.GetTempPath(), "vnotch-import-security-" + Guid.NewGuid().ToString("N"));
        internal string History => Path.Combine(Root, "history");
        internal Fixture() => Directory.CreateDirectory(Root);
        public void Dispose() { if (Directory.Exists(Root)) Directory.Delete(Root, true); }
    }
}
