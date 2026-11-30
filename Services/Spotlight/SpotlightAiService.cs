using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Threading.Channels;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

public sealed class SpotlightAiException(string resourceKey, string? diagnostic = null)
    : InvalidOperationException(resourceKey)
{
    internal string? Diagnostic { get; } = diagnostic;
}

internal sealed class SpotlightAiService : IDisposable
{
    internal static readonly string[] Providers = ["OpenAI", "Gemini", "Claude", "DeepSeek"];

    private readonly SpotlightSessionChannel? _channel;
    private readonly bool _ownsChannel;
    private readonly SpotlightAiHandle? _handle;
    private readonly Func<string, CancellationToken, Action<AiUsageSnapshot>?, IAsyncEnumerable<string>>? _streamOverride;
    private bool _disposed;

    internal SpotlightAiService()
        : this(new SpotlightSessionChannel(), ownsChannel: true)
    {
    }

    internal SpotlightAiService(SpotlightSessionChannel channel)
        : this(channel, ownsChannel: false)
    {
    }

    internal SpotlightAiService(
        Func<string, CancellationToken, Action<AiUsageSnapshot>?, IAsyncEnumerable<string>> streamOverride)
    {
        _streamOverride = streamOverride ?? throw new ArgumentNullException(nameof(streamOverride));
    }

    private SpotlightAiService(SpotlightSessionChannel channel, bool ownsChannel)
    {
        _channel = channel ?? throw new ArgumentNullException(nameof(channel));
        _ownsChannel = ownsChannel;
        _handle = SpotlightAiHandle.Create(_channel.SessionId);
    }

    internal static bool IsConfigured(NotchSettings settings)
    {
        (string key, string model) = Configuration(settings, settings.SpotlightAiProvider);
        return !string.IsNullOrWhiteSpace(key) && !string.IsNullOrWhiteSpace(model);
    }

    internal static (string Key, string Model) Configuration(NotchSettings s, string provider) => provider switch
    {
        "OpenAI" => (s.SpotlightOpenAIApiKey, s.SpotlightOpenAIModel),
        "Gemini" => (s.SpotlightGeminiApiKey, s.SpotlightGeminiModel),
        "Claude" => (s.SpotlightClaudeApiKey, s.SpotlightClaudeModel),
        "DeepSeek" => (s.SpotlightDeepSeekApiKey, s.SpotlightDeepSeekModel),
        _ => (string.Empty, string.Empty),
    };

    internal static void Configure(NotchSettings s, string provider, string key, string model)
    {
        switch (provider)
        {
            case "OpenAI":
                s.SpotlightOpenAIApiKey = key;
                s.SpotlightOpenAIModel = model;
                break;
            case "Gemini":
                s.SpotlightGeminiApiKey = key;
                s.SpotlightGeminiModel = model;
                break;
            case "Claude":
                s.SpotlightClaudeApiKey = key;
                s.SpotlightClaudeModel = model;
                break;
            case "DeepSeek":
                s.SpotlightDeepSeekApiKey = key;
                s.SpotlightDeepSeekModel = model;
                break;
        }
    }

    internal async IAsyncEnumerable<string> StreamAsync(
        NotchSettings settings,
        IReadOnlyList<SpotlightAiMessage> history,
        [EnumeratorCancellation] CancellationToken token,
        Action<JsonElement[]>? onGeminiParts = null,
        Action<AiUsageSnapshot>? onUsage = null)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ObjectDisposedException.ThrowIf(_disposed, this);
        EnsurePrivacy(settings);
        _ = onGeminiParts;

        string reqJson = BuildRequestJson(settings, history);
        if (_streamOverride != null)
        {
            await foreach (string text in _streamOverride(reqJson, token, onUsage).WithCancellation(token).ConfigureAwait(false))
            {
                yield return text;
            }

            yield break;
        }

        var events = Channel.CreateUnbounded<StreamChunk>(
            new UnboundedChannelOptions { SingleReader = true, SingleWriter = false });

        ulong requestId = 0;
        using IDisposable activity = _channel!.BeginActivity();
        using IDisposable sub = _channel.Subscribe((kind, ev) =>
            HandleStreamEvent(kind, ev, requestId, events.Writer));

        int startStatus = _handle!.TryStartStream(reqJson, out requestId);
        ThrowIfRequestRejected(startStatus, nameof(_handle.TryStartStream));

        using CancellationTokenRegistration cancelReg = token.Register(() =>
        {
            if (!_disposed)
            {
                _ = _handle.CancelStream(requestId);
            }
        });

