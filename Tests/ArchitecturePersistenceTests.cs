using System.IO;
using System.Text.Json;
using VNotch.ApplicationServices;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

public sealed class ArchitecturePersistenceTests : IDisposable
{
    private readonly string _root = Path.Combine(Path.GetTempPath(), "vnotch-architecture-" + Guid.NewGuid().ToString("N"));

    private SpotlightChatStore Store(IReadOnlyList<SpotlightSavedChat>? legacyChats = null)
    {
        Directory.CreateDirectory(_root);
        string legacyPath = Path.Combine(_root, "chats.enc");
        if (legacyChats != null && !File.Exists(legacyPath))
        {
            File.WriteAllText(legacyPath, DataProtection.Protect(JsonSerializer.Serialize(legacyChats)));
        }

        return new SpotlightChatStore(legacyPath);
    }

    private string StoreDir => Path.Combine(_root, "chats.enc.store");

    private static SpotlightSavedChat Chat(int count = 80) => new()
    {
        Provider = "test",
        Model = "model",
        Draft = "private draft",
        Messages = Enumerable.Range(0, count).Select(i => new SpotlightAiMessage(i % 2 == 0 ? "user" : "assistant", $"private message {i}")).ToList()
    };

    [Fact]
    public async Task MigrationPagesAndTailWritesPreserveEarlierMessagesAndOtherChats()
    {
        var original = Chat();
        var other = Chat(4);
        using var repository = Store([original, other]);
        var summaries = await repository.ListAsync(0, 1);
        Assert.Single(summaries.Items);
        Assert.Equal(2, summaries.TotalCount);
        string otherIndex = Path.Combine(StoreDir, other.Id, "index.enc");
        byte[] otherBytes = File.ReadAllBytes(otherIndex);
        var tail = (await repository.LoadAsync(original.Id))!;
        Assert.Equal(48, tail.MessageOffset);
        Assert.Equal(32, tail.Messages.Count);
        tail.Messages.Add(new("user", "new turn"));
        await repository.SaveChatAsync(tail);
        Assert.Equal(otherBytes, File.ReadAllBytes(otherIndex));
        using var reopened = Store();
        var full = (await reopened.LoadAsync(original.Id, count: 100))!;
        Assert.Equal(original.Messages.Concat([new SpotlightAiMessage("user", "new turn")]), full.Messages);
        Assert.Equal(81, full.TotalMessages);
        Assert.All(Directory.EnumerateFiles(StoreDir, "*.enc", SearchOption.AllDirectories), file =>
            Assert.DoesNotContain("private", File.ReadAllText(file)));
        await reopened.DeleteAsync(other.Id);
        using var verify = Store();
        Assert.Null(await verify.LoadAsync(other.Id));
    }

    [Fact]
    public async Task GeminiPartsAndIncompleteFlagsRoundTripAfterReopen()
    {
        var chat = Chat(0);
        chat.Provider = "Gemini";
        chat.Messages =
        [
            new("user", "question"),
            new("assistant", "partial") { IsIncomplete = true, GeminiParts =
                JsonSerializer.Deserialize<JsonElement[]>("""[{"text":"回答","thoughtSignature":"sig"},{"nested":[1,true]}]""") },
            new("assistant", "continued") { GeminiParts = [] },
        ];
        using (var writer = Store())
        {
            await writer.SaveChatAsync(chat);
            await writer.FlushAsync();
        }

        using var reader = Store();
        var loaded = (await reader.LoadAsync(chat.Id))!;
        Assert.Equal(3, loaded.TotalMessages);
        Assert.Equal(chat.Messages[0], loaded.Messages[0]);
        Assert.True(loaded.Messages[1].IsIncomplete);
        Assert.Equal("回答", loaded.Messages[1].GeminiParts![0].GetProperty("text").GetString());
        Assert.Equal("sig", loaded.Messages[1].GeminiParts![0].GetProperty("thoughtSignature").GetString());
        Assert.True(loaded.Messages[1].GeminiParts![1].GetProperty("nested")[1].GetBoolean());
        Assert.Empty(loaded.Messages[2].GeminiParts!);
        Assert.False(loaded.Messages[2].IsIncomplete);
    }

