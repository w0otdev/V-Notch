using System.Text.Json;
using System.Windows.Input;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightAiTests
{
    [Fact]
    public async Task RemovedProviderSettingsCannotSendWithAnotherProvidersCredentials()
    {
        var settings = JsonSerializer.Deserialize<NotchSettings>(
            """{"SpotlightAiProvider":"GitHub Copilot","SpotlightCopilotModel":"old-model","AllowCopilot":true}""")!;
        settings.AllowOnlineAi = true;
        settings.SpotlightOpenAIApiKey = "private-key";
        Assert.DoesNotContain(settings.SpotlightAiProvider, SpotlightAiService.Providers);
        Assert.False(SpotlightAiService.IsConfigured(settings));
        Assert.Equal(("", ""), SpotlightAiService.Configuration(settings, settings.SpotlightAiProvider));
        using var service = new SpotlightAiService();
        var error = await Assert.ThrowsAsync<SpotlightAiException>(() =>
            service.SendAsync(settings, [new("user", "hello")], CancellationToken.None));
        Assert.Equal("spotlight.ai.configure", error.Message);
        string saved = JsonSerializer.Serialize(settings);
        Assert.DoesNotContain("SpotlightCopilotModel", saved);
        Assert.DoesNotContain("AllowCopilot", saved);
    }

    [Fact]
    public void KeysAreEncryptedAndExcludedFromExports()
    {
        var settings = new NotchSettings();
        foreach (string provider in SpotlightAiService.Providers)
            SpotlightAiService.Configure(settings, provider, "test-secret-" + provider, "model-id");
        string json = JsonSerializer.Serialize(settings);
        Assert.DoesNotContain("test-secret", json);
        var restored = JsonSerializer.Deserialize<NotchSettings>(json)!;
        var service = new SettingsService(System.IO.Path.Combine(System.IO.Path.GetTempPath(), Guid.NewGuid().ToString(), "settings.json"));
        string exported = service.ExportSettingsToString(settings);
        foreach (string provider in SpotlightAiService.Providers)
        {
            Assert.Equal("test-secret-" + provider,
                SpotlightAiService.Configuration(restored, provider).Key);
            Assert.DoesNotContain("Spotlight" + provider + "ApiKey", exported);
        }
    }

    [Fact]
    public void OnlyUnmodifiedTabTogglesAi()
    {
        Assert.True(SpotlightWindow.IsAiToggle(Key.Tab, ModifierKeys.None));
        Assert.False(SpotlightWindow.IsAiToggle(Key.Tab, ModifierKeys.Shift));
        Assert.False(SpotlightWindow.IsAiToggle(Key.Enter, ModifierKeys.Control));
    }

    [Fact]
    public void MarkdownRenderer_AppliesMacDarkThemeTypography()
    {
        var doc = VNotch.Controls.AiMarkdown.Render("# Header\n```csharp\nvar x = 1;\n```\n> Quote\n`inline code`");
        Assert.NotNull(doc);
        Assert.True(doc.Blocks.Count >= 3);
    }
}
