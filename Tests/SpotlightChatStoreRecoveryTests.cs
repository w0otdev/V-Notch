using System.IO;
using VNotch.Services;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SpotlightChatStoreRecoveryTests : IDisposable
{
    private readonly string _directory = Path.Combine(Path.GetTempPath(), "vnotch-chat-recovery-" + Guid.NewGuid().ToString("N"));
    private string ChatPath => Path.Combine(_directory, "chats.enc");

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CorruptLegacyHistoryDoesNotPreventSavingNewChats(bool validEncryption)
    {
        Directory.CreateDirectory(_directory);
        string original = validEncryption ? DataProtection.Protect("{invalid JSON") : "enc:invalid base64";
        File.WriteAllText(ChatPath, original);
        using var store = new SpotlightChatStore(ChatPath);

        Assert.Empty((await store.ListAsync(0, 40)).Items);
        var saved = new SpotlightSavedChat { Draft = "new conversation" };
        await store.SaveChatAsync(saved);
        await store.FlushAsync();

        using var reloaded = new SpotlightChatStore(ChatPath);
        ChatSummary summary = Assert.Single((await reloaded.ListAsync(0, 40)).Items);
        Assert.Equal("new conversation", (await reloaded.LoadAsync(summary.Id))!.Draft);
    }

    [Fact]
    public async Task MultipleChatsPersistAndDeleteAcrossStoreInstances()
    {
        Directory.CreateDirectory(_directory);
        var first = new SpotlightSavedChat { Draft = "first chat" };
        var second = new SpotlightSavedChat { Draft = "second chat" };

        using (var store = new SpotlightChatStore(ChatPath))
        {
            await store.SaveChatAsync(first);
            await store.SaveChatAsync(second);
            await store.FlushAsync();
        }

        using (var reopened = new SpotlightChatStore(ChatPath))
        {
            ChatPage page = await reopened.ListAsync(0, 40);
            Assert.Equal(2, page.TotalCount);
            await reopened.DeleteAsync(first.Id);
            await reopened.FlushAsync();
        }

        using var finalReader = new SpotlightChatStore(ChatPath);
        ChatSummary remaining = Assert.Single((await finalReader.ListAsync(0, 40)).Items);
        Assert.Equal(second.Id, remaining.Id);
        Assert.Equal("second chat", (await finalReader.LoadAsync(remaining.Id))!.Draft);
    }

    public void Dispose()
    {
        Assert.StartsWith(Path.GetFullPath(Path.GetTempPath()), Path.GetFullPath(_directory), StringComparison.OrdinalIgnoreCase);
        if (Directory.Exists(_directory)) Directory.Delete(_directory, true);
    }
}