    [Fact]
    public async Task LegacyHistoryWithoutGeminiFieldsLoadsAsCompleteText()
    {
        string id = Guid.NewGuid().ToString("N");
        string json = $$"""[{"Id":"{{id}}","Messages":[{"Role":"user","Content":"older turn"}]}]""";
        Directory.CreateDirectory(_root);
        File.WriteAllText(Path.Combine(_root, "chats.enc"), DataProtection.Protect(json));
        using var reader = Store();
        var loaded = (await reader.LoadAsync(id))!;
        Assert.Equal(new SpotlightAiMessage("user", "older turn"), Assert.Single(loaded.Messages));
    }

    [Fact]
    public async Task ChatSavesFinishWhileUiEventDispatchIsBlocked()
    {
        using var channel = new SpotlightSessionChannel();
        using var repository = new SpotlightChatStore(channel, Path.Combine(_root, "chats.enc"));
        using var release = new ManualResetEventSlim();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var blockedDispatch = Task.Run(() => channel.SubmitSerialized(() =>
        {
            entered.SetResult();
            return release.Wait(TimeSpan.FromSeconds(30));
        }));
        var chat = Chat(1);
        try
        {
            await entered.Task.WaitAsync(TimeSpan.FromSeconds(10));
            await repository.SaveChatAsync(chat).WaitAsync(TimeSpan.FromSeconds(10));
            chat.Draft = "second draft";
            await repository.SaveChatAsync(chat).WaitAsync(TimeSpan.FromSeconds(10));
            Assert.Equal("second draft", (await repository.LoadAsync(chat.Id))!.Draft);
        }
        finally
        {
            release.Set();
            await blockedDispatch;
        }
    }

    [Fact]
    public async Task SaveAndDeleteReleaseConversationIdsBeforeStoreDisposal()
    {
        using var repository = Store();
        var ids = new List<WeakReference>();
        for (int i = 0; i < 12; i++)
        {
            ids.Add(await SaveAndDeleteChat(repository));
        }

        await Task.Yield();
        Assert.True(SpinWait.SpinUntil(() =>
        {
            GC.Collect();
            return ids.All(id => !id.IsAlive);
        }, TimeSpan.FromSeconds(2)));
        GC.KeepAlive(repository);
    }

    private static async Task<WeakReference> SaveAndDeleteChat(SpotlightChatStore repository)
    {
        var chat = Chat(1);
        var id = new WeakReference(chat.Id);
        await repository.SaveChatAsync(chat);
        await repository.DeleteAsync(chat.Id);
        return id;
    }

