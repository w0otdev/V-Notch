using System.Text.Json;
using VNotch.Models;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

public sealed class TranslationAdvancedTests
{
    [Fact]
    public void SettingsRoundTripAndCloneKeepClampedValues()
    {
        var settings = new NotchSettings
        {
            TranslationGpuLayers = -5,
            TranslationThreads = 999,
            TranslationContextSize = 1,
            TranslationModelIdleMinutes = 0,
            TranslationCacheEntries = 0,
            TranslationTemperaturePercent = 42,
            TranslationTimeoutSeconds = 300
        };
        var restored = JsonSerializer.Deserialize<NotchSettings>(JsonSerializer.Serialize(settings))!;
        Assert.Equal(TranslationOptions.From(settings), TranslationOptions.From(restored.Clone()));
        Assert.Equal(0, restored.TranslationGpuLayers);
        Assert.Equal(64, restored.TranslationThreads);
        Assert.Equal(2048, restored.TranslationContextSize);
        Assert.Equal(0, restored.TranslationCacheEntries);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void HumanizerSettingRoundTripsThroughSettingsAndOptions(bool enabled)
    {
        var settings = new NotchSettings { EnableTranslationHumanizer = enabled };
        var restored = JsonSerializer.Deserialize<NotchSettings>(JsonSerializer.Serialize(settings))!;
        Assert.Equal(enabled, restored.EnableTranslationHumanizer);
        Assert.Equal(enabled, TranslationOptions.From(restored).EnableHumanizer);
    }
}
