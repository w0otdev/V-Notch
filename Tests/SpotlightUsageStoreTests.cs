using System.IO;
using System.Text.Json;
using VNotch.Models;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightUsageStoreTests : IDisposable
{
    private readonly string _directory;
    private readonly string _path;

    public SpotlightUsageStoreTests()
    {
        _directory = Directory.CreateTempSubdirectory("vnotch-usage-").FullName;
        _path = Path.Combine(_directory, "usage.json");
    }

    public void Dispose()
    {
        for (int i = 0; i < 10; i++)
        {
            try
            {
                if (Directory.Exists(_directory))
                    Directory.Delete(_directory, recursive: true);
                return;
            }
            catch (IOException)
            {
                Thread.Sleep(50);
            }
            catch (UnauthorizedAccessException)
            {
                Thread.Sleep(50);
            }
        }
    }

    private SpotlightUsageStore CreateStore() => new(_path);

    private static SpotlightSearchItem Item(string id, string target,
        SpotlightResultKind kind = SpotlightResultKind.Application) =>
        new(id, kind, $"Title {id}", "subtitle", target);

    [Fact]
    public async Task RecordLaunch_IncrementsCountAndPersistsAcrossInstances()
    {
        var item = Item("app:one", "shell:AppsFolder\\One!App");
        using (var store = CreateStore())
        {
            store.RecordLaunch(item, "one");
            await store.WaitForPendingSavesAsync();
            using (var doc1 = JsonDocument.Parse(await File.ReadAllTextAsync(_path)))
                Assert.Equal(1, doc1.RootElement.GetProperty("app:one").GetProperty("Count").GetInt32());

            store.RecordLaunch(item, "one");
            await store.WaitForPendingSavesAsync();
        }

        Assert.True(File.Exists(_path));
        using (var doc2 = JsonDocument.Parse(await File.ReadAllTextAsync(_path)))
            Assert.Equal(2, doc2.RootElement.GetProperty("app:one").GetProperty("Count").GetInt32());

        using var reloaded = CreateStore();
        reloaded.RecordLaunch(item, "one");
        await reloaded.WaitForPendingSavesAsync();
        using var doc3 = JsonDocument.Parse(await File.ReadAllTextAsync(_path));
        Assert.Equal(3, doc3.RootElement.GetProperty("app:one").GetProperty("Count").GetInt32());
    }

    [Fact]
    public async Task Preferences_PersistPinnedAliasAndExcludedFolders()
    {
        string prefsPath = Path.Combine(_directory, "spotlight-preferences.json");
        var pinned = Item("app:notepad", @"C:\Windows\notepad.exe");
        using (var prefs = new SpotlightPreferences(prefsPath))
        {
            Assert.True(prefs.SetApp(pinned, pinned: true, alias: "np"));
            prefs.AddExcludedFolder(@"C:\SecretFolder");
            await prefs.FlushAsync();
        }

        using var reloaded = new SpotlightPreferences(prefsPath);
        Assert.True(reloaded.IsPinned(pinned.Target));
        Assert.Equal("np", reloaded.GetAlias(pinned.Target));
        Assert.Contains(@"C:\SecretFolder", reloaded.GetExcludedFolders());
    }

    [Fact]
    public async Task Preferences_And_ChatStore_HandleBareFileNameWithoutDirectorySegment()
    {
        string origDir = Environment.CurrentDirectory;
        Environment.CurrentDirectory = _directory;
        try
        {
            using var prefs = new SpotlightPreferences("bare-prefs.json");
            Assert.True(prefs.SetApp(Item("app:a", @"C:\Windows\notepad.exe"), pinned: true, alias: "a"));
            await prefs.FlushAsync();
            Assert.True(File.Exists(Path.Combine(_directory, "bare-prefs.json")));

            using var chats = new SpotlightChatStore("bare-chats.enc");
            await chats.SaveChatAsync(new SpotlightSavedChat { Draft = "hello" });
            await chats.FlushAsync();
            Assert.True(Directory.Exists(Path.Combine(_directory, "bare-chats.enc.store")));
        }
        finally
        {
            Environment.CurrentDirectory = origDir;
        }
    }

    [Fact]
    public async Task CorruptStoreFileIsTreatedAsEmpty()
    {
        await File.WriteAllTextAsync(_path, "{not json");
        using var store = CreateStore();
        store.RecordLaunch(Item("app:one", "shell:AppsFolder\\One!App"));
        await store.WaitForPendingSavesAsync();

        using var doc = JsonDocument.Parse(await File.ReadAllTextAsync(_path));
        Assert.Equal(1, doc.RootElement.GetProperty("app:one").GetProperty("Count").GetInt32());
    }

    [Fact]
    public async Task RecordLaunch_IgnoresCalculations()
    {
        using var store = CreateStore();
        store.RecordLaunch(Item("calc:1+1", "2", SpotlightResultKind.Calculation));
        await store.WaitForPendingSavesAsync();

        if (File.Exists(_path))
        {
            using var doc = JsonDocument.Parse(await File.ReadAllTextAsync(_path));
            Assert.False(doc.RootElement.TryGetProperty("calc:1+1", out _));
        }
    }
}
