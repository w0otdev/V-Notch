using System;
using System.Buffers.Binary;
using System.Net;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Models;
using VNotch.Services.AiUsage;
using VNotch.Services.Clipboard;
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
        string expected = "\"%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand " +
            Convert.ToBase64String(Encoding.Unicode.GetBytes(invoke));

        Assert.Equal(expected, bridge.Command);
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
}
