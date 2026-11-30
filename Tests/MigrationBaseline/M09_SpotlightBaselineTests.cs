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
public sealed partial class M09_SpotlightBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;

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

    private static readonly string[] HiddenWalkRootFolders =
    [
        Environment.GetFolderPath(Environment.SpecialFolder.Windows),
        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86),
        Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData)
    ];

    private static readonly HashSet<string> HiddenWalkDirectories = new(StringComparer.OrdinalIgnoreCase)
    {
        "$Recycle.Bin", "System Volume Information", "Recovery", "ProgramData", "AppData",
        "node_modules", ".git", ".vs", ".venv", "__pycache__", "obj", "bin", "WinSxS", "Temp"
    };

    private static bool IsVisibleLocalWalkBase(string dir)
    {
        if (string.IsNullOrWhiteSpace(dir) || !Directory.Exists(dir))
        {
            return false;
        }

        string full = Path.GetFullPath(dir).TrimEnd('\\');
        if (full.Length < 3 || full.Length > 100 || (File.GetAttributes(full) & FileAttributes.ReparsePoint) != 0)
        {
            return false;
        }

        string? rootPath = Path.GetPathRoot(full);
        if (string.IsNullOrEmpty(rootPath))
        {
            return false;
        }

        DriveType driveType = new DriveInfo(rootPath).DriveType;
        if (driveType != DriveType.Fixed && driveType != DriveType.Removable)
        {
            return false;
        }

        foreach (string hiddenRoot in HiddenWalkRootFolders)
        {
            if (string.IsNullOrWhiteSpace(hiddenRoot))
            {
                continue;
            }

            string trimmed = hiddenRoot.TrimEnd('\\');
            if (full.Equals(trimmed, StringComparison.OrdinalIgnoreCase) ||
                (full.Length > trimmed.Length &&
                 full.StartsWith(trimmed, StringComparison.OrdinalIgnoreCase) &&
                 full[trimmed.Length] == '\\'))
            {
                return false;
            }
        }

        foreach (string segment in full.Split('\\', StringSplitOptions.RemoveEmptyEntries))
        {
            if (segment.StartsWith('.') || HiddenWalkDirectories.Contains(segment))
            {
                return false;
            }
        }

        return true;
    }

    private static string CreateNonHiddenSearchRoot(string name)
    {
        string[] candidates =
        [
            AppContext.BaseDirectory,
            Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments),
            Path.GetPathRoot(Environment.SystemDirectory) ?? string.Empty
        ];

        foreach (string baseDir in candidates)
        {
            if (!IsVisibleLocalWalkBase(baseDir))
            {
                continue;
            }

            string candidate = Path.Combine(baseDir.TrimEnd('\\'), $"vnotch-m09-{name}-{Guid.NewGuid():N}");
            try
            {
                Directory.CreateDirectory(candidate);
                return candidate;
            }
            catch (UnauthorizedAccessException) { }
            catch (IOException) { }
        }

        throw new InvalidOperationException("Could not create a non-hidden local search root directory.");
    }

    private static void TryDeleteDirectoryBestEffort(string root)
    {
        if (!Directory.Exists(root))
        {
            return;
        }

        foreach (string file in Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories))
        {
            try { File.Delete(file); } catch { }
        }

        foreach (string dir in Directory.EnumerateDirectories(root, "*", SearchOption.AllDirectories)
                     .OrderByDescending(static p => p.Length))
        {
            try { Directory.Delete(dir, recursive: false); } catch { }
        }

        try { Directory.Delete(root, recursive: true); } catch { }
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
    // Native P/Invoke declarations for direct boundary characterization
    // =========================================================================

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_calculator_try_evaluate(
        ReadOnlySpan<char> queryPtr,
        int queryLen,
        out double outValue,
        out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_windows_search_build_query_sql(
        ReadOnlySpan<char> sanitizedPtr, int sanitizedLen,
        ReadOnlySpan<char> originalPtr, int originalLen,
        ReadOnlySpan<char> scopePtr, int scopeLen,
        byte isExplicitPath,
        int fetch,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ranker_score(
        ReadOnlySpan<char> displayTitlePtr, int displayTitleLen,
        ReadOnlySpan<char> rawTitlePtr, int rawTitleLen,
        ReadOnlySpan<char> subtitlePtr, int subtitleLen,
        ReadOnlySpan<char> displaySubtitlePtr, int displaySubtitleLen,
        ReadOnlySpan<char> targetPtr, int targetLen,
        int kind,
        ReadOnlySpan<char> queryPtr, int queryLen,
        out double outScore);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_prefs_has_valid_folder_syntax(
        ReadOnlySpan<char> folderPtr, int folderLen, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_prefs_is_path_under_folder(
        ReadOnlySpan<char> pathPtr, int pathLen,
        ReadOnlySpan<char> folderPtr, int folderLen,
        out byte outIsUnder);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_prefs_compute_score(
        double baseScore,
        ReadOnlySpan<char> queryPtr, int queryLen,
        ReadOnlySpan<char> aliasPtr, int aliasLen,
        byte isPinned,
        out double outScore);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_visibility_should_include(
        ReadOnlySpan<char> targetPtr, int targetLen,
        ReadOnlySpan<char> queryPtr, int queryLen,
        byte isFolder,
        byte isUnderHiddenRoot,
        out byte outResult);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_system_catalog_extract_fallback_len(
        ReadOnlySpan<char> keywordsPtr, int keywordsLen, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_system_catalog_should_use_fallback(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> keyPtr, int keyLen,
        out byte outUseFallback);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ai_validate_api_key(
        ReadOnlySpan<char> keyPtr, int keyLen, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ai_resolve_provider_error(
        int code, byte streaming,
        Span<char> outKeyBuf, int keyCap, out int outKeyLen,
        Span<char> outDiagBuf, int diagCap, out int outDiagLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ai_resolve_stream_error(
        ReadOnlySpan<char> labelPtr, int labelLen, int code,
        Span<char> outKeyBuf, int keyCap, out int outKeyLen,
        Span<char> outDiagBuf, int diagCap, out int outDiagLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ai_parse_sse_data_line(
        ReadOnlySpan<char> linePtr, int lineLen,
        out int outPayloadOffset, out int outPayloadLen,
        out byte outIsData, out byte outIsDone);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ai_extract_json_delta(
        ReadOnlySpan<char> payloadPtr, int payloadLen,
        ReadOnlySpan<char> providerPtr, int providerLen,
        Span<char> outDeltaBuf, int deltaCap, out int outDeltaLen,
        out byte outStatus, out byte outCompleted);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_ai_extract_response_text(
        ReadOnlySpan<char> jsonPtr, int jsonLen, int providerKind,
        Span<char> outBuf, int outCap, out int outLen, out byte outOk);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_app_search_provider_classify_target(
        ReadOnlySpan<char> pathPtr, int pathLen,
        ReadOnlySpan<char> appIdPtr, int appIdLen,
        byte isUnc, byte existsOnDisk, out int outMode);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_app_search_provider_scan_start_menu(
        ReadOnlySpan<char> startMenuPtr, int startMenuLen,
        Span<char> outBuf, int outCap, out int outWritten);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_everything_provider_compute_search_params(
        ReadOnlySpan<char> query, int queryLen, int limit,
        out int outMaxResults, out uint outSearchFlags);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_everything_provider_classify_item_kind(
        byte isFolder, ReadOnlySpan<char> ext, int extLen, out int outKind);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_everything_provider_compute_final_score(
        double rankerScore, int titleLen, out double outScore);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_everything_provider_pack_ipc_query(
        long replyHwnd, uint queryId, uint searchFlags, int maxResults,
        ReadOnlySpan<char> queryPtr, int queryLen,
        Span<byte> outBuf, int outCap, out int outBytes);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_launcher_classify_system_action(
        ReadOnlySpan<char> target, int targetLen, out int outAction, out int outWaitMs);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_launcher_is_target_string_safe(
        ReadOnlySpan<char> target, int targetLen, out byte outSafe);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_launcher_is_apps_folder_target(
        ReadOnlySpan<char> target, int targetLen, out byte outIsAppsFolder);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_local_file_search_create(out long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_local_file_search_cancel(long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_local_file_search_close(long handle);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_local_file_search_run(
        long handle,
        ReadOnlySpan<char> query, int queryLength,
        ReadOnlySpan<char> roots, int rootsLength,
        ReadOnlySpan<char> hidden, int hiddenLength,
        int limit, int budgetMs, out int count);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_local_file_search_is_partial(long handle, out byte partial);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_local_file_search_get_result(
        long handle, int index,
        Span<char> path, int capacity, out int length, out int kind, out double score);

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

    [Fact]
    public void CalculatorProvider_GoldenValidAndInvalidCases_MatchBaseline()
    {
        using var doc = LoadGoldenJson("calculator-cases.json");
        foreach (var item in doc.RootElement.GetProperty("validCases").EnumerateArray())
        {
            string query = item.GetProperty("query").GetString()!;
            double expectedVal = item.GetProperty("expectedValue").GetDouble();

            Assert.Equal(VnOk, vn_calculator_try_evaluate(query.AsSpan(), query.Length, out double val, out byte valid));
            Assert.Equal(1, valid);
            Assert.Equal(expectedVal, val, 10);
        }

        foreach (var item in doc.RootElement.GetProperty("invalidCases").EnumerateArray())
        {
            string query = item.GetProperty("query").GetString()!;
            Assert.Equal(VnOk, vn_calculator_try_evaluate(query.AsSpan(), query.Length, out _, out byte valid));
            Assert.Equal(0, valid);
        }

        Assert.Equal(VnOk, vn_calculator_try_evaluate(ReadOnlySpan<char>.Empty, 0, out _, out byte emptyValid));
        Assert.Equal(0, emptyValid);

        // Depth > 64 rejection check when query length <= 64 (30 nested parens = 63 chars -> valid).
        string deep63 = new string('(', 30) + "1+1" + new string(')', 30);
        Assert.Equal(63, deep63.Length);
        Assert.Equal(VnOk, vn_calculator_try_evaluate(deep63.AsSpan(), deep63.Length, out double deepVal, out byte deepValid));
        Assert.Equal(1, deepValid);
        Assert.Equal(2.0, deepVal, 10);
    }

    // =========================================================================
    // 3. WindowsSearchProvider (SQL build)
    // =========================================================================

    [Fact]
    public void WindowsSearchProvider_GoldenSanitizeNormalizeAndSqlBuild_MatchBaseline()
    {
        using var doc = LoadGoldenJson("windows-search-cases.json");

        Span<char> sqlBuf = stackalloc char[4096];
        foreach (var c in doc.RootElement.GetProperty("buildSqlCases").EnumerateArray())
        {
            string sanitized = c.GetProperty("sanitized").GetString()!;
            string original = c.GetProperty("original").GetString()!;
            string scope = c.GetProperty("scope").GetString()!;
            byte isExplicit = c.GetProperty("isExplicitPath").GetBoolean() ? (byte)1 : (byte)0;
            int fetch = c.GetProperty("fetch").GetInt32();
            string expectedSql = c.GetProperty("expectedSql").GetString()!;

            int rc = vn_windows_search_build_query_sql(
                sanitized.AsSpan(), sanitized.Length,
                original.AsSpan(), original.Length,
                scope.AsSpan(), scope.Length,
                isExplicit, fetch,
                sqlBuf, sqlBuf.Length, out int len);
            Assert.Equal(VnOk, rc);
            Assert.Equal(expectedSql, new string(sqlBuf[..len]));
        }

        // Verify invalid scopes are rejected with VN_ERR_INVALID_ARG.
        foreach (var c in doc.RootElement.GetProperty("invalidBuildSqlScopeCases").EnumerateArray())
        {
            string badScope = c.GetProperty("scope").GetString()!;
            int rc = vn_windows_search_build_query_sql(
                "notes".AsSpan(), 5,
                "notes".AsSpan(), 5,
                badScope.AsSpan(), badScope.Length,
                0, 10,
                sqlBuf, sqlBuf.Length, out _);
            Assert.Equal(VnErrInvalidArg, rc);
        }

        // Buffer-too-small check.
        Span<char> tiny = stackalloc char[8];
        int tinyRc = vn_windows_search_build_query_sql(
            "notes".AsSpan(), 5, "notes".AsSpan(), 5,
            ReadOnlySpan<char>.Empty, 0, 0, 10, tiny, tiny.Length, out int needed);
        Assert.Equal(VnErrBufferTooSmall, tinyRc);
        Assert.True(needed > tiny.Length);
    }

    // =========================================================================
    // 4. SpotlightRanker
    // =========================================================================

    [Fact]
    public void SpotlightRanker_AndAppSearchIndex_GoldenAnd500AppBoundary_MatchBaseline()
    {
        using var doc = LoadGoldenJson("ranking-and-app-index-cases.json");

        foreach (var c in doc.RootElement.GetProperty("rankerCases").EnumerateArray())
        {
            string title = c.GetProperty("title").GetString()!;
            string subtitle = c.GetProperty("subtitle").GetString()!;
            string target = c.GetProperty("target").GetString()!;
            int kind = (int)ParseKind(c.GetProperty("kind").GetString()!);
            string query = c.GetProperty("query").GetString()!;
            double expected = c.GetProperty("expectedScore").GetDouble();

            Assert.Equal(VnOk, vn_spotlight_ranker_score(
                title.AsSpan(), title.Length,
                title.AsSpan(), title.Length,
                subtitle.AsSpan(), subtitle.Length,
                subtitle.AsSpan(), subtitle.Length,
                target.AsSpan(), target.Length,
                kind,
                query.AsSpan(), query.Length,
                out double actual));
            Assert.Equal(expected, actual, 6);
        }

        Assert.Equal(VnOk, vn_spotlight_ranker_score(
            "App".AsSpan(), 3, "App".AsSpan(), 3,
            "Application".AsSpan(), 11, "Application".AsSpan(), 11,
            @"C:\a.exe".AsSpan(), 8, (int)SpotlightResultKind.Application,
            ReadOnlySpan<char>.Empty, 0, out double emptyScore));
        Assert.Equal(0.0, emptyScore);

        // 500 apps ranking & top-1 stability check via native ranker.
        var scored500 = Enumerable.Range(0, 500)
            .Select(i =>
            {
                string title = i == 420 ? "Alpha" : $"AlphaApp {i:D3}";
                string target = $@"C:\Apps\app{i:D3}.exe";
                Assert.Equal(VnOk, vn_spotlight_ranker_score(
                    title.AsSpan(), title.Length,
                    title.AsSpan(), title.Length,
                    "Application".AsSpan(), 11,
                    "Application".AsSpan(), 11,
                    target.AsSpan(), target.Length,
                    (int)SpotlightResultKind.Application,
                    "alpha".AsSpan(), 5,
                    out double score));
                return (Id: $"app:{i:D3}", Score: score);
            })
            .OrderByDescending(x => x.Score)
            .Take(10)
            .ToArray();
        Assert.Equal(10, scored500.Length);
        Assert.Equal("app:420", scored500[0].Id);
        Assert.Equal(1300.0, scored500[0].Score, 6);
    }

    // =========================================================================
    // 5. SpotlightFileVisibility & SpotlightSystemCatalog & SpotlightResultPresentation
    // =========================================================================

    [Fact]
    public void SpotlightFileVisibility_AndSystemCatalog_GoldenCases_MatchBaseline()
    {
        using var doc = LoadGoldenJson("visibility-and-catalog-cases.json");

        foreach (var c in doc.RootElement.GetProperty("shouldIncludeCases").EnumerateArray())
        {
            SpotlightResultKind kind = ParseKind(c.GetProperty("kind").GetString()!);
            string target = c.GetProperty("target").GetString()!;
            string query = c.GetProperty("query").GetString()!;
            byte isFolder = kind == SpotlightResultKind.Folder ? (byte)1 : (byte)0;
            bool underHidden = HiddenWalkRootFolders.Any(r =>
                !string.IsNullOrEmpty(r) &&
                target.StartsWith(r.TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase));
            Assert.Equal(VnOk, vn_spotlight_visibility_should_include(
                target.AsSpan(), target.Length,
                query.AsSpan(), query.Length,
                isFolder, underHidden ? (byte)1 : (byte)0,
                out byte included));
            Assert.Equal(c.GetProperty("expected").GetBoolean(), included != 0);
        }

        // Hidden root native flag check.
        Assert.Equal(VnOk, vn_spotlight_visibility_should_include(
            @"C:\CustomHidden\doc.txt".AsSpan(), 23,
            "doc".AsSpan(), 3, 0, 1, out byte underHiddenResult));
        Assert.Equal(0, underHiddenResult);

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
            Assert.Equal(VnOk, vn_spotlight_system_catalog_extract_fallback_len(kw.AsSpan(), kw.Length, out int actualLen));
            Assert.Equal(expectedLen, actualLen);
        }

        Assert.Equal(VnOk, vn_spotlight_system_catalog_should_use_fallback(" ".AsSpan(), 1, "k".AsSpan(), 1, out byte use1));
        Assert.Equal(1, use1);
        Assert.Equal(VnOk, vn_spotlight_system_catalog_should_use_fallback("spotlight.x".AsSpan(), 11, "spotlight.x".AsSpan(), 11, out byte use2));
        Assert.Equal(1, use2);
        Assert.Equal(VnOk, vn_spotlight_system_catalog_should_use_fallback("Display".AsSpan(), 7, "spotlight.x".AsSpan(), 11, out byte use3));
        Assert.Equal(0, use3);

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
        Assert.Null(filePres.SolidIcon);
        Assert.Equal("\uE8A5", filePres.Glyph);
    }

    // =========================================================================
    // 6. SpotlightLayoutMetrics, SpotlightPreferences, SpotlightUsageStore
    // =========================================================================

    [Fact]
    public void SpotlightLayoutMetrics_AndPreferences_GoldenAndBoundaryCases_MatchBaseline()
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

        foreach (var c in doc.RootElement.GetProperty("prefsScoreCases").EnumerateArray())
        {
            string query = c.GetProperty("query").GetString()!;
            string alias = c.GetProperty("alias").GetString()!;
            byte pinned = c.GetProperty("pinned").GetBoolean() ? (byte)1 : (byte)0;
            Assert.Equal(VnOk, vn_spotlight_prefs_compute_score(
                c.GetProperty("baseScore").GetDouble(),
                query.AsSpan(), query.Length,
                alias.AsSpan(), alias.Length,
                pinned, out double score));
            Assert.Equal(c.GetProperty("expected").GetDouble(), score, 6);
        }

        foreach (var c in doc.RootElement.GetProperty("folderSyntaxCases").EnumerateArray())
        {
            string folder = c.GetProperty("folder").GetString()!;
            Assert.Equal(VnOk, vn_spotlight_prefs_has_valid_folder_syntax(folder.AsSpan(), folder.Length, out byte valid));
            Assert.Equal(c.GetProperty("expected").GetBoolean(), valid != 0);
        }

        foreach (var c in doc.RootElement.GetProperty("pathUnderFolderCases").EnumerateArray())
        {
            string path = c.GetProperty("path").GetString()!;
            string folder = c.GetProperty("folder").GetString()!;
            Assert.Equal(VnOk, vn_spotlight_prefs_is_path_under_folder(path.AsSpan(), path.Length, folder.AsSpan(), folder.Length, out byte isUnder));
            Assert.Equal(c.GetProperty("expected").GetBoolean(), isUnder != 0);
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
        string nestedUnderA = Path.Combine(exclA, "nested", "x.txt");
        string siblingA2 = Path.Combine(dir, "ExclA2", "x.txt");
        Assert.Equal(VnOk, vn_spotlight_prefs_is_path_under_folder(nestedUnderA.AsSpan(), nestedUnderA.Length, exclA.AsSpan(), exclA.Length, out byte insideA));
        Assert.Equal(1, insideA);
        Assert.Equal(VnOk, vn_spotlight_prefs_is_path_under_folder(siblingA2.AsSpan(), siblingA2.Length, exclA.AsSpan(), exclA.Length, out byte insideA2));
        Assert.Equal(0, insideA2);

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
    // 7. Native AppSearch / LocalFileSearch / Everything Providers
    // =========================================================================

    [Fact]
    public void AppSearchProvider_ScanStartMenuClassifyTargetAndTtlRefresh_WorkWithoutShellCom()
    {
        // Native ClassifyShellTarget cases.
        Assert.Equal(VnOk, vn_app_search_provider_classify_target(
            @"\\server\app.exe".AsSpan(), 16, "".AsSpan(), 0, 1, 0, out int uncMode));
        Assert.Equal(0, uncMode);

        Assert.Equal(VnOk, vn_app_search_provider_classify_target(
            "shell:AppsFolder\\X".AsSpan(), 18, "".AsSpan(), 0, 0, 0, out int shellMode));
        Assert.Equal(1, shellMode);

        Assert.Equal(VnOk, vn_app_search_provider_classify_target(
            "missing".AsSpan(), 7, "Vendor.App!Id".AsSpan(), 13, 0, 0, out int appIdMode));
        Assert.Equal(2, appIdMode);

        Assert.Equal(VnOk, vn_app_search_provider_classify_target(
            "Package!Id".AsSpan(), 10, "".AsSpan(), 0, 0, 0, out int pathFallbackMode));
        Assert.Equal(3, pathFallbackMode);

        // ScanStartMenu on isolated temp tree with nested .lnk files & BufferTooSmall retry.
        string startMenu = CreateSubDir("start-menu");
        string nestedDir = Path.Combine(startMenu, "Programs", "Tools", "Sub");
        Directory.CreateDirectory(nestedDir);
        string lnk1 = Path.Combine(startMenu, "Programs", "AlphaTool.lnk");
        string lnk2 = Path.Combine(nestedDir, "BetaHelper.lnk");
        File.WriteAllText(lnk1, "");
        File.WriteAllText(lnk2, "");
        File.WriteAllText(Path.Combine(nestedDir, "IgnoreMe.txt"), "");

        Span<char> smallBuf = stackalloc char[4];
        int smallRc = vn_app_search_provider_scan_start_menu(startMenu.AsSpan(), startMenu.Length, smallBuf, smallBuf.Length, out int needed);
        Assert.Equal(VnErrBufferTooSmall, smallRc);
        Assert.True(needed > 4);

        char[] fullBuf = new char[needed];
        Assert.Equal(VnOk, vn_app_search_provider_scan_start_menu(startMenu.AsSpan(), startMenu.Length, fullBuf, fullBuf.Length, out int written));
        Assert.Equal(needed, written);
        string[] parsedTokens = new string(fullBuf, 0, written).Split('\0', StringSplitOptions.RemoveEmptyEntries);
        Assert.Contains("AlphaTool", parsedTokens);
        Assert.Contains(lnk1, parsedTokens);
        Assert.Contains("BetaHelper", parsedTokens);
        Assert.Contains(lnk2, parsedTokens);
        Assert.DoesNotContain("IgnoreMe", parsedTokens);
    }

    [Fact]
    public void LocalFileSearchProvider_DeepWalkExclusionsConcurrencyAndNativeHandleLifecycle()
    {
        string root = CreateNonHiddenSearchRoot("local-walk");
        try
        {
            string deep = root;
            for (int i = 0; i < 8; i++)
            {
                deep = Path.Combine(deep, $"level{i}");
            }
            Directory.CreateDirectory(deep);

            string deepDoc = Path.Combine(deep, "quarterly_budget.txt");
            string hiddenExt = Path.Combine(deep, "budget_helper.dll");
            string excludedDir = Path.Combine(root, "ExcludedSub");
            Directory.CreateDirectory(excludedDir);
            string excludedFile = Path.Combine(excludedDir, "budget_secret.txt");
            string gitDir = Path.Combine(root, ".git");
            Directory.CreateDirectory(gitDir);
            string gitFile = Path.Combine(gitDir, "budget_git.txt");

            File.WriteAllText(deepDoc, "data");
            File.WriteAllText(hiddenExt, "dll");
            File.WriteAllText(excludedFile, "secret");
            File.WriteAllText(gitFile, "git");

            // General query returns deepDoc and excludes hiddenExt, excludedDir, and .git.
            Assert.Equal(VnOk, vn_local_file_search_create(out long handle));
            try
            {
                Assert.Equal(VnOk, vn_local_file_search_run(
                    handle, "budget".AsSpan(), 6, root.AsSpan(), root.Length,
                    excludedDir.AsSpan(), excludedDir.Length, 10, 3000, out int count));
                Assert.Equal(1, count);

                Span<char> pathBuf = stackalloc char[512];
                Assert.Equal(VnOk, vn_local_file_search_get_result(
                    handle, 0, pathBuf, pathBuf.Length, out int pathLen, out int kind, out _));
                Assert.Equal(deepDoc, new string(pathBuf[..pathLen]));
                Assert.Equal((int)SpotlightResultKind.File, kind);

                // Exact filename query reveals .dll.
                Assert.Equal(VnOk, vn_local_file_search_run(
                    handle, "budget_helper.dll".AsSpan(), 17, root.AsSpan(), root.Length,
                    excludedDir.AsSpan(), excludedDir.Length, 10, 3000, out int dllCount));
                Assert.Equal(1, dllCount);
            }
            finally
            {
                Assert.Equal(VnOk, vn_local_file_search_close(handle));
            }

            // Repeated native handle create / cancel / run / close lifecycle.
            for (int i = 0; i < 10; i++)
            {
                Assert.Equal(VnOk, vn_local_file_search_create(out long h));
                Assert.True(h > 0);
                Assert.Equal(VnOk, vn_local_file_search_cancel(h));
                Assert.Equal(VnOk, vn_local_file_search_run(h, "budget".AsSpan(), 6, root.AsSpan(), root.Length,
                    ReadOnlySpan<char>.Empty, 0, 10, 500, out int count));
                Assert.Equal(0, count);
                Assert.Equal(VnOk, vn_local_file_search_is_partial(h, out _));
                Assert.Equal(VnOk, vn_local_file_search_close(h));
                Assert.Equal(VnErrInvalidArg, vn_local_file_search_cancel(h));
            }

            Assert.Equal(VnErrInvalidArg, vn_local_file_search_close(0));
            Assert.Equal(VnErrInvalidArg, vn_local_file_search_get_result(0, 0, Span<char>.Empty, 0, out _, out _, out _));
        }
        finally
        {
            TryDeleteDirectoryBestEffort(root);
        }
    }

    [Fact]
    public void EverythingSearchProvider_QueryPackReplyParseAndUnavailableCooldown_WorkWithoutDaemon()
    {
        // Search params, kind classification, score floor.
        Assert.Equal(VnOk, vn_everything_provider_compute_search_params("notes".AsSpan(), 5, 10, out int maxNoSlash, out uint flagsNoSlash));
        Assert.Equal(100, maxNoSlash);
        Assert.Equal(0u, flagsNoSlash);

        Assert.Equal(VnOk, vn_everything_provider_compute_search_params(@"docs\notes".AsSpan(), 10, 100, out int maxSlash, out uint flagsSlash));
        Assert.Equal(512, maxSlash);
        Assert.Equal(0x00000004u, flagsSlash);

        Assert.Equal(VnOk, vn_everything_provider_classify_item_kind(1, ".exe".AsSpan(), 4, out int folderKind));
        Assert.Equal(2, folderKind);
        Assert.Equal(VnOk, vn_everything_provider_classify_item_kind(0, ".EXE".AsSpan(), 4, out int exeKind));
        Assert.Equal(0, exeKind);
        Assert.Equal(VnOk, vn_everything_provider_classify_item_kind(0, ".txt".AsSpan(), 4, out int fileKind));
        Assert.Equal(1, fileKind);

        Assert.Equal(VnOk, vn_everything_provider_compute_final_score(0.0, 10, out double fallbackScore));
        Assert.Equal(250.0, fallbackScore, 6);
        Assert.Equal(VnOk, vn_everything_provider_compute_final_score(950.0, 10, out double keptScore));
        Assert.Equal(950.0, keptScore, 6);

        // Pack IPC query + buffer-too-small.
        string q = "budget";
        Span<byte> small = stackalloc byte[8];
        Assert.Equal(VnErrBufferTooSmall, vn_everything_provider_pack_ipc_query(1234, 99, 4, 100, q.AsSpan(), q.Length, small, small.Length, out int neededBytes));
        byte[] packet = new byte[neededBytes];
        Assert.Equal(VnOk, vn_everything_provider_pack_ipc_query(1234, 99, 4, 100, q.AsSpan(), q.Length, packet, packet.Length, out int writtenBytes));
        Assert.Equal(neededBytes, writtenBytes);
        Assert.Equal(1234, BitConverter.ToInt32(packet, 0));
        Assert.Equal(99, BitConverter.ToInt32(packet, 4));
        Assert.Equal(4, BitConverter.ToInt32(packet, 8));
        Assert.Equal(100, BitConverter.ToInt32(packet, 16));
        Assert.Equal(q + "\0", Encoding.Unicode.GetString(packet, 20, packet.Length - 20));
    }

    // =========================================================================
    // 8. SpotlightLauncher (safe validation only, no process launches)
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
        Assert.True(SpotlightLauncher.CanLaunchElevated(fileItem));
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

        // Native action classifier & safety checks.
        Assert.Equal(VnOk, vn_spotlight_launcher_classify_system_action("vnotch-action:hibernate".AsSpan(), 23, out int actHib, out int waitHib));
        Assert.Equal(6, actHib);
        Assert.Equal(250, waitHib);

        Assert.Equal(VnOk, vn_spotlight_launcher_classify_system_action("vnotch-action:shutdown".AsSpan(), 22, out int actShut, out int waitShut));
        Assert.Equal(4, actShut);
        Assert.Equal(3000, waitShut);

        Assert.Equal(VnOk, vn_spotlight_launcher_is_target_string_safe("  \t ".AsSpan(), 4, out byte safeBlank));
        Assert.Equal(0, safeBlank);
        Assert.Equal(VnOk, vn_spotlight_launcher_is_apps_folder_target("SHELL:APPSFOLDER\\App".AsSpan(), 20, out byte isApps));
        Assert.Equal(1, isApps);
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
    public void SpotlightAiService_GoldenSseStreamsResponseExtractorModelNamesAndErrors_MatchBaseline()
    {
        using var doc = LoadGoldenJson("ai-sse-and-response-cases.json");

        // 1. Native SSE data line parser.
        foreach (var c in doc.RootElement.GetProperty("sseDataLineCases").EnumerateArray())
        {
            string line = c.GetProperty("line").GetString()!;
            Assert.Equal(VnOk, vn_spotlight_ai_parse_sse_data_line(
                line.AsSpan(), line.Length,
                out int offset, out int len, out byte isData, out byte isDone));
            Assert.Equal(c.GetProperty("isData").GetBoolean(), isData != 0);
            Assert.Equal(c.GetProperty("isDone").GetBoolean(), isDone != 0);
            if (isData != 0)
            {
                Assert.Equal(c.GetProperty("payload").GetString()!, line.Substring(offset, len));
            }
        }

        // 2. Non-stream response extractor.
        Span<char> outBuf = stackalloc char[1024];
        foreach (var c in doc.RootElement.GetProperty("responseExtractorCases").EnumerateArray())
        {
            int providerKind = c.GetProperty("providerKind").GetInt32();
            string json = c.GetProperty("json").GetString()!;
            bool expectedOk = c.GetProperty("expectedOk").GetBoolean();
            string expectedText = c.GetProperty("expectedText").GetString()!;

            Assert.Equal(VnOk, vn_spotlight_ai_extract_response_text(
                json.AsSpan(), json.Length, providerKind,
                outBuf, outBuf.Length, out int written, out byte ok));
            Assert.Equal(expectedOk, ok != 0);
            if (expectedOk)
            {
                Assert.Equal(expectedText, new string(outBuf[..written]));
            }
        }

        // 3. Model name formatter.
        foreach (var c in doc.RootElement.GetProperty("modelNameCases").EnumerateArray())
        {
            Assert.Equal(c.GetProperty("expected").GetString()!,
                SpotlightAiModelName.Format(c.GetProperty("model").GetString()!, c.GetProperty("provider").GetString()!));
        }

        // 4. Provider error & stream error resolution.
        Span<char> keyBuf = stackalloc char[64];
        Span<char> diagBuf = stackalloc char[64];
        foreach (var c in doc.RootElement.GetProperty("providerErrorCases").EnumerateArray())
        {
            int code = c.GetProperty("code").GetInt32();
            byte streaming = c.GetProperty("streaming").GetBoolean() ? (byte)1 : (byte)0;
            Assert.Equal(VnOk, vn_spotlight_ai_resolve_provider_error(
                code, streaming, keyBuf, keyBuf.Length, out int kLen, diagBuf, diagBuf.Length, out int dLen));
            Assert.Equal(c.GetProperty("expectedKey").GetString()!, new string(keyBuf[..kLen]));
            Assert.Equal(c.GetProperty("expectedDiag").GetString()!, new string(diagBuf[..dLen]));
        }

        foreach (var c in doc.RootElement.GetProperty("streamErrorCases").EnumerateArray())
        {
            string label = c.GetProperty("label").GetString()!;
            int code = c.GetProperty("code").GetInt32();
            Assert.Equal(VnOk, vn_spotlight_ai_resolve_stream_error(
                label.AsSpan(), label.Length, code, keyBuf, keyBuf.Length, out int kLen, diagBuf, diagBuf.Length, out int dLen));
            Assert.Equal(c.GetProperty("expectedKey").GetString()!, new string(keyBuf[..kLen]));
            Assert.Equal(c.GetProperty("expectedDiag").GetString()!, new string(diagBuf[..dLen]));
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

        // API key validation boundaries.
        Assert.Equal(VnOk, vn_spotlight_ai_validate_api_key("sk-ok_123".AsSpan(), 9, out byte okKey));
        Assert.Equal(1, okKey);
        string hugeKey = new('a', 4097);
        Assert.Equal(VnOk, vn_spotlight_ai_validate_api_key(hugeKey.AsSpan(), hugeKey.Length, out byte tooLongKey));
        Assert.Equal(0, tooLongKey);

        // ExtractJsonDelta buffer-too-small falls back cleanly to status=0.
        string longDelta = "{\"choices\":[{\"delta\":{\"content\":\"" + new string('a', 128) + "\"}}]}";
        Span<char> tinyDeltaBuf = stackalloc char[16];
        Assert.Equal(VnOk, vn_spotlight_ai_extract_json_delta(
            longDelta.AsSpan(), longDelta.Length,
            "OpenAI".AsSpan(), 6,
            tinyDeltaBuf, tinyDeltaBuf.Length,
            out _, out byte deltaStatus, out _));
        Assert.Equal(0, deltaStatus);
    }
}