        await foreach (StreamChunk chunk in events.Reader.ReadAllAsync(token).ConfigureAwait(false))
        {
            if (chunk.Error != null)
            {
                throw chunk.Error;
            }

            if (chunk.Usage != null)
            {
                onUsage?.Invoke(chunk.Usage);
                yield break;
            }

            if (chunk.Delta != null)
            {
                yield return chunk.Delta;
            }
        }
    }

    internal Task<string> SendAsync(
        NotchSettings settings,
        IReadOnlyList<SpotlightAiMessage> history,
        CancellationToken token)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ObjectDisposedException.ThrowIf(_disposed, this);
        EnsurePrivacy(settings);
        string reqJson = BuildRequestJson(settings, history);
        return Task.Run(() =>
        {
            token.ThrowIfCancellationRequested();
            SpotlightAiHandle handle = _handle ?? throw new InvalidOperationException("AI transport override only supports streaming.");
            int status = handle.TrySendOnce(reqJson, out string respJson);
            ThrowIfRequestRejected(status, nameof(SpotlightAiHandle.TrySendOnce));
            using var doc = JsonDocument.Parse(respJson);
            return doc.RootElement.TryGetProperty("text", out JsonElement text)
                ? text.GetString() ?? string.Empty
                : string.Empty;
        }, token);
    }

    internal Task<string> GetBalanceAsync(NotchSettings settings, CancellationToken token = default)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ObjectDisposedException.ThrowIf(_disposed, this);
        EnsurePrivacy(settings);
        string key = Configuration(settings, "DeepSeek").Key.Trim();
        return Task.Run(() =>
        {
            token.ThrowIfCancellationRequested();
            SpotlightAiHandle handle = _handle ?? throw new InvalidOperationException("AI transport override only supports streaming.");
            int status = handle.TryGetBalance(key, out string balance);
            if (status == (int)NativeStatus.Unauthorized)
            {
                throw new InvalidOperationException("Invalid credential format.");
            }

            NativeResult.RequireSuccess(status, nameof(SpotlightAiHandle.TryGetBalance));
            return balance;
        }, token);
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _handle?.Dispose();
        if (_ownsChannel)
        {
            _channel?.Dispose();
        }
    }

    private static void EnsurePrivacy(NotchSettings settings)
    {
        if (!NetworkPrivacy.Allows(settings, NetworkFeature.Ai))
        {
            throw new SpotlightAiException("spotlight.ai.privacyBlocked");
        }
    }

    private static string BuildRequestJson(NotchSettings settings, IReadOnlyList<SpotlightAiMessage> history)
    {
        string provider = settings.SpotlightAiProvider;
        (string key, string model) = Configuration(settings, provider);
        if (string.IsNullOrWhiteSpace(key) || string.IsNullOrWhiteSpace(model))
        {
            throw new SpotlightAiException("spotlight.ai.configure");
        }

        return JsonSerializer.Serialize(new
        {
            provider,
            apiKey = key.Trim(),
            model = model.Trim(),
            messages = history,
        });
    }

    private static void ThrowIfRequestRejected(int status, string operation)
    {
        if (status == (int)NativeStatus.Unauthorized)
        {
            throw new SpotlightAiException("spotlight.ai.authError");
        }

        if (status == (int)NativeStatus.InvalidArgument)
        {
            throw new SpotlightAiException("spotlight.ai.configure");
        }

        if (status == (int)NativeStatus.Failure)
        {
            throw new SpotlightAiException("spotlight.ai.networkError");
        }

        NativeResult.RequireSuccess(status, operation);
    }

    private static void HandleStreamEvent(
        string kind,
        JsonElement ev,
        ulong requestId,
        ChannelWriter<StreamChunk> writer)
    {
        if (requestId == 0 || !ev.TryGetProperty("request_id", out JsonElement idProp) ||
            idProp.GetUInt64() != requestId)
        {
            return;
        }

        switch (kind)
        {
            case "aiStreamDelta":
                string delta = ev.TryGetProperty("delta", out JsonElement d) ? d.GetString() ?? string.Empty : string.Empty;
                _ = writer.TryWrite(new StreamChunk(delta, null, null));
                break;
            case "aiStreamCompleted":
                AiUsageSnapshot usage = ev.TryGetProperty("usage", out JsonElement u)
                    ? ParseUsage(u)
                    : new AiUsageSnapshot();
                _ = writer.TryWrite(new StreamChunk(null, usage, null));
                writer.TryComplete();
                break;
            case "aiStreamError":
                Exception error = MapStreamError(ev);
                _ = writer.TryWrite(new StreamChunk(null, null, error));
                writer.TryComplete();
                break;
        }
    }

    private static Exception MapStreamError(JsonElement ev)
    {
        string key = ev.TryGetProperty("message_key", out JsonElement k)
            ? k.GetString() ?? "spotlight.ai.networkError"
            : "spotlight.ai.networkError";
        string? diag = ev.TryGetProperty("diagnostic", out JsonElement d) && d.ValueKind == JsonValueKind.String
            ? d.GetString()
            : null;

        if (key == "spotlight.ai.cancelled")
        {
            return new OperationCanceledException();
        }

        if (key == "spotlight.ai.timeout")
        {
            return new TimeoutException("AI stream stalled waiting for data.");
        }

        string mappedKey = key == "spotlight.ai.streamInterrupted" ? "spotlight.ai.networkError" : key;
        return new SpotlightAiException(mappedKey, diag);
    }

    private static AiUsageSnapshot ParseUsage(JsonElement u)
    {
        static long? OptInt64(JsonElement obj, string name) =>
            obj.TryGetProperty(name, out JsonElement p) && p.ValueKind == JsonValueKind.Number
                ? p.GetInt64()
                : null;

        string? reset = u.TryGetProperty("reset", out JsonElement r) && r.ValueKind == JsonValueKind.String
            ? r.GetString()
            : null;
        return new AiUsageSnapshot(
            Tokens: OptInt64(u, "tokens"),
            Remaining: OptInt64(u, "remaining"),
            Limit: OptInt64(u, "limit"),
            Reset: reset,
            Updated: DateTimeOffset.Now);
    }

    private readonly record struct StreamChunk(string? Delta, AiUsageSnapshot? Usage, Exception? Error);
}
