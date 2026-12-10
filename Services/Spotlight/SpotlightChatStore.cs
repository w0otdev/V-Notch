using System.IO;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightChatStore : IChatRepository, IDisposable
{
    private readonly object _gate = new();
    private readonly SpotlightSessionChannel _channel;
    private readonly bool _ownsChannel;
    private readonly string _storeDir;
    private readonly string _legacyPath;
    private ChatRepoHandle? _repo;
    private bool _disposed;

    internal SpotlightChatStore(string? path = null)
        : this(path, new SpotlightSessionChannel(), ownsChannel: true)
    {
    }

    internal SpotlightChatStore(SpotlightSessionChannel channel, string? path = null)
        : this(path, channel, ownsChannel: false)
    {
    }

    private SpotlightChatStore(string? path, SpotlightSessionChannel channel, bool ownsChannel)
    {
        _channel = channel ?? throw new ArgumentNullException(nameof(channel));
        _ownsChannel = ownsChannel;
        _legacyPath = path ?? Path.Combine(AppPaths.LocalAppDataRoot, "spotlight-chats.enc");
        _storeDir = _legacyPath + ".store";
    }

    public Task<ChatPage> ListAsync(int offset, int count, CancellationToken cancellation = default) =>
        Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            int status = EnsureRepo().TryList(offset, count, out ChatPage page);
            ThrowOnError(status, nameof(ChatRepoHandle.TryList));
            return page;
        }, cancellation);

    public Task<SpotlightSavedChat?> LoadAsync(
        string id,
        int before = int.MaxValue,
        int count = 32,
        CancellationToken cancellation = default) =>
        Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            int status = EnsureRepo().TryLoad(id, before, count, out SpotlightSavedChat? chat);
            ThrowOnError(status, nameof(ChatRepoHandle.TryLoad));
            return chat;
        }, cancellation);

    public Task<ChatSummary?> LatestAsync(
        string provider,
        string model,
        CancellationToken cancellation = default) =>
        Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            int status = EnsureRepo().TryLatest(provider, model, out ChatSummary? summary);
            ThrowOnError(status, nameof(ChatRepoHandle.TryLatest));
            return summary;
        }, cancellation);

    public async Task SaveChatAsync(SpotlightSavedChat chat, CancellationToken cancellation = default)
    {
        ArgumentNullException.ThrowIfNull(chat);
        cancellation.ThrowIfCancellationRequested();
        string json = SerializeChat(chat);
        await Task.Run(() =>
        {
            int status = EnsureRepo().TrySave(json);
            ThrowOnError(status, nameof(ChatRepoHandle.TrySave));
        }, cancellation).ConfigureAwait(false);
    }

    public Task DeleteAsync(string id, CancellationToken cancellation = default) =>
        Task.Run(() =>
        {
            cancellation.ThrowIfCancellationRequested();
            int status = EnsureRepo().TryDelete(id);
            ThrowOnError(status, nameof(ChatRepoHandle.TryDelete));
        }, cancellation);

    public Task FlushAsync() =>
        Task.Run(() =>
        {
            if (_disposed)
            {
                return;
            }

            ChatRepoHandle? repo;
            lock (_gate)
            {
                repo = _repo;
            }

            if (repo == null)
            {
                return;
            }

            int status = repo.TryFlush();
            ThrowOnError(status, nameof(ChatRepoHandle.TryFlush));
        });

    public void Dispose()
    {
        ChatRepoHandle? repo;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            repo = _repo;
            _repo = null;
        }

        repo?.Dispose();
        if (_ownsChannel)
        {
            _channel.Dispose();
        }
    }

    private ChatRepoHandle EnsureRepo()
    {
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_repo != null)
            {
                return _repo;
            }

            int status = ChatRepoHandle.TryCreate(_channel.SessionId, _storeDir, _legacyPath, out ChatRepoHandle? created);
            ThrowOnError(status, nameof(ChatRepoHandle.TryCreate));
            _repo = created!;
            return _repo;
        }
    }

    private static string SerializeChat(SpotlightSavedChat chat) =>
        JsonSerializer.Serialize(new
        {
            chat.Id,
            chat.Provider,
            chat.Model,
            chat.Draft,
            UpdatedUtcTicks = chat.UpdatedUtc.ToUniversalTime().Ticks,
            chat.Messages,
            chat.MessageOffset,
            chat.TotalMessages,
        });

    private static void ThrowOnError(int status, string operation)
    {
        if (status == (int)NativeStatus.Ok)
        {
            return;
        }

        if (status == (int)NativeStatus.LimitExceeded)
        {
            throw new IOException("Chat persistence queue is full; retry saving.");
        }

        if (status == (int)NativeStatus.Failure)
        {
            throw new IOException($"{operation} failed in native chat store.");
        }

        NativeResult.RequireSuccess(status, operation);
    }
}
