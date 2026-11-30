using System;
using System.Buffers.Binary;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Models;
using VNotch.Services.AiUsage;
using VNotch.Services.Clipboard;
using VNotch.Services.Spotlight;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

public sealed class SubSafeConversionsTests
{
    [Theory]
    [InlineData(@"C:\Users\dev\AppData\Local\V-Notch\ai-usage")]
    [InlineData(@"C:\Users\O'Connor & Sons\$env\ai'usage")]
    [InlineData(@"D:\Thư mục Tiếng Việt\ai-usage")]
    public void ClaudeUsageBridge_Command_MatchesManagedUtf16Base64Encoding(string dir)
    {
        var bridge = new ClaudeUsageBridge(dataDirectory: dir, settingsPath: @"C:\temp\settings.json");
        string script = System.IO.Path.Combine(dir, "claude-statusline.ps1");
        string invoke = "& '" + script.Replace("'", "''") + "'";
        string expected = "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand " +
            Convert.ToBase64String(Encoding.Unicode.GetBytes(invoke));

        Assert.Equal(expected, bridge.Command);
    }

    [Fact]
    public void QwenTranslationEngine_TryReadOutput_EnforcesSingleTranslationProperty()
    {
        Assert.True(QwenTranslationEngine.TryReadOutput("  { \"translation\" : \"  Xin chào thế giới! \\n \" } ", out string ok));
        Assert.Equal("Xin chào thế giới!", ok);

        Assert.True(QwenTranslationEngine.TryReadOutput("{\"translation\":\"Emoji \\uD83D\\uDE80 ok\"}", out string emoji));
        Assert.Equal("Emoji 🚀 ok", emoji);

        Assert.False(QwenTranslationEngine.TryReadOutput("{\"translation\":\"a\",\"extra\":\"b\"}", out _));
        Assert.False(QwenTranslationEngine.TryReadOutput("{\"translation\":\"a\",\"translation\":\"b\"}", out _));
        Assert.False(QwenTranslationEngine.TryReadOutput("{\"t\":\"wrong key\"}", out _));
        Assert.False(QwenTranslationEngine.TryReadOutput("{\"translation\":123}", out _));
        Assert.False(QwenTranslationEngine.TryReadOutput("{\"translation\":\"ok\"} trailing", out _));
    }

    [Fact]
    public void TranslationTextIntegrity_ProtectAndInspect_HandlesUnicodeNumbersEntitiesAndIdioms()
    {
        // HTML entities stay unmasked in Protect, while URLs/tickets/identifiers are masked.
        var protectedText = TranslationTextIntegrity.Protect(
            "See &amp; https://example.com/path)* ticket VN-2048 item12 Chờ 1 tí và giá １２ USD.");
        Assert.Contains("&amp;", protectedText.Text);
        Assert.Contains("1 tí", protectedText.Text);
        Assert.DoesNotContain("https://example.com/path", protectedText.Text);
        Assert.DoesNotContain("VN-2048", protectedText.Text);

        string restored = protectedText.Restore(protectedText.Text);
        Assert.True(TranslationTextIntegrity.Verify(
            "See &amp; https://example.com/path)* ticket VN-2048 item12 Chờ 1 tí và giá １２ USD.",
            restored));

        // 1 tỷ (billion) is NOT idiomatic one and must be preserved.
        Assert.False(TranslationTextIntegrity.Verify("Doanh thu 1 tỷ đồng", "Revenue billion dong"));

        // Identifier-attached numbers ("item12") are protected facts even when unverified numbers are allowed.
        Assert.False(TranslationTextIntegrity.CanPresentUnverifiedNumbers("Check item12 now", "Check item now"));
        Assert.True(TranslationTextIntegrity.CanPresentUnverifiedNumbers("Buy 12 apples", "Buy twelve apples"));
    }

    [Fact]
    public async Task TranslationStructuredText_Shortcodes_SkipsShortcodeOnlyAndVerifiesSignature()
    {
        bool called = false;
        string skipped = await TranslationStructuredText.TranslateAsync(
            ":rocket: :tada:",
            (_, _) => { called = true; return Task.FromResult("bad"); },
            CancellationToken.None);
        Assert.False(called);
        Assert.Equal(":rocket: :tada:", skipped);

        await Assert.ThrowsAsync<TranslationException>(() =>
            TranslationStructuredText.TranslateAsync(
                "Hello :rocket: world",
                (_, _) => Task.FromResult("Xin chào :sparkles: thế giới"),
                CancellationToken.None));
    }

    [Fact]
    public void SelectedPrice_TryParseAndConflict_PreservesExactCurrencyRules()
    {
        Assert.True(TranslationCurrencies.TryParse("US$ 1,250.50", "en", out var usPrice));
        Assert.Equal(1250.50m, usPrice.Amount);
        Assert.Equal("USD", usPrice.Currency);
        Assert.False(usPrice.AssumedCurrency);

        Assert.True(TranslationCurrencies.TryParse("$100 CAD", "en", out var cadPrice));
        Assert.Equal(100m, cadPrice.Amount);
        Assert.Equal("CAD", cadPrice.Currency);
        Assert.False(cadPrice.AssumedCurrency);

        Assert.True(TranslationCurrencies.HasConflictingCurrency("Total is USD 50 EUR today", "en"));
        Assert.False(TranslationCurrencies.HasConflictingCurrency("Total is $50 CAD today", "en"));
        Assert.False(TranslationCurrencies.HasConflictingCurrency("Total is ¥500 JPY today", "ja"));
    }

    [Fact]
    public async Task SpotlightAiService_SendAsync_ExtractsProviderResponsesViaNative()
    {
        using var geminiClient = CreateMockSpotlightClient("""
            {
              "candidates": [{
                "content": {
                  "parts": [
                    { "text": "internal chain", "thought": true },
                    { "text": "Hello " },
                    { "text": "Gemini!" }
                  ]
                }
              }]
            }
            """);
        string geminiReply = await new SpotlightAiService(geminiClient).SendAsync(
            CreateSpotlightSettings("Gemini"), [new SpotlightAiMessage("user", "hi")], CancellationToken.None);
        Assert.Equal("Hello Gemini!", geminiReply);

        using var claudeClient = CreateMockSpotlightClient("""
            {
              "content": [
                { "type": "thinking", "thinking": "hmm" },
                { "type": "text", "text": "Claude response" }
              ]
            }
            """);
        string claudeReply = await new SpotlightAiService(claudeClient).SendAsync(
            CreateSpotlightSettings("Claude"), [new SpotlightAiMessage("user", "hi")], CancellationToken.None);
        Assert.Equal("Claude response", claudeReply);

        using var emptyClient = CreateMockSpotlightClient("{\"choices\":[{\"message\":{\"content\":\"   \"}}]}");
        var err = await Assert.ThrowsAsync<SpotlightAiException>(() =>
            new SpotlightAiService(emptyClient).SendAsync(
                CreateSpotlightSettings("OpenAI"), [new SpotlightAiMessage("user", "hi")], CancellationToken.None));
        Assert.Equal("spotlight.ai.emptyError", err.Message);
    }

    private static NotchSettings CreateSpotlightSettings(string provider)
    {
        var settings = new NotchSettings { SpotlightAiProvider = provider };
        SpotlightAiService.Configure(settings, provider, "test-secret", "model-id");
        return settings;
    }

    private static HttpClient CreateMockSpotlightClient(string jsonBody) =>
        new(new StubHttpMessageHandler(jsonBody));

    private sealed class StubHttpMessageHandler(string body) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new StringContent(body, Encoding.UTF8, "application/json")
            });
    }
}
