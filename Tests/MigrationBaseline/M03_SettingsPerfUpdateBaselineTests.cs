using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M03_SettingsPerfUpdateBaselineTests
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    private const int VnPerfSelectionBackup = -2;
    private const int VnPerfSelectionCustom = -1;
    private const int VnPerfPresetEco = 0;
    private const int VnPerfPresetEveryday = 1;
    private const int VnPerfPresetBalanced = 2;
    private const int VnPerfPresetCount = 4;

    private sealed class TempWorkspace : IDisposable
    {
        public string Root { get; }

        public TempWorkspace(string prefix)
        {
            Root = Path.Combine(Path.GetTempPath(), $"vnotch-m03-{prefix}-{Guid.NewGuid():N}");
            Directory.CreateDirectory(Root);
        }

        public string FilePath(string relativeName) => Path.Combine(Root, relativeName);

        public void Dispose()
        {
            try
            {
                if (Directory.Exists(Root))
                {
                    Directory.Delete(Root, recursive: true);
                }
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    private static string ResolveGoldenPath(string fileName)
    {
        foreach (string seed in new[] { AppContext.BaseDirectory, Directory.GetCurrentDirectory() })
        {
            var dir = new DirectoryInfo(seed);
            while (dir != null)
            {
                string candidate = Path.Combine(dir.FullName, "tests", "golden", "m03-settings-perf-update", fileName);
                if (File.Exists(candidate))
                {
                    return candidate;
                }
                dir = dir.Parent;
            }
        }
        throw new FileNotFoundException($"Could not locate golden dataset file '{fileName}' under tests/golden/m03-settings-perf-update.");
    }

    private sealed class StubHttpHandler(Func<HttpRequestMessage, HttpResponseMessage> responder) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            return Task.FromResult(responder(request));
        }
    }

    private sealed class StubStartupManager(bool initialAutoStart = true) : IStartupManager
    {
        public bool Enabled { get; set; } = initialAutoStart;
        public bool IsAutoStartEnabled() => Enabled;
        public void SetAutoStart(bool enable) => Enabled = enable;
    }

    private sealed class StubChangelogUpdateService(
        string currentVersion,
        IReadOnlyDictionary<int, ReleaseHistoryPage> pages) : IUpdateService
    {
        public string CurrentVersion => currentVersion;
        public event EventHandler<UpdateInfo?>? UpdateCheckCompleted { add { } remove { } }
        public UpdateInfo? LatestUpdateInfo => null;
        public Task<UpdateInfo?> CheckForUpdatesAsync(bool includePrereleases = false, bool forceRefresh = false) => Task.FromResult<UpdateInfo?>(null);
        public Task<IReadOnlyList<UpdateInfo>> GetAllReleasesAsync() =>
            Task.FromResult<IReadOnlyList<UpdateInfo>>(pages.TryGetValue(1, out var p) ? p.Releases : Array.Empty<UpdateInfo>());
        public Task<ReleaseHistoryPage> GetChangelogPageAsync(int page, CancellationToken token) =>
            Task.FromResult(pages.TryGetValue(page, out var p) ? p : new ReleaseHistoryPage(Array.Empty<UpdateInfo>(), false));
        public Task<bool> DownloadAndInstallUpdateAsync(UpdateInfo updateInfo, IProgress<double>? progress = null, CancellationToken cancellationToken = default) =>
            Task.FromResult(false);
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 1. NotchSettings, LiquidGlassConfig, AiSubscriptions & DPAPI
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public void NotchSettings_ClampingAndAiColorHexValidation_MatchesBaseline()
    {
        var s = new NotchSettings
        {
            InteractionSoundVolume = -5.0,
            Width = 0,
            Height = 99999,
            DynamicIslandWidth = -10,
            DynamicIslandHeight = 10000,
            CornerRadius = -1,
            ClipboardCaptureDelay = 50,
            TranslationModelIdleMinutes = 99,
            TranslationCacheMinutes = 0,
            TranslationCacheEntries = 9999,
            TranslationGpuLayers = 999,
            TranslationThreads = -1,
            TranslationBatchThreads = 999,
            TranslationContextSize = 100,
            TranslationBatchSize = 9999,
            TranslationOutputTokens = 10,
            TranslationTemperaturePercent = 150,
            TranslationTopPPercent = 0,
            TranslationTopK = 500,
            TranslationTimeoutSeconds = 1,
            AiUsageBarHeight = 1,
            AiUsageMotionIntensity = 200,
            AiUsageCodexColor = "#12abef",
            AiUsageClaudeColor = "not-a-color"
        };

        Assert.Equal(0.0, s.InteractionSoundVolume);
        Assert.Equal(1, s.Width);
        Assert.Equal(8192, s.Height);
        Assert.Equal(1, s.DynamicIslandWidth);
        Assert.Equal(8192, s.DynamicIslandHeight);
        Assert.Equal(0, s.CornerRadius);
        Assert.Equal(100, s.ClipboardCaptureDelay);
        Assert.Equal(60, s.TranslationModelIdleMinutes);
        Assert.Equal(1, s.TranslationCacheMinutes);
        Assert.Equal(512, s.TranslationCacheEntries);
        Assert.Equal(128, s.TranslationGpuLayers);
        Assert.Equal(0, s.TranslationThreads);
        Assert.Equal(64, s.TranslationBatchThreads);
        Assert.Equal(2048, s.TranslationContextSize);
        Assert.Equal(512, s.TranslationBatchSize);
        Assert.Equal(128, s.TranslationOutputTokens);
        Assert.Equal(100, s.TranslationTemperaturePercent);
        Assert.Equal(1, s.TranslationTopPPercent);
        Assert.Equal(100, s.TranslationTopK);
        Assert.Equal(15, s.TranslationTimeoutSeconds);
        Assert.Equal(3, s.AiUsageBarHeight);
        Assert.Equal(100, s.AiUsageMotionIntensity);
        Assert.Equal("#12ABEF", s.AiUsageCodexColor);
        Assert.Equal("#D97757", s.AiUsageClaudeColor);

        s.InteractionSoundVolume = double.NaN;
        Assert.Equal(0.55, s.InteractionSoundVolume);
        s.InteractionSoundVolume = double.PositiveInfinity;
        Assert.Equal(0.55, s.InteractionSoundVolume);
        s.AiUsageCodexColor = "#GGGGGG";
        Assert.Equal("#00D491", s.AiUsageCodexColor);
        s.AiUsageClaudeColor = null!;
        Assert.Equal("#D97757", s.AiUsageClaudeColor);
        s.AiUsageBarHeight = 99;
        Assert.Equal(10, s.AiUsageBarHeight);
        s.AiUsageMotionIntensity = -5;
        Assert.Equal(0, s.AiUsageMotionIntensity);
    }

    [Fact]
    public void NotchSettings_CloneAndValueEquals_DeepCopiesAndComparesWithTolerance()
    {
        var original = new NotchSettings
        {
            SettingsVersion = 99,
            IsDirty = true,
            Opacity = 0.85,
            DebugWindowX = 120.0,
            LiquidGlassCustom = new LiquidGlassConfig { BlurAmount = 0.45, TargetFps = 120 },
            ExtensionData = new Dictionary<string, JsonElement>(StringComparer.Ordinal)
            {
                ["FutureKey"] = JsonDocument.Parse("{\"nested\":42}").RootElement.Clone()
            }
        };

        NotchSettings clone = original.Clone();
        Assert.False(clone.IsDirty);
        Assert.True(original.ValueEquals(clone));
        Assert.False(original.ValueEquals(null));

        clone.LiquidGlass.BlurAmount = 0.9;
        Assert.False(original.ValueEquals(clone));

        clone.LiquidGlass.BlurAmount = original.LiquidGlass.BlurAmount;
        clone.LiquidGlassCustom!.TargetFps = 60;
        Assert.False(original.ValueEquals(clone));

        clone.LiquidGlassCustom.TargetFps = 120;
        clone.Opacity = 0.85005; // within 0.0001 tolerance
        Assert.True(original.ValueEquals(clone));

        clone.Opacity = 0.8505; // outside 0.0001 tolerance
        Assert.False(original.ValueEquals(clone));

        clone.Opacity = 0.85;
        clone.ExtensionData!["FutureKey"] = JsonDocument.Parse("{\"nested\":99}").RootElement.Clone();
        Assert.False(original.ValueEquals(clone));

        // Top-level non-finite doubles use IEEE == (NaN != NaN)
        var nanA = new NotchSettings { DebugWindowX = double.NaN };
        var nanB = new NotchSettings { DebugWindowX = double.NaN };
        Assert.False(nanA.ValueEquals(nanB));
    }

    [Fact]
    public void NotchSettings_DpapiFields_EncryptOnSerializeAndDecryptOnDeserialize()
    {
        var original = new NotchSettings
        {
            SettingsVersion = SettingsMigrator.CurrentVersion,
            YouTubeApiKey = "yt-key-123",
            SpotlightOpenAIApiKey = "sk-test-openai",
            SpotlightGeminiApiKey = "gem-key",
            SpotlightClaudeApiKey = "claude-key",
            SpotlightDeepSeekApiKey = "ds-key",
            SpotifySpDc = "sp-dc-token"
        };

        string json = JsonSerializer.Serialize(original);
        using var doc = JsonDocument.Parse(json);
        foreach (string prop in new[]
        {
            nameof(NotchSettings.YouTubeApiKey),
            nameof(NotchSettings.SpotlightOpenAIApiKey),
            nameof(NotchSettings.SpotlightGeminiApiKey),
            nameof(NotchSettings.SpotlightClaudeApiKey),
            nameof(NotchSettings.SpotlightDeepSeekApiKey),
            nameof(NotchSettings.SpotifySpDc)
        })
        {
            string stored = doc.RootElement.GetProperty(prop).GetString()!;
            Assert.True(DataProtection.IsEncrypted(stored));
            Assert.StartsWith("enc:", stored, StringComparison.Ordinal);
        }

        var roundTripped = JsonSerializer.Deserialize<NotchSettings>(json)!;
        Assert.Equal("yt-key-123", roundTripped.YouTubeApiKey);
        Assert.Equal("sk-test-openai", roundTripped.SpotlightOpenAIApiKey);
        Assert.Equal("gem-key", roundTripped.SpotlightGeminiApiKey);
        Assert.Equal("claude-key", roundTripped.SpotlightClaudeApiKey);
        Assert.Equal("ds-key", roundTripped.SpotlightDeepSeekApiKey);
        Assert.Equal("sp-dc-token", roundTripped.SpotifySpDc);

        // Plaintext secret rejected directly by DpapiJsonConverter
        Assert.Throws<CryptographicException>(() =>
            JsonSerializer.Deserialize<NotchSettings>("""{"YouTubeApiKey":"plaintext-not-migrated"}"""));
        // Invalid ciphertext rejected by DpapiJsonConverter
        Assert.Throws<CryptographicException>(() =>
            JsonSerializer.Deserialize<NotchSettings>("""{"YouTubeApiKey":"enc:not-valid-base64!!!"}"""));
        // Empty string calls DpapiJsonConverter.Read (-> ""); JSON null bypasses converter (HandleNull=false -> null)
        var empty = JsonSerializer.Deserialize<NotchSettings>("""{"YouTubeApiKey":null,"SpotifySpDc":""}""")!;
        Assert.Null(empty.YouTubeApiKey);
        Assert.Equal("", empty.SpotifySpDc);
    }

    [Fact]
    public void LiquidGlassConfig_ValueEquals_HandlesToleranceAndNonFiniteConsistently()
    {
        var a = new LiquidGlassConfig();
        var b = a.Clone();
        Assert.True(a.ValueEquals(b));
        Assert.False(a.ValueEquals(null));

        b.BlurAmount = a.BlurAmount + 0.00005;
        Assert.True(a.ValueEquals(b));

        b.BlurAmount = a.BlurAmount + 0.001;
        Assert.False(a.ValueEquals(b));

        // Native LiquidGlassEquals uses allow_nan_equal = true
        var nan1 = new LiquidGlassConfig { BlurAmount = double.NaN, Refraction = double.PositiveInfinity };
        var nan2 = new LiquidGlassConfig { BlurAmount = double.NaN, Refraction = double.PositiveInfinity };
        Assert.True(nan1.ValueEquals(nan2));

        var negInf = new LiquidGlassConfig { Refraction = double.NegativeInfinity };
        Assert.False(nan1.ValueEquals(negInf));
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 2. SettingsMigrator & Legacy V0-V14 Golden Dataset
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public void SettingsMigrator_GoldenLegacyV0ThroughV14AndForwardV99_MatchExpected()
    {
        string goldenPath = ResolveGoldenPath("legacy-settings-v0-to-v14.json");
        using var doc = JsonDocument.Parse(File.ReadAllText(goldenPath));
        Assert.Equal(SettingsMigrator.CurrentVersion, doc.RootElement.GetProperty("schemaCurrentVersion").GetInt32());

        foreach (JsonElement testCase in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            string name = testCase.GetProperty("name").GetString()!;
            string rawInput = testCase.GetProperty("input").GetRawText();
            JsonElement expected = testCase.GetProperty("expected");

            var (settings, migrated) = SettingsMigrator.Migrate(rawInput);

            Assert.True(expected.GetProperty("SettingsVersion").GetInt32() == settings.SettingsVersion, $"[{name}] SettingsVersion");
            Assert.True(expected.GetProperty("Migrated").GetBoolean() == migrated, $"[{name}] Migrated");

            if (expected.TryGetProperty("NotchStyle", out var style))
                Assert.Equal(style.GetString(), settings.NotchStyle);
            if (expected.TryGetProperty("HoverZoneMargin", out var margin))
                Assert.Equal(margin.GetInt32(), settings.HoverZoneMargin);
            if (expected.TryGetProperty("MediaBlurBrightnessBoost", out var boost))
                Assert.Equal(boost.GetDouble(), settings.MediaBlurBrightnessBoost, 6);
            if (expected.TryGetProperty("DynamicIslandWidth", out var diW))
                Assert.Equal(diW.GetInt32(), settings.DynamicIslandWidth);
            if (expected.TryGetProperty("DynamicIslandHeight", out var diH))
                Assert.Equal(diH.GetInt32(), settings.DynamicIslandHeight);
            if (expected.TryGetProperty("EnableBlurEffects", out var blur))
                Assert.Equal(blur.GetBoolean(), settings.EnableBlurEffects);
            if (expected.TryGetProperty("AnimationFps", out var fps))
                Assert.Equal(fps.GetInt32(), settings.AnimationFps);
            if (expected.TryGetProperty("ReopenLastViewOnExpand", out var reopen))
                Assert.Equal(reopen.GetBoolean(), settings.ReopenLastViewOnExpand);
            if (expected.TryGetProperty("EnableWeather", out var weather))
                Assert.Equal(weather.GetBoolean(), settings.EnableWeather);
            if (expected.TryGetProperty("ManualCity", out var city))
                Assert.Equal(city.GetString(), settings.ManualCity);
            if (expected.TryGetProperty("EnableSpotlight", out var spotlight))
                Assert.Equal(spotlight.GetBoolean(), settings.EnableSpotlight);
            if (expected.TryGetProperty("EnableLocalOnlyMode", out var localOnly))
                Assert.Equal(localOnly.GetBoolean(), settings.EnableLocalOnlyMode);
            if (expected.TryGetProperty("AutoCheckUpdates", out var autoUpdate))
                Assert.Equal(autoUpdate.GetBoolean(), settings.AutoCheckUpdates);
            if (expected.TryGetProperty("EnableOnlineArtworkLookup", out var onlineArt))
                Assert.Equal(onlineArt.GetBoolean(), settings.EnableOnlineArtworkLookup);
            if (expected.TryGetProperty("EnableOnlineLyrics", out var onlineLyrics))
                Assert.Equal(onlineLyrics.GetBoolean(), settings.EnableOnlineLyrics);
            if (expected.TryGetProperty("EnableBrowserUrlInspection", out var browserUrl))
                Assert.Equal(browserUrl.GetBoolean(), settings.EnableBrowserUrlInspection);
            if (expected.TryGetProperty("EnablePrivacyIndicators", out var privacyInd))
                Assert.Equal(privacyInd.GetBoolean(), settings.EnablePrivacyIndicators);
            if (expected.TryGetProperty("EnableDiagnosticLogging", out var diagLog))
                Assert.Equal(diagLog.GetBoolean(), settings.EnableDiagnosticLogging);
            if (expected.TryGetProperty("EnableSpotlightHistory", out var spotHist))
                Assert.Equal(spotHist.GetBoolean(), settings.EnableSpotlightHistory);
            if (expected.TryGetProperty("EnableSpotifyCanvas", out var canvas))
                Assert.Equal(canvas.GetBoolean(), settings.EnableSpotifyCanvas);
            if (expected.TryGetProperty("AllowOnlineCanvas", out var onlineCanvas))
                Assert.Equal(onlineCanvas.GetBoolean(), settings.AllowOnlineCanvas);
            if (expected.TryGetProperty("SpotifyCanvasConsentVersion", out var consentVer))
                Assert.Equal(consentVer.GetInt32(), settings.SpotifyCanvasConsentVersion);
            if (expected.TryGetProperty("NavTabOrder", out var navOrder))
                Assert.Equal(navOrder.GetString(), settings.NavTabOrder);
            if (expected.TryGetProperty("VisibleNavTabs", out var visTabs))
                Assert.Equal(visTabs.GetString(), settings.VisibleNavTabs);

            if (expected.TryGetProperty("HasPaxSenixExtensionRemoved", out var paxRemoved) && paxRemoved.GetBoolean())
                Assert.True(settings.ExtensionData == null || !settings.ExtensionData.ContainsKey("PaxSenixApiKey"));

            if (expected.TryGetProperty("PreservesUnknownExtensionData", out var preservesExt) && preservesExt.GetBoolean())
            {
                Assert.NotNull(settings.ExtensionData);
                Assert.Equal("preserve-me", settings.ExtensionData!["FutureFlag"].GetString());
            }
        }
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("   \r\n  ")]
    [InlineData("null")]
    [InlineData("[1, 2, 3]")]
    [InlineData("{invalid json")]
    [InlineData("""{"SettingsVersion": -1}""")]
    public void SettingsMigrator_InvalidAndNullInputs_ThrowJsonException(string? rawJson)
    {
        Assert.ThrowsAny<JsonException>(() => SettingsMigrator.Migrate(rawJson!));
    }

    [Fact]
    public void SettingsMigrator_PlaintextCredentials_AreProtectedDuringMigration()
    {
        string json = """
        {
          "SettingsVersion": 15,
          "YouTubeApiKey": "plain-yt",
          "SpotifySpDc": "plain-spdc",
          "EnableSpotifyCanvas": true,
          "AllowOnlineCanvas": false,
          "SpotifyCanvasConsentVersion": 0
        }
        """;

        var (settings, migrated) = SettingsMigrator.Migrate(json);
        Assert.True(migrated);
        Assert.Equal("plain-yt", settings.YouTubeApiKey);
        Assert.Equal("plain-spdc", settings.SpotifySpDc);
        Assert.False(settings.EnableSpotifyCanvas);
        Assert.False(settings.AllowOnlineCanvas);
        Assert.Equal(0, settings.SpotifyCanvasConsentVersion);
    }

    [Theory]
    [InlineData("", "AiUsage", "AiUsage")]
    [InlineData("Media,Timer", "AiUsage", "Media,Timer,AiUsage")]
    [InlineData("Media, aiusage ,Timer", "AiUsage", "Media, aiusage ,Timer")]
    [InlineData("Media,Timer, ", "AiUsage", "Media,Timer,AiUsage")]
    [InlineData("Media", "", "Media")]
    public void SettingsMigrator_AppendCsvTokenIfMissing_HandlesEmptyCaseAndDuplicates(string csv, string token, string expected)
    {
        Assert.Equal(expected, SettingsMigrator.AppendCsvTokenIfMissing(csv, token));
    }

    [Fact]
    public async Task SettingsMigrator_ConcurrentMigrations_AreThreadSafeAndDeterministic()
    {
        string v0Json = File.ReadAllText(ResolveGoldenPath("legacy-settings-v0-to-v14.json"));
        using var doc = JsonDocument.Parse(v0Json);
        string input = doc.RootElement.GetProperty("cases")[0].GetProperty("input").GetRawText();

        var tasks = Enumerable.Range(0, 16).Select(_ => Task.Run(() =>
        {
            for (int i = 0; i < 20; i++)
            {
                var (s, migrated) = SettingsMigrator.Migrate(input);
                Assert.True(migrated);
                Assert.Equal(15, s.SettingsVersion);
                Assert.Equal(260, s.DynamicIslandWidth);
                Assert.Equal("Media,Timer,AiUsage", s.NavTabOrder);
            }
        }));

        await Task.WhenAll(tasks);
    }

    [Fact]
    public void SettingsMigrator_NativeExports_HandleInvalidArgsAndBoundaries()
    {
        Assert.Equal(VnErrInvalidArg, SettingsStoreSafeHandle.TryMigrateJson("{not-json", out _));
        Assert.Equal(VnErrInvalidArg, SettingsStoreSafeHandle.TryExecuteStatelessCommand(0xFFFF, ReadOnlySpan<byte>.Empty, out _));

        const string legacyV0 = "{\"SchemaVersion\":0,\"EnableSpotifyCanvas\":true}";
        Assert.Equal(VnOk, SettingsStoreSafeHandle.TryMigrateJson(legacyV0, out string? migratedJson));
        Assert.NotNull(migratedJson);
        using var doc = JsonDocument.Parse(migratedJson!);
        Assert.True(doc.RootElement.GetProperty("migrated").GetBoolean());
        Assert.False(doc.RootElement.GetProperty("settings").GetProperty("EnableSpotifyCanvas").GetBoolean());
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 3. SettingsService (Store, Normalization, Backup, Quarantine, Export/Import)
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public void SettingsService_LoadMissingFile_CreatesDefaultsAndCachesByStamp()
    {
        using var ws = new TempWorkspace("load-missing");
        string settingsPath = ws.FilePath("settings.json");
        var warnings = new List<string>();

        using var service = new SettingsService(settingsPath, warnings.Add);
        NotchSettings first = service.Load();
        Assert.True(File.Exists(settingsPath));
        Assert.Equal(SettingsMigrator.CurrentVersion, first.SettingsVersion);
        Assert.Empty(warnings);

        first.Width = 999; // mutate caller copy; cache must stay isolated
        NotchSettings second = service.Load();
        Assert.NotEqual(999, second.Width);
        Assert.Equal(230, second.Width);
    }

    [Fact]
    public void SettingsService_Load_NormalizesOutOfRangeFieldsAndCleansCityAndLanguage()
    {
        using var ws = new TempWorkspace("normalize");
        string settingsPath = ws.FilePath("settings.json");

        string dirtyJson = """
        {
          "SettingsVersion": 15,
          "Width": 20,
          "Height": 999,
          "CornerRadius": 999,
          "DynamicIslandWidth": 9999,
          "DynamicIslandHeight": 999,
          "NotificationDuration": 100,
          "AnimationFps": 9999,
          "SpotifyCanvasBrightness": 0.01,
          "Opacity": 0.01,
          "AnimationSpeed": 9.0,
          "HoverExpandDelay": 9999,
          "HoverCollapseDelay": 10,
          "HoverZoneMargin": 500,
          "IdleAutoHideDelay": 0,
          "MediaBlurBrightnessBoost": 9.0,
          "MediaBlurDarkOverlay": 2.0,
          "CompactExpandMultiplier": 0.2,
          "MediumExpandMultiplier": 9.0,
          "LargeExpandMultiplier": 9.0,
          "SpotlightAiWordsPerSecond": 1,
          "GpuPreference": 9,
          "ProcessPriority": "  hIgH  ",
          "Language": "en/bad",
          "ManualCity": "  Ho\u0007 Chi\n Minh  ",
          "LiquidGlass": {
            "BlurAmount": 5.0,
            "CornerRadius": 200,
            "TargetFps": 999
          },
          "LiquidGlassCustom": {
            "ZRadius": 0.001,
            "ShadowSpread": 999
          }
        }
        """;
        File.WriteAllText(settingsPath, dirtyJson);

        using var service = new SettingsService(settingsPath, _ => { });
        NotchSettings loaded = service.Load();

        Assert.Equal(100, loaded.Width);
        Assert.Equal(200, loaded.Height);
        Assert.Equal(50, loaded.CornerRadius);
        Assert.Equal(110, loaded.DynamicIslandWidth); // RoundToEven(100*1.12/10)*10
        Assert.Equal(40, loaded.DynamicIslandHeight);
        Assert.Equal(1000, loaded.NotificationDuration);
        Assert.Equal(AnimationConfig.MaxFps, loaded.AnimationFps);
        Assert.Equal(0.2, loaded.SpotifyCanvasBrightness);
        Assert.Equal(0.1, loaded.Opacity);
        Assert.Equal(2.0, loaded.AnimationSpeed);
        Assert.Equal(500, loaded.HoverExpandDelay);
        Assert.Equal(100, loaded.HoverCollapseDelay);
        Assert.Equal(100, loaded.HoverZoneMargin);
        Assert.Equal(1, loaded.IdleAutoHideDelay);
        Assert.Equal(2.0, loaded.MediaBlurBrightnessBoost);
        Assert.Equal(1.0, loaded.MediaBlurDarkOverlay);
        Assert.Equal(1.0, loaded.CompactExpandMultiplier);
        Assert.Equal(2.6, loaded.MediumExpandMultiplier);
        Assert.Equal(4.0, loaded.LargeExpandMultiplier);
        Assert.Equal(2, loaded.SpotlightAiWordsPerSecond);
        Assert.Equal(2, loaded.GpuPreference);
        // ProcessPriorityPolicy does not trim leading/trailing spaces; "  hIgH  " falls back to "Normal"
        Assert.Equal("Normal", loaded.ProcessPriority);
        Assert.Equal("High", ProcessPriorityPolicy.Normalize("hIgH"));
        Assert.Equal("en", loaded.Language);
        Assert.Equal("Ho Chi Minh", loaded.ManualCity);
        Assert.Equal(1.0, loaded.LiquidGlass.BlurAmount);
        Assert.Equal(50, loaded.LiquidGlass.CornerRadius);
        Assert.Equal(240, loaded.LiquidGlass.TargetFps);
        Assert.NotNull(loaded.LiquidGlassCustom);
        Assert.Equal(0.05, loaded.LiquidGlassCustom!.ZRadius);
        Assert.Equal(40, loaded.LiquidGlassCustom.ShadowSpread);
    }

    [Fact]
    public void SettingsService_Load_QuarantinesCorruptJsonAndRecoversBadDpapiKey()
    {
        using var ws = new TempWorkspace("quarantine");
        string settingsPath = ws.FilePath("settings.json");
        var warnings = new List<string>();

        File.WriteAllText(settingsPath, "{corrupt json");
        using (var service = new SettingsService(settingsPath, warnings.Add))
        {
            NotchSettings recovered = service.Load();
            Assert.False(recovered.EnableBrowserUrlInspection);
            Assert.Single(Directory.GetFiles(ws.Root, "settings.corrupt-*.json"));
        }

        // Bad DPAPI key recovery preserves valid preferences and warns once
        string goodProtected = DataProtection.Protect("valid-openai-secret");
        string partialCorrupt = $$"""
        {
          "SettingsVersion": 15,
          "Width": 310,
          "YouTubeApiKey": "enc:INVALID_BASE64_DATA!!!",
          "SpotlightOpenAIApiKey": "{{goodProtected}}"
        }
        """;
        File.WriteAllText(settingsPath, partialCorrupt);
        warnings.Clear();

        using (var service = new SettingsService(settingsPath, warnings.Add))
        {
            NotchSettings recovered = service.Load();
            Assert.Single(warnings);
            Assert.Equal(310, recovered.Width);
            Assert.Equal("", recovered.YouTubeApiKey);
            Assert.Equal("valid-openai-secret", recovered.SpotlightOpenAIApiKey);
        }
    }

    [Fact]
    public void SettingsService_BackupFilenamePatterns_MatchGoldenDataset()
    {
        using var doc = JsonDocument.Parse(File.ReadAllText(ResolveGoldenPath("backup-filename-patterns.json")));
        foreach (JsonElement valid in doc.RootElement.GetProperty("valid").EnumerateArray())
        {
            string pattern = valid.GetString()!;
            Assert.True(SettingsService.IsGeneratedSettingsBackup(pattern), $"Expected valid backup pattern: {pattern}");
        }
        foreach (JsonElement invalid in doc.RootElement.GetProperty("invalid").EnumerateArray())
        {
            string pattern = invalid.GetString()!;
            Assert.False(SettingsService.IsGeneratedSettingsBackup(pattern), $"Expected invalid backup pattern: {pattern}");
        }
    }

    [Fact]
    public void SettingsService_Save_DeduplicatesUnchangedBackupsAndPrunesBeyondTen()
    {
        using var ws = new TempWorkspace("backup-prune");
        string settingsPath = ws.FilePath("settings.json");
        using var service = new SettingsService(settingsPath, _ => { });

        var s = service.Load();
        // Saving identical serialized state twice must not create duplicate backups
        service.Save(s);
        int afterFirst = Directory.GetFiles(ws.Root, "settings.bak-*.json").Length;
        service.Save(s);
        int afterSecond = Directory.GetFiles(ws.Root, "settings.bak-*.json").Length;
        Assert.Equal(afterFirst, afterSecond);

        // Saving 14 distinct mutations must prune rolling backups to MaxSettingsBackups (10)
        for (int i = 0; i < 14; i++)
        {
            s.Width = 200 + i;
            service.Save(s);
        }

        string[] backups = Directory.GetFiles(ws.Root, "settings.bak-*.json");
        Assert.Equal(10, backups.Length);
    }

    [Fact]
    public void SettingsService_ExportAndImport_StripsCredentialsRevokesConsentAndChecksRestart()
    {
        using var ws = new TempWorkspace("export-import");
        string settingsPath = ws.FilePath("settings.json");
        string exportPath = ws.FilePath("nested/export.vns");
        using var service = new SettingsService(settingsPath, _ => { });

        var current = new NotchSettings
        {
            Width = 300,
            GpuPreference = 0,
            ProcessPriority = "Normal",
            EnableAiUsageMonitoring = true,
            CodexUsageExecutable = "C:\\tools\\codex.exe",
            YouTubeApiKey = "local-yt-secret",
            SpotlightOpenAIApiKey = "local-openai-secret",
            EnableSpotifyCanvas = true,
            AllowOnlineCanvas = true,
            SpotifyCanvasConsentVersion = 1
        };

        service.ExportSettingsToFile(exportPath, current);
        string exportedJson = File.ReadAllText(exportPath);
        using (var doc = JsonDocument.Parse(exportedJson))
        {
            Assert.Equal("vns", doc.RootElement.GetProperty("format").GetString());
            Assert.Equal(1, doc.RootElement.GetProperty("fileVersion").GetInt32());
            JsonElement inner = doc.RootElement.GetProperty("settings");
            Assert.False(inner.TryGetProperty(nameof(NotchSettings.YouTubeApiKey), out _));
            Assert.False(inner.TryGetProperty(nameof(NotchSettings.SpotlightOpenAIApiKey), out _));
            Assert.False(inner.TryGetProperty(nameof(NotchSettings.CodexUsageExecutable), out _));
            Assert.False(inner.GetProperty(nameof(NotchSettings.EnableSpotifyCanvas)).GetBoolean());
        }

        // Import tampered envelope trying to smuggle credentials & executable & consent & GPU change
        string tamperedVns = """
        {
          "format": "vns",
          "settings": {
            "SettingsVersion": 14,
            "Width": 420,
            "GpuPreference": 2,
            "ProcessPriority": "High",
            "YouTubeApiKey": "attacker-key",
            "CodexUsageExecutable": "evil.exe",
            "EnableAiUsageMonitoring": false,
            "EnableSpotifyCanvas": true,
            "AllowOnlineCanvas": true,
            "SpotifyCanvasConsentVersion": 1,
            "NavTabOrder": "Media,Timer"
          }
        }
        """;
        string tamperedPath = ws.FilePath("tampered.vns");
        File.WriteAllText(tamperedPath, tamperedVns);

        var (imported, requiresRestart) = service.ImportSettingsFromFile(tamperedPath, current);
        Assert.True(requiresRestart);
        Assert.Equal(420, imported.Width);
        Assert.Equal("local-yt-secret", imported.YouTubeApiKey);
        Assert.Equal("local-openai-secret", imported.SpotlightOpenAIApiKey);
        Assert.Equal("C:\\tools\\codex.exe", imported.CodexUsageExecutable);
        Assert.True(imported.EnableAiUsageMonitoring);
        Assert.False(imported.EnableSpotifyCanvas);
        Assert.False(imported.AllowOnlineCanvas);
        Assert.Equal(0, imported.SpotifyCanvasConsentVersion);
        Assert.Equal("Media,Timer,AiUsage", imported.NavTabOrder);

        Assert.False(SettingsService.CheckRequiresRestart(current, current.Clone()));
        Assert.False(SettingsService.CheckRequiresRestart(current, null));
    }

    [Fact]
    public void SettingsService_ImportOversizedPayload_ThrowsInvalidOperationException()
    {
        string hugeNonWhitespace = "{\"a\":\"" + new string('a', 2 * 1024 * 1024) + "\"}";
        Assert.Throws<InvalidOperationException>(() => SettingsService.ImportSettingsFromString(hugeNonWhitespace));
        // Whitespace-only payloads fail IsNullOrWhiteSpace before the 2 MB length check
        string hugeWhitespace = new(' ', (2 * 1024 * 1024) + 16);
        Assert.Throws<JsonException>(() => SettingsService.ImportSettingsFromString(hugeWhitespace));
        Assert.Throws<JsonException>(() => SettingsService.ImportSettingsFromString("   "));
        Assert.Throws<JsonException>(() => SettingsService.ImportSettingsFromString("[1,2,3]"));
    }

    [Fact]
    public async Task SettingsService_RepeatedOpenSaveDisposeCycles_AndConcurrentSaves_Succeed()
    {
        using var ws = new TempWorkspace("lifecycle");
        string settingsPath = ws.FilePath("settings.json");

        for (int cycle = 0; cycle < 15; cycle++)
        {
            await using var service = new SettingsService(settingsPath, _ => { });
            NotchSettings s = service.Load();
            s.Width = 220 + cycle;
            await service.SaveAsync(s);
        }

        using (var concurrent = new SettingsService(settingsPath, _ => { }))
        {
            var tasks = Enumerable.Range(0, 12).Select(i => Task.Run(async () =>
            {
                var snap = concurrent.Load();
                snap.Height = 30 + (i % 10);
                await concurrent.SaveAsync(snap);
            }));
            await Task.WhenAll(tasks);

            var finalSettings = concurrent.Load();
            Assert.InRange(finalSettings.Height, 30, 39);
            concurrent.Dispose();
            Assert.Throws<ObjectDisposedException>(() => concurrent.Load());
            await Assert.ThrowsAsync<ObjectDisposedException>(() => concurrent.SaveAsync(finalSettings));
        }
    }

    [Fact]
    public void SettingsService_NativeExports_ValidateNullAndBufferBoundaries()
    {
        Assert.False(SettingsStoreSafeHandle.CheckRequiresRestart(0, "Normal", 0, "Normal"));
        Assert.True(SettingsStoreSafeHandle.CheckRequiresRestart(1, "Normal", 0, "Normal"));
        Assert.False(SettingsStoreSafeHandle.IsGeneratedBackupName(string.Empty));
        Assert.True(SettingsStoreSafeHandle.IsGeneratedBackupName("settings.bak-20261126-082323-000.json"));

        string longCityWithLeadingSpaces = "  " + new string('A', 150) + "  ";
        string longCityNoLeadingSpaces = new string('B', 150);
        Assert.Equal(new string('A', 150), M05Native.CleanWeatherCity(longCityWithLeadingSpaces));
        Assert.Equal(new string('B', 150), M05Native.CleanWeatherCity(longCityNoLeadingSpaces));
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 4. SettingsEditSession
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public void SettingsEditSession_RepeatedPreviewCommitRevertResetCycles_IsolateSnapshots()
    {
        var initial = new NotchSettings { Width = 230, Opacity = 0.9 };
        var session = new SettingsEditSession(initial);

        for (int i = 0; i < 20; i++)
        {
            var preview = session.Applied;
            Assert.False(session.Preview(preview));

            preview.Width = 250 + i;
            Assert.True(session.Preview(preview));
            Assert.Equal(250 + i, session.Applied.Width);
            Assert.Equal(230 + (i > 0 ? i - 1 : 0), session.Baseline.Width);

            var reverted = session.Revert();
            Assert.Equal(session.Baseline.Width, reverted.Width);
            Assert.Equal(session.Baseline.Width, session.Applied.Width);

            preview.Width = 230 + i;
            session.Commit(preview);
            session.Reset(preview);
            Assert.Equal(230 + i, session.Baseline.Width);
            Assert.Equal(230 + i, session.Applied.Width);
        }

        var invisible = session.CommitInvisibleMode(true);
        Assert.True(invisible.InvisibleMode);
        var cppNotice = session.CommitCpp26NoticeSeen();
        Assert.True(cppNotice.HasSeenCpp26Notice);

        session.EnsureCustomGlass(new LiquidGlassConfig { BlurAmount = 0.77 });
        Assert.NotNull(session.Applied.LiquidGlassCustom);
        Assert.Equal(0.77, session.Applied.LiquidGlassCustom!.BlurAmount);
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 5. SettingsSearchMatcher & Native Search Batch
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public unsafe void SettingsSearchMatcher_GoldenQueries_MatchExpectedNormalizationScoringAndRanking()
    {
        using var doc = JsonDocument.Parse(File.ReadAllText(ResolveGoldenPath("search-queries.json")));

        foreach (JsonElement item in doc.RootElement.GetProperty("normalizationCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(expected, SettingsSearchMatcher.Normalize(input));
        }

        foreach (JsonElement item in doc.RootElement.GetProperty("matchCases").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            string normTitle = SettingsSearchMatcher.Normalize(item.GetProperty("title").GetString());
            string normContent = SettingsSearchMatcher.Normalize(item.GetProperty("content").GetString());
            string normSection = SettingsSearchMatcher.Normalize(item.GetProperty("section").GetString());
            string normCombined = string.IsNullOrEmpty(normSection) ? normContent : $"{normSection} {normContent}";
            string normQuery = SettingsSearchMatcher.Normalize(item.GetProperty("query").GetString());
            bool allowFuzzy = item.GetProperty("allowFuzzy").GetBoolean();
            bool expectedMatch = item.GetProperty("expectedMatch").GetBoolean();

            int score = SettingsSearchMatcher.GetRowMatchScore(normTitle, normContent, normCombined, normQuery, allowFuzzy);
            Assert.True((score > 0) == expectedMatch, $"[{name}] score={score}, expectedMatch={expectedMatch}");
        }

        // Batch evaluate order via SettingsSearchNative ABI 2.2
        JsonElement batch = doc.RootElement.GetProperty("batchOrderCase");
        string batchQuery = SettingsSearchNative.NormalizeUtf8(batch.GetProperty("query").GetString()!);
        JsonElement rowsJson = batch.GetProperty("rows");
        int rowCount = rowsJson.GetArrayLength();

        using var arenaStream = new MemoryStream();
        var spans = new SettingsStoreSafeHandle.VnSettingsSearchRowSpan[rowCount];
        for (int i = 0; i < rowCount; i++)
        {
            byte[] tBytes = Encoding.UTF8.GetBytes(SettingsSearchNative.NormalizeUtf8(rowsJson[i].GetProperty("title").GetString()));
            byte[] cBytes = Encoding.UTF8.GetBytes(SettingsSearchNative.NormalizeUtf8(rowsJson[i].GetProperty("content").GetString()));
            string sec = SettingsSearchNative.NormalizeUtf8(rowsJson[i].GetProperty("section").GetString());
            byte[] combinedBytes = Encoding.UTF8.GetBytes(string.IsNullOrEmpty(sec)
                ? Encoding.UTF8.GetString(cBytes)
                : $"{sec} {Encoding.UTF8.GetString(cBytes)}");

            int tOff = (int)arenaStream.Position;
            arenaStream.Write(tBytes);
            int cOff = (int)arenaStream.Position;
            arenaStream.Write(cBytes);
            int mOff = (int)arenaStream.Position;
            arenaStream.Write(combinedBytes);
            spans[i] = new SettingsStoreSafeHandle.VnSettingsSearchRowSpan
            {
                TitleOffset = tOff,
                TitleLen = tBytes.Length,
                ContentOffset = cOff,
                ContentLen = cBytes.Length,
                CombinedOffset = mOff,
                CombinedLen = combinedBytes.Length,
            };
        }

        byte[] arenaBytes = arenaStream.ToArray();
        byte[] queryUtf8 = Encoding.UTF8.GetBytes(batchQuery);
        var results = new SettingsStoreSafeHandle.VnSettingsSearchMatchResult[16];
        int rcBatch = SettingsSearchNative.EvalBatch(arenaBytes, spans, queryUtf8, results, out int matchCount);
        Assert.Equal(VnOk, rcBatch);

        int[] expectedOrder = batch.GetProperty("expectedRowIndices").EnumerateArray().Select(e => e.GetInt32()).ToArray();
        Assert.Equal(expectedOrder.Length, matchCount);
        Assert.Equal(expectedOrder, results.Take(matchCount).Select(r => r.RowIndex).ToArray());
    }

    [Fact]
    public void SettingsSearchMatcher_HugeBatchOver512AndHugeString_RespectNativeCapsAndBufferSizing()
    {
        string huge = string.Join(" ", Enumerable.Repeat("LiquidGlassBlur", 1024));
        string normalizedHuge = SettingsSearchMatcher.Normalize(huge);
        Assert.False(string.IsNullOrEmpty(normalizedHuge));

        const int rowCount = 1024;
        byte[] rowArena = "blur"u8.ToArray();
        var rows = Enumerable.Repeat(new SettingsStoreSafeHandle.VnSettingsSearchRowSpan
        {
            TitleOffset = 0,
            TitleLen = 4,
            ContentOffset = 0,
            ContentLen = 4,
            CombinedOffset = 0,
            CombinedLen = 4
        }, rowCount).ToArray();

        var smallOut = new SettingsStoreSafeHandle.VnSettingsSearchMatchResult[8];
        int rc = SettingsSearchNative.EvalBatch(rowArena, rows, "blur"u8, smallOut, out int matchCount);
        Assert.Equal(VnErrBufferTooSmall, rc);
        Assert.Equal(512, matchCount);

        var fullOut = new SettingsStoreSafeHandle.VnSettingsSearchMatchResult[matchCount];
        rc = SettingsSearchNative.EvalBatch(rowArena, rows, "blur"u8, fullOut, out int fullCount);
        Assert.Equal(VnOk, rc);
        Assert.Equal(512, fullCount);
        Assert.Equal(0, fullOut[0].RowIndex);
        Assert.Equal(7, fullOut[7].RowIndex);
    }

    [Fact]
    public async Task SettingsSearchMatcher_ConcurrentSearches_ProduceDeterministicScores()
    {
        string normTitle = SettingsSearchMatcher.Normalize("Độ mờ Kính Lỏng");
        string normContent = SettingsSearchMatcher.Normalize("Điều chỉnh độ mờ và khúc xạ");
        string normCombined = $"{normTitle} {normContent}";
        string normQuery = SettingsSearchMatcher.Normalize("kinh long");
        int expectedScore = SettingsSearchMatcher.GetRowMatchScore(normTitle, normContent, normCombined, normQuery);
        Assert.True(expectedScore > 0);

        var tasks = Enumerable.Range(0, 16).Select(_ => Task.Run(() =>
        {
            for (int i = 0; i < 50; i++)
            {
                Assert.True(SettingsSearchMatcher.IsMatch("Độ mờ Kính Lỏng", "kinh long"));
                Assert.Equal(expectedScore, SettingsSearchMatcher.GetRowMatchScore(normTitle, normContent, normCombined, normQuery));
            }
        }));

        await Task.WhenAll(tasks);
    }

    [Fact]
    public void SettingsSearchMatcher_NativeExports_HandleInvalidArgsAndSmallBuffers()
    {
        Assert.Equal(string.Empty, SettingsSearchNative.NormalizeUtf8(null));
        Assert.Equal("hello world", SettingsSearchNative.NormalizeUtf8("  Hello   World  "));
        Assert.Equal(0, SettingsSearchNative.MatchUtf8(0, null, null, null, "query", false));
        Assert.Equal(VnOk, SettingsSearchNative.EvalBatch(
            ReadOnlySpan<byte>.Empty,
            ReadOnlySpan<SettingsStoreSafeHandle.VnSettingsSearchRowSpan>.Empty,
            ReadOnlySpan<byte>.Empty,
            Span<SettingsStoreSafeHandle.VnSettingsSearchMatchResult>.Empty,
            out int written));
        Assert.Equal(0, written);
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 6. PerformancePresets & PerformancePresetSession
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public void PerformancePresets_ApplyAndMatch_CoverAllPresetsAndCustomFallback()
    {
        Assert.Equal(4, PerformancePresetCatalog.All.Count);

        var glassStart = new PerfMonitorSafeHandle.VnPerformancePresetStateV2
        {
            IsLiquidGlass = 1,
            UseGpuRefraction = 1,
            UseUltimateGpu = 0,
            GlassTargetFps = 60,
            AnimationFps = 144
        };

        for (int presetId = 0; presetId < VnPerfPresetCount; presetId++)
        {
            Assert.Equal(VnOk, PerfMonitorSafeHandle.ApplyPresetV2(presetId, in glassStart, out var applied));
            Assert.Equal(VnOk, PerfMonitorSafeHandle.MatchPresetV2(in applied, out int matched));
            Assert.Equal(presetId, matched);

            if (presetId is VnPerfPresetEco or VnPerfPresetEveryday)
            {
                Assert.Equal((byte)0, applied.IsLiquidGlass);
                Assert.Equal((byte)0, applied.UseGpuRefraction);
                Assert.Equal((byte)0, applied.UseUltimateGpu);
            }
            else
            {
                Assert.Equal((byte)1, applied.IsLiquidGlass);
                Assert.Equal((byte)1, applied.UseGpuRefraction);
            }
        }

        var custom = glassStart;
        custom.AnimationFps = 165;
        Assert.Equal(VnOk, PerfMonitorSafeHandle.MatchPresetV2(in custom, out int customMatch));
        Assert.Equal(VnPerfSelectionCustom, customMatch);
    }

    [Fact]
    public void PerformancePresets_RecommendHardwareTier_ReturnsValidPresetId()
    {
        int tier = PerformancePresetCatalog.QueryRecommendedHardwareTier();
        Assert.True(PerformancePresetCatalog.IsValidPresetId(tier));
        Assert.Equal(tier, PerformancePresetCatalog.QueryRecommendedHardwareTier());
    }

    [Fact]
    public async Task PerformancePresetSession_ApplyBackupAndRollback_PersistAndRestoreSecrets()
    {
        using var ws = new TempWorkspace("perf-presets");
        string settingsPath = ws.FilePath("settings.json");
        using var settingsService = new SettingsService(settingsPath, _ => { });
        var appService = new SettingsApplicationService(settingsService, new StubStartupManager());

        var initial = new NotchSettings
        {
            Width = 265,
            AnimationFps = 165,
            NotchStyle = "liquid-glass",
            YouTubeApiKey = "secret-during-session",
            EnableSpotifyCanvas = true,
            AllowOnlineCanvas = true,
            SpotifyCanvasConsentVersion = 1
        };
        await appService.ApplyAsync(initial);

        var session = new PerformancePresetSession
        {
            BackupFilePathOverride = ws.FilePath(PerformancePresetCatalog.BackupFileName)
        };

        Assert.True(session.TryPreparePresetSelection(
            VnPerfPresetEco, appService, initial,
            out NotchSettings ecoSnapshot, out bool capturedBackup));
        Assert.True(capturedBackup);
        Assert.True(session.HasUserBackup);
        Assert.True(File.Exists(session.BackupFilePathOverride));
        Assert.Equal("default", ecoSnapshot.NotchStyle);
        Assert.Equal(60, ecoSnapshot.AnimationFps);
        session.CommitPresetApplied(ecoSnapshot);
        Assert.Equal(VnPerfPresetEco, session.ResolveActiveSelection(ecoSnapshot));

        // Rollback preserves live secrets and restores original performance fields
        Assert.True(session.TryPrepareRollback(appService, ecoSnapshot, out NotchSettings restored));
        Assert.Equal(265, restored.Width);
        Assert.Equal(165, restored.AnimationFps);
        Assert.Equal("liquid-glass", restored.NotchStyle);
        Assert.Equal("secret-during-session", restored.YouTubeApiKey);
        session.CommitRollbackApplied(restored);
        Assert.Equal(VnPerfSelectionBackup, session.ResolveActiveSelection(restored));

        // Fresh session loads backup from disk .vns envelope and merges live secrets/consent
        var reloadedSession = new PerformancePresetSession
        {
            BackupFilePathOverride = session.BackupFilePathOverride
        };
        reloadedSession.EnsureDiskBackupLoaded(appService, ecoSnapshot);
        Assert.True(reloadedSession.HasUserBackup);
        Assert.True(reloadedSession.TryPrepareRollback(appService, initial, out NotchSettings restoredFromDisk));
        Assert.Equal("secret-during-session", restoredFromDisk.YouTubeApiKey);
        Assert.True(restoredFromDisk.EnableSpotifyCanvas);
    }

    [Fact]
    public void PerformancePresets_NativeExports_RejectNullPointersAndInvalidIds()
    {
        var state = new PerfMonitorSafeHandle.VnPerformancePresetStateV2();
        Assert.Equal(VnErrInvalidArg, PerfMonitorSafeHandle.ApplyPresetV2(-1, in state, out _));
        Assert.Equal(VnErrInvalidArg, PerfMonitorSafeHandle.ApplyPresetV2(99, in state, out _));
        Assert.Equal(VnOk, PerfMonitorSafeHandle.DecideSelectionV2(in state, 0, -1, out int activeItem, out _));
        Assert.True(activeItem == -1 || PerformancePresetCatalog.IsValidPresetId(activeItem));
        Assert.Equal(VnOk, PerfMonitorSafeHandle.RecommendHardwareTier(out int tier));
        Assert.True(PerformancePresetCatalog.IsValidPresetId(tier));
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 7. PerformanceDiagnosticService, SystemResourceSampling & GpuMonitorService
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public void PerformanceDiagnosticService_HeadlessSnapshotLogsAndVerboseCapture_BehaveDeterministically()
    {
        var diag = new PerformanceDiagnosticService(subscribeToRuntimeLog: false);
        PerformanceDebugSnapshot snap = diag.SampleSnapshot(fps: 120, hz: 120, frameTimeMs: 8.3, netDown: 1024, netUp: 512);
        Assert.Equal(120, snap.Fps);
        Assert.Equal(120, snap.RefreshRateHz);
        Assert.True(snap.GlobalRamTotalBytes > 0);
        Assert.True(snap.ProcessThreadCount >= 1);
        Assert.True(snap.ProcessHandleCount >= 1);

        // Diagnostic logs capped at 200
        for (int i = 0; i < 250; i++)
            diag.AddLog(PerformanceHealthLevel.Nominal, "TEST", $"entry-{i}");
        Assert.Equal(200, diag.GetRecentLogs().Count);
        diag.ClearLogs();
        Assert.Single(diag.GetRecentLogs());

        // Service logs capped at 500; Info filtered unless verbose capture active
        diag.ClearServiceLogs();
        diag.CaptureRuntimeLogEntry(LogLevel.Info, "IGNORED", "should be filtered");
        Assert.Single(diag.GetRecentServiceLogs());

        using (diag.BeginVerboseServiceLogCapture())
        {
            diag.CaptureRuntimeLogEntry(LogLevel.Info, "CAPTURED", "should appear");
            Assert.Equal(2, diag.GetRecentServiceLogs().Count);
        }

        for (int i = 0; i < 550; i++)
            diag.AddServiceLog(PerformanceHealthLevel.Warning, "SVC", $"msg-{i}");
        Assert.Equal(500, diag.GetRecentServiceLogs().Count);
    }

    [Fact]
    public void PerformanceDiagnosticNativeMath_ComputesCpuAllocThreadAndMemoryCleanly()
    {
        using var perf = PerfMonitorSafeHandle.Create();
        perf.SetGpuSampling(false);
        var snap1 = perf.SampleSnapshotWithInputs(new PerfMonitorSafeHandle.VnPerfSampleInputsPod
        {
            Fps = 120.0,
            FrameTimeMs = 8.3,
            Hz = 120,
            ManagedHeapBytes = 1024 * 1024,
            TotalAllocatedBytes = 2 * 1024 * 1024,
            GlobalRamTotalBytes = 16UL * 1024 * 1024 * 1024,
            GlobalRamUsedBytes = 8UL * 1024 * 1024 * 1024,
            GlobalRamAvailBytes = 8UL * 1024 * 1024 * 1024,
            GlobalRamPercent = 50.0,
            MonoMs = 100,
            ProcessThreadCount = 4,
            ProcessHandleCount = 100,
        });
        Assert.Equal(120, snap1.RefreshRateHz);
        Assert.True(snap1.GlobalRamTotalBytes > 0);
        Assert.InRange(snap1.GlobalRamPercent, 0.0, 100.0);
        Assert.True(snap1.ProcessThreadCount >= 1);
        Assert.True(snap1.ProcessHandleCount >= 1);
    }

    [Fact]
    public async Task SystemMetricsAndGpuMonitor_RepeatedSampleAndResetCycles_SucceedAndRejectNullArgs()
    {
        using (var perf = PerfMonitorSafeHandle.Create())
        {
            var (adapterName, _) = PerfMonitorSafeHandle.FindBestGpuAdapter();
            Assert.NotNull(adapterName);
            for (int i = 0; i < 5; i++)
            {
                var (procGpu, globalGpu) = perf.GetGpuUsage();
                Assert.InRange(procGpu, 0.0, 100.0);
                Assert.InRange(globalGpu, 0.0, 100.0);
            }
        }

        await using var gpu = new GpuMonitorService();
        var (gpuName, _) = gpu.GetGpuInfo();
        Assert.False(string.IsNullOrWhiteSpace(gpuName));
        PerformanceDebugSnapshot fast = await gpu.GetMetricsAsync(fps: 60, hz: 60);
        Assert.Equal(60, fast.Fps);
        Assert.True(fast.GlobalRamTotalBytes > 0);
        gpu.Start();
        Assert.True(gpu.IsRunning);
        Assert.Equal(1, gpu.ConsumerCount);
        gpu.Stop();
        Assert.False(gpu.IsRunning);
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 8. UpdateService, ReleaseFeed, SecurityPolicy, SignedManifest & ChangelogView
    // ───────────────────────────────────────────────────────────────────────────

    [Theory]
    [InlineData("1.2.3", true, 1, 2, 3, 0, new string[0])]
    [InlineData("v2.4", true, 2, 4, 0, 0, new string[0])]
    [InlineData(" V3.1.4.15-beta.2+build.09 ", true, 3, 1, 4, 15, new[] { "beta", "2" })]
    [InlineData("", false, 0, 0, 0, 0, new string[0])]
    [InlineData("1", false, 0, 0, 0, 0, new string[0])]
    [InlineData("1.2.3.4.5", false, 0, 0, 0, 0, new string[0])]
    [InlineData("1.2.3-01", false, 0, 0, 0, 0, new string[0])]
    [InlineData("1.2.3-", false, 0, 0, 0, 0, new string[0])]
    [InlineData("1.2.3+", false, 0, 0, 0, 0, new string[0])]
    public void UpdateService_TryParseReleaseVersion_CoversValidAndInvalidForms(
        string input, bool expectedOk, int maj, int min, int bld, int rev, string[] expectedPre)
    {
        bool ok = UpdateService.TryParseReleaseVersion(input, out Version ver, out string[] pre);
        Assert.Equal(expectedOk, ok);
        if (expectedOk)
        {
            Assert.Equal(new Version(maj, min, bld, rev), ver);
            Assert.Equal(expectedPre, pre);
        }
    }

    [Theory]
    [InlineData("2.0.0", "1.9.9", 1)]
    [InlineData("1.0.0", "1.0.0-rc.1", 1)]
    [InlineData("1.0.0-1", "1.0.0-alpha", -1)]
    [InlineData("1.0.0-beta.2", "1.0.0-beta.10", -1)]
    [InlineData("1.0.0-alpha", "1.0.0-alpha.1", -1)]
    [InlineData("1.2.0+a", "1.2.0+b", 0)]
    [InlineData("invalid", "1.0.0", 0)]
    public void UpdateService_CompareVersions_EnforcesSemVerPrecedence(string left, string right, int expectedSign)
    {
        Assert.Equal(expectedSign, Math.Sign(UpdateService.CompareVersions(left, right)));
    }

    [Fact]
    public void UpdateReleaseFeed_GoldenAtomXmlAndEdgeCases_ParseAndRejectDtdAndInvalidArgs()
    {
        byte[] xmlBytes = File.ReadAllBytes(ResolveGoldenPath("release-feed-atom.xml"));
        Assert.Throws<InvalidDataException>(() => UpdaterSafeHandle.ParseAtomReleases(ReadOnlySpan<byte>.Empty));
        byte[] oversized = new byte[(2 * 1024 * 1024) + 1];
        Assert.Throws<InvalidDataException>(() => UpdaterSafeHandle.ParseAtomReleases(oversized));

        var entries = UpdaterSafeHandle.ParseAtomReleases(xmlBytes);
        Assert.Equal(3, entries.Count); // 4th entry missing <updated> is skipped
        Assert.Equal("v99.5.0-beta.2", entries[0].ReleaseTag);
        Assert.Equal("v99.4.0", entries[1].ReleaseTag);
        Assert.Equal("v99.3.0", entries[2].ReleaseTag);

        byte[] dtdXml = "<!DOCTYPE feed [<!ENTITY x \"y\">]><feed></feed>"u8.ToArray();
        Assert.Throws<InvalidDataException>(() => UpdaterSafeHandle.ParseAtomReleases(dtdXml));
    }

    [Fact]
    public async Task UpdateService_OfflineAtomAndApiFeeds_FormatMarkdownPaginateAndVerifySignedManifest()
    {
        using var ws = new TempWorkspace("update-feeds");
        using var vectorDoc = JsonDocument.Parse(File.ReadAllText(ResolveGoldenPath("signed-manifest-vector.json")));
        string publicKeyPem = vectorDoc.RootElement.GetProperty("publicKeyPem").GetString()!;
        byte[] manifestBytes = Encoding.UTF8.GetBytes(vectorDoc.RootElement.GetProperty("manifestJson").GetString()!);
        byte[] sigBytes = Convert.FromBase64String(vectorDoc.RootElement.GetProperty("signatureBase64").GetString()!);
        byte[] atomBytes = File.ReadAllBytes(ResolveGoldenPath("release-feed-atom.xml"));
        byte[] apiPage1 = File.ReadAllBytes(ResolveGoldenPath("release-feed-api.json"));

        var handler = new StubHttpHandler(req =>
        {
            string url = req.RequestUri!.AbsoluteUri;
            if (url.EndsWith("/releases.atom", StringComparison.Ordinal))
            {
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Headers = { ETag = new("\"golden-etag\"") },
                    Content = new ByteArrayContent(atomBytes)
                };
            }
            if (url.Contains("api.github.com/repos/w0otdev/V-Notch/releases", StringComparison.Ordinal))
            {
                if (url.EndsWith("page=1", StringComparison.Ordinal))
                {
                    var msg = new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(apiPage1) };
                    msg.Headers.TryAddWithoutValidation("Link", "<https://api.github.com/repos/w0otdev/V-Notch/releases?page=2>; rel=\"next\"");
                    return msg;
                }
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent("[]") };
            }
            if (url.EndsWith("/v99.4.0/V-Notch-Setup.exe.manifest.json", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(manifestBytes) };
            if (url.EndsWith("/v99.4.0/V-Notch-Setup.exe.manifest.sig", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(sigBytes) };
            return new HttpResponseMessage(HttpStatusCode.NotFound);
        });

        using var http = new HttpClient(handler);
        string cachePath = ws.FilePath("update-cache.json");

        using (var service = new UpdateService(http, new UpdateSecurityPolicy(), manifestPublicKey: publicKeyPem, cachePath: cachePath))
        {
            UpdateInfo? update = await service.CheckForUpdatesAsync(includePrereleases: false);
            Assert.NotNull(update);
            Assert.Equal("99.4.0", update!.Version);
            Assert.Equal(UpdateService.SetupName, update.InstallerName);
            Assert.True(update.IsNewerVersion);
            Assert.Contains("[x] Signed manifest check", update.ReleaseNotes);
            Assert.Contains("[ ] Pending item", update.ReleaseNotes);
            Assert.DoesNotContain("alert(1)", update.ReleaseNotes);
            Assert.DoesNotContain("color:red", update.ReleaseNotes);

            IReadOnlyList<UpdateInfo> all = await service.GetAllReleasesAsync();
            Assert.Equal(3, all.Count); // draft excluded, duplicate v99.4.0 deduplicated
            Assert.Equal("99.5.0-beta.2", all[0].Version);
            Assert.True(all[0].IsPrerelease);
        }

        // Reopening with persisted cache uses cached release without hitting network
        Assert.True(File.Exists(cachePath));
        using var offlineClient = new HttpClient(new StubHttpHandler(_ => throw new HttpRequestException("Must use cache")));
        using var restarted = new UpdateService(offlineClient, new UpdateSecurityPolicy(), manifestPublicKey: publicKeyPem, cachePath: cachePath);
        UpdateInfo? cached = await restarted.CheckForUpdatesAsync(includePrereleases: false);
        Assert.NotNull(cached);
        Assert.Equal("99.4.0", cached!.Version);

        // Asset selection preference: SelfContainedSetupName over SetupName
        using var apiDoc = JsonDocument.Parse(apiPage1);
        var (installer, checksum) = UpdateService.SelectReleaseAssets(apiDoc.RootElement[2]);
        Assert.Equal(UpdateService.SelfContainedSetupName, installer?.Name);
        Assert.Equal(UpdateService.SelfContainedSetupName + ".sha256", checksum?.Name);
    }

    [Fact]
    public async Task UpdateService_OversizedFeed_IsRejected()
    {
        byte[] huge = new byte[(2 * 1024 * 1024) + 128];
        Array.Fill(huge, (byte)' ');
        using var http = new HttpClient(new StubHttpHandler(_ =>
            new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(huge) }));
        using var service = new UpdateService(http, new UpdateSecurityPolicy(), manifestPublicKey: "");
        Assert.Null(await service.CheckForUpdatesAsync());
    }

    [Fact]
    public unsafe void SignedUpdateManifest_GoldenEcdsaVectorAndTamperMatrix_VerifyOrReject()
    {
        using var doc = JsonDocument.Parse(File.ReadAllText(ResolveGoldenPath("signed-manifest-vector.json")));
        string pub = doc.RootElement.GetProperty("publicKeyPem").GetString()!;
        byte[] payload = Encoding.UTF8.GetBytes(doc.RootElement.GetProperty("manifestJson").GetString()!);
        byte[] sig = Convert.FromBase64String(doc.RootElement.GetProperty("signatureBase64").GetString()!);
        string expectedVersion = doc.RootElement.GetProperty("expectedVersion").GetString()!;
        string expectedInstaller = doc.RootElement.GetProperty("expectedInstaller").GetString()!;
        string currentVersion = doc.RootElement.GetProperty("currentVersion").GetString()!;

        SignedUpdateManifest verified = SignedUpdateManifest.Verify(
            payload, sig, pub, expectedVersion, expectedInstaller, currentVersion);
        Assert.Equal(1, verified.SchemaVersion);
        Assert.Equal(expectedVersion, verified.Version);
        Assert.Equal(expectedInstaller, verified.InstallerName);
        Assert.Equal(1048576, verified.Size);

        // Tampered payload
        byte[] badPayload = (byte[])payload.Clone();
        badPayload[20] ^= 0x01;
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(badPayload, sig, pub, expectedVersion, expectedInstaller, currentVersion));

        // Tampered signature
        byte[] badSig = (byte[])sig.Clone();
        badSig[0] ^= 0x80;
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(payload, badSig, pub, expectedVersion, expectedInstaller, currentVersion));

        // Wrong version / already current / wrong installer / invalid sizes
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(payload, sig, pub, "99.5.0", expectedInstaller, currentVersion));
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(payload, sig, pub, expectedVersion, expectedInstaller, "99.4.0"));
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(payload, sig, pub, expectedVersion, UpdateService.SelfContainedSetupName, currentVersion));
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(Array.Empty<byte>(), sig, pub, expectedVersion, expectedInstaller, currentVersion));
        Assert.Throws<InvalidDataException>(() =>
            SignedUpdateManifest.Verify(payload, new byte[63], pub, expectedVersion, expectedInstaller, currentVersion));
    }

    [Fact]
    public void UpdateSecurityPolicy_AllowlistAndThumbprintNormalization_EnforcePolicyAndIgnoreEnv()
    {
        var empty = new UpdateSecurityPolicy();
        Assert.True(empty.IsTrustedSignature("missing.exe", out _));

        var incomplete = new UpdateSecurityPolicy { AllowedPublisherNames = new HashSet<string> { "V-Notch" } };
        Assert.False(incomplete.IsTrustedSignature("missing.exe", out string reason));
        Assert.Contains("incomplete", reason, StringComparison.OrdinalIgnoreCase);

        var complete = new UpdateSecurityPolicy
        {
            AllowedPublisherNames = new HashSet<string> { "  V-Notch  " },
            AllowedCertificateThumbprints = new HashSet<string> { " aa bb cc dd " }
        };
        Assert.Contains("AABBCCDD", complete.AllowedCertificateThumbprints);
        Assert.False(complete.IsTrustedSignature("nonexistent-installer.exe", out _));
        Assert.Equal(string.Empty, UpdaterSafeHandle.NormalizeThumbprint(null));
    }

    [Fact]
    public void ChangelogView_OfflinePages_MergeSortBadgeAndRenderMarkdown() => SharedStaTestRunner.RunAsync(async () =>
    {
        var pages = new Dictionary<int, ReleaseHistoryPage>
        {
            [1] = new(
            [
                new UpdateInfo { Version = "1.0.0", ReleaseTag = "v1.0.0", PublishedAt = new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc), ReleaseNotes = "" },
                new UpdateInfo { Version = "2.1.0-beta.1", ReleaseTag = "v2.1.0-beta.1", IsPrerelease = true, PublishedAt = new DateTime(2026, 2, 1, 0, 0, 0, DateTimeKind.Utc), ReleaseNotes = "- Beta item" },
                new UpdateInfo { Version = "legacy-tag", ReleaseTag = "legacy-tag", PublishedAt = new DateTime(2025, 1, 1, 0, 0, 0, DateTimeKind.Utc), ReleaseNotes = "Legacy" }
            ], HasMore: true),
            [2] = new(
            [
                new UpdateInfo { Version = "2.0.0", ReleaseTag = "v2.0.0", PublishedAt = new DateTime(2026, 1, 15, 0, 0, 0, DateTimeKind.Utc), ReleaseNotes = "## Highlights\n\n- Stable release" }
            ], HasMore: false)
        };

        var view = new ChangelogView();
        await view.LoadAsync(new StubChangelogUpdateService("0.9.0", pages), () => true);

        // Installed-only 0.9.0 + 3 page-1 releases => 4 rows, numbered descending, unnumbered last
        Assert.Equal(4, view.VersionList.Items.Count);
        Assert.Equal("2.1.0-beta.1", ((ListBoxItem)view.VersionList.Items[0]).Tag);
        Assert.Equal("0.9.0", ((ListBoxItem)view.VersionList.Items[2]).Tag);
        Assert.Equal("legacy-tag", ((ListBoxItem)view.VersionList.Items[3]).Tag);

        await view.LoadOlderVersionsAsync();
        Assert.Equal(5, view.VersionList.Items.Count);
        Assert.Equal("2.0.0", ((ListBoxItem)view.VersionList.Items[1]).Tag);

        var panel = new StackPanel();
        ChangelogView.RenderMarkdownContent(panel, "");
        Assert.Single(panel.Children);
        panel.Children.Clear();
        ChangelogView.RenderMarkdownContent(panel, "# Heading\n\n- Item");
        Assert.True(panel.Children.Count >= 2);
    });

    [Fact]
    public void RustAbi22_M03_VerifyManifestAndThumbprintContract()
    {
        Assert.Equal("ABCDEF0123", UpdaterSafeHandle.NormalizeThumbprint("ab cd ef 01 23"));

        using var vectorDoc = JsonDocument.Parse(File.ReadAllText(ResolveGoldenPath("signed-manifest-vector.json")));
        string publicKeyPem = vectorDoc.RootElement.GetProperty("publicKeyPem").GetString()!;
        byte[] manifestBytes = Encoding.UTF8.GetBytes(vectorDoc.RootElement.GetProperty("manifestJson").GetString()!);
        byte[] sigBytes = Convert.FromBase64String(vectorDoc.RootElement.GetProperty("signatureBase64").GetString()!);
        SignedUpdateManifest verified = UpdaterSafeHandle.VerifyManifest(
            manifestBytes,
            sigBytes,
            publicKeyPem,
            "99.4.0",
            UpdateService.SetupName,
            "1.0.0");
        Assert.Equal("99.4.0", verified.Version);
        Assert.Equal(UpdateService.SetupName, verified.InstallerName);
        byte[] tampered = (byte[])manifestBytes.Clone();
        tampered[0] ^= 0x20;
        Assert.Throws<InvalidDataException>(() => UpdaterSafeHandle.VerifyManifest(
            tampered,
            sigBytes,
            publicKeyPem,
            "99.4.0",
            UpdateService.SetupName,
            "1.0.0"));
    }

    [Fact]
    public void M03SafeHandles_RepeatedCreateDestroy1000CyclesAndErrorPaths_DoNotLeak()
    {
        using var ws = new TempWorkspace("safehandle-leaks");
        string settingsPath = ws.FilePath("settings.json");

        for (int i = 0; i < 1000; i++)
        {
            using var store = SettingsStoreSafeHandle.Create(settingsPath);
            Assert.False(store.IsInvalid);

            using var perf = PerfMonitorSafeHandle.Create();
            perf.SetGpuSampling(false);
            Assert.False(perf.IsInvalid);

            using var updater = UpdaterSafeHandle.Create("1.0.0");
            Assert.False(updater.IsInvalid);
        }

        Assert.True(SettingsStoreSafeHandle.DestroyRaw(0) < 0);
        Assert.True(SettingsStoreSafeHandle.DestroyRaw(-1) < 0);
        Assert.True(PerfMonitorSafeHandle.DestroyRaw(0) < 0);
        Assert.True(PerfMonitorSafeHandle.DestroyRaw(-1) < 0);
        Assert.True(UpdaterSafeHandle.DestroyRaw(0) < 0);
        Assert.True(UpdaterSafeHandle.DestroyRaw(-1) < 0);

        using (var store = SettingsStoreSafeHandle.Create(settingsPath))
        {
            Assert.NotEqual(0, store.TryExecuteCommand(0xFFFF, ReadOnlySpan<byte>.Empty, out _));
            store.Dispose();
            Assert.Throws<ObjectDisposedException>(() => store.ExecuteCommand(SettingsStoreSafeHandle.OpLoad));
        }

        using (var perf = PerfMonitorSafeHandle.Create())
        {
            perf.SetGpuSampling(false);
            perf.Dispose();
            Assert.Throws<ObjectDisposedException>(() => perf.ClearLogs(PerfMonitorSafeHandle.LogKindDiagnostic));
        }

        using (UpdaterSafeHandle updater = UpdaterSafeHandle.Create("1.0.0"))
        {
            var strictPolicy = new UpdateSecurityPolicy
            {
                AllowedPublisherNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "Trusted Publisher" },
                AllowedCertificateThumbprints = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "0123456789ABCDEF" }
            };
            Assert.False(strictPolicy.IsTrustedSignature(ws.FilePath("missing.exe"), out string reason));
            Assert.False(string.IsNullOrWhiteSpace(reason));
            updater.Dispose();
            Assert.Throws<ObjectDisposedException>(() => updater.CancelJob(1));
        }
    }
}
