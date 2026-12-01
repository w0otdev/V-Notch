using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Services;
using VNotch.Services.AiUsage;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M05_PowerPrivacyNotifyBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    private readonly string _tempRoot;

    public M05_PowerPrivacyNotifyBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m05-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        try
        {
            if (Directory.Exists(_tempRoot))
            {
                Directory.Delete(_tempRoot, recursive: true);
            }
        }
        catch (IOException) { }
        catch (UnauthorizedAccessException) { }
    }

    private string CreateSubDir(string prefix)
    {
        string dir = Path.Combine(_tempRoot, $"{prefix}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(dir);
        return dir;
    }

    private static string ResolveGoldenPath(string fileName)
    {
        foreach (string seed in new[] { AppContext.BaseDirectory, Directory.GetCurrentDirectory() })
        {
            var dir = new DirectoryInfo(seed);
            while (dir != null)
            {
                string candidate = Path.Combine(dir.FullName, "tests", "golden", "m05-power-privacy-notify", fileName);
                if (File.Exists(candidate))
                {
                    return candidate;
                }
                dir = dir.Parent;
            }
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}'.");
    }

    private static JsonDocument LoadGolden(string fileName)
    {
        string path = ResolveGoldenPath(fileName);
        return JsonDocument.Parse(File.ReadAllText(path, Encoding.UTF8));
    }

    private static unsafe partial class RustM05Checks
    {
        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_claude_bridge_build_command_v2(
            byte* scriptUtf8,
            uint scriptLen,
            VnOwnedBytes* outUtf8);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_privacy_create(long session, uint pollMs, long* outHandle);

        [LibraryImport(NativeAbi.RustLibraryName)]
        internal static partial int vn_netprivacy_allows_v2(int feature, nint flagsPtr, byte* outAllowed);
    }

    // =========================================================================
    // 1. Battery & Bluetooth
    // =========================================================================

    [Fact]
    public unsafe void BatteryAndBluetooth_GoldenBehaviorAndBoundaryChecks()
    {
        using var doc = LoadGolden("battery-and-bluetooth.json");
        var root = doc.RootElement;

        // BatteryInfo formatting & ratios
        foreach (var item in root.GetProperty("batteryInfoFormattingCases").EnumerateArray())
        {
            var info = new BatteryInfo
            {
                HasBattery = item.GetProperty("hasBattery").GetBoolean(),
                IsPluggedIn = item.GetProperty("isPluggedIn").GetBoolean(),
                IsCharging = item.GetProperty("isCharging").GetBoolean(),
                Percentage = item.GetProperty("percentage").GetInt32(),
            };
            Assert.Equal(item.GetProperty("expectedIsFullyCharged").GetBoolean(), info.IsFullyCharged);
            Assert.Equal(item.GetProperty("expectedIsPowerConnected").GetBoolean(), info.IsPowerConnected);
            Assert.Equal(item.GetProperty("expectedFillRatio").GetDouble(), info.FillRatio, 6);
            Assert.Equal(item.GetProperty("expectedIcon").GetString(), info.GetBatteryIcon());
            Assert.Equal(item.GetProperty("expectedText").GetString(), info.GetPercentageText());
        }

        // SystemPowerStatus -> BatteryInfo
        foreach (var item in root.GetProperty("systemPowerStatusCases").EnumerateArray())
        {
            var info = new BatteryInfo();
            BatteryServiceImpl.ApplySystemPowerStatus(info, new BatteryServiceImpl.SystemPowerStatus
            {
                ACLineStatus = item.GetProperty("acLineStatus").GetByte(),
                BatteryFlag = item.GetProperty("batteryFlag").GetByte(),
                BatteryLifePercent = item.GetProperty("batteryLifePercent").GetByte(),
                SystemStatusFlag = item.GetProperty("systemStatusFlag").GetByte(),
                BatteryLifeTime = item.GetProperty("batteryLifeTime").GetInt32(),
                BatteryFullLifeTime = -1,
            });
            Assert.Equal(item.GetProperty("expectedHasBattery").GetBoolean(), info.HasBattery);
            Assert.Equal(item.GetProperty("expectedPercentage").GetInt32(), info.Percentage);
            Assert.Equal(item.GetProperty("expectedIsPluggedIn").GetBoolean(), info.IsPluggedIn);
            Assert.Equal(item.GetProperty("expectedIsCharging").GetBoolean(), info.IsCharging);
            Assert.Equal(item.GetProperty("expectedIsBatterySaver").GetBoolean(), info.IsBatterySaver);
            Assert.Equal(item.GetProperty("expectedRemainingMinutes").GetInt32(), info.RemainingMinutes);
        }

        // SystemBatteryState -> BatteryInfo
        foreach (var item in root.GetProperty("ntBatteryStateCases").EnumerateArray())
        {
            var info = new BatteryInfo
            {
                HasBattery = item.GetProperty("initialHasBattery").GetBoolean(),
                Percentage = item.GetProperty("initialPercentage").GetInt32(),
                RemainingMinutes = item.GetProperty("initialRemainingMinutes").GetInt32(),
            };
            BatteryServiceImpl.ApplyNtBatteryState(info, new BatteryServiceImpl.SystemBatteryState
            {
                AcOnLine = item.GetProperty("acOnLine").GetBoolean(),
                BatteryPresent = item.GetProperty("batteryPresent").GetBoolean(),
                Charging = item.GetProperty("charging").GetBoolean(),
                MaxCapacity = item.GetProperty("maxCapacity").GetUInt32(),
                RemainingCapacity = item.GetProperty("remainingCapacity").GetUInt32(),
                Rate = item.GetProperty("rate").GetInt32(),
            });
            Assert.Equal(item.GetProperty("expectedHasBattery").GetBoolean(), info.HasBattery);
            Assert.Equal(item.GetProperty("expectedPercentage").GetInt32(), info.Percentage);
            Assert.Equal(item.GetProperty("expectedIsPluggedIn").GetBoolean(), info.IsPluggedIn);
            Assert.Equal(item.GetProperty("expectedIsCharging").GetBoolean(), info.IsCharging);
            Assert.Equal(item.GetProperty("expectedRemainingMinutes").GetInt32(), info.RemainingMinutes);
            Assert.Equal(item.GetProperty("expectedPowerWatts").GetDouble(), info.PowerWatts, 6);
            Assert.Equal(item.GetProperty("expectedHasPowerRate").GetBoolean(), info.HasPowerRate);
        }

        // SelectSource
        var system = new BatteryInfo
        {
            DeviceId = NotchSettings.SystemBatteryDeviceId,
            DeviceName = "System",
            Percentage = 88,
            HasBattery = true,
            IsBatterySaver = true,
        };
        BatteryDevice[] btDevices =
        [
            new("bt-offline", "AirPods Pro", 95, false),
            new("bt-invalid", "Bad Reading", 101, true),
            new("bt-headset", "WH-1000XM5", 72, true),
            new("bt-mouse", "MX Master 3S", 40, true),
        ];
        foreach (var item in root.GetProperty("selectSourceCases").EnumerateArray())
        {
            var selected = BatteryServiceImpl.SelectSource(system, item.GetProperty("deviceId").GetString()!, btDevices);
            Assert.Equal(item.GetProperty("expectedDeviceId").GetString(), selected.DeviceId);
            Assert.Equal(item.GetProperty("expectedDeviceName").GetString(), selected.DeviceName);
            Assert.Equal(item.GetProperty("expectedPercentage").GetInt32(), selected.Percentage);
            Assert.Equal(item.GetProperty("expectedHasBattery").GetBoolean(), selected.HasBattery);
            Assert.Equal(item.GetProperty("expectedIsBatterySaver").GetBoolean(), selected.IsBatterySaver);
        }

        // Bluetooth battery percentage parsing (M05 ABI 2.2)
        foreach (var item in root.GetProperty("btParsePercentageCases").EnumerateArray())
        {
            byte[] bytes = item.GetProperty("bytes").EnumerateArray().Select(e => e.GetByte()).ToArray();
            Assert.Equal(item.GetProperty("expected").GetInt32(), M05Native.ParseBtBatteryPercentage(bytes));
        }

        // BluetoothMonitorService.DetectDeviceType & ExtractNameStart
        foreach (var item in root.GetProperty("btDeviceTypeCases").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            Assert.Equal((BluetoothDeviceType)item.GetProperty("expectedType").GetInt32(), BluetoothMonitorService.DetectDeviceType(name));
        }

        foreach (var item in root.GetProperty("btExtractNameStartCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            int expectedStart = item.GetProperty("expectedStart").GetInt32();
            Assert.Equal(id[expectedStart..], M05Native.ExtractBtNameFromId(id));
        }
    }

    [Fact]
    public void BatteryAndBluetooth_InvalidArgsAndLifecycle()
    {
        AssertBatteryAndBluetoothNativeInvalidArgs();

        // BluetoothMonitorService restart backoff + repeated create/dispose
        Assert.Equal(TimeSpan.FromMilliseconds(500), BluetoothMonitorService.ComputeRestartDelay(-5));
        Assert.Equal(TimeSpan.FromMilliseconds(500), BluetoothMonitorService.ComputeRestartDelay(0));
        Assert.Equal(TimeSpan.FromMilliseconds(1000), BluetoothMonitorService.ComputeRestartDelay(1));
        Assert.Equal(TimeSpan.FromMilliseconds(30000), BluetoothMonitorService.ComputeRestartDelay(10));

        SharedStaTestRunner.RunAsync(async () =>
        {
            var dispatcher = Dispatcher.CurrentDispatcher;
            for (int i = 0; i < 5; i++)
            {
                using var monitor = new BluetoothMonitorService(
                    dispatcher,
                    (_, _) => Task.CompletedTask,
                    () => { });
                monitor.AddDevice(new BluetoothDeviceInfo { Id = "bt-1", Name = "AirPods", DeviceType = BluetoothDeviceType.Headphones });
                monitor.RemoveDevice("bt-1");
                for (int r = 0; r < BluetoothMonitorService.MaxConsecutiveRestarts; r++)
                    Assert.True(monitor.TryScheduleRestartForTest());
                Assert.False(monitor.TryScheduleRestartForTest());
            }

            // Drain queued InvokeAsync callbacks from ExecuteDelayedRestartAsync before exiting
            // so all CancellationTokenSources are disposed and no operations remain pending.
            await dispatcher.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle);
        });
    }

    private static unsafe void AssertBatteryAndBluetoothNativeInvalidArgs()
    {
        M05Native.VnSystemPowerStatusPod sps = default;
        M05Native.VnNtBatteryStatePod sbs = default;
        M05Native.VnBatterySnapshotPod state = default;

        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_apply_system_power_status_v2(null, &state));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_apply_system_power_status_v2(&sps, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_apply_nt_battery_state_v2(null, &state));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_apply_nt_battery_state_v2(&sbs, null));

        // 0-capacity / overflow rate edge
        sbs.BatteryPresent = 1;
        sbs.MaxCapacity = 0;
        sbs.RemainingCapacity = 100;
        sbs.Rate = int.MinValue;
        state.Percentage = -1;
        Assert.Equal(VnOk, M05Native.vn_power_apply_nt_battery_state_v2(&sbs, &state));
        Assert.Equal(-1, state.Percentage);
        Assert.Equal(0, state.HasPowerRate);
        Assert.Equal(0.0, state.PowerWatts);

        // Bluetooth ABI 2.2 invalid args
        int outVal = 0;
        VnOwnedBytes ownedName = default;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_bt_detect_device_type(null, 0, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_bt_extract_name_from_id(null, 0, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_bt_extract_name_from_id(null, 1, &ownedName));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_bt_parse_percentage(null, 0, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_bt_parse_percentage(null, 1, &outVal));

        Assert.Equal(-1, M05Native.ParseBtBatteryPercentage(ReadOnlySpan<byte>.Empty));
        Assert.Equal(0, M05Native.ParseBtBatteryPercentage([0]));
        Assert.Equal(100, M05Native.ParseBtBatteryPercentage([100]));
        Assert.Equal(-1, M05Native.ParseBtBatteryPercentage([101]));
        Assert.Equal(-1, M05Native.ParseBtBatteryPercentage([50, 0]));
        byte[] hugeBytes = new byte[256];
        hugeBytes[0] = 75;
        Assert.Equal(-1, M05Native.ParseBtBatteryPercentage(hugeBytes));

        Assert.Equal((int)BluetoothDeviceType.Unknown, M05Native.DetectBtDeviceType(null));
        Assert.Equal((int)BluetoothDeviceType.Unknown, M05Native.DetectBtDeviceType(string.Empty));
        Assert.Equal(string.Empty, M05Native.ExtractBtNameFromId(null));
        Assert.Equal(string.Empty, M05Native.ExtractBtNameFromId(string.Empty));
    }

    // =========================================================================
    // 2. Privacy Indicators, Process Snapshot, Recorder & Mic Probes
    // =========================================================================

    [Fact]
    public unsafe void PrivacyAndRecorders_GoldenBehavior()
    {
        using var doc = LoadGolden("privacy-and-recorders.json");
        var root = doc.RootElement;

        // ScreenCaptureActivity overlay rules
        foreach (var item in root.GetProperty("captureOverlayCases").EnumerateArray())
        {
            bool actual = ScreenCaptureActivity.IsCaptureOverlay(
                item.GetProperty("className").GetString()!,
                item.GetProperty("processName").GetString()!,
                item.GetProperty("borderlessFullscreen").GetBoolean());
            Assert.Equal(item.GetProperty("expected").GetBoolean(), actual);
        }

        // PrivacyMonitorHandle ABI 2.2 snapshot + toggle
        using var privacy = PrivacyMonitorHandle.Create(0, 1000);
        privacy.SetEnabled(false);
        string snap = privacy.SnapshotStateJson();
        Assert.False(string.IsNullOrWhiteSpace(snap));
    }

    [Fact]
    public unsafe void PrivacyAndRecorders_ErrorBoundaryAndRepeatedLifecycle()
    {
        byte allowed = 0;
        byte* flagsBuf = stackalloc byte[16];
        Assert.Equal(VnErrInvalidArg, RustM05Checks.vn_privacy_create(0, 1000, null));
        Assert.Equal(VnErrInvalidArg, RustM05Checks.vn_netprivacy_allows_v2(0, 0, &allowed));
        Assert.Equal(VnErrInvalidArg, RustM05Checks.vn_netprivacy_allows_v2(0, (nint)flagsBuf, null));

        for (int iter = 0; iter < 15; iter++)
        {
            using var privacy = PrivacyMonitorHandle.Create(0, 1000);
            privacy.SetEnabled(iter % 2 == 0);
            Assert.False(string.IsNullOrWhiteSpace(privacy.SnapshotStateJson()));
        }

        // ScreenCaptureActivity handoff window
        long fakeTick = 10_000;
        bool keyDown = true;
        var captureActivity = new ScreenCaptureActivity(
            foreground: () => IntPtr.Zero,
            isCaptureWindow: _ => false,
            captureKeyDown: () => keyDown,
            ticks: () => fakeTick,
            pointerWindow: () => IntPtr.Zero);
        Assert.True(captureActivity.IsActive());
        keyDown = false;
        fakeTick += 999;
        Assert.True(captureActivity.IsActive());
        fakeTick += 1;
        Assert.False(captureActivity.IsActive());
    }

    // =========================================================================
    // 3. App Notifications
    // =========================================================================

    [Fact]
    public unsafe void AppNotifications_GoldenFilterMetricsInitialsAndCrop()
    {
        using var doc = LoadGolden("app-notifications.json");
        var root = doc.RootElement;

        AppNotificationService.ResetNativeState();
        try
        {
            const long nowMs = 1_700_000_000_000L;
            foreach (var item in root.GetProperty("filterAndFormatCases").EnumerateArray())
            {
                uint id = item.GetProperty("id").GetUInt32();
                long creationMs = nowMs + item.GetProperty("creationOffsetMs").GetInt64();
                bool accepted = AppNotificationService.TryEvaluateAndFormat(
                    id,
                    creationMs,
                    nowMs,
                    item.GetProperty("appId").GetString()!,
                    item.GetProperty("appName").GetString()!,
                    item.GetProperty("title").GetString()!,
                    item.GetProperty("body").GetString()!,
                    out string app,
                    out string title,
                    out string body);

                Assert.Equal(item.GetProperty("expectedAccepted").GetBoolean(), accepted);
                Assert.Equal(item.GetProperty("expectedApp").GetString(), app);
                Assert.Equal(item.GetProperty("expectedTitle").GetString(), title);
                Assert.Equal(item.GetProperty("expectedBody").GetString(), body);
            }

            // Dedup ring: seed existing ID, duplicate ID, duplicate content within 8000ms vs outside 8000ms, 64-slot ring eviction
            AppNotificationService.ResetNativeState();
            AppNotificationService.SeedExistingId(777, nowMs - 100);
            Assert.False(AppNotificationService.TryEvaluateAndFormat(777, nowMs, nowMs, "a", "Mail", "T", "B", out _, out _, out _));
            Assert.True(AppNotificationService.TryEvaluateAndFormat(778, nowMs, nowMs, "a", "Mail", "Hello", "World", out _, out _, out _));
            Assert.False(AppNotificationService.TryEvaluateAndFormat(779, nowMs, nowMs + 8000, "a", "MAIL", "hello", "world", out _, out _, out _));
            Assert.True(AppNotificationService.TryEvaluateAndFormat(780, nowMs + 8001, nowMs + 8001, "a", "MAIL", "hello", "world", out _, out _, out _));

            // Evict ID 777 by inserting 64 unique items into the 64-slot ring
            for (uint i = 1000; i < 1064; i++)
            {
                Assert.True(AppNotificationService.TryEvaluateAndFormat(i, nowMs + i, nowMs + i, "a", "App", $"T{i}", $"B{i}", out _, out _, out _));
            }
            Assert.True(AppNotificationService.TryEvaluateAndFormat(777, nowMs + 2000, nowMs + 2000, "a", "Mail", "Fresh", "", out _, out _, out _));
        }
        finally
        {
            AppNotificationService.ResetNativeState();
        }

        // Banner metrics
        foreach (var item in root.GetProperty("bannerMetricsCases").EnumerateArray())
        {
            var metrics = AppNotificationService.ComputeBannerMetrics(
                item.GetProperty("collapsedWidth").GetDouble(),
                item.GetProperty("collapsedHeight").GetDouble(),
                item.GetProperty("expandedWidth").GetDouble(),
                item.GetProperty("cornerRadiusCollapsed").GetDouble(),
                item.GetProperty("cornerRadiusExpanded").GetDouble(),
                item.GetProperty("isDynamicIsland").GetBoolean(),
                item.GetProperty("reduceMotion").GetBoolean(),
                item.GetProperty("configuredDurationMs").GetInt32(),
                item.GetProperty("title").GetString(),
                item.GetProperty("body").GetString());

            Assert.Equal(item.GetProperty("expectedWidth").GetDouble(), metrics.TargetWidth, 4);
            Assert.Equal(item.GetProperty("expectedHeight").GetDouble(), metrics.TargetHeight, 4);
            Assert.Equal(item.GetProperty("expectedCornerRadius").GetDouble(), metrics.TargetCornerRadius, 4);
            Assert.Equal(item.GetProperty("expectedMorphMs").GetInt32(), metrics.MorphDurationMs);
            Assert.Equal(item.GetProperty("expectedFadeMs").GetInt32(), metrics.ContentFadeMs);
            Assert.Equal(item.GetProperty("expectedDismissMs").GetInt32(), metrics.DismissDurationMs);
            Assert.Equal(item.GetProperty("expectedHasBody").GetByte(), metrics.HasBody);
            Assert.Equal(item.GetProperty("expectedIsMultiline").GetByte(), metrics.IsMultilineBody);
        }

        // Extract initials
        foreach (var item in root.GetProperty("extractInitialsCases").EnumerateArray())
        {
            Assert.Equal(
                item.GetProperty("expected").GetString(),
                AppNotificationService.ExtractInitials(item.GetProperty("title").GetString(), item.GetProperty("appName").GetString()));
        }

        // Icon crop bounds
        foreach (var item in root.GetProperty("iconCropBoundsCases").EnumerateArray())
        {
            int w = item.GetProperty("width").GetInt32();
            int h = item.GetProperty("height").GetInt32();
            byte[] bgra = new byte[w * h * 4];
            foreach (var pt in item.GetProperty("opaquePoints").EnumerateArray())
            {
                int x = pt[0].GetInt32();
                int y = pt[1].GetInt32();
                int idx = (y * w + x) * 4;
                bgra[idx + 0] = 255;
                bgra[idx + 1] = 255;
                bgra[idx + 2] = 255;
                bgra[idx + 3] = 255;
            }
            bool ok = AppNotificationService.TryComputeIconCropBounds(bgra, w, h, w * 4, out var rect, out bool shouldCrop);
            Assert.Equal(item.GetProperty("expectedHasOpaque").GetBoolean(), ok);
            Assert.Equal(item.GetProperty("expectedShouldCrop").GetBoolean(), shouldCrop);
            int[] expRect = item.GetProperty("expectedRect").EnumerateArray().Select(e => e.GetInt32()).ToArray();
            Assert.Equal(new Int32Rect(expRect[0], expRect[1], expRect[2], expRect[3]), rect);
        }
    }

    [Fact]
    public unsafe void AppNotifications_InvalidArgsAndSurrogateTruncation()
    {
        VnOwnedBytes owned = default;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_notify_compute_banner_metrics(null, 0, &owned));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_notify_extract_initials(null, &owned));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_notify_resolve_app_icon_source(null, &owned));

        // Surrogate pair preservation / safe formatting through NotificationMonitorHandle
        AppNotificationService.ResetNativeState();
        try
        {
            Assert.True(AppNotificationService.TryEvaluateAndFormat(
                9001, 1000, 1000, "app", "Mail", "A\U0001F680B", "Body",
                out string normApp, out string normTitle, out string normBody));
            Assert.Equal("Mail", normApp);
            Assert.Equal("A\U0001F680B", normTitle);
            Assert.Equal("Body", normBody);
        }
        finally
        {
            AppNotificationService.ResetNativeState();
        }
    }

    // =========================================================================
    // 4. AI Usage, Quota Alerts, Claude Bridge & Codex Session
    // =========================================================================

    [Fact]
    public unsafe void AiUsage_GoldenParsingAlertsVisualsBridgeAndPolicy()
    {
        using var doc = LoadGolden("ai-usage.json");
        var root = doc.RootElement;
        DateTimeOffset now = DateTimeOffset.FromUnixTimeSeconds(1800000000);

        // Window visual computation (ABI 2.2)
        foreach (var item in root.GetProperty("windowVisualCases").EnumerateArray())
        {
            bool hasReset = item.GetProperty("hasResetsAt").GetBoolean();
            bool hasUpdated = item.GetProperty("hasUpdatedAt").GetBoolean();
            var visual = M05Native.ComputeAiWindowVisual(new M05Native.VnAiWindowVisualRequest
            {
                UsedPercent = item.GetProperty("usedPercent").GetDouble(),
                DurationMinutes = item.GetProperty("durationMinutes").GetInt32(),
                ResetsAtUtcTicks = hasReset ? now.AddSeconds(item.GetProperty("resetOffsetSeconds").GetInt64()).UtcTicks : 0,
                UpdatedAtUtcTicks = hasUpdated ? now.AddSeconds(item.GetProperty("updatedOffsetSeconds").GetInt64()).UtcTicks : 0,
                NowUtcTicks = now.UtcTicks,
                Flags = (hasReset ? 1u : 0u) | (hasUpdated ? 2u : 0u),
            });
            Assert.Equal(item.GetProperty("expectedClampedUsed").GetDouble(), visual.ClampedUsedPercent, 6);
            Assert.Equal(item.GetProperty("expectedClampedRemaining").GetDouble(), visual.ClampedRemainingPercent, 6);
            Assert.Equal(item.GetProperty("expectedRowOpacity").GetDouble(), visual.RowOpacity, 6);
            Assert.Equal(item.GetProperty("expectedIsExpired").GetByte(), visual.IsExpired);
            Assert.Equal(item.GetProperty("expectedIsStale").GetByte(), visual.IsStale);
            Assert.Equal(item.GetProperty("expectedSeverity").GetByte(), visual.SeverityTier);
            Assert.Equal(item.GetProperty("expectedResetMode").GetByte(), visual.ResetMode);
            Assert.Equal(item.GetProperty("expectedResetHours").GetInt32(), visual.ResetHours);
            Assert.Equal(item.GetProperty("expectedResetMinutes").GetInt32(), visual.ResetMinutes);
        }

        // Claude bridge command encoding (ABI 2.2)
        const string cmdPrefix = "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ";
        foreach (var item in root.GetProperty("claudeBridgeCommandCases").EnumerateArray())
        {
            string script = item.GetProperty("script").GetString()!;
            byte[] utf8 = Encoding.UTF8.GetBytes(script);
            VnOwnedBytes owned = default;
            try
            {
                fixed (byte* pUtf8 = utf8)
                {
                    Assert.Equal(VnOk, RustM05Checks.vn_claude_bridge_build_command_v2(pUtf8, (uint)utf8.Length, &owned));
                }

                string actual = Encoding.UTF8.GetString(owned.AsSpan());
                if (item.TryGetProperty("expectedCommand", out var expCmd))
                {
                    Assert.Equal(expCmd.GetString(), actual);
                }

                Assert.StartsWith(cmdPrefix, actual, StringComparison.Ordinal);
                string decoded = Encoding.Unicode.GetString(Convert.FromBase64String(actual[cmdPrefix.Length..]));
                Assert.Equal(item.GetProperty("expectedPayload").GetString(), decoded);
            }
            finally
            {
                owned.Free();
            }
        }
    }

    [Fact]
    public unsafe void AiUsage_InvalidArgsAndRepeatedCreateDestroy()
    {
        // Claude bridge invalid args
        VnOwnedBytes badCmd = default;
        Assert.Equal(VnErrInvalidArg, RustM05Checks.vn_claude_bridge_build_command_v2(null, 1, &badCmd));

        // Repeated AiUsageMonitorHandle create/snapshot/dispose (25x)
        for (int i = 0; i < 25; i++)
        {
            using var ai = AiUsageMonitorHandle.Create(0);
            Assert.False(string.IsNullOrWhiteSpace(ai.SnapshotJson()));
        }

        // Quota preview invalid args
        uint msg = 0;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_ai_usage_preview_register(0, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_ai_usage_preview_register(0, &msg));

        // Account windows resolution + card summary + claude setup state
        int shortIdx = -99, longIdx = -99;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_ai_usage_resolve_account_windows_v2(null, 1, null, &longIdx));
        Assert.Equal(VnOk, M05Native.vn_ai_usage_resolve_account_windows_v2(null, 0, &shortIdx, &longIdx));
        Assert.Equal(-1, shortIdx);
        Assert.Equal(-1, longIdx);

        M05Native.VnAiWindowEntryPod[] entries =
        [
            new() { IsCodexBucket = 0, MatchesFirstBucket = 1, HasDuration = 1, DurationMinutes = 300 },
            new() { IsCodexBucket = 1, MatchesFirstBucket = 0, HasDuration = 1, DurationMinutes = 10080 },
            new() { IsCodexBucket = 1, MatchesFirstBucket = 0, HasDuration = 1, DurationMinutes = 300 },
        ];
        M05Native.ResolveAiAccountWindows(entries, out shortIdx, out longIdx);
        Assert.Equal(2, shortIdx);
        Assert.Equal(1, longIdx);

        long nowTicks = DateTimeOffset.FromUnixTimeSeconds(1800000000).UtcTicks;
        var summary = M05Native.ComputeAiCardSummary(new M05Native.VnAiCardSummaryRequest
        {
            State = (int)AiUsageState.Ready,
            WindowCount = 5,
            HasUpdatedAt = 1,
            UpdatedAtUtcTicks = nowTicks,
            NowUtcTicks = nowTicks,
        });
        Assert.Equal(1, summary.ShowQuotaRows);
        Assert.Equal(2, summary.VisibleWindowCount);
        Assert.Equal(0, summary.IsStale);
        Assert.Equal(0, summary.ActionKind);

        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, 1u | 2u, out byte actionKind, out int promptMode);
        Assert.Equal(1, actionKind);
        Assert.Equal(3, promptMode);
    }

    [Fact]
    public async Task AiUsage_IsolatedBridgeFilesAndMonitorLifecycle()
    {
        DateTimeOffset now = DateTimeOffset.UtcNow;
        string dataDir = CreateSubDir("ai-data");
        string claudeDir = CreateSubDir("claude-cfg");
        string settingsPath = Path.Combine(claudeDir, "settings.json");

        var bridge = new ClaudeUsageBridge(dataDir, settingsPath);
        Assert.Equal(default, bridge.InspectSetupState());

        Assert.Equal(ClaudeBridgeSetup.Installed, bridge.Install());
        Assert.True(File.Exists(Path.Combine(dataDir, "claude-statusline.ps1")));
        var status = bridge.InspectSetupState();
        Assert.True(status.HasSettingsFile);
        Assert.True(status.HasStatusLine);
        Assert.True(status.MatchesBridgeCommand);
        Assert.False(status.HasCustomApiEndpoint);
        Assert.Equal(ClaudeBridgeSetup.AlreadyInstalled, bridge.Install());

        string rustLocalAppData = CreateSubDir("rust-local");
        string rustSampleDir = Path.Combine(rustLocalAppData, "V-Notch", "ai-usage");
        Directory.CreateDirectory(rustSampleDir);
        string claudeJsonPath = Path.Combine(rustSampleDir, "claude.json");
        AiUsageFiles.WriteAtomic(claudeJsonPath,
            """{"observed_at":"__OBS__","rate_limits":{"five_hour":{"used_percentage":33.5,"resets_at":1800010000}}}"""
                .Replace("__OBS__", now.ToString("O"), StringComparison.Ordinal));
        string? prevLocalAppData = Environment.GetEnvironmentVariable("LOCALAPPDATA");
        Environment.SetEnvironmentVariable("LOCALAPPDATA", rustLocalAppData);
        try
        {
            using var aiHandle = AiUsageMonitorHandle.Create(0);
            using (var readyDoc = JsonDocument.Parse(aiHandle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpSample)))
            {
                Assert.Equal("Ready", readyDoc.RootElement.GetProperty("state").GetString());
                Assert.Equal(33.5, readyDoc.RootElement.GetProperty("windows")[0].GetProperty("usedPercent").GetDouble(), 6);
            }

            AiUsageFiles.WriteAtomic(claudeJsonPath,
                """{"observed_at":"__OBS__","rate_limits":{"five_hour":{"used_percentage":33.5,"resets_at":1800010000}}}"""
                    .Replace("__OBS__", now.AddMinutes(5).ToString("O"), StringComparison.Ordinal));
            using (var futureDoc = JsonDocument.Parse(aiHandle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpSample)))
            {
                Assert.Equal("Waiting", futureDoc.RootElement.GetProperty("state").GetString());
            }
        }
        finally
        {
            Environment.SetEnvironmentVariable("LOCALAPPDATA", prevLocalAppData);
        }

        Assert.True(bridge.Remove());
        Assert.False(bridge.Remove());

        await File.WriteAllTextAsync(settingsPath, """{"statusLine":{"type":"command","command":"custom.exe"},"env":{"ANTHROPIC_BASE_URL":"https://proxy.example.com"}}""");
        Assert.Equal(ClaudeBridgeSetup.ExistingStatusLine, bridge.Install());
        var customStatus = bridge.InspectSetupState();
        Assert.True(customStatus.HasStatusLine);
        Assert.False(customStatus.MatchesBridgeCommand);
        Assert.True(customStatus.HasCustomApiEndpoint);
        Assert.False(bridge.Remove());

        await using var monitor = new AiAccountUsageMonitor();
        monitor.ApplySettings(new NotchSettings
        {
            EnableAiUsageMonitoring = true,
            TrackCodexUsage = true,
            TrackClaudeUsage = false,
            AllowOnlineAi = false,
            EnableLocalOnlyMode = true,
        });
        Assert.Equal(AiUsageState.PrivacyBlocked, monitor.Codex.State);
        Assert.Equal(AiUsageState.Disabled, monitor.Claude.State);
        await monitor.RefreshAsync();
    }

    // =========================================================================
    // 5. Weather
    // =========================================================================

    [Fact]
    public unsafe void Weather_GoldenBehaviorAndSettingsDecisions()
    {
        using var doc = LoadGolden("weather.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("cleanCityCases").EnumerateArray())
        {
            string? input = item.GetProperty("input").GetString();
            string? expected = item.GetProperty("expected").GetString();
            Assert.Equal(expected, WeatherService.CleanCity(input));
        }

        string prevLang = Loc.CurrentLanguage;
        try
        {
            Loc.SetLanguage("en");
            foreach (var item in root.GetProperty("wmoCodeCases").EnumerateArray())
            {
                int code = item.GetProperty("code").GetInt32();
                string expectedDesc = item.GetProperty("expectedDescription").GetString()!;
                string expectedKey = item.GetProperty("expectedLocKey").GetString()!;
                Assert.Equal(expectedDesc, WeatherService.DescribeWeatherCode(code));
                Assert.Equal(expectedKey, WeatherConditionFormatter.GetLocalizationKey(code));
                Assert.Equal(Loc.Get(expectedKey), WeatherConditionFormatter.Format(code));
            }
        }
        finally
        {
            Loc.SetLanguage(prevLang);
        }

        foreach (var item in root.GetProperty("weatherSettingsDecisionCases").EnumerateArray())
        {
            byte prevFlags = (byte)(
                (item.GetProperty("prevEnable").GetByte() != 0 ? 1 : 0) |
                (item.GetProperty("prevLocalOnly").GetByte() != 0 ? 2 : 0) |
                (item.GetProperty("prevAllowOnline").GetByte() != 0 ? 4 : 0));
            byte curFlags = (byte)(
                (item.GetProperty("enable").GetByte() != 0 ? 1 : 0) |
                (item.GetProperty("localOnly").GetByte() != 0 ? 2 : 0) |
                (item.GetProperty("allowOnline").GetByte() != 0 ? 4 : 0));
            var decision = M05Native.EvaluateWeatherModule(
                item.GetProperty("prevCity").GetString()!,
                item.GetProperty("newCity").GetString()!,
                prevFlags,
                curFlags,
                item.GetProperty("isRunning").GetByte() != 0,
                item.GetProperty("isFetching").GetByte() != 0);
            Assert.Equal(item.GetProperty("expectedAction").GetInt32(), decision.Action);
            Assert.Equal(item.GetProperty("expectedShouldClear").GetByte(), decision.ShouldClear);
        }
    }

    private static unsafe void AssertWeatherNativeInvalidArgsAndEdges()
    {
        VnOwnedBytes owned = default;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_format_code(0, 0, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_format_code(0, 99, &owned));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_clean_city_v2(null, 1, &owned));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_clean_city_v2(null, 0, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_evaluate_module_v2(null, null));

        Assert.Equal("Clear", M05Native.FormatWeatherCode(0, M05Native.WeatherFormatDescription));
        Assert.Equal("weather.condition.clear", M05Native.FormatWeatherCode(0, M05Native.WeatherFormatLocalizationKey));

        var refreshable = M05Native.EvaluateWeatherModule(null, null, 1 | 4, 1 | 4, isRunning: false, isFetching: false);
        Assert.Equal(1, refreshable.CanRefresh);

        var blocked = M05Native.EvaluateWeatherModule(null, null, 1 | 2 | 4, 1 | 2 | 4, isRunning: false, isFetching: false);
        Assert.Equal(0, blocked.CanRefresh);
    }

    [Fact]
    public unsafe void Weather_InvalidArgsAndRustEngineLifecycle()
    {
        AssertWeatherNativeInvalidArgsAndEdges();

        Assert.Equal("Clear", WeatherService.DescribeWeatherCode(0));
        Assert.Equal("weather.condition.clear", WeatherConditionFormatter.GetLocalizationKey(0));
        Assert.Equal("Hanoi", WeatherService.CleanCity("  Hanoi\u0007  "));
        Assert.Null(WeatherService.CleanCity("  \t\r\n "));

        using var engine = WeatherEngineHandle.Create(M05SessionChannel.Shared.SessionId);
        engine.ApplySettingsJson("""{"enableWeather":false,"localOnly":true,"allowOnline":false,"city":"Hanoi","lastRefreshMs":0,"nowMs":0}""");
        Assert.Equal("null", engine.SnapshotJson());
    }

    // =========================================================================
    // 6. Calendar, CountdownHandle, CountdownController & TimerViewModel
    // =========================================================================

    [Fact]
    public void CountdownAndCalendar_GoldenStateTransitionsAndLifecycle()
    {
        using var doc = LoadGolden("countdown-timer.json");
        var root = doc.RootElement;

        // TimerViewModel SetCustomDuration clamp & display
        var vm = new TimerViewModel();
        foreach (var item in root.GetProperty("setCustomDurationClampCases").EnumerateArray())
        {
            Assert.True(vm.SetCustomDuration(TimeSpan.FromSeconds(item.GetProperty("inputSeconds").GetInt32())));
            Assert.Equal(TimeSpan.FromSeconds(item.GetProperty("expectedDurationSeconds").GetInt32()), vm.Duration);
            Assert.Equal(vm.Duration, vm.Remaining);
            Assert.False(vm.IsRunning);
            Assert.Equal(item.GetProperty("expectedDisplay").GetString(), vm.DisplayText);
        }

        // CountdownHandle deterministic timestamp sequence
        var seq = root.GetProperty("trackerLifecycleSequence");
        long durationTicks = TimeSpan.FromSeconds(seq.GetProperty("durationSeconds").GetInt32()).Ticks;
        using var cdHandle = CountdownHandle.Create(0);
        cdHandle.Command(M05Native.CountdownOpSetCustomTicks, durationTicks);
        long freq = Stopwatch.Frequency;

        foreach (var step in seq.GetProperty("steps").EnumerateArray())
        {
            string op = step.GetProperty("op").GetString()!;
            long ts = step.GetProperty("timestampSeconds").GetInt64() * freq;
            if (op == "start")
            {
                var snap = cdHandle.Command(M05Native.CountdownOpStart, ts);
                Assert.Equal(step.GetProperty("expectedIsRunning").GetBoolean(), snap.IsRunning != 0);
                Assert.Equal(step.GetProperty("expectedCompleted").GetBoolean(), snap.CompletedEdge != 0);
                Assert.Equal(TimeSpan.FromSeconds(step.GetProperty("expectedRemainingSeconds").GetInt32()).Ticks, snap.RemainingTicks);
            }
            else if (op == "advance")
            {
                var snap = cdHandle.Command(M05Native.CountdownOpTick, ts);
                Assert.Equal(step.GetProperty("expectedIsRunning").GetBoolean(), snap.IsRunning != 0);
                Assert.Equal(step.GetProperty("expectedCompleted").GetBoolean(), snap.CompletedEdge != 0);
                Assert.Equal(TimeSpan.FromSeconds(step.GetProperty("expectedRemainingSeconds").GetInt32()).Ticks, snap.RemainingTicks);
            }
            else if (op == "pause")
            {
                var snap = cdHandle.Command(M05Native.CountdownOpPause, ts);
                Assert.Equal(step.GetProperty("expectedIsRunning").GetBoolean(), snap.IsRunning != 0);
                Assert.Equal(step.GetProperty("expectedCompleted").GetBoolean(), snap.CompletedEdge != 0);
                Assert.Equal(TimeSpan.FromSeconds(step.GetProperty("expectedRemainingSeconds").GetInt32()).Ticks, snap.RemainingTicks);
            }
            else
            {
                throw new InvalidOperationException(op);
            }
        }

        // CountdownController lifecycle, completion-once guard, Adjust/Reset & Dispose
        Assert.Throws<ArgumentNullException>(() => new CountdownController(null!, a => a()));
        Assert.Throws<ArgumentNullException>(() => new CountdownController(new TimerViewModel(), null!));

        for (int cycle = 0; cycle < 10; cycle++)
        {
            var cVm = new TimerViewModel();
            cVm.SetCustomDuration(TimeSpan.FromSeconds(30));
            using var controller = new CountdownController(cVm, action => action());
            var completedRuns = new List<long>();
            int tickEvents = 0;
            controller.Completed += (_, args) => completedRuns.Add(args.RunId);
            controller.Tick += (_, _) => tickEvents++;

            Assert.True(controller.AdjustDuration(1));
            Assert.True(controller.Duration > TimeSpan.FromSeconds(30));
            Assert.True(controller.SetCustomDuration(TimeSpan.FromSeconds(20)));

            controller.Start();
            Assert.True(controller.IsRunning);
            Assert.False(controller.AdjustDuration(1)); // blocked while running

            Assert.False(controller.Advance(10 * freq));
            Assert.True(controller.Advance(21 * freq));
            Assert.Equal(2, tickEvents);
            var runId = Assert.Single(completedRuns);
            Assert.Equal(1L, runId);

            // Second advance after completion does nothing
            Assert.False(controller.Advance(30 * freq));
            Assert.Single(completedRuns);

            controller.Reset();
            Assert.False(controller.IsRunning);
            Assert.Equal(TimeSpan.FromSeconds(20), controller.Remaining);
            controller.Dispose();
            controller.Dispose(); // idempotent
            Assert.False(controller.Advance());
        }

        // CalendarModule lifecycle
        using var calendar = new CalendarModule();
        Assert.Equal("Calendar", calendar.ModuleName);
        Assert.Equal(TimeSpan.FromSeconds(30), calendar.TickInterval);
        Assert.False(calendar.IsRunning);
        int calendarTicks = 0;
        calendar.CalendarUpdated += (_, args) =>
        {
            Assert.NotEqual(default, args.Now);
            calendarTicks++;
        };
        calendar.Tick(); // ignored when stopped
        Assert.Equal(0, calendarTicks);

        calendar.Start();
        Assert.True(calendar.IsRunning);
        Assert.Equal(1, calendarTicks);

        calendar.Tick();
        Assert.Equal(2, calendarTicks);

        calendar.Stop();
        Assert.False(calendar.IsRunning);
        calendar.Tick();
        Assert.Equal(2, calendarTicks);
    }

    // =========================================================================
    // 7. Concurrent Thread-Safety Across M05 Components
    // =========================================================================

    [Fact]
    public unsafe void ConcurrentCalls_AreThreadSafeAcrossM05Components()
    {
        var previousCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            Parallel.For(0, 32, i =>
            {
                // Battery & Bluetooth
                var info = new BatteryInfo();
                BatteryServiceImpl.ApplySystemPowerStatus(info, new BatteryServiceImpl.SystemPowerStatus
                {
                    ACLineStatus = (byte)(i & 1),
                    BatteryFlag = 1,
                    BatteryLifePercent = (byte)(i % 101),
                    BatteryLifeTime = 600,
                });
                Assert.Equal(i % 101, info.Percentage);
                Assert.Equal(BluetoothDeviceType.Headphones, BluetoothMonitorService.DetectDeviceType($"Sony WH-{i}"));
                Assert.Equal(i % 101, M05Native.ParseBtBatteryPercentage([(byte)(i % 101)]));

                // Privacy handle per thread
                using (var privacy = PrivacyMonitorHandle.Create(0, 1000))
                {
                    Assert.False(string.IsNullOrWhiteSpace(privacy.SnapshotStateJson()));
                }

                // AppNotify stateless metrics & initials
                var metrics = AppNotificationService.ComputeBannerMetrics(230, 34, 580, 8, 20, i % 2 == 0, false, 5000, "Title", $"Body {i}");
                Assert.True(metrics.TargetWidth >= 388.0);
                Assert.Equal("AG", AppNotificationService.ExtractInitials("Hi", "Antigravity"));

                // AI Usage bridge & window visual
                byte[] scriptUtf8 = Encoding.UTF8.GetBytes($@"C:\Users\u{i}\claude-statusline.ps1");
                VnOwnedBytes cmdOwned = default;
                try
                {
                    fixed (byte* pScript = scriptUtf8)
                    {
                        Assert.Equal(VnOk, RustM05Checks.vn_claude_bridge_build_command_v2(pScript, (uint)scriptUtf8.Length, &cmdOwned));
                    }
                    Assert.True(cmdOwned.Len > 84);
                }
                finally
                {
                    cmdOwned.Free();
                }

                long nowTicks = 638500000000000000L;
                var visual = M05Native.ComputeAiWindowVisual(new M05Native.VnAiWindowVisualRequest
                {
                    UsedPercent = i % 101,
                    ResetsAtUtcTicks = nowTicks + 3600_0000000L,
                    UpdatedAtUtcTicks = nowTicks,
                    NowUtcTicks = nowTicks,
                    DurationMinutes = 300,
                    Flags = 3u,
                });
                Assert.Equal(i % 101, visual.ClampedUsedPercent);

                // Weather stateless helpers
                Assert.Equal($"City {i}", WeatherService.CleanCity($"  City {i}\u0007 "));
                Assert.Equal("Clear", WeatherService.DescribeWeatherCode(0));

                // Independent CountdownHandle per thread
                using var cd = CountdownHandle.Create(0);
                cd.Command(M05Native.CountdownOpSetCustomTicks, TimeSpan.FromSeconds(100).Ticks);
                cd.Command(M05Native.CountdownOpStart, 100 * Stopwatch.Frequency);
                var snap = cd.Command(M05Native.CountdownOpTick, (100 + i) * Stopwatch.Frequency);
                Assert.Equal(TimeSpan.FromSeconds(100 - i).Ticks, snap.RemainingTicks);
            });
        }
        finally
        {
            CultureInfo.CurrentCulture = previousCulture;
        }
    }

    // =========================================================================
    // 8. Rust ABI 2.2 POD Sizes, SafeHandles, Error Paths & Leak Checks
    // =========================================================================

    [Fact]
    public unsafe void AbiV2_PodSizes_SafeHandles_ErrorPaths_And_LeakChecks()
    {
        Assert.Equal(32, sizeof(M05Native.VnBatterySnapshotPod));
        Assert.Equal(40, sizeof(M05Native.VnCountdownSnapshotPod));
        Assert.Equal(16, sizeof(M05Native.VnBtBatteryQueryRequest));
        Assert.Equal(24, sizeof(M05Native.VnBtNotifyCommandRequest));
        Assert.Equal(24, sizeof(M05Native.VnNotifyActivateRequest));
        Assert.Equal(24, sizeof(M05Native.VnCalendarGeometryPod));
        Assert.Equal(16, sizeof(M05Native.VnCalendarScrollRequest));
        Assert.Equal(24, sizeof(M05Native.VnCalendarScrollResultPod));
        Assert.Equal(16, sizeof(M05Native.VnSystemPowerStatusPod));
        Assert.Equal(24, sizeof(M05Native.VnNtBatteryStatePod));
        Assert.Equal(40, sizeof(M05Native.VnAiWindowVisualRequest));
        Assert.Equal(40, sizeof(M05Native.VnAiWindowVisualPod));
        Assert.Equal(32, sizeof(M05Native.VnAiCardSummaryRequest));
        Assert.Equal(8, sizeof(M05Native.VnAiCardSummaryPod));
        Assert.Equal(8, sizeof(M05Native.VnAiWindowEntryPod));
        Assert.Equal(32, sizeof(M05Native.VnWeatherModuleRequest));
        Assert.Equal(8, sizeof(M05Native.VnWeatherModuleDecisionPod));

        // Null/invalid ABI 2.2 error checks
        VnOwnedBytes owned = default;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_m05_poll_events(0, 10, &owned));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_m05_poll_events(1, 10, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_m05_set_wake_hwnd(0, 0));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_power_bt_detect_device_type(null, 1, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_notify_compute_banner_metrics(null, 0, &owned));
        uint previewMsg = 0;
        Assert.Equal(VnErrInvalidArg, M05Native.vn_ai_usage_preview_register(0, &previewMsg));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_format_code(0, 99, &owned));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_weather_evaluate_module_v2(null, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_countdown_adjust_ticks_v2(0, 1, null, null));
        Assert.Equal(VnErrInvalidArg, M05Native.vn_calendar_clamp_index_v2(0, null));

        // Repeated create/use/dispose & double-dispose & ObjectDisposedException across all 6 SafeHandles
        for (int i = 0; i < 64; i++)
        {
            using var power = PowerBtMonitorHandle.Create(0);
            _ = power.QueryBattery(null, out _);

            using var privacy = PrivacyMonitorHandle.Create(0, 1000);
            _ = privacy.SnapshotStateJson();

            using var notify = NotificationMonitorHandle.Create(0, enabled: false);
            notify.ResetState();

            using var ai = AiUsageMonitorHandle.Create(0);
            _ = ai.SnapshotJson();

            using var weather = WeatherEngineHandle.Create(0);
            _ = weather.SnapshotJson();

            using var countdown = CountdownHandle.Create(0);
            _ = countdown.Command(M05Native.CountdownOpSnapshot);

            if (i == 0)
            {
                power.Dispose(); power.Dispose();
                Assert.Throws<ObjectDisposedException>(() => power.QueryBattery(null, out _));

                privacy.Dispose(); privacy.Dispose();
                Assert.Throws<ObjectDisposedException>(() => privacy.SnapshotStateJson());

                notify.Dispose(); notify.Dispose();
                Assert.Throws<ObjectDisposedException>(() => notify.ResetState());

                ai.Dispose(); ai.Dispose();
                Assert.Throws<ObjectDisposedException>(() => ai.SnapshotJson());

                weather.Dispose(); weather.Dispose();
                Assert.Throws<ObjectDisposedException>(() => weather.SnapshotJson());

                countdown.Dispose(); countdown.Dispose();
                Assert.Throws<ObjectDisposedException>(() => countdown.Command(M05Native.CountdownOpSnapshot));
            }
        }

        // M05SessionChannel attach/drain/dispose under concurrent access
        using var channel = new M05SessionChannel();
        using var sub = channel.Subscribe((_, _) => { }, requireBackgroundPump: false);
        channel.AttachWakeHwnd(new nint(0x1234));
        channel.AttachWakeHwnd(0);
        channel.Dispose();
        channel.AttachWakeHwnd(new nint(0x5678));
    }
}
