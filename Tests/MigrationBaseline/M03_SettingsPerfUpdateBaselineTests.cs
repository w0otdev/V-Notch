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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnPerformancePresetState
    {
        public byte AutoAnimationFps;
        public int AnimationFps;
        public byte EnableBlurEffects;
        public byte EnableSubjectBlur;
        public byte EnableSmartCrop;
        public byte ShowMediaArtBackground;
        public byte EnableShadow;
        public byte IsLiquidGlass;
        public byte UseGpuRefraction;
        public byte UseUltimateGpu;
        public int GlassTargetFps;
        public int GpuPreference;
        public int ProcessPriority;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSettingsSearchRowSpan
    {
        public int TitleOffset;
        public int TitleLen;
        public int ContentOffset;
        public int ContentLen;
        public int CombinedOffset;
        public int CombinedLen;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSettingsSearchMatchResult
    {
        public int RowIndex;
        public int Score;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSystemMetricsState
    {
        public ulong ProcessTime;
        public ulong IdleTime;
        public ulong KernelTime;
        public ulong UserTime;
        public long Timestamp;
        public double ProcessCpu;
        public double GlobalCpu;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSystemMetricsSnapshot
    {
        public double ProcessCpu;
        public double GlobalCpu;
        public ulong WorkingSet;
        public ulong RamUsed;
        public ulong RamTotal;
        public double RamPercent;
        public double ProcessGpu;
        public double GlobalGpu;
    }

    private static unsafe partial class NativeBoundary
    {
        private const string NativeDll = "VNotch.Native.dll";

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_service_is_language_valid(
            char* lang, int langLen, byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_service_clean_manual_city(
            char* city, int cityLen, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_service_check_requires_restart(
            int importedGpu, int currentGpu,
            char* importedPriority, int importedPriorityLen,
            char* currentPriority, int currentPriorityLen,
            byte* outRequiresRestart);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_migrator_compute_dynamic_island_width_v3(
            int width, int* outWidth);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_migrator_clamp_animation_fps(
            int parsedFps, int minFps, int maxFps, int* outFps);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_migrator_should_revoke_canvas_consent(
            byte hasAccepted, byte enableCanvas, byte allowOnline, int consentVersion, byte* outRevoke);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_is_generated_backup_name(
            char* name, int len, byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_search_normalize(
            char* inputPtr, int inputLen, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_search_normalize_row(
            char* titlePtr, int titleLen,
            char* contentPtr, int contentLen,
            char* sectionPtr, int sectionLen,
            char* outArenaBuf, int arenaCap,
            VnSettingsSearchRowSpan* outSpan,
            int* outArenaLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_settings_search_evaluate_batch(
            char* arenaPtr, int arenaLen,
            VnSettingsSearchRowSpan* rowsPtr, int rowCount,
            char* queryPtr, int queryLen,
            VnSettingsSearchMatchResult* outResults, int resultsCap,
            int* outMatchCount);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_preset_apply(
            int presetId, VnPerformancePresetState* currentState, VnPerformancePresetState* outState);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_preset_match(
            VnPerformancePresetState* state, int* outPresetId);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_preset_decide_selection(
            VnPerformancePresetState* currentState,
            byte hasBackup, byte matchesBackupFull, byte matchesLastPresetFull,
            int preferredSelection, int* outActiveItem, byte* outShouldBackupOnPresetSelect);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_preset_recommend_hardware_tier(int* outPresetId);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_diag_compute_process_cpu(
            ulong procTotalTime, ulong lastProcTime,
            long nowTicks, long lastProcTicks,
            long stopwatchFreq, int processorCount,
            double smoothedProcCpu, double* outSmoothedProcCpu);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_diag_compute_global_cpu(
            ulong idle, ulong lastSysIdle,
            ulong kernel, ulong lastSysKernel,
            ulong user, ulong lastSysUser,
            byte hasGlobalCpuMeasurement, double smoothedGlobalCpu,
            double* outSmoothedGlobalCpu, byte* outHasGlobalCpuMeasurement);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_diag_compute_smoothed_alloc_rate(
            long currentTotalAlloc, long lastAllocatedBytes,
            long nowTicks, long lastAllocSampleTicks,
            long stopwatchFreq, double smoothedAllocBytesPerSec,
            double* outSmoothedAllocBytesPerSec, byte* outUpdated);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_diag_sample_thread_and_handle_counts(
            long nowTicks, long* ioLastThreadTicks, int* ioCachedThreadCount,
            long stopwatchFreq, int* outThreadCount, int* outHandleCount);

        [LibraryImport(NativeDll)]
        internal static partial int vn_perf_diag_sample_global_memory(
            ulong* outRamUsed, ulong* outRamTotal, ulong* outRamAvail, double* outRamPercent);

        [LibraryImport(NativeDll)]
        internal static partial int vn_system_metrics_sample(
            VnSystemMetricsState* state, VnSystemMetricsSnapshot* output);

        [LibraryImport(NativeDll)]
        internal static partial int vn_gpu_monitor_sample(VnSystemMetricsSnapshot* output);

        [LibraryImport(NativeDll)]
        internal static partial int vn_gpu_monitor_reset();

        [LibraryImport(NativeDll)]
        internal static partial int vn_gpu_monitor_find_best_adapter(
            char* outName, int outNameCap, int* outNameLen, ulong* outDedicatedVram);

        [LibraryImport(NativeDll)]
        internal static partial int vn_update_parse_atom(
            byte* data, int size, char* output, int capacity, int* written);

        [LibraryImport(NativeDll)]
        internal static partial int vn_update_security_policy_evaluate_allowlist(
            int publisherCount, int thumbprintCount, int* outState);

        [LibraryImport(NativeDll)]
        internal static partial int vn_update_security_policy_normalize_thumbprint(
            char* value, int valueLen, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_signed_update_manifest_validate_sizes(
            int payloadLength, int signatureLength, byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_signed_update_manifest_validate_metadata(
            int schemaVersion, long size, long maxInstallerBytes,
            char* sha256Ptr, int sha256Len, byte* outValid);
    }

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
    public unsafe void SettingsMigrator_NativeExports_HandleInvalidArgsAndBoundaries()
    {
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_migrator_compute_dynamic_island_width_v3(230, null));
        int outVal = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_migrator_clamp_animation_fps(60, 240, 30, &outVal));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_migrator_clamp_animation_fps(60, 30, 240, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_migrator_should_revoke_canvas_consent(0, 1, 0, 0, null));

        byte revoke = 0;
        Assert.Equal(VnOk, NativeBoundary.vn_settings_migrator_should_revoke_canvas_consent(0, 1, 0, 0, &revoke));
        Assert.Equal(1, revoke);
        Assert.Equal(VnOk, NativeBoundary.vn_settings_migrator_should_revoke_canvas_consent(1, 1, 1, 1, &revoke));
        Assert.Equal(0, revoke);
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
    public unsafe void SettingsService_NativeExports_ValidateNullAndBufferBoundaries()
    {
        byte flag = 0;
        int len = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_service_is_language_valid(null, 2, &flag));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_service_is_language_valid(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_service_clean_manual_city(null, 2, null, 0, &len));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_service_check_requires_restart(0, 0, null, -1, null, 0, &flag));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_is_generated_backup_name(null, 5, &flag));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_is_generated_backup_name(null, 0, null));

        // CleanManualCity caps raw non-control chars at 100 BEFORE trimming (2 leading spaces + 98 'A's -> 98 trimmed)
        string longCityWithLeadingSpaces = "  " + new string('A', 150) + "  ";
        string longCityNoLeadingSpaces = new string('B', 150);
        char[] small = new char[10];
        fixed (char* pCitySpaces = longCityWithLeadingSpaces)
        fixed (char* pCityRaw = longCityNoLeadingSpaces)
        fixed (char* pSmall = small)
        {
            int rc1 = NativeBoundary.vn_settings_service_clean_manual_city(pCitySpaces, longCityWithLeadingSpaces.Length, pSmall, small.Length, &len);
            Assert.Equal(VnErrBufferTooSmall, rc1);
            Assert.Equal(98, len);

            int rc2 = NativeBoundary.vn_settings_service_clean_manual_city(pCityRaw, longCityNoLeadingSpaces.Length, pSmall, small.Length, &len);
            Assert.Equal(VnErrBufferTooSmall, rc2);
            Assert.Equal(100, len);
        }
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

        // Batch evaluate order
        JsonElement batch = doc.RootElement.GetProperty("batchOrderCase");
        string batchQuery = batch.GetProperty("query").GetString()!;
        JsonElement rowsJson = batch.GetProperty("rows");
        int rowCount = rowsJson.GetArrayLength();

        var arena = new StringBuilder();
        var spans = new VnSettingsSearchRowSpan[rowCount];
        char[] scratch = new char[512];
        for (int i = 0; i < rowCount; i++)
        {
            string t = rowsJson[i].GetProperty("title").GetString()!;
            string c = rowsJson[i].GetProperty("content").GetString()!;
            string s = rowsJson[i].GetProperty("section").GetString()!;
            fixed (char* pT = t, pC = c, pS = s, pScratch = scratch)
            {
                VnSettingsSearchRowSpan localSpan;
                int arenaLen;
                int rc = NativeBoundary.vn_settings_search_normalize_row(
                    pT, t.Length, pC, c.Length, pS, s.Length,
                    pScratch, scratch.Length, &localSpan, &arenaLen);
                Assert.Equal(VnOk, rc);

                int baseOffset = arena.Length;
                arena.Append(scratch, 0, arenaLen);
                localSpan.TitleOffset += baseOffset;
                localSpan.ContentOffset += baseOffset;
                localSpan.CombinedOffset += baseOffset;
                spans[i] = localSpan;
            }
        }

        string arenaStr = arena.ToString();
        var results = new VnSettingsSearchMatchResult[16];
        int matchCount = 0;
        fixed (char* pArena = arenaStr, pQuery = batchQuery)
        fixed (VnSettingsSearchRowSpan* pRows = spans)
        fixed (VnSettingsSearchMatchResult* pRes = results)
        {
            int rc = NativeBoundary.vn_settings_search_evaluate_batch(
                pArena, arenaStr.Length, pRows, rowCount,
                pQuery, batchQuery.Length, pRes, results.Length, &matchCount);
            Assert.Equal(VnOk, rc);
        }

        int[] expectedOrder = batch.GetProperty("expectedRowIndices").EnumerateArray().Select(e => e.GetInt32()).ToArray();
        Assert.Equal(expectedOrder.Length, matchCount);
        Assert.Equal(expectedOrder, results.Take(matchCount).Select(r => r.RowIndex).ToArray());
    }

    [Fact]
    public unsafe void SettingsSearchMatcher_HugeBatchOver512AndHugeString_RespectNativeCapsAndBufferSizing()
    {
        // Huge normalization string (16K chars)
        string huge = string.Join(" ", Enumerable.Repeat("LiquidGlassBlur", 1024));
        string normalizedHuge = SettingsSearchMatcher.Normalize(huge);
        Assert.False(string.IsNullOrEmpty(normalizedHuge));

        // 1024 matching rows -> native EvaluateBatch caps internal local_matches at 512
        const int rowCount = 1024;
        string rowArena = "blur";
        var rows = Enumerable.Repeat(new VnSettingsSearchRowSpan
        {
            TitleOffset = 0,
            TitleLen = 4,
            ContentOffset = 0,
            ContentLen = 4,
            CombinedOffset = 0,
            CombinedLen = 4
        }, rowCount).ToArray();

        var smallOut = new VnSettingsSearchMatchResult[8];
        int matchCount = 0;
        string q = "blur";
        fixed (char* pArena = rowArena, pQ = q)
        fixed (VnSettingsSearchRowSpan* pRows = rows)
        fixed (VnSettingsSearchMatchResult* pOut = smallOut)
        {
            int rc = NativeBoundary.vn_settings_search_evaluate_batch(
                pArena, rowArena.Length, pRows, rowCount,
                pQ, q.Length, pOut, smallOut.Length, &matchCount);
            Assert.Equal(VnErrBufferTooSmall, rc);
            Assert.Equal(512, matchCount);
            Assert.Equal(0, smallOut[0].RowIndex);
            Assert.Equal(7, smallOut[7].RowIndex);
        }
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
    public unsafe void SettingsSearchMatcher_NativeExports_HandleInvalidArgsAndSmallBuffers()
    {
        int outLen = 0;
        int matchCount = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_search_normalize(null, 4, null, 0, &outLen));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_search_normalize(null, 0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_search_evaluate_batch(null, 1, null, 0, null, 0, null, 0, &matchCount));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_settings_search_evaluate_batch(null, 0, null, 0, null, 0, null, 0, null));

        string input = "Hello World";
        char[] tiny = new char[2];
        fixed (char* pIn = input, pTiny = tiny)
        {
            int rc = NativeBoundary.vn_settings_search_normalize(pIn, input.Length, pTiny, tiny.Length, &outLen);
            Assert.Equal(VnErrBufferTooSmall, rc);
            Assert.Equal("hello world".Length, outLen);
        }
    }

    // ───────────────────────────────────────────────────────────────────────────
    // 6. PerformancePresets & PerformancePresetSession
    // ───────────────────────────────────────────────────────────────────────────

    [Fact]
    public unsafe void PerformancePresets_ApplyAndMatch_CoverAllPresetsAndCustomFallback()
    {
        Assert.Equal(4, PerformancePresetCatalog.All.Count);

        var glassStart = new VnPerformancePresetState
        {
            IsLiquidGlass = 1,
            UseGpuRefraction = 1,
            UseUltimateGpu = 0,
            GlassTargetFps = 60,
            AnimationFps = 144
        };

        for (int presetId = 0; presetId < VnPerfPresetCount; presetId++)
        {
            VnPerformancePresetState applied;
            Assert.Equal(VnOk, NativeBoundary.vn_perf_preset_apply(presetId, &glassStart, &applied));

            int matched;
            Assert.Equal(VnOk, NativeBoundary.vn_perf_preset_match(&applied, &matched));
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

        // Custom tweak no longer matches any built-in preset
        VnPerformancePresetState custom = glassStart;
        custom.AnimationFps = 165;
        int customMatch;
        Assert.Equal(VnOk, NativeBoundary.vn_perf_preset_match(&custom, &customMatch));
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
    public unsafe void PerformancePresets_NativeExports_RejectNullPointersAndInvalidIds()
    {
        var state = new VnPerformancePresetState();
        int id = 0;
        byte shouldBackup = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_apply(-1, &state, &state));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_apply(99, &state, &state));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_apply(0, null, &state));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_apply(0, &state, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_match(null, &id));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_match(&state, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_decide_selection(null, 0, 0, 0, -1, &id, &shouldBackup));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_preset_recommend_hardware_tier(null));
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
    public unsafe void PerformanceDiagnosticNativeMath_ComputesCpuAllocThreadAndMemoryAndRejectsInvalidArgs()
    {
        double procCpu = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_diag_compute_process_cpu(0, 0, 100, 10, 1000, 4, 0, null));
        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_compute_process_cpu(
            procTotalTime: 10_000_000, lastProcTime: 0,
            nowTicks: 10_000, lastProcTicks: 0, stopwatchFreq: 10_000, processorCount: 4,
            smoothedProcCpu: 12.5, &procCpu));
        Assert.Equal(12.5, procCpu);

        // 1s wall, 1s proc across 2 cores -> 50% raw; last_proc_time == 0 => raw (50.0)
        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_compute_process_cpu(
            procTotalTime: 10_000_000, lastProcTime: 0,
            nowTicks: 20_000, lastProcTicks: 10_000, stopwatchFreq: 10_000, processorCount: 2,
            smoothedProcCpu: 0.0, &procCpu));
        Assert.Equal(50.0, procCpu, 4);

        // Global CPU
        double globalCpu = 0;
        byte hasMeas = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_diag_compute_global_cpu(0, 0, 0, 0, 0, 0, 0, 0, null, &hasMeas));
        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_compute_global_cpu(
            idle: 200, lastSysIdle: 100,
            kernel: 200, lastSysKernel: 100,
            user: 300, lastSysUser: 100,
            hasGlobalCpuMeasurement: 1, smoothedGlobalCpu: 50.0,
            &globalCpu, &hasMeas));
        // delta_idle=100, delta_total=300 => busy=200 => raw=66.6667; 50*0.88 + 66.6667*0.12 = 52.0
        Assert.Equal(1, hasMeas);
        Assert.Equal(52.0, globalCpu, 3);

        // Alloc rate
        double allocRate = 0;
        byte updated = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_diag_compute_smoothed_alloc_rate(0, 0, 0, 0, 1000, 0, null, &updated));
        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_compute_smoothed_alloc_rate(
            currentTotalAlloc: 2000, lastAllocatedBytes: 1000,
            nowTicks: 1100, lastAllocSampleTicks: 1000, stopwatchFreq: 1000, // 0.1s < 0.2s threshold
            smoothedAllocBytesPerSec: 123.0, &allocRate, &updated));
        Assert.Equal(0, updated);
        Assert.Equal(123.0, allocRate);

        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_compute_smoothed_alloc_rate(
            currentTotalAlloc: 3000, lastAllocatedBytes: 1000,
            nowTicks: 2000, lastAllocSampleTicks: 1000, stopwatchFreq: 1000, // 1.0s => 2000 B/s
            smoothedAllocBytesPerSec: 1000.0, &allocRate, &updated));
        Assert.Equal(1, updated);
        Assert.Equal(1300.0, allocRate, 4); // 1000*0.7 + 2000*0.3

        // Thread/handle + global memory
        long lastThreadTicks = 0;
        int cachedThreads = 1, threadCount = 0, handleCount = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_diag_sample_thread_and_handle_counts(100, null, &cachedThreads, 1000, &threadCount, &handleCount));
        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_sample_thread_and_handle_counts(1000, &lastThreadTicks, &cachedThreads, 1000, &threadCount, &handleCount));
        Assert.True(threadCount >= 1);
        Assert.True(handleCount >= 1);

        ulong ramUsed = 0, ramTotal = 0, ramAvail = 0;
        double ramPct = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_perf_diag_sample_global_memory(null, &ramTotal, &ramAvail, &ramPct));
        Assert.Equal(VnOk, NativeBoundary.vn_perf_diag_sample_global_memory(&ramUsed, &ramTotal, &ramAvail, &ramPct));
        Assert.True(ramTotal > 0);
        Assert.InRange(ramPct, 0.0, 100.0);
    }

    [Fact]
    public async Task SystemMetricsAndGpuMonitor_RepeatedSampleAndResetCycles_SucceedAndRejectNullArgs()
    {
        AssertNativeSystemMetricsAndGpuMonitorCycles();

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

    private static unsafe void AssertNativeSystemMetricsAndGpuMonitorCycles()
    {
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_system_metrics_sample(null, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gpu_monitor_sample(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gpu_monitor_find_best_adapter(null, 0, null, null));

        VnSystemMetricsState state = default;
        VnSystemMetricsSnapshot snap = default;
        Assert.Equal(VnOk, NativeBoundary.vn_system_metrics_sample(&state, &snap));
        Assert.True(snap.WorkingSet > 0);
        Assert.True(snap.RamTotal > 0);

        for (int i = 0; i < 5; i++)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_gpu_monitor_sample(&snap));
            Assert.InRange(snap.ProcessGpu, 0.0, 100.0);
            Assert.InRange(snap.GlobalGpu, 0.0, 100.0);
            Assert.Equal(VnOk, NativeBoundary.vn_gpu_monitor_reset());
        }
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
    public unsafe void UpdateReleaseFeed_GoldenAtomXmlAndEdgeCases_ParseAndRejectDtdAndInvalidArgs()
    {
        byte[] xmlBytes = File.ReadAllBytes(ResolveGoldenPath("release-feed-atom.xml"));
        char[] outBuf = new char[64 * 1024];
        int written = 0;

        fixed (byte* pXml = xmlBytes)
        fixed (char* pOut = outBuf)
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_parse_atom(null, xmlBytes.Length, pOut, outBuf.Length, &written));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_parse_atom(pXml, 0, pOut, outBuf.Length, &written));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_parse_atom(pXml, (2 * 1024 * 1024) + 1, pOut, outBuf.Length, &written));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_parse_atom(pXml, xmlBytes.Length, pOut, outBuf.Length, null));

            int smallRc = NativeBoundary.vn_update_parse_atom(pXml, xmlBytes.Length, pOut, 4, &written);
            Assert.Equal(VnErrBufferTooSmall, smallRc);
            Assert.True(written > 4);

            Assert.Equal(VnOk, NativeBoundary.vn_update_parse_atom(pXml, xmlBytes.Length, pOut, outBuf.Length, &written));
        }

        string json = new(outBuf, 0, written);
        using var doc = JsonDocument.Parse(json);
        JsonElement[] entries = doc.RootElement.EnumerateArray().ToArray();
        Assert.Equal(3, entries.Length); // 4th entry missing <updated> is skipped
        Assert.Equal("v99.5.0-beta.2", entries[0].GetProperty("tag_name").GetString());
        Assert.Equal("v99.4.0", entries[1].GetProperty("tag_name").GetString());
        Assert.Equal("html", entries[1].GetProperty("body_format").GetString());
        Assert.Equal("v99.3.0", entries[2].GetProperty("tag_name").GetString());

        // DTD must be prohibited
        byte[] dtdXml = Encoding.UTF8.GetBytes("<!DOCTYPE feed [<!ENTITY x \"y\">]><feed></feed>");
        fixed (byte* pDtd = dtdXml)
        fixed (char* pOut = outBuf)
        {
            Assert.Equal(VnErrFail, NativeBoundary.vn_update_parse_atom(pDtd, dtdXml.Length, pOut, outBuf.Length, &written));
        }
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

        // Native boundary checks
        byte valid = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_signed_update_manifest_validate_sizes(100, 64, null));
        Assert.Equal(VnOk, NativeBoundary.vn_signed_update_manifest_validate_sizes(SignedUpdateManifest.MaximumManifestBytes + 1, 64, &valid));
        Assert.Equal(0, valid);
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_signed_update_manifest_validate_metadata(1, 100, 1000, null, 0, null));

        string badSha = new('Z', 64);
        fixed (char* pBadSha = badSha)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_signed_update_manifest_validate_metadata(1, 100, UpdateSecurityPolicy.MaximumInstallerBytes, pBadSha, badSha.Length, &valid));
            Assert.Equal(0, valid);
        }
    }

    [Fact]
    public unsafe void UpdateSecurityPolicy_AllowlistAndThumbprintNormalization_EnforcePolicyAndIgnoreEnv()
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

        int state = 0;
        int len = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_security_policy_evaluate_allowlist(0, 0, null));
        Assert.Equal(VnOk, NativeBoundary.vn_update_security_policy_evaluate_allowlist(1, 1, &state));
        Assert.Equal(2, state);
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_security_policy_normalize_thumbprint(null, 2, null, 0, &len));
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
    public unsafe void DualBackendRouter_M03RepresentativeExports_MatchCppAndRust()
    {
        using var router = new NativeBackendRouter();

        // 1. settings
        var cppIsBackup = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)router.GetExportPointer(router.CppModule, "vn_settings_is_generated_backup_name");
        var rustIsBackup = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)router.GetExportPointer(router.RustModule, "vn_settings_is_generated_backup_name");
        string backupName = "settings.bak-20260228-235959-999.json";
        byte bC = 0, bR = 0;
        fixed (char* pName = backupName)
        {
            NativeBackendRouter.CompareStatus("m03", "vn_settings_is_generated_backup_name",
                cppIsBackup(pName, backupName.Length, &bC),
                rustIsBackup(pName, backupName.Length, &bR));
        }
        Assert.Equal(bC, bR);
        Assert.Equal(1, bR);

        var cppCleanCity = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)router.GetExportPointer(router.CppModule, "vn_settings_service_clean_manual_city");
        var rustCleanCity = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)router.GetExportPointer(router.RustModule, "vn_settings_service_clean_manual_city");
        string rawCity = "  Tokyo , Japan  ";
        Span<char> cityBufC = stackalloc char[64], cityBufR = stackalloc char[64];
        int cityLenC = 0, cityLenR = 0;
        fixed (char* pCity = rawCity, pOutC = cityBufC, pOutR = cityBufR)
        {
            NativeBackendRouter.CompareStatus("m03", "vn_settings_service_clean_manual_city",
                cppCleanCity(pCity, rawCity.Length, pOutC, 64, &cityLenC),
                rustCleanCity(pCity, rawCity.Length, pOutR, 64, &cityLenR));
        }
        Assert.Equal(cityBufC[..cityLenC].ToString(), cityBufR[..cityLenR].ToString());

        var cppRestart = (delegate* unmanaged[Stdcall]<int, int, char*, int, char*, int, byte*, int>)router.GetExportPointer(router.CppModule, "vn_settings_service_check_requires_restart");
        var rustRestart = (delegate* unmanaged[Stdcall]<int, int, char*, int, char*, int, byte*, int>)router.GetExportPointer(router.RustModule, "vn_settings_service_check_requires_restart");
        byte rstC = 0, rstR = 0;
        fixed (char* pImp = "High", pCur = "Normal")
        {
            NativeBackendRouter.CompareStatus("m03", "vn_settings_service_check_requires_restart",
                cppRestart(0, 1, pImp, 4, pCur, 6, &rstC),
                rustRestart(0, 1, pImp, 4, pCur, 6, &rstR));
        }
        Assert.Equal(rstC, rstR);
        Assert.Equal(1, rstR);

        // 2. migrator
        var cppWidth = (delegate* unmanaged[Stdcall]<int, int*, int>)router.GetExportPointer(router.CppModule, "vn_settings_migrator_compute_dynamic_island_width_v3");
        var rustWidth = (delegate* unmanaged[Stdcall]<int, int*, int>)router.GetExportPointer(router.RustModule, "vn_settings_migrator_compute_dynamic_island_width_v3");
        int wC = 0, wR = 0;
        NativeBackendRouter.CompareStatus("m03", "vn_settings_migrator_compute_dynamic_island_width_v3",
            cppWidth(320, &wC),
            rustWidth(320, &wR));
        Assert.Equal(wC, wR);

        var cppClamp = (delegate* unmanaged[Stdcall]<int, int, int, int*, int>)router.GetExportPointer(router.CppModule, "vn_settings_migrator_clamp_animation_fps");
        var rustClamp = (delegate* unmanaged[Stdcall]<int, int, int, int*, int>)router.GetExportPointer(router.RustModule, "vn_settings_migrator_clamp_animation_fps");
        int fpsC = 0, fpsR = 0;
        NativeBackendRouter.CompareStatus("m03", "vn_settings_migrator_clamp_animation_fps",
            cppClamp(240, 15, 144, &fpsC),
            rustClamp(240, 15, 144, &fpsR));
        Assert.Equal(fpsC, fpsR);
        Assert.Equal(144, fpsR);

        var cppRevoke = (delegate* unmanaged[Stdcall]<byte, byte, byte, int, byte*, int>)router.GetExportPointer(router.CppModule, "vn_settings_migrator_should_revoke_canvas_consent");
        var rustRevoke = (delegate* unmanaged[Stdcall]<byte, byte, byte, int, byte*, int>)router.GetExportPointer(router.RustModule, "vn_settings_migrator_should_revoke_canvas_consent");
        byte rvC = 0, rvR = 0;
        NativeBackendRouter.CompareStatus("m03", "vn_settings_migrator_should_revoke_canvas_consent",
            cppRevoke(0, 1, 0, 0, &rvC),
            rustRevoke(0, 1, 0, 0, &rvR));
        Assert.Equal(rvC, rvR);
        Assert.Equal(1, rvR);

        // 3. search
        var cppNormRow = (delegate* unmanaged[Stdcall]<char*, int, char*, int, char*, int, char*, int, VnSettingsSearchRowSpan*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_settings_search_normalize_row");
        var rustNormRow = (delegate* unmanaged[Stdcall]<char*, int, char*, int, char*, int, char*, int, VnSettingsSearchRowSpan*, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_settings_search_normalize_row");
        var cppEvalBatch = (delegate* unmanaged[Stdcall]<char*, int, VnSettingsSearchRowSpan*, int, char*, int, VnSettingsSearchMatchResult*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_settings_search_evaluate_batch");
        var rustEvalBatch = (delegate* unmanaged[Stdcall]<char*, int, VnSettingsSearchRowSpan*, int, char*, int, VnSettingsSearchMatchResult*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_settings_search_evaluate_batch");
        Span<char> arenaC = stackalloc char[256], arenaR = stackalloc char[256];
        VnSettingsSearchRowSpan spanC = default, spanR = default;
        int aLenC = 0, aLenR = 0;
        fixed (char* pTitle = "Animation FPS", pContent = "Frame rate cap", pSec = "Performance", pQuery = "fps", pAC = arenaC, pAR = arenaR)
        {
            NativeBackendRouter.CompareStatus("m03", "vn_settings_search_normalize_row",
                cppNormRow(pTitle, 13, pContent, 14, pSec, 11, pAC, 256, &spanC, &aLenC),
                rustNormRow(pTitle, 13, pContent, 14, pSec, 11, pAR, 256, &spanR, &aLenR));
            NativeBackendRouter.CompareStruct("m03", "vn_settings_search_normalize_row", in spanC, in spanR);
            Assert.Equal(arenaC[..aLenC].ToString(), arenaR[..aLenR].ToString());

            VnSettingsSearchMatchResult resC = default, resR = default;
            int mcC = 0, mcR = 0;
            NativeBackendRouter.CompareStatus("m03", "vn_settings_search_evaluate_batch",
                cppEvalBatch(pAC, aLenC, &spanC, 1, pQuery, 3, &resC, 1, &mcC),
                rustEvalBatch(pAR, aLenR, &spanR, 1, pQuery, 3, &resR, 1, &mcR));
            Assert.Equal(mcC, mcR);
            NativeBackendRouter.CompareStruct("m03", "vn_settings_search_evaluate_batch", in resC, in resR);
        }

        // 4. perf_preset
        var cppPresetApply = (delegate* unmanaged[Stdcall]<int, VnPerformancePresetState*, VnPerformancePresetState*, int>)
            router.GetExportPointer(router.CppModule, "vn_perf_preset_apply");
        var rustPresetApply = (delegate* unmanaged[Stdcall]<int, VnPerformancePresetState*, VnPerformancePresetState*, int>)
            router.GetExportPointer(router.RustModule, "vn_perf_preset_apply");
        var cppPresetMatch = (delegate* unmanaged[Stdcall]<VnPerformancePresetState*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_perf_preset_match");
        var rustPresetMatch = (delegate* unmanaged[Stdcall]<VnPerformancePresetState*, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_perf_preset_match");
        var curPreset = new VnPerformancePresetState { AutoAnimationFps = 1, AnimationFps = 60 };
        VnPerformancePresetState nextC = default, nextR = default;
        int matchC = 0, matchR = 0;
        NativeBackendRouter.CompareStatus("m03", "vn_perf_preset_apply",
            cppPresetApply(VnPerfPresetBalanced, &curPreset, &nextC),
            rustPresetApply(VnPerfPresetBalanced, &curPreset, &nextR));
        NativeBackendRouter.CompareStruct("m03", "vn_perf_preset_apply", in nextC, in nextR);
        NativeBackendRouter.CompareStatus("m03", "vn_perf_preset_match",
            cppPresetMatch(&nextC, &matchC),
            rustPresetMatch(&nextR, &matchR));
        Assert.Equal(matchC, matchR);

        // 5. metrics
        var cppProcCpu = (delegate* unmanaged[Stdcall]<ulong, ulong, long, long, long, int, double, double*, int>)
            router.GetExportPointer(router.CppModule, "vn_perf_diag_compute_process_cpu");
        var rustProcCpu = (delegate* unmanaged[Stdcall]<ulong, ulong, long, long, long, int, double, double*, int>)
            router.GetExportPointer(router.RustModule, "vn_perf_diag_compute_process_cpu");
        double cpuC = 0, cpuR = 0;
        NativeBackendRouter.CompareStatus("m03", "vn_perf_diag_compute_process_cpu",
            cppProcCpu(2_000_000, 1_000_000, 20_000_000, 10_000_000, 10_000_000, 8, 5.0, &cpuC),
            rustProcCpu(2_000_000, 1_000_000, 20_000_000, 10_000_000, 10_000_000, 8, 5.0, &cpuR));
        Assert.Equal(cpuC, cpuR, 9);

        var cppGlobCpu = (delegate* unmanaged[Stdcall]<ulong, ulong, ulong, ulong, ulong, ulong, byte, double, double*, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_perf_diag_compute_global_cpu");
        var rustGlobCpu = (delegate* unmanaged[Stdcall]<ulong, ulong, ulong, ulong, ulong, ulong, byte, double, double*, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_perf_diag_compute_global_cpu");
        double gCpuC = 0, gCpuR = 0;
        byte gHasC = 0, gHasR = 0;
        NativeBackendRouter.CompareStatus("m03", "vn_perf_diag_compute_global_cpu",
            cppGlobCpu(200, 100, 400, 200, 400, 200, 1, 10.0, &gCpuC, &gHasC),
            rustGlobCpu(200, 100, 400, 200, 400, 200, 1, 10.0, &gCpuR, &gHasR));
        Assert.Equal(gHasC, gHasR);
        Assert.Equal(gCpuC, gCpuR, 9);

        // 6. atom
        var cppAtom = (delegate* unmanaged[Stdcall]<byte*, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_update_parse_atom");
        var rustAtom = (delegate* unmanaged[Stdcall]<byte*, int, char*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_update_parse_atom");
        byte[] atomBytes = File.ReadAllBytes(ResolveGoldenPath("release-feed-atom.xml"));
        char[] atomOutC = new char[16384], atomOutR = new char[16384];
        int atomLenC = 0, atomLenR = 0;
        fixed (byte* pAtom = atomBytes)
        fixed (char* pOutC = atomOutC, pOutR = atomOutR)
        {
            NativeBackendRouter.CompareStatus("m03", "vn_update_parse_atom",
                cppAtom(pAtom, atomBytes.Length, pOutC, atomOutC.Length, &atomLenC),
                rustAtom(pAtom, atomBytes.Length, pOutR, atomOutR.Length, &atomLenR));
        }
        using var atomDocC = JsonDocument.Parse(new string(atomOutC, 0, atomLenC));
        using var atomDocR = JsonDocument.Parse(new string(atomOutR, 0, atomLenR));
        Assert.Equal(atomDocC.RootElement.GetArrayLength(), atomDocR.RootElement.GetArrayLength());
        for (int i = 0; i < atomDocC.RootElement.GetArrayLength(); i++)
        {
            Assert.Equal(
                atomDocC.RootElement[i].GetProperty("tag_name").GetString(),
                atomDocR.RootElement[i].GetProperty("tag_name").GetString());
        }

        // 7. manifest_verify (ABI 2.2 Rust verify + C++/Rust thumbprint normalization parity)
        var cppThumb = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_update_security_policy_normalize_thumbprint");
        var rustThumb = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_update_security_policy_normalize_thumbprint");
        string rawThumb = "ab:cd:ef-01 23";
        Span<char> tOutC = stackalloc char[32], tOutR = stackalloc char[32];
        int tLenC = 0, tLenR = 0;
        fixed (char* pThumb = rawThumb, pTC = tOutC, pTR = tOutR)
        {
            NativeBackendRouter.CompareStatus("m03", "vn_update_security_policy_normalize_thumbprint",
                cppThumb(pThumb, rawThumb.Length, pTC, 32, &tLenC),
                rustThumb(pThumb, rawThumb.Length, pTR, 32, &tLenR));
        }
        Assert.Equal(tOutC[..tLenC].ToString(), tOutR[..tLenR].ToString());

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
