using System;
using System.Buffers;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;
using VNotch.ApplicationServices;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed class M09_SpotlightBaselineTests : IDisposable
{
    private readonly string _tempRoot;

    public M09_SpotlightBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m09-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m09-spotlight", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m09-spotlight.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    private static SpotlightResultKind ParseKind(string kind) =>
        Enum.Parse<SpotlightResultKind>(kind, ignoreCase: false);

    // =========================================================================
    // 1. ChatModels, ChatSession, LatestQuery, EncryptedChatRepository, SpotlightChatStore
    // =========================================================================

    [Fact]
    public void SpotlightSavedChat_Title_HandlesEmptyNewlineTruncationAndSurrogates()
    {
        var emptyChat = new SpotlightSavedChat();
        Assert.Equal("…", emptyChat.Title);

        var assistantOnly = new SpotlightSavedChat
        {
            Messages = [new SpotlightAiMessage("assistant", "reply")]
        };
        Assert.Equal("…", assistantOnly.Title);

        var multiline = new SpotlightSavedChat
        {
            Messages = [new SpotlightAiMessage("user", "First line\r\nSecond line")]
        };
        Assert.Equal("First line", multiline.Title);

        // High surrogate at index 63 must not be split across the 64-char cap.
        string prefix63 = new('a', 63);
        string surrogateContent = prefix63 + "\U0001F680rest";
        var surrogateChat = new SpotlightSavedChat
        {
            Messages = [new SpotlightAiMessage("user", surrogateContent)]
        };
        Assert.Equal(63, surrogateChat.Title.Length);
        Assert.Equal(prefix63, surrogateChat.Title);
    }

    [Fact]
    public void ChatSession_RequestContext_PrunesAt21Messages64KCharsAndStripsIncompletePairs()
    {
        // Incomplete assistant message removes preceding user message too.
        var withIncomplete = new List<SpotlightAiMessage>
        {
            new("user", "u1"),
            new("assistant", "a1"),
            new("user", "u2"),
            new("assistant", "partial") { IsIncomplete = true }
        };
        var prunedIncomplete = M09Native.PruneAiContext(withIncomplete);
        Assert.Equal(2, prunedIncomplete.Count);
        Assert.Equal(["u1", "a1"], prunedIncomplete.Select(m => m.Content).ToArray());

        // Leading assistant-only messages after truncation are trimmed until first role is "user".
        var messages25 = new List<SpotlightAiMessage>();
        for (int i = 0; i < 25; i++)
        {
            messages25.Add(new SpotlightAiMessage(i % 2 == 0 ? "user" : "assistant", $"m{i}"));
        }
        var ctx21 = M09Native.PruneAiContext(messages25);
        Assert.True(ctx21.Count <= 21);
        Assert.Equal("user", ctx21[0].Role);
        Assert.Equal("m4", ctx21[0].Content);
        Assert.Equal("m24", ctx21[^1].Content);

        // 64,000-char budget stops once history.Count > 1 and characters + next > 64,000.
        var bigMessages = new List<SpotlightAiMessage>
        {
            new("user", new string('x', 30_000)),
            new("assistant", new string('y', 30_000)),
            new("user", new string('z', 5_000)),
            new("assistant", "ok")
        };
        var ctxChars = M09Native.PruneAiContext(bigMessages);
        // Walking backward: "ok" (2), 5000z (5002), 30000y (35002); adding 30000x exceeds 64000 -> stops; trims trailing non-user from end (which is "30000y" at top) -> leaves [5000z, "ok"].
        Assert.Equal(2, ctxChars.Count);
        Assert.Equal("user", ctxChars[0].Role);
        Assert.Equal(5_000, ctxChars[0].Content.Length);
        Assert.Equal("ok", ctxChars[1].Content);
    }

    private sealed class RecordingChatRepository : IChatRepository
    {
        public int FailRemainingSaves;
        public readonly ConcurrentBag<string> SavedIds = new();

        public Task<ChatPage> ListAsync(int offset, int count, CancellationToken cancellation = default) =>
            Task.FromResult(new ChatPage([], 0));

        public Task<SpotlightSavedChat?> LoadAsync(string id, int before = int.MaxValue, int count = 32, CancellationToken cancellation = default) =>
            Task.FromResult<SpotlightSavedChat?>(null);

        public Task<ChatSummary?> LatestAsync(string provider, string model, CancellationToken cancellation = default) =>
            Task.FromResult<ChatSummary?>(null);

        public Task SaveChatAsync(SpotlightSavedChat chat, CancellationToken cancellation = default)
        {
            if (Interlocked.Decrement(ref FailRemainingSaves) >= 0)
            {
                return Task.FromException(new IOException("Transient save error"));
            }
            SavedIds.Add(chat.Id);
            return Task.CompletedTask;
        }

        public Task DeleteAsync(string id, CancellationToken cancellation = default) => Task.CompletedTask;
        public Task FlushAsync() => Task.CompletedTask;
    }

    [Fact]
    public async Task ChatSession_LifecycleCancellationQueueLimitAndRetryFlush_WorkDeterministically()
    {
        var repo = new RecordingChatRepository();
        var session = new ChatSession(repo);

        // Repeated BeginRequest / EndRequest / CancelRequest lifecycle.
        for (int i = 0; i < 15; i++)
        {
            var cts1 = session.BeginRequest();
            var cts2 = session.BeginRequest();
            Assert.True(cts1.IsCancellationRequested);
            Assert.False(cts2.IsCancellationRequested);
            session.EndRequest(cts1); // stale CTS does not clear active
            session.CancelRequest();
            Assert.True(cts2.IsCancellationRequested);
            cts1.Dispose();
            cts2.Dispose();
        }

        // Failed save surfaces AggregateException, then succeeds on FlushAsync.
        repo.FailRemainingSaves = 1;
        string retryId = Guid.NewGuid().ToString("N");
        var chat = new SpotlightSavedChat
        {
            Id = retryId,
            Provider = "OpenAI",
            Model = "gpt-4o",
            Messages = [new SpotlightAiMessage("user", "hello")]
        };
        await Assert.ThrowsAsync<AggregateException>(() => session.SaveAsync(chat));
        await session.FlushAsync();
        Assert.Contains(retryId, repo.SavedIds);

        // Queue overflow beyond 64 distinct failed/pending chats.
        repo.FailRemainingSaves = 100;
        var tasks = new List<Task>();
        for (int i = 0; i < 64; i++)
        {
            var c = new SpotlightSavedChat { Id = Guid.NewGuid().ToString("N"), Provider = "OpenAI", Model = "m" };
            tasks.Add(session.SaveAsync(c));
        }
        await Assert.ThrowsAsync<AggregateException>(() => Task.WhenAll(tasks));

        var overflowChat = new SpotlightSavedChat { Id = Guid.NewGuid().ToString("N"), Provider = "OpenAI", Model = "m" };
        await Assert.ThrowsAsync<IOException>(() => session.SaveAsync(overflowChat));
    }

    [Fact]
    public async Task LatestQuery_ConcurrentSubmissionsAndCompleteAsync_CancelSupersededAndRejectAfterClose()
    {
        var lq = new LatestQuery<int>();
        var firstStarted = new ManualResetEventSlim(false);
        var firstCancelled = new ManualResetEventSlim(false);

        Task<int> t1 = lq.Submit(ct =>
        {
            firstStarted.Set();
            while (!ct.IsCancellationRequested)
            {
                Thread.SpinWait(100);
            }
            firstCancelled.Set();
            ct.ThrowIfCancellationRequested();
            return 1;
        }, CancellationToken.None);

        Assert.True(firstStarted.Wait(TimeSpan.FromSeconds(5)));

        // Submit multiple concurrent replacements; only the last is guaranteed to complete with its value.
        var tasks = Enumerable.Range(2, 20)
            .Select(v => lq.Submit(ct =>
            {
                ct.ThrowIfCancellationRequested();
                return v;
            }, CancellationToken.None))
            .ToArray();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => t1);
        Assert.True(firstCancelled.IsSet);

        int finalResult = await tasks[^1];
        Assert.Equal(21, finalResult);

        await lq.CompleteAsync();
        await Assert.ThrowsAsync<ObjectDisposedException>(() => lq.Submit(_ => 0, CancellationToken.None));
    }

    [Fact]
    public async Task SpotlightChatStore_PagingCorruptionRecoveryConcurrencyAndLegacyMigration()
    {
        string baseDir = CreateSubDir("enc-chat-repo");
        string legacyPath = Path.Combine(baseDir, "spotlight-chats.enc");
        string root = legacyPath + ".store";
        string legacyId = Guid.NewGuid().ToString("N");
        var legacyChat = new SpotlightSavedChat
        {
            Id = legacyId,
            Provider = "Claude",
            Model = "claude-3-5-sonnet",
            Draft = "legacy draft",
            UpdatedUtc = new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc),
            Messages = [new SpotlightAiMessage("user", "from legacy")]
        };
        await File.WriteAllTextAsync(legacyPath, DataProtection.Protect(JsonSerializer.Serialize(new[] { legacyChat })));

        // 1. Legacy migration + multi-chunk save (70 messages -> 3 chunks: 32, 32, 6).
        string bigId = Guid.NewGuid().ToString("N");
        using (var repo1 = new SpotlightChatStore(legacyPath))
        {
            var page1 = await repo1.ListAsync(0, 10);
            Assert.Equal(1, page1.TotalCount);
            Assert.Equal(legacyId, page1.Items[0].Id);

            var messages70 = Enumerable.Range(0, 70)
                .Select(i => new SpotlightAiMessage(i % 2 == 0 ? "user" : "assistant", $"msg-{i}"))
                .ToList();
            var bigChat = new SpotlightSavedChat
            {
                Id = bigId,
                Provider = "OpenAI",
                Model = "gpt-4o",
                Draft = "d1",
                UpdatedUtc = new DateTime(2026, 2, 1, 0, 0, 0, DateTimeKind.Utc),
                Messages = messages70
            };
            await repo1.SaveChatAsync(bigChat);

            // Append 5 messages starting at offset 70 -> tests partial chunk rewrite & backup creation (.bak).
            var tailChat = new SpotlightSavedChat
            {
                Id = bigId,
                Provider = "OpenAI",
                Model = "gpt-4o",
                Draft = "d2",
                UpdatedUtc = new DateTime(2026, 2, 2, 0, 0, 0, DateTimeKind.Utc),
                MessageOffset = 70,
                Messages = Enumerable.Range(70, 5)
                    .Select(i => new SpotlightAiMessage(i % 2 == 0 ? "user" : "assistant", $"msg-{i}"))
                    .ToList()
            };
            await repo1.SaveChatAsync(tailChat);
            await repo1.FlushAsync();
            Assert.True(File.Exists(Path.Combine(root, "catalog.enc")));
            Assert.False(File.Exists(Path.Combine(root, "catalog.dirty")));
            Assert.True(File.Exists(Path.Combine(root, bigId, "index.enc.bak")));

            // Paged load before=40, count=10 -> messages [30..40).
            var loadedPage = await repo1.LoadAsync(bigId, before: 40, count: 10);
            Assert.NotNull(loadedPage);
            Assert.Equal(75, loadedPage!.TotalMessages);
            Assert.Equal(30, loadedPage.MessageOffset);
            Assert.Equal(10, loadedPage.Messages.Count);
            Assert.Equal("msg-30", loadedPage.Messages[0].Content);
            Assert.Equal("msg-39", loadedPage.Messages[^1].Content);
            Assert.Equal("d2", loadedPage.Draft);

            var latest = await repo1.LatestAsync("OpenAI", "gpt-4o");
            Assert.NotNull(latest);
            Assert.Equal(bigId, latest!.Id);
        }

        // 2. Corrupt catalog.enc + corrupt bigId's index.enc -> recovers bigId from .bak!
        await File.WriteAllTextAsync(Path.Combine(root, "catalog.enc"), "CORRUPT");
        await File.WriteAllTextAsync(Path.Combine(root, bigId, "index.enc"), "CORRUPT");

        using (var repo2 = new SpotlightChatStore(legacyPath))
        {
            var page2 = await repo2.ListAsync(0, 10);
            Assert.Equal(2, page2.TotalCount);
            var recoveredIssue = Assert.Single(page2.RecoveryIssues);
            Assert.Equal(bigId, recoveredIssue.ChatId);
            Assert.True(recoveredIssue.RecoveredFromBackup);
            Assert.NotEmpty(Directory.GetFiles(Path.Combine(root, bigId), "index.enc.*.corrupt"));
        }

        // 3. Corrupt BOTH index.enc and index.enc.bak for legacyId -> healthy bigId stays visible, legacyId is flagged.
        await File.WriteAllTextAsync(Path.Combine(root, legacyId, "index.enc"), "BAD");
        await File.WriteAllTextAsync(Path.Combine(root, legacyId, "index.enc.bak"), "BAD");
        File.Delete(Path.Combine(root, "catalog.enc"));

        using var repo3 = new SpotlightChatStore(legacyPath);
        var page3 = await repo3.ListAsync(0, 10);
        Assert.Equal(1, page3.TotalCount);
        Assert.Equal(bigId, page3.Items[0].Id);
        var unrecovered = Assert.Single(page3.RecoveryIssues);
        Assert.Equal(legacyId, unrecovered.ChatId);
        Assert.False(unrecovered.RecoveredFromBackup);
        await Assert.ThrowsAnyAsync<Exception>(() => repo3.LoadAsync(legacyId));

        // 4. Invalid arguments & nonexistent load.
        await Assert.ThrowsAnyAsync<Exception>(() => repo3.LoadAsync("not-a-guid"));
        await Assert.ThrowsAnyAsync<Exception>(() => repo3.ListAsync(-1, 10));
        await Assert.ThrowsAnyAsync<Exception>(() => repo3.ListAsync(0, 101));
        Assert.Null(await repo3.LoadAsync(Guid.NewGuid().ToString("N")));

        // 5. Concurrent saves + reads + delete.
        var concurrentIds = Enumerable.Range(0, 8).Select(_ => Guid.NewGuid().ToString("N")).ToArray();
        await Task.WhenAll(concurrentIds.Select((id, idx) => repo3.SaveChatAsync(new SpotlightSavedChat
        {
            Id = id,
            Provider = "DeepSeek",
            Model = "deepseek-chat",
            Messages = [new SpotlightAiMessage("user", $"concurrent-{idx}")]
        })));
        await repo3.DeleteAsync(concurrentIds[0]);
        Assert.Null(await repo3.LoadAsync(concurrentIds[0]));
        await repo3.FlushAsync();
    }

    [Fact]
    public async Task SpotlightChatStore_QuarantinesCorruptLegacyFileAndRoundTrips()
    {
        string dir = CreateSubDir("chat-store");
        string storePath = Path.Combine(dir, "spotlight-chats.enc");

        await File.WriteAllTextAsync(storePath, "corrupt-ciphertext");
        using var store = new SpotlightChatStore(storePath);
        ChatPage corruptPage = await store.ListAsync(0, 40);
        Assert.Empty(corruptPage.Items);

        string id = Guid.NewGuid().ToString("N");
        var chat = new SpotlightSavedChat
        {
            Id = id,
            Provider = "OpenAI",
            Model = "gpt-4o",
            Messages = [new SpotlightAiMessage("user", "hi")]
        };
        await store.SaveChatAsync(chat);
        var loadedRepo = await store.LoadAsync(id);
        Assert.NotNull(loadedRepo);
        Assert.Equal("hi", loadedRepo!.Messages[0].Content);
        await store.FlushAsync();
    }

    // =========================================================================
    // 2. CalculatorProvider
    // =========================================================================

    // =========================================================================
    // 2. SpotlightSystemCatalog & SpotlightResultPresentation
    // =========================================================================

    [Fact]
    public void SpotlightSystemCatalog_GoldenCases_MatchBaseline()
    {
        using var doc = LoadGoldenJson("visibility-and-catalog-cases.json");

        // System catalog.
        Assert.True(SpotlightSystemCatalog.Entries.Count >= 35);
        foreach (var c in doc.RootElement.GetProperty("systemCatalogCases").EnumerateArray())
        {
            var item = new SpotlightSearchItem(
                "sys",
                ParseKind(c.GetProperty("kind").GetString()!),
                "Title",
                "Sub",
                c.GetProperty("target").GetString()!);
            Assert.Equal(c.GetProperty("known").GetBoolean(), SpotlightSystemCatalog.IsKnownTarget(item));
            Assert.Equal(c.GetProperty("requiresConfirm").GetBoolean(), SpotlightSystemCatalog.RequiresConfirmation(item));
        }

        foreach (var c in doc.RootElement.GetProperty("systemCatalogNativeCases").EnumerateArray())
        {
            string kw = c.GetProperty("keywords").GetString()!;
            int expectedLen = c.GetProperty("expectedFallbackLen").GetInt32();
            Assert.Equal(expectedLen, M09Native.ExtractCatalogFallbackLength(kw));
        }

        Assert.True(M09Native.ShouldUseCatalogFallback(" ", "k"));
        Assert.True(M09Native.ShouldUseCatalogFallback("spotlight.x", "spotlight.x"));
        Assert.False(M09Native.ShouldUseCatalogFallback("Display", "spotlight.x"));

        // SpotlightResultPresentation & SpotlightSolidIcons.
        var settingsEntry = SpotlightSystemCatalog.Find("ms-settings:display")!;
        var settingsItem = settingsEntry.CreateItem();
        var settingsPres = new SpotlightResultPresentation(settingsItem);
        Assert.False(string.IsNullOrWhiteSpace(settingsPres.DisplayTitle));
        Assert.NotNull(settingsPres.SolidIcon);
        Assert.Equal("\uE713", settingsPres.Glyph);

        var fileItem = new SpotlightSearchItem("file:1", SpotlightResultKind.File, "readme.txt", @"C:\Docs\readme.txt", @"C:\Docs\readme.txt");
        var filePres = new SpotlightResultPresentation(fileItem);
        Assert.Equal("readme", filePres.DisplayTitle);
        Assert.Equal(@"C:\Docs", filePres.DisplaySubtitle);
        Assert.NotNull(filePres.SolidIcon);
        Assert.Equal("\uE8A5", filePres.Glyph);
    }

    // =========================================================================
    // 3. SpotlightLayoutMetrics, SpotlightPreferences, SpotlightUsageStore
    // =========================================================================

    [Fact]
    public void SpotlightLayoutMetrics_GoldenAndBoundaryCases_MatchBaseline()
    {
        using var doc = LoadGoldenJson("layout-and-prefs-cases.json");

        foreach (var c in doc.RootElement.GetProperty("resolveMeasureWidthCases").EnumerateArray())
        {
            double actualW = c.GetProperty("actualWidth").ValueKind == JsonValueKind.Null ? double.NaN : c.GetProperty("actualWidth").GetDouble();
            double configW = c.GetProperty("configuredWidth").ValueKind == JsonValueKind.Null ? double.PositiveInfinity : c.GetProperty("configuredWidth").GetDouble();
            Assert.Equal(c.GetProperty("expected").GetDouble(),
                SpotlightLayoutMetrics.ResolveMeasureWidth(actualW, configW), 6);
        }

        foreach (var c in doc.RootElement.GetProperty("entranceSizeCases").EnumerateArray())
        {
            var size = SpotlightLayoutMetrics.CalculateEntranceSize(
                c.GetProperty("measureWidth").GetDouble(),
                c.GetProperty("desiredHeight").GetDouble(),
                c.GetProperty("actualHeight").GetDouble(),
                new Thickness(
                    c.GetProperty("left").GetDouble(),
                    c.GetProperty("top").GetDouble(),
                    c.GetProperty("right").GetDouble(),
                    c.GetProperty("bottom").GetDouble()));
            Assert.Equal(c.GetProperty("expectedWidth").GetDouble(), size.Width, 6);
            Assert.Equal(c.GetProperty("expectedHeight").GetDouble(), size.Height, 6);
        }
    }

    [Fact]
    public async Task SpotlightPreferences_PinLimitAliasTruncationExclusionsAndSearch_WorkDeterministically()
    {
        string dir = CreateSubDir("prefs");
        string usagePath = Path.Combine(dir, "spotlight.usage.json");
        string prefsPath = Path.ChangeExtension(usagePath, ".preferences.json");
        string exeDir = CreateSubDir("fake-apps");
        using var channel = new SpotlightSessionChannel();
        using var searchService = new SpotlightSearchService(channel, ownsChannel: false, usagePath);
        using var usage = new SpotlightUsageStore(searchService);
        SpotlightPreferences prefs = usage.Preferences;

        // Non-application cannot be pinned/aliased.
        var fileItem = new SpotlightSearchItem("file:1", SpotlightResultKind.File, "doc", "sub", Path.Combine(exeDir, "doc.txt"));
        Assert.False(prefs.SetApp(fileItem, pinned: true, alias: "doc"));

        // Pin up to MaxPinnedApps (10); 11th rejected; updating existing succeeds; alias capped at 80 chars.
        for (int i = 0; i < SpotlightPreferences.MaxPinnedApps; i++)
        {
            string exe = Path.Combine(exeDir, $"app{i}.exe");
            File.WriteAllText(exe, "");
            var app = new SpotlightSearchItem($"app:{i}", SpotlightResultKind.Application, $"App {i}", "Application", exe);
            string alias = i == 0 ? $"  {new string('z', 95)}  " : $"a{i}";
            Assert.True(prefs.SetApp(app, pinned: true, alias: alias));
        }

        string extraExe = Path.Combine(exeDir, "app10.exe");
        File.WriteAllText(extraExe, "");
        var extraApp = new SpotlightSearchItem("app:10", SpotlightResultKind.Application, "App 10", "Application", extraExe);
        Assert.False(prefs.SetApp(extraApp, pinned: true, alias: "a10"));
        Assert.True(prefs.SetApp(extraApp, pinned: false, alias: "custom10"));

        string app0Exe = Path.Combine(exeDir, "app0.exe");
        Assert.True(prefs.IsPinned(app0Exe));
        Assert.Equal(80, prefs.GetAlias(app0Exe).Length);

        // Empty query returns pinned items.
        var pinnedResults = searchService.GetPinnedApps(20);
        Assert.Equal(SpotlightPreferences.MaxPinnedApps, pinnedResults.Count);

        // Excluded folders atomic update & deduplication & removal.
        string exclA = Path.Combine(dir, "ExclA");
        string exclB = Path.Combine(dir, "ExclB");
        prefs.SetExcludedFolders([exclA + Path.DirectorySeparatorChar, exclA.ToLowerInvariant(), exclB]);
        Assert.Equal(2, prefs.GetExcludedFolders().Length);

        Assert.Throws<ArgumentException>(() => prefs.SetExcludedFolders(["relative\\path"]));
        Assert.Equal(2, prefs.GetExcludedFolders().Length);

        Assert.True(prefs.RemoveExcludedFolder(exclB));
        Assert.False(prefs.RemoveExcludedFolder(exclB));

        await prefs.FlushAsync();
        Assert.True(File.Exists(prefsPath));

        // Reload from disk preserves state.
        using var reloaded = new SpotlightPreferences(prefsPath);
        Assert.True(reloaded.IsPinned(app0Exe));
        Assert.Single(reloaded.GetExcludedFolders());
    }

    [Fact]
    public async Task SpotlightUsageStore_RecencyBoostQueryReassignmentTrimAndConcurrency_WorkDeterministically()
    {
        string dir = CreateSubDir("usage-store");
        string usagePath = Path.Combine(dir, "usage.json");

        string docDir = CreateSubDir("usage-docs");
        string file1 = Path.Combine(docDir, "report.txt");
        string file2 = Path.Combine(docDir, "notes.txt");
        File.WriteAllText(file1, "1");
        File.WriteAllText(file2, "2");

        await using var store = new SpotlightUsageStore(usagePath);
        var item1 = new SpotlightSearchItem($"file:{file1}", SpotlightResultKind.File, "report.txt", docDir, file1);
        var item2 = new SpotlightSearchItem($"file:{file2}", SpotlightResultKind.File, "notes.txt", docDir, file2);

        // Calculation and SystemAction are never recorded.
        store.RecordLaunch(new SpotlightSearchItem("calc:1+1", SpotlightResultKind.Calculation, "2", "1+1 =", "2"), "1+1");
        store.RecordLaunch(item1, "rep");
        await store.WaitForPendingSavesAsync();
        using (var firstDoc = JsonDocument.Parse(await File.ReadAllTextAsync(usagePath)))
        {
            Assert.False(firstDoc.RootElement.TryGetProperty("calc:1+1", out _));
            Assert.Equal(1, firstDoc.RootElement.GetProperty(item1.Id).GetProperty("Count").GetInt32());
        }

        // Enabled = false disables recording.
        store.Enabled = false;
        store.RecordLaunch(item1, "disabled");
        await store.WaitForPendingSavesAsync();
        using (var disabledDoc = JsonDocument.Parse(await File.ReadAllTextAsync(usagePath)))
        {
            Assert.Equal(1, disabledDoc.RootElement.GetProperty(item1.Id).GetProperty("Count").GetInt32());
        }
        store.Enabled = true;

        // TrimEntries caps at 100 entries.
        for (int i = 0; i < 105; i++)
        {
            string p = Path.Combine(docDir, $"f{i:D3}.txt");
            File.WriteAllText(p, "");
            store.RecordLaunch(new SpotlightSearchItem($"file:{p}", SpotlightResultKind.File, $"f{i:D3}.txt", docDir, p), $"q{i}");
        }
        await store.WaitForPendingSavesAsync();
        using var jsonDoc = JsonDocument.Parse(await File.ReadAllTextAsync(usagePath));
        Assert.Equal(100, jsonDoc.RootElement.EnumerateObject().Count());

        // Concurrent writes.
        Parallel.For(0, 16, i =>
        {
            store.RecordLaunch(item2, $"par{i % 4}");
        });
        await store.WaitForPendingSavesAsync();
        using (var concDoc = JsonDocument.Parse(await File.ReadAllTextAsync(usagePath)))
        {
            Assert.Equal(16, concDoc.RootElement.GetProperty(item2.Id).GetProperty("Count").GetInt32());
        }

        store.ClearHistory();
        Assert.False(File.Exists(usagePath));
    }

    // =========================================================================
    // 4. SpotlightEngineHandle & SpotlightEventSessionHandle ABI 2.2 Lifecycle
    // =========================================================================

    [Fact]
    public void SpotlightEngineAndSessionHandles_RepeatedLifecycleAndErrorPaths_DoNotLeak()
    {
        for (int i = 0; i < 16; i++)
        {
            using var session = SpotlightEventSessionHandle.Create();
            using var engine = SpotlightEngineHandle.Create(session.SessionId, "{}");
            engine.Warmup();
            ulong qId = engine.SubmitQuery("2+2", 10);
            Assert.True(qId > 0);
            engine.CancelQuery();
            _ = engine.GetStatus();
            _ = session.PollEventsJson(32);

            if (i == 0)
            {
                engine.Dispose();
                engine.Dispose();
                Assert.Throws<ObjectDisposedException>(() => engine.CancelQuery());
                session.Dispose();
                session.Dispose();
                Assert.Throws<ObjectDisposedException>(() => session.PollEventsJson(8));
            }
        }
    }

    // =========================================================================
    // 5. SpotlightLauncher (safe validation & ABI 2.2 checks, no process launches)
    // =========================================================================

    [Fact]
    public async Task SpotlightLauncher_TargetValidationCopyableTextAndSystemActions_WorkSafely()
    {
        string dir = CreateSubDir("launcher");
        string realFile = Path.Combine(dir, "sample.txt");
        string realExe = Path.Combine(dir, "app.exe");
        File.WriteAllText(realFile, "x");
        File.WriteAllText(realExe, "mz");

        // Unsafe / UNC / missing targets rejected.
        Assert.False(SpotlightLauncher.IsValidTarget(new SpotlightSearchItem("1", SpotlightResultKind.File, "bad", "", "bad\r\n.txt")));
        Assert.False(SpotlightLauncher.IsValidTarget(new SpotlightSearchItem("2", SpotlightResultKind.File, "unc", "", @"\\server\share\a.txt")));
        Assert.False(SpotlightLauncher.IsValidTarget(new SpotlightSearchItem("3", SpotlightResultKind.File, "missing", "", Path.Combine(dir, "nope.txt"))));

        var fileItem = new SpotlightSearchItem("f:1", SpotlightResultKind.File, "sample.txt", dir, realFile);
        var folderItem = new SpotlightSearchItem("d:1", SpotlightResultKind.Folder, "launcher", dir, dir);
        var appsFolderItem = new SpotlightSearchItem("a:uwp", SpotlightResultKind.Application, "Calc", "App", @"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App");
        var calcItem = new SpotlightSearchItem("calc:1+1", SpotlightResultKind.Calculation, "2", "1+1 =", "2");
        var settingsItem = new SpotlightSearchItem("sys:display", SpotlightResultKind.Settings, "Display", "Settings", "ms-settings:display");
        var shutdownItem = new SpotlightSearchItem("sys:shutdown", SpotlightResultKind.SystemAction, "Shut down", "Actions", "vnotch-action:shutdown");

        Assert.True(SpotlightLauncher.IsValidTarget(fileItem));
        Assert.True(SpotlightLauncher.CanReveal(fileItem));
        Assert.False(SpotlightLauncher.CanLaunchElevated(fileItem));
        Assert.True(SpotlightLauncher.CanLaunchElevated(new SpotlightSearchItem("e:1", SpotlightResultKind.Application, "app.exe", dir, realExe)));
        Assert.Equal(realFile, SpotlightLauncher.GetCopyableText(fileItem));

        Assert.True(SpotlightLauncher.IsValidTarget(folderItem));
        Assert.True(SpotlightLauncher.CanReveal(folderItem));
        Assert.False(SpotlightLauncher.CanLaunchElevated(folderItem));

        Assert.True(SpotlightLauncher.IsValidTarget(appsFolderItem));
        Assert.False(SpotlightLauncher.CanReveal(appsFolderItem));
        Assert.False(SpotlightLauncher.CanLaunchElevated(appsFolderItem));

        Assert.False(SpotlightLauncher.IsValidTarget(calcItem));
        Assert.Equal("2", SpotlightLauncher.GetCopyableText(calcItem));

        Assert.True(SpotlightLauncher.IsValidTarget(settingsItem));
        Assert.True(SpotlightLauncher.IsValidTarget(shutdownItem));

        // TryLaunchAsync with requiresConfirmation && !confirmed must immediately return false without launching anything.
        var launcher = new SpotlightLauncher();
        Assert.False(await launcher.TryLaunchAsync(shutdownItem, systemActionConfirmed: false));
        Assert.False(await launcher.TryLaunchAsync(calcItem, systemActionConfirmed: true));

        Assert.False(M09Native.IsTargetStringSafe("  \t "));
        Assert.True(M09Native.IsAppsFolderTarget("SHELL:APPSFOLDER\\App"));
    }

    // =========================================================================
    // 9. SpotlightViewModel
    // =========================================================================

    private sealed class StubSearchBackend(
        SpotlightSearchItem[] instantItems,
        Task<SpotlightSearchItem[]> slowItems) : ISpotlightSearchBackend
    {
        public bool IsWindowsSearchAvailable => true;

        public async IAsyncEnumerable<SearchUpdate> SearchUpdatesAsync(
            string query,
            int limit,
            [EnumeratorCancellation] CancellationToken cancellationToken)
        {
            yield return new SearchUpdate(instantItems, false, true);
            SpotlightSearchItem[] late = await slowItems.WaitAsync(cancellationToken);
            yield return new SearchUpdate(late, true, true);
        }

        public IReadOnlyList<SpotlightSearchItem> GetPinnedApps(int limit) => [];
        public void CancelQuery() { }
        public void UpdateLocale() { }
    }

    [Fact]
    public async Task SpotlightViewModel_ApplyDiffAndSelectionRetention_WorkDeterministically()
    {
        string usageDir = CreateSubDir("vm-usage");
        await using var usage = new SpotlightUsageStore(Path.Combine(usageDir, "usage.json"));

        var tcsSlow = new TaskCompletionSource<SpotlightSearchItem[]>(TaskCreationOptions.RunContinuationsAsynchronously);
        var itemA = new SpotlightSearchItem("id:a", SpotlightResultKind.Application, "Alpha", "Application", @"C:\A.exe") { Score = 900 };
        var itemB = new SpotlightSearchItem("id:b", SpotlightResultKind.Application, "Beta", "Application", @"C:\B.exe") { Score = 800 };
        var itemC = new SpotlightSearchItem("id:c", SpotlightResultKind.Application, "Gamma", "Application", @"C:\C.exe") { Score = 700 };

        var search = new StubSearchBackend([itemA, itemB, itemC], tcsSlow.Task);
        using var vm = new SpotlightViewModel(search, usage, Dispatcher.CurrentDispatcher);

        int publishedCount = 0;
        TaskCompletionSource firstPublish = new(TaskCreationOptions.RunContinuationsAsynchronously);
        vm.ResultsPublished += (_, _) =>
        {
            if (Interlocked.Increment(ref publishedCount) == 1)
                firstPublish.TrySetResult();
        };

        Task searchTask = vm.SearchAsync("test");
        await firstPublish.Task.WaitAsync(TimeSpan.FromSeconds(5));

        Assert.Equal(3, vm.Results.Count);
        Assert.Equal("id:a", vm.SelectedResult?.Id);

        var selectedBeta = vm.Results[1];
        vm.SelectedResult = selectedBeta;
        var itemBReordered = new SpotlightSearchItem("id:b", SpotlightResultKind.Application, "Beta", "Application", @"C:\B.exe") { Score = 1200 };
        var itemD = new SpotlightSearchItem("id:d", SpotlightResultKind.File, "Delta", "File", @"C:\D.txt") { Score = 1100 };
        tcsSlow.SetResult([itemBReordered, itemD, itemA, itemC]);

        await searchTask.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal("id:b", vm.SelectedResult?.Id);
        Assert.Same(selectedBeta, vm.SelectedResult);
        Assert.Equal(["id:b", "id:d", "id:a", "id:c"], vm.Results.Select(r => r.Id).ToArray());

        vm.RemoveResult(selectedBeta);
        Assert.Equal("id:d", vm.SelectedResult?.Id);

        vm.Reset();
        Assert.Empty(vm.Results);
        Assert.Null(vm.SelectedResult);
        Assert.Equal(string.Empty, vm.Query);
    }

    // =========================================================================
    // 10. SpotlightAiService, SpotlightAiModelName, Native AI Shims
    // =========================================================================

    private static NotchSettings CreateAiSettings(string provider, string key = "sk-test-1234", string model = "gpt-4o")
    {
        var s = new NotchSettings
        {
            EnableLocalOnlyMode = false,
            AllowOnlineAi = true,
            SpotlightAiProvider = provider
        };
        SpotlightAiService.Configure(s, provider, key, model);
        return s;
    }

    [Fact]
    public void SpotlightAiService_ModelNames_MatchGoldenBaseline()
    {
        using var doc = LoadGoldenJson("ai-sse-and-response-cases.json");
        foreach (var c in doc.RootElement.GetProperty("modelNameCases").EnumerateArray())
        {
            Assert.Equal(c.GetProperty("expected").GetString()!,
                SpotlightAiModelName.Format(c.GetProperty("model").GetString()!, c.GetProperty("provider").GetString()!));
        }

        for (int i = 0; i < 8; i++)
        {
            using var ai = SpotlightAiHandle.Create();
            Assert.False(ai.CancelStream(0));
            if (i == 0)
            {
                ai.Dispose();
                ai.Dispose();
                Assert.Throws<ObjectDisposedException>(() => ai.CancelStream(1));
            }
        }
    }

    [Fact]
    public async Task SpotlightAiService_CreateRequestPrivacyValidationAndErrorPaths_WorkWithoutNetwork()
    {
        using var aiService = new SpotlightAiService();

        // Privacy blocked.
        var blockedSettings = new NotchSettings { EnableLocalOnlyMode = true, AllowOnlineAi = true };
        var privacyEx = await Assert.ThrowsAsync<SpotlightAiException>(() =>
            aiService.SendAsync(blockedSettings, [new SpotlightAiMessage("user", "hi")], CancellationToken.None));
        Assert.Equal("spotlight.ai.privacyBlocked", privacyEx.Message);

        // Missing config / invalid key.
        var unconfigured = new NotchSettings { EnableLocalOnlyMode = false, AllowOnlineAi = true, SpotlightAiProvider = "OpenAI" };
        Assert.False(SpotlightAiService.IsConfigured(unconfigured));
        Assert.Equal("spotlight.ai.configure", (await Assert.ThrowsAsync<SpotlightAiException>(() =>
            aiService.SendAsync(unconfigured, [new SpotlightAiMessage("user", "hi")], CancellationToken.None))).Message);

        var badKeySettings = CreateAiSettings("OpenAI", "bad key with spaces\r\n", "gpt-4o");
        Assert.Equal("spotlight.ai.authError", (await Assert.ThrowsAsync<SpotlightAiException>(() =>
            aiService.SendAsync(badKeySettings, [new SpotlightAiMessage("user", "hi")], CancellationToken.None))).Message);
    }
}
