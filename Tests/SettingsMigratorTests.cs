using System.Text.Json;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public class SettingsMigratorTests
{
    [Fact]
    public void BatteryPercentageDefaultsToOffAndPreservesExplicitPreference()
    {
        Assert.False(new NotchSettings().ShowBatteryPercentage);
        var (defaults, _) = SettingsMigrator.Migrate("{}");
        Assert.False(defaults.ShowBatteryPercentage);
        foreach (bool enabled in new[] { false, true })
        {
            var settings = new NotchSettings { ShowBatteryPercentage = enabled };
            var (restored, _) = SettingsMigrator.Migrate(JsonSerializer.Serialize(settings));
            Assert.Equal(enabled, restored.ShowBatteryPercentage);
        }
    }

    [Fact]
    public void CanvasIsOnByDefaultForNewSettingsAndMissingPreferences()
    {
        var settings = new NotchSettings();
        Assert.True(settings.EnableSpotifyCanvas);
        Assert.True(settings.AllowOnlineCanvas);
        Assert.True(SpotifyCanvasConsent.HasAccepted(settings));
        foreach (int version in new[] { 0, 13, 14, SettingsMigrator.CurrentVersion })
        {
            var (loaded, _) = SettingsMigrator.Migrate(JsonSerializer.Serialize(new { SettingsVersion = version }));
            Assert.True(loaded.EnableSpotifyCanvas);
            Assert.True(loaded.AllowOnlineCanvas);
            Assert.True(NetworkPrivacy.Allows(loaded, NetworkFeature.Canvas));
        }
    }

    [Fact]
    public void ExplicitCanvasOptOutSurvivesSaveAndReload()
    {
        var settings = new NotchSettings { SettingsVersion = SettingsMigrator.CurrentVersion };
        SpotifyCanvasConsent.Revoke(settings);
        var (loaded, _) = SettingsMigrator.Migrate(JsonSerializer.Serialize(settings));
        Assert.False(loaded.EnableSpotifyCanvas);
        Assert.False(loaded.AllowOnlineCanvas);
        Assert.False(NetworkPrivacy.Allows(loaded, NetworkFeature.Canvas));
    }

    [Theory]
    [InlineData(13, 0)]
    [InlineData(13, 2)]
    [InlineData(14, 0)]
    [InlineData(14, 2)]
    [InlineData(15, 0)]
    [InlineData(15, 2)]
    public void MigrationNeverInfersConsentFromEnabledFlags(int version, int consentVersion)
    {
        string json = $$"""
            { "SettingsVersion": {{version}}, "EnableSpotifyCanvas": true,
              "AllowOnlineCanvas": true, "SpotifyCanvasConsentVersion": {{consentVersion}} }
            """;
        var (settings, migrated) = SettingsMigrator.Migrate(json);
        Assert.True(migrated);
        Assert.False(settings.EnableSpotifyCanvas);
        Assert.False(settings.AllowOnlineCanvas);
        Assert.Equal(0, settings.SpotifyCanvasConsentVersion);
    }

    [Fact]
    public void AcceptedCanvasSettingsSurviveLocalSaveAndReload()
    {
        var settings = new NotchSettings { SettingsVersion = SettingsMigrator.CurrentVersion };
        Assert.True(SpotifyCanvasConsent.TryEnable(settings, () => true));
        var (loaded, migrated) = SettingsMigrator.Migrate(JsonSerializer.Serialize(settings));
        Assert.False(migrated);
        Assert.True(NetworkPrivacy.Allows(loaded, NetworkFeature.Canvas));
    }

    [Theory]
    [InlineData(true, true)]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    public void AcceptedCanvasPreferencesSurviveEverySupportedSchemaUpgrade(bool enabled, bool allowOnline)
    {
        for (int version = 0; version <= SettingsMigrator.CurrentVersion; version++)
        {
            var original = new NotchSettings
            {
                SettingsVersion = version,
                EnableSpotifyCanvas = enabled,
                AllowOnlineCanvas = allowOnline,
                SpotifyCanvasConsentVersion = SpotifyCanvasConsent.CurrentNoticeVersion,
                SpotifyCanvasBrightness = 0.45
            };
            var (upgraded, _) = SettingsMigrator.Migrate(JsonSerializer.Serialize(original));
            var (reloaded, migratedAgain) = SettingsMigrator.Migrate(JsonSerializer.Serialize(upgraded));

            Assert.Equal(enabled, reloaded.EnableSpotifyCanvas);
            Assert.Equal(allowOnline, reloaded.AllowOnlineCanvas);
            Assert.True(SpotifyCanvasConsent.HasAccepted(reloaded));
            Assert.Equal(0.45, reloaded.SpotifyCanvasBrightness);
            Assert.Equal(enabled && allowOnline, NetworkPrivacy.Allows(reloaded, NetworkFeature.Canvas));
            Assert.False(migratedAgain);
        }
    }

    [Fact]
    public void Migrate_Version3_AddsDynamicIslandWidthFromExistingWidth()
    {
        const string rawJson = """
            {
              "SettingsVersion": 3,
              "Width": 230
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.True(migrated);
        Assert.Equal(SettingsMigrator.CurrentVersion, settings.SettingsVersion);
        Assert.Equal(260, settings.DynamicIslandWidth);
    }

    [Fact]
    public void Migrate_PreservesExistingDynamicIslandWidth()
    {
        const string rawJson = """
            {
              "SettingsVersion": 3,
              "Width": 230,
              "DynamicIslandWidth": 320
            }
            """;

        var (settings, _) = SettingsMigrator.Migrate(rawJson);

        Assert.Equal(320, settings.DynamicIslandWidth);
    }

    [Fact]
    public void NewDefaults_UseSliderAlignedDynamicIslandWidth()
    {
        var settings = new NotchSettings();

        Assert.Equal(220, settings.DynamicIslandWidth);
    }

    [Fact]
    public void NewDefaults_UseReadableSpotifyCanvasBrightness()
    {
        var settings = new NotchSettings();

        Assert.Equal(0.7, settings.SpotifyCanvasBrightness);
    }

    [Fact]
    public void NewDefaults_AllowHighRefreshDisplays()
    {
        var settings = new NotchSettings();

        Assert.Equal(240, settings.AnimationFps);
    }

    [Fact]
    public void NewDefaults_EnableGpuGlassWithoutHidingNotchFromCapture()
    {
        var settings = new NotchSettings();

        Assert.True(settings.LiquidGlass.UseGpuRefraction);
        Assert.False(settings.LiquidGlass.HideFromScreenCapture);
    }

    [Fact]
    public void CurrentSettings_PreserveExplicitGpuOptOut()
    {
        string rawJson = $$"""
            {
              "SettingsVersion": {{SettingsMigrator.CurrentVersion}},
              "LiquidGlass": {
                "UseGpuRefraction": false
              }
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.False(migrated);
        Assert.False(settings.LiquidGlass.UseGpuRefraction);
    }

    [Fact]
    public void Migrate_Version4_AddsPerformanceDefaults()
    {
        const string rawJson = """
            {
              "SettingsVersion": 4
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.True(migrated);
        Assert.Equal(SettingsMigrator.CurrentVersion, settings.SettingsVersion);
        Assert.True(settings.EnableBlurEffects);
        Assert.Equal(AnimationConfig.MaxFps, settings.AnimationFps);
    }

    [Fact]
    public void Migrate_Version10_PreservesSupportedHighRefreshRate()
    {
        const string rawJson = """
            {
              "SettingsVersion": 10,
              "AnimationFps": 144
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.True(migrated);
        Assert.Equal(SettingsMigrator.CurrentVersion, settings.SettingsVersion);
        Assert.Equal(144, settings.AnimationFps);
    }

    [Fact]
    public void Migrate_Version11_EnablesSpotlightByDefault()
    {
        const string rawJson = """
            {
              "SettingsVersion": 11
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.True(migrated);
        Assert.Equal(SettingsMigrator.CurrentVersion, settings.SettingsVersion);
        Assert.True(settings.EnableSpotlight);
    }

    [Fact]
    public void Migrate_Version11_PreservesExplicitSpotlightOptOut()
    {
        const string rawJson = """
            {
              "SettingsVersion": 11,
              "EnableSpotlight": false
            }
            """;

        var (settings, _) = SettingsMigrator.Migrate(rawJson);

        Assert.False(settings.EnableSpotlight);
    }

    [Theory]
    [InlineData(int.MinValue)]
    [InlineData(-1)]
    public void Migrate_InvalidVersion_ThrowsJsonException(int invalidVersion)
    {
        string rawJson = $$"""
            {
              "SettingsVersion": {{invalidVersion}}
            }
            """;
        var ex = Assert.Throws<JsonException>(() => SettingsMigrator.Migrate(rawJson));
        Assert.Contains($"Unsupported settings version: {invalidVersion}", ex.Message);
    }
    [Fact]
    public void Migrate_FutureVersion_LoadsForwardCompatibleSettingsWithoutThrowing()
    {
        string rawJson = $$"""
            {
              "SettingsVersion": {{SettingsMigrator.CurrentVersion + 1}},
              "DynamicIslandWidth": 310
            }
            """;
        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);
        Assert.False(migrated);
        Assert.Equal(310, settings.DynamicIslandWidth);
    }

    [Fact]
    public void Migrate_Version14_AppendsAiUsageTabAndKeepsAiUsageWidget()
    {
        const string rawJson = """
            {
              "SettingsVersion": 14,
              "NavTabOrder": "Media,Secondary,Timer,AudioMixer,Camera",
              "VisibleNavTabs": "Media,Secondary,Timer,AudioMixer,Camera",
              "ExpandedWidget": "aiusage"
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.True(migrated);
        Assert.Equal(SettingsMigrator.CurrentVersion, settings.SettingsVersion);
        Assert.Equal("Media,Secondary,Timer,AudioMixer,Camera,AiUsage", settings.NavTabOrder);
        Assert.Equal("Media,Secondary,Timer,AudioMixer,Camera,AiUsage", settings.VisibleNavTabs);
        Assert.Equal("aiusage", settings.ExpandedWidget);
    }

    [Fact]
    public void CurrentSettings_PreserveExplicitAiUsageTabOptOut()
    {
        string rawJson = $$"""
            {
              "SettingsVersion": {{SettingsMigrator.CurrentVersion}},
              "NavTabOrder": "Media,Secondary,Timer,AudioMixer,Camera,AiUsage",
              "VisibleNavTabs": "Media,Secondary,Timer"
            }
            """;

        var (settings, migrated) = SettingsMigrator.Migrate(rawJson);

        Assert.False(migrated);
        Assert.Equal("Media,Secondary,Timer", settings.VisibleNavTabs);
    }
}
