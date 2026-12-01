using System.Text;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightAiStreamAndPrivacyTests
{
    [Theory]
    [InlineData(true, true)]
    [InlineData(false, false)]
    public async Task GetBalanceAsync_WhenPrivacyBlocksAi_ThrowsWithoutCallingTransport(bool localOnly, bool allowOnlineAi)
    {
        var settings = new NotchSettings
        {
            EnableLocalOnlyMode = localOnly,
            AllowOnlineAi = allowOnlineAi,
            SpotlightDeepSeekApiKey = "sk-test"
        };

        using var service = new SpotlightAiService();
        await Assert.ThrowsAsync<SpotlightAiException>(() => service.GetBalanceAsync(settings, CancellationToken.None));
    }

    [Fact]
    public async Task StreamEvents_ForwardsAiStreamGeminiPartsDeltaAndUsage()
    {
        const ulong targetRequestId = 7;
        string eventsJson = JsonSerializer.Serialize(new object[]
        {
            new { kind = "aiStreamDelta", request_id = 99UL, delta = "wrong-request" },
            new { kind = "aiStreamDelta", request_id = targetRequestId, delta = "Hello " },
            new
            {
                kind = "aiStreamGeminiParts",
                request_id = targetRequestId,
                parts = new object[]
                {
                    new { text = "Hello ", thoughtSignature = "sig-abc-123" },
                },
            },
            new
            {
                kind = "aiStreamCompleted",
                request_id = targetRequestId,
                usage = new { tokens = 42L, remaining = 100L, limit = 200L, reset = "2026-12-01" },
            },
        });

        using var channel = new SpotlightSessionChannel();
        var receivedParts = new List<JsonElement>();
        AiUsageSnapshot? receivedUsage = null;
        var text = new StringBuilder();

        await foreach (string delta in SpotlightAiService.StreamFromSerializedEventsAsync(
            channel,
            targetRequestId,
            eventsJson,
            (receivedParts.AddRange, usage => receivedUsage = usage)))
        {
            _ = text.Append(delta);
        }

        Assert.Equal("Hello ", text.ToString());
        JsonElement part = Assert.Single(receivedParts);
        Assert.Equal("sig-abc-123", part.GetProperty("thoughtSignature").GetString());
        Assert.NotNull(receivedUsage);
        Assert.Equal(42L, receivedUsage.Tokens);
    }
}