    [Fact]
    public async Task IdleRepositoryReleasesLastLoadedConversation()
    {
        var original = Chat(4);
        using var repository = Store();
        await repository.SaveChatAsync(original);
        var weak = await Task.Run(() => LoadWeak(repository, original.Id));
        Assert.True(SpinWait.SpinUntil(() => { GC.Collect(); return !weak.IsAlive; }, TimeSpan.FromSeconds(2)));
        GC.KeepAlive(repository);
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference LoadWeak(SpotlightChatStore repository, string id)
        => new(repository.LoadAsync(id).GetAwaiter().GetResult()!);

    [Fact]
    public async Task CorruptManifestRecoversPreviousCommittedGenerationAndPreservesEvidence()
    {
        var chat = Chat(2);
        using (var repository = Store())
        {
            await repository.SaveChatAsync(chat);
            chat.Messages.Add(new("user", "later"));
            await repository.SaveChatAsync(chat);
        }

        string index = Path.Combine(StoreDir, chat.Id, "index.enc");
        File.WriteAllText(index, DataProtection.Protect("invalid json"));
        File.Delete(Path.Combine(StoreDir, "catalog.enc"));
        using var recovery = Store();
        var recovered = (await recovery.LoadAsync(chat.Id))!;
        Assert.Equal(2, recovered.Messages.Count);
        Assert.Single(Directory.GetFiles(Path.GetDirectoryName(index)!, "*.corrupt"));
        Assert.Equal(2, (await recovery.LoadAsync(chat.Id))!.Messages.Count);
    }

    [Fact]
    public async Task UnrecoverableChatDoesNotBlockHealthyChatsOrDisappearAfterFlush()
    {
        var damaged = Chat(2);
        var healthy = Chat(4);
        using (var writer = Store())
        {
            await writer.SaveChatAsync(damaged);
            await writer.SaveChatAsync(healthy);
        }

        string index = Path.Combine(StoreDir, damaged.Id, "index.enc");
        File.WriteAllText(index, DataProtection.Protect("invalid json"));
        File.WriteAllText(index + ".bak", DataProtection.Protect("also invalid"));
        File.Delete(Path.Combine(StoreDir, "catalog.enc"));
        byte[] evidence = File.ReadAllBytes(index);

        for (int reopen = 0; reopen < 2; reopen++)
        {
            using var reader = Store();
            var page = await reader.ListAsync(0, 10);
            Assert.Equal(healthy.Id, Assert.Single(page.Items).Id);
            Assert.Equal(new ChatRecoveryIssue(damaged.Id, false), Assert.Single(page.RecoveryIssues));
            Assert.Equal(healthy.Messages, (await reader.LoadAsync(healthy.Id))!.Messages);
            await Assert.ThrowsAsync<IOException>(() => reader.LoadAsync(damaged.Id));
            await reader.FlushAsync();
            Assert.Equal(evidence, File.ReadAllBytes(index));
        }

        using var deleter = Store();
        await deleter.DeleteAsync(damaged.Id);
        await deleter.FlushAsync();
        using var finalReader = Store();
        Assert.Empty((await finalReader.ListAsync(0, 10)).RecoveryIssues);
    }

    [Fact]
    public async Task WriteQueueRejectsOverflowButDrainsAcceptedWorkInOrder()
    {
        var queue = new BoundedSerialQueue(2);
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        var order = new List<int>();
        var first = queue.Enqueue(() =>
        {
            entered.Set();
            if (!release.Wait(TimeSpan.FromSeconds(10))) throw new TimeoutException();
            order.Add(1); return true;
        });
        Assert.True(entered.Wait(TimeSpan.FromSeconds(10)));
        var second = queue.Enqueue(() => { order.Add(2); return true; });
        var third = queue.Enqueue(() => { order.Add(3); return true; });
        try { await Assert.ThrowsAsync<InvalidOperationException>(() => queue.Enqueue(() => true)); }
        finally { release.Set(); }
        await queue.CompleteAsync();
        await Task.WhenAll(first, second, third);
        Assert.Equal(new[] { 1, 2, 3 }, order);
        Assert.Throws<ObjectDisposedException>(() => { _ = queue.Enqueue(() => true); });
    }

    [Fact]
    public async Task LatestQueryCancelsActiveAndPendingQueries()
    {
        var queries = new LatestQuery<int>();
        using var entered = new ManualResetEventSlim();
        var first = queries.Submit(token =>
        {
            entered.Set();
            token.WaitHandle.WaitOne(TimeSpan.FromSeconds(10));
            token.ThrowIfCancellationRequested();
            throw new TimeoutException();
        }, default);
        Assert.True(entered.Wait(TimeSpan.FromSeconds(10)));
        var latest = queries.Submit(_ => 42, default);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => first);
        Assert.Equal(42, await latest);
        await queries.CompleteAsync();
    }

    [Fact]
    public void ApiContextKeepsWholeTurnsAndOmitsIncompleteResponses()
    {
        var messages = Chat(80).Messages;
        messages.Add(new("user", "failed prompt"));
        messages.Add(new("assistant", "partial") { IsIncomplete = true });
        messages.Add(new("user", "retry"));
        var context = M09Native.PruneAiContext(messages);
        Assert.InRange(context.Count, 1, 21);
        Assert.Equal("user", context[0].Role);
        Assert.Equal("retry", context[^1].Content);
        Assert.DoesNotContain(context, m => m.Content is "failed prompt" or "partial");
    }

    public void Dispose()
    {
        Assert.StartsWith(Path.GetFullPath(Path.GetTempPath()), Path.GetFullPath(_root), StringComparison.OrdinalIgnoreCase);
        if (Directory.Exists(_root)) Directory.Delete(_root, true);
    }
}
