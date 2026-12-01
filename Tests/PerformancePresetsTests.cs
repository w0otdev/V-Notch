using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed partial class PerformancePresetsTests
{
    [StructLayout(LayoutKind.Sequential)]
    private struct VnPerformancePresetStateV2
    {
        public byte AutoAnimationFps;
        private byte _pad0;
        private byte _pad1;
        private byte _pad2;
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

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_preset_apply_v2(
        int presetId,
        in VnPerformancePresetStateV2 currentState,
        out VnPerformancePresetStateV2 outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_perf_preset_match_v2(
        in VnPerformancePresetStateV2 state,
        out int outPresetId);

    [Fact]
    public void StructLayout_MatchesNaturalNativeAbi()
    {
        Assert.Equal(28, Marshal.SizeOf<VnPerformancePresetStateV2>());
        Assert.Equal(PerformancePresetCatalog.PresetCount, PerformancePresetCatalog.All.Count);
    }

    [Theory]
    [InlineData(PerformancePresetCatalog.PresetEco, 0)]
    [InlineData(PerformancePresetCatalog.PresetEveryday, 0)]
    [InlineData(PerformancePresetCatalog.PresetBalanced, 1)]
    [InlineData(PerformancePresetCatalog.PresetHighEnd, 1)]
    public void ApplyAndMatch_RoundTripsAllHardwareTiers(int presetId, byte expectedLiquidGlassWhenEnabled)
    {
        var initial = new VnPerformancePresetStateV2
        {
            AutoAnimationFps = 1,
            AnimationFps = 165,
            EnableBlurEffects = 1,
            EnableSubjectBlur = 1,
            EnableSmartCrop = 1,
            ShowMediaArtBackground = 1,
            EnableShadow = 1,
            IsLiquidGlass = 1,
            UseGpuRefraction = 1,
            UseUltimateGpu = 0,
            GlassTargetFps = 60,
            GpuPreference = 0,
            ProcessPriority = 0,
        };

        int applyStatus = vn_perf_preset_apply_v2(presetId, in initial, out VnPerformancePresetStateV2 applied);
        Assert.Equal((int)NativeStatus.Ok, applyStatus);
        Assert.Equal(expectedLiquidGlassWhenEnabled, applied.IsLiquidGlass);

        int matchStatus = vn_perf_preset_match_v2(in applied, out int matchedId);
        Assert.Equal((int)NativeStatus.Ok, matchStatus);
        Assert.Equal(presetId, matchedId);
    }

    [Fact]
    public void Session_CapturesBackupOncePreservesAcrossPresetsAndRestoresWithoutManualLoad()
    {
        string tempDir = Path.Combine(Path.GetTempPath(), "vnotch-perf-preset-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tempDir);
        string backupPath = Path.Combine(tempDir, PerformancePresetCatalog.BackupFileName);

        try
        {
            var stubAppService = new StubSettingsApplicationService();
            var session = new PerformancePresetSession { BackupFilePathOverride = backupPath };

            var userCustom = new NotchSettings
            {
                AutoAnimationFps = false,
                AnimationFps = 144,
                EnableBlurEffects = true,
                EnableSubjectBlur = false,
                EnableSmartCrop = true,
                ShowMediaArtBackground = true,
                EnableShadow = true,
                NotchStyle = "liquid-glass",
                GpuPreference = 0,
                ProcessPriority = ProcessPriorityPolicy.Normal,
                SpotlightOpenAIApiKey = "sk-live-secret",
            };

            Assert.Equal(PerformancePresetCatalog.SelectionCustom, session.ResolveActiveSelection(userCustom));

            // 1. Selecting Eco backs up userCustom immediately and writes .vns file.
            Assert.True(session.TryPreparePresetSelection(
                PerformancePresetCatalog.PresetEco,
                stubAppService,
                userCustom,
                out NotchSettings ecoSnapshot,
                out bool capturedFirst));
            session.CommitPresetApplied(ecoSnapshot);

            Assert.True(capturedFirst);
            Assert.True(session.HasUserBackup);
            Assert.True(File.Exists(backupPath));
            Assert.Equal(PerformancePresetCatalog.PresetEco, session.ResolveActiveSelection(ecoSnapshot));
            Assert.Equal(60, ecoSnapshot.AnimationFps);
            Assert.False(ecoSnapshot.EnableBlurEffects);

            // 2. Switching directly to HighEnd keeps original userCustom backup intact.
            Assert.True(session.TryPreparePresetSelection(
                PerformancePresetCatalog.PresetHighEnd,
                stubAppService,
                ecoSnapshot,
                out NotchSettings highSnapshot,
                out bool capturedSecond));
            session.CommitPresetApplied(highSnapshot);

            Assert.False(capturedSecond);
            Assert.Equal(PerformancePresetCatalog.PresetHighEnd, session.ResolveActiveSelection(highSnapshot));

            // 3. Reopening a fresh session loads the .vns backup automatically and rolls back while keeping live API keys.
            var reopenedSession = new PerformancePresetSession { BackupFilePathOverride = backupPath };
            reopenedSession.EnsureDiskBackupLoaded(stubAppService, highSnapshot);
            Assert.True(reopenedSession.HasUserBackup);

            Assert.True(reopenedSession.TryPrepareRollback(stubAppService, highSnapshot, out NotchSettings restored));
            reopenedSession.CommitRollbackApplied(restored);

            Assert.Equal(144, restored.AnimationFps);
            Assert.Equal("liquid-glass", restored.NotchStyle);
            Assert.Equal("sk-live-secret", restored.SpotlightOpenAIApiKey);
            Assert.Equal(PerformancePresetCatalog.SelectionBackup, reopenedSession.ResolveActiveSelection(restored));
        }
        finally
        {
            if (Directory.Exists(tempDir))
            {
                Directory.Delete(tempDir, recursive: true);
            }
        }
    }

    [Fact]
    public void RecommendHardwareTier_ReturnsValidPresetIndex()
    {
        int tier = PerformancePresetCatalog.QueryRecommendedHardwareTier();
        Assert.InRange(tier, 0, PerformancePresetCatalog.PresetCount - 1);
    }

    private sealed class StubSettingsApplicationService : ISettingsApplicationService
    {
        public event EventHandler<NotchSettings>? SettingsApplied;

        public NotchSettings Load() => new();

        public Task ApplyAsync(NotchSettings settings, CancellationToken ct = default)
        {
            SettingsApplied?.Invoke(this, settings.Clone());
            return Task.CompletedTask;
        }

        public Task<(NotchSettings Settings, bool RequiresRestart)> ImportAsync(
            string filePath,
            NotchSettings? currentSettings = null,
            CancellationToken ct = default)
        {
            string json = File.ReadAllText(filePath);
            return Task.FromResult(SettingsService.ImportSettingsFromString(json, currentSettings));
        }

        public void Export(string filePath, NotchSettings settings)
        {
            string? dir = Path.GetDirectoryName(filePath);
            if (!string.IsNullOrEmpty(dir))
            {
                Directory.CreateDirectory(dir);
            }
            using var svc = new SettingsService(filePath);
            File.WriteAllText(filePath, svc.ExportSettingsToString(settings));
        }

        public bool IsAutoStartEnabled() => false;
    }
}
