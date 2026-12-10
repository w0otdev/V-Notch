using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Services.Spotlight;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M09 <c>ChatRepoActor</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class ChatRepoHandle : VNotchSafeHandle
{
    private ChatRepoHandle()
    {
    }

    internal ChatRepoHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_create(
        long session,
        M09Native.VnChatRepoCreateReq* req,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_list(
        long handle,
        int offset,
        int count,
        VnOwnedBytes* outPagePostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_load_json(
        long handle,
        M09Native.VnChatRepoLoadReq* req,
        VnOwnedBytes* outChatJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_latest(
        long handle,
        M09Native.VnChatRepoLatestReq* req,
        VnOwnedBytes* outSummaryJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_save_sync(
        long handle,
        byte* chatJsonUtf8,
        uint jsonLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_delete(
        long handle,
        byte* chatIdUtf8,
        uint idLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_chat_repo_flush(long handle);

    internal static int TryCreate(long session, string storeDir, string? legacyPath, out ChatRepoHandle? handle)
    {
        long rawHandle = 0;
        int rc = M05Native.WithUtf8Pair(
            storeDir,
            legacyPath,
            (dirUtf8, legacyUtf8) =>
            {
                fixed (byte* pDir = dirUtf8, pLegacy = legacyUtf8)
                {
                    var req = new M09Native.VnChatRepoCreateReq
                    {
                        StoreDirUtf8 = pDir,
                        DirLen = (uint)dirUtf8.Length,
                        LegacyPathUtf8 = legacyUtf8.Length == 0 ? null : pLegacy,
                        LegacyLen = (uint)legacyUtf8.Length,
                    };
                    return vn_chat_repo_create(session, &req, out rawHandle);
                }
            });
        handle = rc == (int)NativeStatus.Ok ? new ChatRepoHandle(checked((nint)rawHandle)) : null;
        return rc;
    }

    internal int TryList(int offset, int count, out ChatPage page)
    {
        ChatPage? localPage = null;
        int rc = WithHandle(rawHandle =>
        {
            VnOwnedBytes owned = default;
            int status = vn_chat_repo_list(rawHandle, offset, count, &owned);
            try
            {
                if (status == (int)NativeStatus.Ok)
                {
                    localPage = DecodeChatPage(owned.AsSpan());
                }
            }
            finally
            {
                owned.Free();
            }

            return status;
        });
        page = localPage ?? new ChatPage([], 0);
        return rc;
    }

    internal int TryLoad(string chatId, int before, int count, out SpotlightSavedChat? chat)
    {
        SpotlightSavedChat? localChat = null;
        int rc = WithHandle(rawHandle =>
            M05Native.WithUtf8(
                chatId,
                utf8 =>
                {
                    VnOwnedBytes owned = default;
                    int status;
                    fixed (byte* p = utf8)
                    {
                        var req = new M09Native.VnChatRepoLoadReq
                        {
                            ChatIdUtf8 = p,
                            IdLen = (uint)utf8.Length,
                            Before = before,
                            Count = count,
                        };
                        status = vn_chat_repo_load_json(rawHandle, &req, &owned);
                    }

                    try
                    {
                        if (status == (int)NativeStatus.Ok && owned.Len > 0)
                        {
                            localChat = DecodeSavedChat(owned.AsSpan());
                        }
                    }
                    finally
                    {
                        owned.Free();
                    }

                    return status;
                }));
        chat = localChat;
        return rc;
    }

    internal int TryLatest(string provider, string model, out ChatSummary? summary)
    {
        ChatSummary? localSummary = null;
        int rc = WithHandle(rawHandle =>
            M05Native.WithUtf8Pair(
                provider,
                model,
                (provUtf8, modelUtf8) =>
                {
                    VnOwnedBytes owned = default;
                    int status;
                    fixed (byte* pProv = provUtf8, pModel = modelUtf8)
                    {
                        var req = new M09Native.VnChatRepoLatestReq
                        {
                            ProviderUtf8 = pProv,
                            ProviderLen = (uint)provUtf8.Length,
                            ModelUtf8 = pModel,
                            ModelLen = (uint)modelUtf8.Length,
                        };
                        status = vn_chat_repo_latest(rawHandle, &req, &owned);
                    }

                    string json = status == (int)NativeStatus.Ok
                        ? M05Native.CopyOwnedUtf8AndFree(ref owned)
                        : string.Empty;
                    if (status != (int)NativeStatus.Ok)
                    {
                        owned.Free();
                    }

                    if (!string.IsNullOrEmpty(json))
                    {
                        localSummary = DeserializeSummary(json);
                    }

                    return status;
                }));
        summary = localSummary;
        return rc;
    }

    internal int TrySave(string chatJson) => WithHandle(rawHandle =>
            M05Native.WithUtf8(
                chatJson,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        return vn_chat_repo_save_sync(rawHandle, p, (uint)utf8.Length);
                    }
                }));

    internal int TryDelete(string chatId) =>
        WithHandle(rawHandle =>
            M05Native.WithUtf8(
                chatId,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        return vn_chat_repo_delete(rawHandle, p, (uint)utf8.Length);
                    }
                }));

    internal int TryFlush() =>
        WithHandle(static rawHandle => vn_chat_repo_flush(rawHandle));

    protected override bool ReleaseHandle() =>
        vn_chat_repo_destroy((long)handle) == (int)NativeStatus.Ok;

    private static ChatPage DecodeChatPage(ReadOnlySpan<byte> data)
    {
        var reader = new PostcardReader(data);
        int itemCount = reader.ReadCount();
        var items = new ChatSummary[itemCount];
        for (int i = 0; i < itemCount; i++)
        {
            string id = reader.ReadString();
            string provider = reader.ReadString();
            string model = reader.ReadString();
            string title = reader.ReadString();
            string preview = reader.ReadString();
            long utcTicks = reader.ReadZigZagInt64();
            int messageCount = reader.ReadCount();
            items[i] = new ChatSummary(id, provider, model, title, preview, TicksToUtc(utcTicks), messageCount);
        }

        int totalCount = reader.ReadCount();
        int issueCount = reader.ReadCount();
        var issues = new ChatRecoveryIssue[issueCount];
        for (int i = 0; i < issueCount; i++)
        {
            string chatId = reader.ReadString();
            bool recovered = reader.ReadBool();
            issues[i] = new ChatRecoveryIssue(chatId, recovered);
        }

        reader.EnsureEnd();
        return new ChatPage(items, totalCount) { RecoveryIssues = issues };
    }

    private sealed record LoadedChat(string Id, string Provider, string Model, string Draft,
        long UpdatedUtcTicks, List<SpotlightAiMessage> Messages, int MessageOffset, int TotalMessages);

    private static SpotlightSavedChat DecodeSavedChat(ReadOnlySpan<byte> data)
    {
        var chat = JsonSerializer.Deserialize<LoadedChat>(data) ?? throw new JsonException("Missing chat payload.");
        return new SpotlightSavedChat
        {
            Id = chat.Id,
            Provider = chat.Provider,
            Model = chat.Model,
            Draft = chat.Draft,
            UpdatedUtc = TicksToUtc(chat.UpdatedUtcTicks),
            Messages = chat.Messages,
            MessageOffset = chat.MessageOffset,
            TotalMessages = chat.TotalMessages,
        };
    }

    private static ChatSummary? DeserializeSummary(string json)
    {
        using var doc = JsonDocument.Parse(json);
        JsonElement root = doc.RootElement;
        if (root.ValueKind != JsonValueKind.Object)
        {
            return null;
        }

        long ticks = root.TryGetProperty("UpdatedUtcTicks", out JsonElement t) ? t.GetInt64() : 0;
        return new ChatSummary(
            root.GetProperty("Id").GetString() ?? string.Empty,
            root.GetProperty("Provider").GetString() ?? string.Empty,
            root.GetProperty("Model").GetString() ?? string.Empty,
            root.GetProperty("Title").GetString() ?? string.Empty,
            root.GetProperty("Preview").GetString() ?? string.Empty,
            TicksToUtc(ticks),
            root.GetProperty("MessageCount").GetInt32());
    }

    private static DateTime TicksToUtc(long ticks)
    {
        long clamped = Math.Clamp(ticks, DateTime.MinValue.Ticks, DateTime.MaxValue.Ticks);
        return new DateTime(clamped, DateTimeKind.Utc);
    }
}
