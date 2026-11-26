using System;
using System.Buffers;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;
using VNotch.ApplicationServices;
using VNotch.Infrastructure.Windows;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.Services.Spotlight.Providers;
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

    private static bool IsVisibleLocalWalkBase(string dir)
    {
        if (string.IsNullOrWhiteSpace(dir) || !Directory.Exists(dir))
        {
            return false;
        }

        string full = Path.GetFullPath(dir).TrimEnd('\\');
        if (full.Length < 3 || (File.GetAttributes(full) & FileAttributes.ReparsePoint) != 0)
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

        foreach (string hiddenRoot in SpotlightFileVisibility.HiddenRoots)
        {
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
            if (SpotlightFileVisibility.HiddenDirectories.Contains(segment))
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

    private static string FakeProtect(string plain) => "ENC:" + plain;

    private static string FakeUnprotect(string stored) =>
        stored.StartsWith("ENC:", StringComparison.Ordinal)
            ? stored[4..]
            : throw new CryptographicException("Invalid fake ciphertext.");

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
        var prunedIncomplete = ChatSession.RequestContext(withIncomplete);
        Assert.Equal(2, prunedIncomplete.Count);
        Assert.Equal(["u1", "a1"], prunedIncomplete.Select(m => m.Content).ToArray());

        // Leading assistant-only messages after truncation are trimmed until first role is "user".
        var messages25 = new List<SpotlightAiMessage>();
        for (int i = 0; i < 25; i++)
        {
            messages25.Add(new SpotlightAiMessage(i % 2 == 0 ? "user" : "assistant", $"m{i}"));
        }
        var ctx21 = ChatSession.RequestContext(messages25);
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
        var ctxChars = ChatSession.RequestContext(bigMessages);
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
    public async Task EncryptedChatRepository_PagingCorruptionRecoveryConcurrencyAndLegacyMigration()
    {
        string root = CreateSubDir("enc-chat-repo");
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

        // 1. Legacy migration + multi-chunk save (70 messages -> 3 chunks: 32, 32, 6).
        var repo1 = new EncryptedChatRepository(root, FakeProtect, FakeUnprotect, () => [legacyChat]);
        var page1 = await repo1.ListAsync(0, 10);
        Assert.Equal(1, page1.TotalCount);
        Assert.Equal(legacyId, page1.Items[0].Id);

        string bigId = Guid.NewGuid().ToString("N");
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

        // 2. Corrupt catalog.enc + corrupt bigId's index.enc -> recovers bigId from .bak!
        await File.WriteAllTextAsync(Path.Combine(root, "catalog.enc"), "CORRUPT");
        await File.WriteAllTextAsync(Path.Combine(root, bigId, "index.enc"), "CORRUPT");

        var repo2 = new EncryptedChatRepository(root, FakeProtect, FakeUnprotect, () => []);
        var page2 = await repo2.ListAsync(0, 10);
        Assert.Equal(2, page2.TotalCount);
        var recoveredIssue = Assert.Single(page2.RecoveryIssues);
        Assert.Equal(bigId, recoveredIssue.ChatId);
        Assert.True(recoveredIssue.RecoveredFromBackup);
        Assert.NotEmpty(Directory.GetFiles(Path.Combine(root, bigId), "index.enc.*.corrupt"));

        // 3. Corrupt BOTH index.enc and index.enc.bak for legacyId -> healthy bigId stays visible, legacyId is flagged.
        await File.WriteAllTextAsync(Path.Combine(root, legacyId, "index.enc"), "BAD");
        await File.WriteAllTextAsync(Path.Combine(root, legacyId, "index.enc.bak"), "BAD");
        File.Delete(Path.Combine(root, "catalog.enc"));

        var repo3 = new EncryptedChatRepository(root, FakeProtect, FakeUnprotect, () => []);
        var page3 = await repo3.ListAsync(0, 10);
        Assert.Equal(1, page3.TotalCount);
        Assert.Equal(bigId, page3.Items[0].Id);
        var unrecovered = Assert.Single(page3.RecoveryIssues);
        Assert.Equal(legacyId, unrecovered.ChatId);
        Assert.False(unrecovered.RecoveredFromBackup);
        await Assert.ThrowsAsync<InvalidDataException>(() => repo3.LoadAsync(legacyId));
        await Assert.ThrowsAsync<InvalidDataException>(() => repo3.SaveChatAsync(legacyChat));

        // 4. Invalid arguments & nonexistent load.
        await Assert.ThrowsAsync<ArgumentException>(() => repo3.LoadAsync("not-a-guid"));
        await Assert.ThrowsAsync<ArgumentOutOfRangeException>(() => repo3.ListAsync(-1, 10));
        await Assert.ThrowsAsync<ArgumentOutOfRangeException>(() => repo3.ListAsync(0, 101));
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
        var store = new SpotlightChatStore(storePath);
        List<SpotlightSavedChat> loadedCorrupt = store.Load();
        Assert.Empty(loadedCorrupt);
        Assert.NotEmpty(Directory.GetFiles(dir, "spotlight-chats.enc.*.corrupt"));

        string id = Guid.NewGuid().ToString("N");
        var chat = new SpotlightSavedChat
        {
            Id = id,
            Provider = "OpenAI",
            Model = "gpt-4o",
            Messages = [new SpotlightAiMessage("user", "hi")]
        };
        Assert.True(await store.SaveAsync([chat]));
        List<SpotlightSavedChat> reloaded = store.Load();
        Assert.Single(reloaded);
        Assert.Equal(id, reloaded[0].Id);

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
    public async Task CalculatorProvider_GoldenValidAndInvalidCases_MatchBaseline()
    {
        using var doc = LoadGoldenJson("calculator-cases.json");
        var prevCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            var provider = new CalculatorProvider();
            Assert.True(provider.IsAvailable);
            Assert.True(provider.IsInstant);

            foreach (var item in doc.RootElement.GetProperty("validCases").EnumerateArray())
            {
                string query = item.GetProperty("query").GetString()!;
                double expectedVal = item.GetProperty("expectedValue").GetDouble();
                string expectedDisplay = item.GetProperty("expectedDisplay").GetString()!;

                Assert.True(CalculatorProvider.TryEvaluate(query, out var searchItem),
                    $"Expected valid evaluation for '{query}'");
                Assert.NotNull(searchItem);
                Assert.Equal(SpotlightResultKind.Calculation, searchItem!.Kind);
                Assert.Equal(CalculatorProvider.ResultScore, searchItem.Score);
                Assert.Equal(expectedDisplay, searchItem.Title);
                Assert.Equal(expectedDisplay, searchItem.Target);

                Assert.Equal(VnOk, vn_calculator_try_evaluate(query.AsSpan(), query.Length, out double val, out byte valid));
                Assert.Equal(1, valid);
                Assert.Equal(expectedVal, val, 10);

                var results = await provider.SearchAsync(query, 5, CancellationToken.None);
                Assert.Single(results);
            }

            foreach (var item in doc.RootElement.GetProperty("invalidCases").EnumerateArray())
            {
                string query = item.GetProperty("query").GetString()!;
                Assert.False(CalculatorProvider.TryEvaluate(query, out _),
                    $"Expected invalid evaluation for '{query}'");
                Assert.Empty(await provider.SearchAsync(query, 5, CancellationToken.None));
            }

            Assert.Empty(await provider.SearchAsync("1+2", 0, CancellationToken.None));
            Assert.False(CalculatorProvider.TryEvaluate(null!, out _));

            // Depth > 64 rejection via direct native call when query length <= 64 (33 nested parens: 69 chars, so 30 nested = 63 chars).
            string deep63 = new string('(', 30) + "1+1" + new string(')', 30);
            Assert.Equal(63, deep63.Length);
            Assert.True(CalculatorProvider.TryEvaluate(deep63, out var deepResult));
            Assert.Equal("2", deepResult!.Title);
        }
        finally
        {
            CultureInfo.CurrentCulture = prevCulture;
        }
    }

    // =========================================================================
    // 3. WindowsSearchProvider (SQL build / sanitize / path normalization)
    // =========================================================================

    [Fact]
    public void WindowsSearchProvider_GoldenSanitizeNormalizeAndSqlBuild_MatchBaseline()
    {
        using var doc = LoadGoldenJson("windows-search-cases.json");

        foreach (var c in doc.RootElement.GetProperty("sanitizeCases").EnumerateArray())
        {
            string input = c.GetProperty("input").GetString()!;
            string expected = c.GetProperty("expected").GetString()!;
            Assert.Equal(expected, WindowsSearchProvider.SanitizeQuery(input));
        }

        Assert.Equal(string.Empty, WindowsSearchProvider.SanitizeQuery(null!));
        // 255 ASCII + surrogate pair clamped to 255 (high surrogate not orphaned).
        string highSurrogateBoundary = new string('a', 255) + "\U0001F600tail";
        string sanitizedClamped = WindowsSearchProvider.SanitizeQuery(highSurrogateBoundary);
        Assert.Equal(255, sanitizedClamped.Length);

        foreach (var c in doc.RootElement.GetProperty("normalizePathCases").EnumerateArray())
        {
            string input = c.GetProperty("input").GetString()!;
            string expected = c.GetProperty("expected").GetString()!;
            Assert.Equal(expected, WindowsSearchProvider.NormalizeResultPath(input));
        }
        Assert.Equal(string.Empty, WindowsSearchProvider.NormalizeResultPath(null!));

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

        // Verify C# BuildQuerySql non-explicit path wraps default exclusion scopes cleanly.
        string builtSql = WindowsSearchProvider.BuildQuerySql("budget", "budget", 20);
        Assert.StartsWith("SELECT TOP 20 System.ItemNameDisplay", builtSql, StringComparison.Ordinal);
        Assert.Contains("System.FileName LIKE '%budget%'", builtSql, StringComparison.Ordinal);
        Assert.EndsWith("ORDER BY System.Search.Rank DESC", builtSql, StringComparison.Ordinal);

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
    // 4. SpotlightRanker & AppSearchIndex
    // =========================================================================

    [Fact]
    public void SpotlightRanker_AndAppSearchIndex_GoldenAnd500AppBoundary_MatchBaseline()
    {
        using var doc = LoadGoldenJson("ranking-and-app-index-cases.json");

        foreach (var c in doc.RootElement.GetProperty("rankerCases").EnumerateArray())
        {
            var item = new SpotlightSearchItem(
                c.GetProperty("id").GetString()!,
                ParseKind(c.GetProperty("kind").GetString()!),
                c.GetProperty("title").GetString()!,
                c.GetProperty("subtitle").GetString()!,
                c.GetProperty("target").GetString()!);
            string query = c.GetProperty("query").GetString()!;
            double expected = c.GetProperty("expectedScore").GetDouble();

            double actual = SpotlightRanker.Score(item, query);
            Assert.Equal(expected, actual, 6);
        }

        Assert.Equal(0.0, SpotlightRanker.Score(
            new SpotlightSearchItem("app:a", SpotlightResultKind.Application, "App", "Application", "C:\\a.exe"), ""));
        Assert.Equal(0.0, SpotlightRanker.Score(
            new SpotlightSearchItem("app:a", SpotlightResultKind.Application, "App", "Application", "C:\\a.exe"), null!));

        // AppSearchIndex golden cases.
        var catalog = new[]
        {
            new SpotlightSearchItem("app:decode", SpotlightResultKind.Application, "DeCode Helper", "Application", "C:\\Tools\\decode.exe"),
            new SpotlightSearchItem("app:codex", SpotlightResultKind.Application, "Codex Studio", "Application", "C:\\Tools\\codex.exe"),
            new SpotlightSearchItem("app:vscode", SpotlightResultKind.Application, "Visual Studio Code", "Application", "C:\\Programs\\Code.exe"),
            new SpotlightSearchItem("app:notepad", SpotlightResultKind.Application, "Notepad", "Application", "C:\\Windows\\System32\\notepad.exe")
        };
        var index = new AppSearchIndex(catalog);
        foreach (var c in doc.RootElement.GetProperty("appIndexCases").EnumerateArray())
        {
            string query = c.GetProperty("query").GetString()!;
            int limit = c.GetProperty("limit").GetInt32();
            string[] expectedIds = c.GetProperty("expectedOrderedIds").EnumerateArray().Select(e => e.GetString()!).ToArray();

            var found = index.Search(query, limit, CancellationToken.None);
            Assert.Equal(expectedIds, found.Select(r => r.Id).ToArray());
        }

        Assert.Empty(index.Search("", 10, CancellationToken.None));
        Assert.Empty(index.Search("code", 0, CancellationToken.None));

        // Huge: 500 apps ranking & top-K heap stability.
        var apps500 = Enumerable.Range(0, 500)
            .Select(i => new SpotlightSearchItem(
                $"app:{i:D3}",
                SpotlightResultKind.Application,
                i == 420 ? "Alpha" : $"AlphaApp {i:D3}",
                "Application",
                $@"C:\Apps\app{i:D3}.exe"))
            .ToArray();
        var bigIndex = new AppSearchIndex(apps500);
        var top10 = bigIndex.Search("alpha", 10, CancellationToken.None);
        Assert.Equal(10, top10.Count);
        Assert.Equal("app:420", top10[0].Id);
        Assert.Equal(1300.0, top10[0].Score, 6);
    }

    // =========================================================================
    // 5. SpotlightFileVisibility & SpotlightSystemCatalog & SpotlightResultPresentation
    // =========================================================================

    [Fact]
    public void SpotlightFileVisibility_AndSystemCatalog_GoldenCases_MatchBaseline()
    {
        using var doc = LoadGoldenJson("visibility-and-catalog-cases.json");

        foreach (var c in doc.RootElement.GetProperty("explicitPathCases").EnumerateArray())
        {
            Assert.Equal(c.GetProperty("expected").GetBoolean(),
                SpotlightFileVisibility.IsExplicitPath(c.GetProperty("query").GetString()!));
        }
        foreach (var c in doc.RootElement.GetProperty("shouldSearchCases").EnumerateArray())
        {
            Assert.Equal(c.GetProperty("expected").GetBoolean(),
                SpotlightFileVisibility.ShouldSearch(c.GetProperty("query").GetString()!));
        }
        foreach (var c in doc.RootElement.GetProperty("fileNameQueryCases").EnumerateArray())
        {
            Assert.Equal(c.GetProperty("expected").GetBoolean(),
                SpotlightFileVisibility.IsFileNameQuery(c.GetProperty("query").GetString()!));
        }
        foreach (var c in doc.RootElement.GetProperty("shouldIncludeCases").EnumerateArray())
        {
            var item = new SpotlightSearchItem(
                "test:" + c.GetProperty("name").GetString(),
                ParseKind(c.GetProperty("kind").GetString()!),
                "title",
                "sub",
                c.GetProperty("target").GetString()!);
            Assert.Equal(c.GetProperty("expected").GetBoolean(),
                SpotlightFileVisibility.ShouldInclude(item, c.GetProperty("query").GetString()!));
        }

        // Hidden root native flag check.
        Assert.Equal(VnOk, vn_spotlight_visibility_should_include(
            @"C:\CustomHidden\doc.txt".AsSpan(), 23,
            "doc".AsSpan(), 3, 0, 1, out byte underHiddenResult));
        Assert.Equal(0, underHiddenResult);

        // Query builders.
        Assert.Equal("report.pdf", SpotlightFileVisibility.BuildEverythingQuery("report.pdf"));
        Assert.Equal("C:\\Docs", SpotlightFileVisibility.BuildEverythingQuery("C:\\Docs"));
        string generalEverything = SpotlightFileVisibility.BuildEverythingQuery("budget");
        Assert.StartsWith("<budget>", generalEverything, StringComparison.Ordinal);
        Assert.Contains("!\"\\.git\\\"", generalEverything, StringComparison.Ordinal);
        Assert.Contains("!*.dll", generalEverything, StringComparison.Ordinal);

        Assert.Equal(string.Empty, SpotlightFileVisibility.BuildWindowsScope("report.pdf"));
        Assert.Equal(string.Empty, SpotlightFileVisibility.BuildWindowsScope("C:\\Docs"));
        Assert.Contains("AND NOT SCOPE='file:", SpotlightFileVisibility.BuildWindowsScope("budget"), StringComparison.Ordinal);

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
        string prefsPath = Path.Combine(dir, "spotlight.preferences.json");
        string exeDir = CreateSubDir("fake-apps");
        var prefs = new SpotlightPreferences(prefsPath);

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

        // Empty query returns pinned items; alias query boosts non-pinned item too.
        var pinnedResults = prefs.Search("");
        Assert.Equal(SpotlightPreferences.MaxPinnedApps, pinnedResults.Count);
        var aliasResults = prefs.Search("custom10");
        Assert.Contains(aliasResults, r => r.Target == extraExe && r.Score >= 2000.0);

        // Excluded folders atomic update & deduplication & removal.
        string exclA = Path.Combine(dir, "ExclA");
        string exclB = Path.Combine(dir, "ExclB");
        prefs.SetExcludedFolders([exclA + Path.DirectorySeparatorChar, exclA.ToLowerInvariant(), exclB]);
        Assert.Equal(2, prefs.GetExcludedFolders().Length);
        Assert.True(prefs.IsExcluded(Path.Combine(exclA, "nested", "x.txt")));
        Assert.False(prefs.IsExcluded(Path.Combine(dir, "ExclA2", "x.txt")));

        Assert.Throws<ArgumentException>(() => prefs.SetExcludedFolders(["relative\\path"]));
        Assert.Equal(2, prefs.GetExcludedFolders().Length); // unchanged on validation failure

        Assert.True(prefs.RemoveExcludedFolder(exclB));
        Assert.False(prefs.RemoveExcludedFolder(exclB));

        await prefs.FlushAsync();
        Assert.True(File.Exists(prefsPath));

        // Reload from disk preserves state.
        var reloaded = new SpotlightPreferences(prefsPath);
        Assert.True(reloaded.IsPinned(app0Exe));
        Assert.Single(reloaded.GetExcludedFolders());
    }

    [Fact]
    public async Task SpotlightUsageStore_RecencyBoostQueryReassignmentTrimAndConcurrency_WorkDeterministically()
    {
        string dir = CreateSubDir("usage-store");
        string usagePath = Path.Combine(dir, "usage.json");
        DateTime now = new(2026, 6, 1, 12, 0, 0, DateTimeKind.Utc);

        string docDir = CreateSubDir("usage-docs");
        string file1 = Path.Combine(docDir, "report.txt");
        string file2 = Path.Combine(docDir, "notes.txt");
        File.WriteAllText(file1, "1");
        File.WriteAllText(file2, "2");

        await using var store = new SpotlightUsageStore(usagePath, () => now);
        var item1 = new SpotlightSearchItem($"file:{file1}", SpotlightResultKind.File, "report.txt", docDir, file1);
        var item2 = new SpotlightSearchItem($"file:{file2}", SpotlightResultKind.File, "notes.txt", docDir, file2);

        // Calculation and SystemAction are never recorded.
        store.RecordLaunch(new SpotlightSearchItem("calc:1+1", SpotlightResultKind.Calculation, "2", "1+1 =", "2"), "1+1");
        Assert.Equal(0.0, store.GetBoostNormalized("calc:1+1", "1+1"));

        store.RecordLaunch(item1, "rep");
        double boostSameDay = store.GetBoostNormalized(item1.Id, "rep");
        // count=1 -> 22*log2(2)=22, age<1d -> +35, remembered -> +350 => 407
        Assert.Equal(407.0, boostSameDay, 6);

        // Advance clock by 40 days: recency drops to 0.
        now = now.AddDays(40);
        double boostOld = store.GetBoostNormalized(item1.Id, "rep");
        Assert.Equal(372.0, boostOld, 6);

        // Remembered query ownership transfers to item2 when launched for the same query.
        store.RecordLaunch(item2, "rep");
        var remembered = store.GetRememberedItems("rep");
        var single = Assert.Single(remembered);
        Assert.Equal(item2.Id, single.Id);

        // Enabled = false disables recording and lookup.
        store.Enabled = false;
        store.RecordLaunch(item1, "disabled");
        Assert.Empty(store.GetRememberedItems("rep"));
        store.Enabled = true;

        // TrimEntries caps at 100 entries.
        for (int i = 0; i < 105; i++)
        {
            now = now.AddMinutes(1);
            string p = Path.Combine(docDir, $"f{i:D3}.txt");
            File.WriteAllText(p, "");
            store.RecordLaunch(new SpotlightSearchItem($"file:{p}", SpotlightResultKind.File, $"f{i:D3}.txt", docDir, p), $"q{i}");
        }
        await store.WaitForPendingSavesAsync();
        using var jsonDoc = JsonDocument.Parse(await File.ReadAllTextAsync(usagePath));
        Assert.Equal(100, jsonDoc.RootElement.EnumerateObject().Count());

        // Concurrent reads + writes.
        Parallel.For(0, 16, i =>
        {
            store.RecordLaunch(item2, $"par{i % 4}");
            _ = store.GetBoostNormalized(item2.Id, "par0");
        });
        await store.WaitForPendingSavesAsync();

        store.ClearHistory();
        Assert.False(File.Exists(usagePath));
        Assert.Equal(0.0, store.GetBoostNormalized(item2.Id, "par0"));
    }

    // =========================================================================
    // 7. SystemCommandProvider, AppSearchProvider, SystemFileSearchProvider, LocalFileSearchProvider, EverythingSearchProvider
    // =========================================================================

    [Fact]
    public async Task SystemCommandProvider_FindsSettingsAndActions_HandlesEmptyAndCancellation()
    {
        var provider = new SystemCommandProvider();
        Assert.True(provider.IsAvailable);
        Assert.True(provider.IsInstant);

        var display = await provider.SearchAsync("display", 5, CancellationToken.None);
        Assert.Contains(display, r => r.Target == "ms-settings:display" && r.Kind == SpotlightResultKind.Settings);

        var lockResults = await provider.SearchAsync("lock", 5, CancellationToken.None);
        Assert.Contains(lockResults, r => r.Target == "vnotch-action:lock" && r.Kind == SpotlightResultKind.SystemAction);

        Assert.Empty(await provider.SearchAsync("", 5, CancellationToken.None));
        Assert.Empty(await provider.SearchAsync("display", 0, CancellationToken.None));

        using var cts = new CancellationTokenSource();
        cts.Cancel();
        await Assert.ThrowsAsync<OperationCanceledException>(() => provider.SearchAsync("display", 5, cts.Token));
    }

    [Fact]
    public async Task AppSearchProvider_ScanStartMenuClassifyTargetAndTtlRefresh_WorkWithoutShellCom()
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

        // AppSearchProvider TTL 30-minute refresh with controllable clock & custom index builder.
        int buildCalls = 0;
        DateTime now = new(2026, 5, 1, 10, 0, 0, DateTimeKind.Utc);
        var provider = new AppSearchProvider(
            () =>
            {
                int generation = Interlocked.Increment(ref buildCalls);
                return [new SpotlightSearchItem($"app:gen{generation}", SpotlightResultKind.Application, $"GenApp{generation}", "Application", $@"C:\Apps\gen{generation}.exe")];
            },
            () => now);

        var r1 = await provider.SearchAsync("genapp", 5, CancellationToken.None);
        Assert.Single(r1);
        Assert.Equal("app:gen1", r1[0].Id);

        now = now.AddMinutes(10);
        var r2 = await provider.SearchAsync("genapp", 5, CancellationToken.None);
        Assert.Equal("app:gen1", r2[0].Id);
        Assert.Equal(1, buildCalls);

        now = now.AddMinutes(21); // >= 30m triggers refresh
        var r3 = await provider.SearchAsync("genapp", 5, CancellationToken.None);
        Assert.Equal("app:gen2", r3[0].Id);
        Assert.Equal(2, buildCalls);

        Assert.Empty(await provider.SearchAsync("", 5, CancellationToken.None));
    }

    [Fact]
    public async Task SystemFileSearchProvider_DeduplicatesRootsAndScoresLaunchables()
    {
        string primary = CreateSubDir("sys-primary");
        string secondary = CreateSubDir("sys-secondary");

        string primaryCmd = Path.Combine(primary, "toolone.exe");
        string secondaryDup = Path.Combine(secondary, "toolone.exe");
        string secondaryOnly = Path.Combine(secondary, "nettool.cmd");
        string nonLaunchable = Path.Combine(primary, "readme.txt");

        File.WriteAllText(primaryCmd, "");
        File.WriteAllText(secondaryDup, "");
        File.WriteAllText(secondaryOnly, "");
        File.WriteAllText(nonLaunchable, "");

        var provider = new SystemFileSearchProvider([primary, secondary, Path.Combine(_tempRoot, "missing-dir")]);
        await provider.WarmupAsync();

        var exact = await provider.SearchAsync("toolone", 10, CancellationToken.None);
        var hit = Assert.Single(exact);
        Assert.Equal(primaryCmd, hit.Target); // primary root wins over secondary
        Assert.Equal(1200.0, hit.Score, 6);

        var prefix = await provider.SearchAsync("net", 10, CancellationToken.None);
        Assert.Single(prefix);
        Assert.Equal(140.0, prefix[0].Score, 6);

        var contains = await provider.SearchAsync("tto", 10, CancellationToken.None);
        Assert.Single(contains);
        Assert.Equal(80.0, contains[0].Score, 6);

        Assert.Empty(await provider.SearchAsync("readme", 10, CancellationToken.None));
        Assert.Empty(await provider.SearchAsync("t", 10, CancellationToken.None));
        Assert.Empty(await provider.SearchAsync("toolone", 0, CancellationToken.None));
    }

    [Fact]
    public async Task LocalFileSearchProvider_DeepWalkExclusionsConcurrencyAndNativeHandleLifecycle()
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

            var provider = new LocalFileSearchProvider([root], budgetMilliseconds: 3000);
            provider.ConfigureExclusions(
                p => p.StartsWith(excludedDir, StringComparison.OrdinalIgnoreCase),
                () => [excludedDir]);

            var batch = await provider.SearchBatchAsync("budget", 10, CancellationToken.None);
            Assert.Equal(SearchCompleteness.Complete, batch.Completeness);
            var match = Assert.Single(batch.Results);
            Assert.Equal(deepDoc, match.Target);
            Assert.Equal(SpotlightResultKind.File, match.Kind);

            // Exact filename query reveals .dll.
            var exactDll = await provider.SearchAsync("budget_helper.dll", 10, CancellationToken.None);
            Assert.Contains(exactDll, r => r.Target == hiddenExt);

            // Explicit path query.
            var explicitBatch = await provider.SearchBatchAsync(deepDoc, 10, CancellationToken.None);
            Assert.Contains(explicitBatch.Results, r => r.Target == deepDoc);

            // Short query or limit <= 0 returns empty.
            Assert.Empty(await provider.SearchAsync("b", 10, CancellationToken.None));
            Assert.Empty(await provider.SearchAsync("budget", 0, CancellationToken.None));

            // Concurrent searches on the same LocalFileSearchProvider (serialized safely via _searchGate).
            var concurrentTasks = Enumerable.Range(0, 6)
                .Select(_ => provider.SearchBatchAsync("budget", 5, CancellationToken.None))
                .ToArray();
            var allBatches = await Task.WhenAll(concurrentTasks);
            Assert.All(allBatches, b => Assert.Contains(b.Results, r => r.Target == deepDoc));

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
    public async Task EverythingSearchProvider_QueryPackReplyParseAndUnavailableCooldown_WorkWithoutDaemon()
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

        // Synthetic EVERYTHING_IPC_LIST2 binary reply buffer -> ParseReply.
        byte[] replyBytes = BuildSyntheticEverythingReply(
            ("report.pdf", @"C:\Docs", IsFolder: false),
            ("Projects", @"C:\", IsFolder: true));
        unsafe
        {
            fixed (byte* ptr = replyBytes)
            {
                var rows = EverythingSearchProvider.ParseReply((IntPtr)ptr, replyBytes.Length);
                Assert.Equal(2, rows.Count);
                Assert.Equal(("report.pdf", @"C:\Docs", false), rows[0]);
                Assert.Equal(("Projects", @"C:\", true), rows[1]);

                Assert.Empty(EverythingSearchProvider.ParseReply(IntPtr.Zero, 0));
                Assert.Empty(EverythingSearchProvider.ParseReply((IntPtr)ptr, 12)); // truncated header
            }
        }

        // Unavailable daemon + 15s cooldown without touching live Everything window.
        DateTime now = new(2026, 3, 1, 0, 0, 0, DateTimeKind.Utc);
        using var provider = new EverythingSearchProvider(() => IntPtr.Zero, () => now);
        Assert.False(provider.IsAvailable);
        Assert.Empty(await provider.SearchAsync("budget", 10, CancellationToken.None));
    }

    private static byte[] BuildSyntheticEverythingReply(params (string Name, string Parent, bool IsFolder)[] items)
    {
        const int headerBytes = 28;
        const int itemBytes = 12;
        int tableBytes = headerBytes + items.Length * itemBytes;

        using var ms = new MemoryStream();
        ms.Write(new byte[tableBytes]);

        var offsets = new (int Flags, int NameOffset, int PathOffset)[items.Length];
        for (int i = 0; i < items.Length; i++)
        {
            int nameOffset = (int)ms.Position;
            byte[] nameBytes = Encoding.Unicode.GetBytes(items[i].Name + "\0");
            ms.Write(nameBytes);

            int pathOffset = (int)ms.Position;
            byte[] pathBytes = Encoding.Unicode.GetBytes(items[i].Parent + "\0");
            ms.Write(pathBytes);

            offsets[i] = (items[i].IsFolder ? 1 : 0, nameOffset, pathOffset);
        }

        byte[] buffer = ms.ToArray();
        BitConverter.GetBytes(items.Length).CopyTo(buffer, 20); // numitems at offset 20
        for (int i = 0; i < items.Length; i++)
        {
            int itemPos = headerBytes + i * itemBytes;
            BitConverter.GetBytes(offsets[i].Flags).CopyTo(buffer, itemPos);
            BitConverter.GetBytes(offsets[i].NameOffset).CopyTo(buffer, itemPos + 4);
            BitConverter.GetBytes(offsets[i].PathOffset).CopyTo(buffer, itemPos + 8);
        }
        return buffer;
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
    // 9. SpotlightSearchService & SpotlightViewModel
    // =========================================================================

    private sealed class StubProvider : ISpotlightProvider
    {
        private readonly Func<string, int, CancellationToken, Task<SearchBatch>> _search;

        public StubProvider(
            bool isAvailable,
            bool isInstant,
            FileSearchRole role,
            Func<string, int, CancellationToken, Task<SearchBatch>> search)
        {
            IsAvailable = isAvailable;
            IsInstant = isInstant;
            FileRole = role;
            _search = search;
        }

        public bool IsAvailable { get; }
        public bool IsInstant { get; }
        public FileSearchRole FileRole { get; }

        public Task<SearchBatch> SearchBatchAsync(string query, int limit, CancellationToken cancellationToken) =>
            _search(query, limit, cancellationToken);

        public Task<IReadOnlyList<SpotlightSearchItem>> SearchAsync(string query, int limit, CancellationToken cancellationToken) =>
            Task.FromResult<IReadOnlyList<SpotlightSearchItem>>([]);
    }

    [Fact]
    public async Task SpotlightSearchService_MergeFallbackPolicyAndUpdates_WorkDeterministically()
    {
        // Merge deduplicates by Target keeping higher Score, and sorts deterministically.
        var dupLow = new SpotlightSearchItem("a:low", SpotlightResultKind.File, "Alpha", "sub", @"C:\x\alpha.txt") { Score = 500 };
        var dupHigh = new SpotlightSearchItem("a:high", SpotlightResultKind.File, "Alpha", "sub", @"C:\X\ALPHA.TXT") { Score = 900 };
        var beta = new SpotlightSearchItem("b:1", SpotlightResultKind.File, "Beta", "sub", @"C:\x\beta.txt") { Score = 700 };
        var merged = SpotlightSearchService.Merge([[dupLow, beta], [dupHigh]], limit: 10);
        Assert.Equal(2, merged.Count);
        Assert.Equal("a:high", merged[0].Id);
        Assert.Equal("b:1", merged[1].Id);
        Assert.Empty(SpotlightSearchService.Merge([[beta]], limit: 0));

        // AuthoritativeIndex Complete skips Fallback provider.
        bool fallbackInvoked = false;
        var authComplete = new StubProvider(true, false, FileSearchRole.AuthoritativeIndex,
            (_, _, _) => Task.FromResult(new SearchBatch([dupHigh], SearchCompleteness.Complete)));
        var fallback = new StubProvider(true, false, FileSearchRole.Fallback,
            (_, _, _) => { fallbackInvoked = true; return Task.FromResult(new SearchBatch([beta], SearchCompleteness.Complete)); });

        var svc1 = new SpotlightSearchService([authComplete, fallback]);
        var res1 = await svc1.SearchAsync("alpha", 10, CancellationToken.None);
        Assert.False(fallbackInvoked);
        Assert.Single(res1);

        // AuthoritativeIndex Unavailable triggers Fallback provider.
        var authUnavailable = new StubProvider(false, false, FileSearchRole.AuthoritativeIndex,
            (_, _, _) => Task.FromResult(new SearchBatch([], SearchCompleteness.Unavailable)));
        var svc2 = new SpotlightSearchService([authUnavailable, fallback]);
        var res2 = await svc2.SearchAsync("beta", 10, CancellationToken.None);
        Assert.True(fallbackInvoked);
        Assert.Single(res2);
        Assert.Equal("b:1", res2[0].Id);

        // Empty query returns empty immediately.
        Assert.Empty(await svc2.SearchAsync("   ", 10, CancellationToken.None));
    }

    [Fact]
    public async Task SpotlightViewModel_ApplyDiffAndSelectionRetention_WorkDeterministically()
    {
        string usageDir = CreateSubDir("vm-usage");
        await using var usage = new SpotlightUsageStore(Path.Combine(usageDir, "usage.json"), () => DateTime.UtcNow);

        var tcsSlow = new TaskCompletionSource<SearchBatch>(TaskCreationOptions.RunContinuationsAsynchronously);
        var itemA = new SpotlightSearchItem("id:a", SpotlightResultKind.Application, "Alpha", "Application", @"C:\A.exe") { Score = 900 };
        var itemB = new SpotlightSearchItem("id:b", SpotlightResultKind.Application, "Beta", "Application", @"C:\B.exe") { Score = 800 };
        var itemC = new SpotlightSearchItem("id:c", SpotlightResultKind.Application, "Gamma", "Application", @"C:\C.exe") { Score = 700 };

        var instantProvider = new StubProvider(true, true, FileSearchRole.None,
            (_, _, _) => Task.FromResult(new SearchBatch([itemA, itemB, itemC], SearchCompleteness.Complete)));
        var slowProvider = new StubProvider(true, false, FileSearchRole.Fallback,
            (_, _, _) => tcsSlow.Task);

        var search = new SpotlightSearchService([instantProvider, slowProvider], usage);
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

        // Initial default selection is index 0 (Alpha).
        Assert.Equal(3, vm.Results.Count);
        Assert.Equal("id:a", vm.SelectedResult?.Id);

        // Simulate explicit user selection of Beta; visually equal Beta with higher score arrives from slow provider.
        // Note: SpotlightSearchService.ApplyUsageBoost clones provider items via record `with` when usage != null,
        // so the published instance in vm.Results[1] is distinct from `itemB`, and ApplyDiff reuses that published instance.
        var selectedBeta = vm.Results[1];
        vm.SelectedResult = selectedBeta;
        var itemBReordered = new SpotlightSearchItem("id:b", SpotlightResultKind.Application, "Beta", "Application", @"C:\B.exe") { Score = 1200 };
        var itemD = new SpotlightSearchItem("id:d", SpotlightResultKind.File, "Delta", "File", @"C:\D.txt") { Score = 1100 };
        tcsSlow.SetResult(new SearchBatch([itemBReordered, itemD], SearchCompleteness.Complete));

        await searchTask.WaitAsync(TimeSpan.FromSeconds(5));
        // User selection "id:b" must be retained across ApplyDiff, and visually-equal container reused.
        Assert.Equal("id:b", vm.SelectedResult?.Id);
        Assert.Same(selectedBeta, vm.SelectedResult);
        Assert.Equal(["id:b", "id:d", "id:a", "id:c"], vm.Results.Select(r => r.Id).ToArray());

        // RemoveResult shifts selection to next item in place.
        vm.RemoveResult(selectedBeta);
        Assert.Equal("id:d", vm.SelectedResult?.Id);

        vm.Reset();
        Assert.Empty(vm.Results);
        Assert.Null(vm.SelectedResult);
        Assert.Equal(string.Empty, vm.Query);
    }

    // =========================================================================
    // 10. SpotlightAiService, SpotlightAiResponseParser, SpotlightAiModelName, AiUsageSnapshot
    // =========================================================================

    private sealed class StubHttpMessageHandler(Func<HttpRequestMessage, CancellationToken, Task<HttpResponseMessage>> handler) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            handler(request, cancellationToken);
    }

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
    public async Task SpotlightAiService_GoldenSseStreamsResponseExtractorModelNamesAndErrors_MatchBaseline()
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

        // 2. Full SSE streams for OpenAI, DeepSeek, Claude, Gemini via fake HttpMessageHandler.
        foreach (var c in doc.RootElement.GetProperty("sseStreams").EnumerateArray())
        {
            string provider = c.GetProperty("provider").GetString()!;
            string model = c.GetProperty("model").GetString()!;
            string rawSse = c.GetProperty("rawSse").GetString()!;
            string[] expectedDeltas = c.GetProperty("expectedDeltas").EnumerateArray().Select(e => e.GetString()!).ToArray();
            long expectedTokens = c.GetProperty("expectedTokens").GetInt64();

            var settings = CreateAiSettings(provider, "sk-valid-key", model);
            using var client = new HttpClient(new StubHttpMessageHandler((_, _) =>
            {
                var resp = new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent(rawSse, Encoding.UTF8, "text/event-stream")
                };
                return Task.FromResult(resp);
            }));

            var ai = new SpotlightAiService(client);
            var deltas = new List<string>();
            AiUsageSnapshot? lastUsage = null;
            await foreach (var delta in ai.StreamAsync(
                settings,
                [new SpotlightAiMessage("user", "hello")],
                CancellationToken.None,
                onUsage: u => lastUsage = u))
            {
                deltas.Add(delta);
            }

            Assert.Equal(expectedDeltas, deltas);
            Assert.NotNull(lastUsage);
            Assert.Equal(expectedTokens, lastUsage!.Tokens);
        }

        // 3. Non-stream response extractor (SpotlightAiResponseParser.cpp).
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

        // 4. Model name formatter.
        foreach (var c in doc.RootElement.GetProperty("modelNameCases").EnumerateArray())
        {
            Assert.Equal(c.GetProperty("expected").GetString()!,
                SpotlightAiModelName.Format(c.GetProperty("model").GetString()!, c.GetProperty("provider").GetString()!));
        }

        // 5. Provider error & stream error resolution.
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
        // Privacy blocked.
        var blockedSettings = new NotchSettings { EnableLocalOnlyMode = true, AllowOnlineAi = true };
        var privacyEx = Assert.Throws<SpotlightAiException>(() => SpotlightAiService.EnsurePrivacy(blockedSettings));
        Assert.Equal("spotlight.ai.privacyBlocked", privacyEx.Message);

        // Missing config / invalid key.
        var unconfigured = new NotchSettings { EnableLocalOnlyMode = false, AllowOnlineAi = true, SpotlightAiProvider = "OpenAI" };
        Assert.False(SpotlightAiService.IsConfigured(unconfigured));
        Assert.Equal("spotlight.ai.configure", Assert.Throws<SpotlightAiException>(() =>
            SpotlightAiService.CreateRequest(unconfigured, [new SpotlightAiMessage("user", "hi")])).Message);

        var badKeySettings = CreateAiSettings("OpenAI", "bad key with spaces\r\n", "gpt-4o");
        Assert.Equal("spotlight.ai.authError", Assert.Throws<SpotlightAiException>(() =>
            SpotlightAiService.CreateRequest(badKeySettings, [new SpotlightAiMessage("user", "hi")])).Message);

        // API key validation boundaries.
        Assert.Equal(VnOk, vn_spotlight_ai_validate_api_key("sk-ok_123".AsSpan(), 9, out byte okKey));
        Assert.Equal(1, okKey);
        string hugeKey = new('a', 4097);
        Assert.Equal(VnOk, vn_spotlight_ai_validate_api_key(hugeKey.AsSpan(), hugeKey.Length, out byte tooLongKey));
        Assert.Equal(0, tooLongKey);

        // CreateRequest headers & URLs for all 4 providers.
        using (var reqOpenAi = SpotlightAiService.CreateRequest(CreateAiSettings("OpenAI", "sk-1", "gpt-4o"), [new SpotlightAiMessage("user", "hi")], streaming: true))
        {
            Assert.Equal("https://api.openai.com/v1/chat/completions", reqOpenAi.RequestUri!.ToString());
            Assert.Equal("Bearer", reqOpenAi.Headers.Authorization?.Scheme);
        }
        using (var reqClaude = SpotlightAiService.CreateRequest(CreateAiSettings("Claude", "sk-ant", "claude-3-5-sonnet"), [new SpotlightAiMessage("user", "hi")], streaming: true))
        {
            Assert.Equal("https://api.anthropic.com/v1/messages", reqClaude.RequestUri!.ToString());
            Assert.True(reqClaude.Headers.Contains("x-api-key"));
            Assert.Equal("2023-06-01", reqClaude.Headers.GetValues("anthropic-version").Single());
        }
        using (var reqGemini = SpotlightAiService.CreateRequest(CreateAiSettings("Gemini", "AIza123", "gemini-2.5-flash"), [new SpotlightAiMessage("user", "hi")], streaming: true))
        {
            Assert.Contains("streamGenerateContent?alt=sse", reqGemini.RequestUri!.ToString(), StringComparison.Ordinal);
            Assert.True(reqGemini.Headers.Contains("x-goog-api-key"));
        }
        using (var reqDeepSeek = SpotlightAiService.CreateRequest(CreateAiSettings("DeepSeek", "sk-ds", "deepseek-chat"), [new SpotlightAiMessage("user", "hi")], streaming: false))
        {
            Assert.Equal("https://api.deepseek.com/chat/completions", reqDeepSeek.RequestUri!.ToString());
        }

        // SendAsync + GetBalanceAsync + stream error handling via fake HttpMessageHandler.
        using var sendClient = new HttpClient(new StubHttpMessageHandler((req, _) =>
        {
            if (req.RequestUri!.AbsolutePath.EndsWith("/user/balance", StringComparison.Ordinal))
            {
                return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new StringContent("{\"balance_infos\":[{\"currency\":\"USD\",\"total_balance\":\"12.50\"},{\"currency\":\"CNY\",\"total_balance\":\"100.00\"}]}", Encoding.UTF8, "application/json")
                });
            }
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent("{\"choices\":[{\"message\":{\"content\":\"Non-stream reply\"}}]}", Encoding.UTF8, "application/json")
            });
        }));

        var prevCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            var aiSvc = new SpotlightAiService(sendClient);
            Assert.Equal("Non-stream reply", await aiSvc.SendAsync(CreateAiSettings("OpenAI"), [new SpotlightAiMessage("user", "hi")], CancellationToken.None));
            Assert.Equal("12.50 USD / 100.00 CNY", await aiSvc.GetBalanceAsync(CreateAiSettings("DeepSeek"), CancellationToken.None));
        }
        finally
        {
            CultureInfo.CurrentCulture = prevCulture;
        }

        // Stream error object inside SSE throws mapped SpotlightAiException.
        using var errClient = new HttpClient(new StubHttpMessageHandler((_, _) =>
            Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent("data: {\"error\":{\"type\":\"rate_limit_error\"}}\n\n", Encoding.UTF8, "text/event-stream")
            })));
        var errAi = new SpotlightAiService(errClient);
        var streamEx = await Assert.ThrowsAsync<SpotlightAiException>(async () =>
        {
            await foreach (var _ in errAi.StreamAsync(CreateAiSettings("OpenAI"), [new SpotlightAiMessage("user", "hi")], CancellationToken.None))
            {
            }
        });
        Assert.Equal("spotlight.ai.rateError", streamEx.Message);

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
