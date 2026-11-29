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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSystemPowerStatus
    {
        public byte AcLineStatus;
        public byte BatteryFlag;
        public byte BatteryLifePercent;
        public byte SystemStatusFlag;
        public int BatteryLifeTime;
        public int BatteryFullLifeTime;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSystemBatteryState
    {
        public byte AcOnLine;
        public byte BatteryPresent;
        public byte Charging;
        public byte Discharging;
        public byte Spare1_0;
        public byte Spare1_1;
        public byte Spare1_2;
        public byte Spare1_3;
        public uint MaxCapacity;
        public uint RemainingCapacity;
        public int Rate;
        public uint EstimatedTime;
        public uint DefaultAlert1;
        public uint DefaultAlert2;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnBatteryStateOut
    {
        public int Percentage;
        public byte IsCharging;
        public byte IsPluggedIn;
        public byte IsBatterySaver;
        public byte HasBattery;
        public int RemainingMinutes;
        public double PowerWatts;
        public byte HasPowerRate;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private unsafe struct VnCoreBtBatteryDevice
    {
        public int Percentage;
        public byte IsConnected;
        public byte Reserved;
        public ushort IdLen;
        public ushort NameLen;
        public fixed char Id[260];
        public fixed char Name[512];
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private unsafe struct VnConsentStoreEntry
    {
        public long LastStartFileTime;
        public int RawLen;
        public int DisplayStart;
        public int DisplayLen;
        public fixed char RawName[260];
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnActiveAppSlice
    {
        public int NameOffset;
        public int NameLen;
        public long LastStartFileTime;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnIconCropRect
    {
        public int X;
        public int Y;
        public int Width;
        public int Height;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAiUsageWindowEntry
    {
        public byte IsCodexBucket;
        public byte MatchesFirstBucket;
        public byte HasDuration;
        public byte Reserved;
        public int DurationMinutes;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAppNotificationFilterResult
    {
        public byte Accepted;
        public ulong ContentHash;
        public int NormalizedAppLen;
        public int NormalizedTitleLen;
        public int NormalizedBodyLen;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAiQuotaWindowVisualOut
    {
        public double ClampedUsedPercent;
        public double ClampedRemainingPercent;
        public double RowOpacity;
        public byte IsExpired;
        public byte IsStale;
        public byte SeverityTier;
        public byte ResetMode;
        public int ResetHours;
        public int ResetMinutes;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAiProviderCardSummaryOut
    {
        public byte ShowQuotaRows;
        public int VisibleWindowCount;
        public byte IsStale;
        public byte ActionKind;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnWeatherSettingsInput
    {
        public byte PreviousEnableWeather;
        public byte PreviousLocalOnly;
        public byte PreviousAllowOnline;
        public byte EnableWeather;
        public byte LocalOnly;
        public byte AllowOnline;
        public byte IsRunning;
        public byte IsFetching;
    }

    private static unsafe partial class NativeBoundary
    {
        private const string NativeDll = NativeAbi.LibraryName;

        // Battery
        [LibraryImport(NativeDll)]
        internal static partial int vn_battery_apply_system_power_status(VnSystemPowerStatus* status, VnBatteryStateOut* ioState);

        [LibraryImport(NativeDll)]
        internal static partial int vn_battery_apply_nt_battery_state(VnSystemBatteryState* state, VnBatteryStateOut* ioState);

        [LibraryImport(NativeDll)]
        internal static partial int vn_battery_query_all(VnBatteryStateOut* outState);

        // Bluetooth
        [LibraryImport(NativeDll)]
        internal static partial int vn_bluetooth_monitor_detect_device_type(char* namePtr, int nameLen, int* outType);

        [LibraryImport(NativeDll)]
        internal static partial int vn_bluetooth_monitor_extract_name_start(char* idPtr, int idLen, int* outStart);

        [LibraryImport(NativeDll)]
        internal static partial int vn_bluetooth_battery_parse_percentage(byte* buf, int len, int* outPercentage);

        [LibraryImport(NativeDll)]
        internal static partial int vn_bluetooth_battery_read_devices(VnCoreBtBatteryDevice* outDevices, int cap, int* outTotalCount);

        // Privacy
        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_indicator_has_min_active_duration(
            long startFileTime, long utcNowTicks, long minimumTicks, byte* outActive);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_indicator_is_ignored_mic_process(
            char* processName, int processNameLen, byte* outIgnored);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_indicator_normalize_app_name_slice(
            char* raw, int rawLen, int* outStart, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_indicator_evaluate_mic_gate(
            byte hasCandidate, byte hasActiveSession, float peakLevel, float signalThreshold,
            long holdDurationTicks, long utcNowTicks, long* inoutLastSignalUtcTicks, byte* outActive);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_indicator_merge_active_apps(
            VnActiveAppSlice* items, int itemCount, char* charPool, int charPoolLen,
            byte sortByName, int* outIndices, int outCap, int* outCount);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consumers_create(Win32Interop.VnProcessEntry* entries, int count, long* handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consumers_close(long handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consumers_match(long handle, char* raw, int length, uint pid, byte* match);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consent_cache_create(long* handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consent_cache_close(long handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consent_cache_refresh(long handle, byte changed);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consumers_cache_package(uint pid, char* family, int length, long expires, long now);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consumers_query_package_cache(uint pid, int* count, byte* contains);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_consumers_clear_package_cache();

        [LibraryImport(NativeDll)]
        internal static partial int vn_privproc_matches_exe_name(char* entryExeFile, char* exeName, int exeNameLen, byte* outMatches);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privproc_contains_consumer(
            Win32Interop.VnProcessEntry* entries, int count, char* consumer, int length, byte package, byte* running);

        [LibraryImport(NativeDll)]
        internal static partial int vn_process_snapshot(Win32Interop.VnProcessEntry* buffer, int capacity, int* outWritten, int* outTotal);

        [LibraryImport(NativeDll)]
        internal static partial int vn_bandicam_is_supported_output_path(char* pathPtr, int pathLen, byte* outSupported);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ffmpeg_is_screen_capture_command(char* cmdPtr, int cmdLen, byte* outIsCapture);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ffmpeg_read_process_command_line(uint processId, char* outBuf, int outCap, int* outWritten);

        [LibraryImport(NativeDll)]
        internal static partial int vn_privacy_poll_recorders(Win32Interop.VnProcessEntry* entries, int count, byte capture, byte* active);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_create(nint callback, long context, long* outHandle, int* outHresult);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_destroy(long handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_clear(long handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_rebuild(long handle, int* outCount, int* outHresult);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_get_process_id(long handle, int index, uint* outProcessId);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_keep(long handle, uint* processIds, int count, int* outCount);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mic_probe_sample(long handle, byte* outHasActive, float* outPeak, byte* outAnyInvalid);

        // App Notifications
        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_reset_state();

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_seed_existing_id(uint notificationId, long creationUnixMs);

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_evaluate_and_format(
            uint notificationId, long creationUnixMs, long nowUnixMs,
            char* appIdPtr, int appIdLen, char* appNamePtr, int appNameLen,
            char* titlePtr, int titleLen, char* bodyPtr, int bodyLen,
            char* outAppBuf, int appCap, char* outTitleBuf, int titleCap, char* outBodyBuf, int bodyCap,
            VnAppNotificationFilterResult* outResult);

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_compute_banner_metrics(
            double collapsedWidth, double collapsedHeight, double expandedWidth,
            double cornerRadiusCollapsed, double cornerRadiusExpanded,
            byte isDynamicIsland, byte reduceMotion, int configuredDurationMs,
            int titleLen, int bodyLen, byte hasNewlineInBody,
            VnAppNotificationBannerMetrics* outMetrics);

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_extract_initials(
            char* titlePtr, int titleLen, char* appNamePtr, int appNameLen,
            char* outBuf, int bufCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_compute_icon_crop_bounds(
            byte* bgra, int width, int height, int stride, byte alphaThreshold,
            VnIconCropRect* outCrop, byte* outHasOpaque, byte* outShouldCrop);

        // AI Usage
        [LibraryImport(NativeDll)]
        internal static partial int vn_claude_bridge_build_command(
            char* scriptPtr, int scriptLen, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_quota_notifications_create(nint* outTracker);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_quota_notifications_destroy(nint tracker);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_quota_notifications_evaluate(
            nint tracker, int provider, int state,
            char* accountPtr, int accountLen, char* bucketPtr, int bucketLen, char* labelPtr, int labelLen,
            int durationMinutes, double usedPercent, long resetUtcTicks, long updatedUtcTicks, long nowUtcTicks,
            int* outThreshold);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_quota_preview_register(nint window, uint* outMessage);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_quota_preview_unregister(nint window);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_quota_preview_send(char* thresholdPtr, int thresholdLen, char* providerPtr, int providerLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_usage_compute_window_visual(
            double usedPercent, int durationMinutes, byte hasResetsAt, long resetsAtUtcTicks,
            byte hasUpdatedAt, long updatedAtUtcTicks, long nowUtcTicks,
            VnAiQuotaWindowVisualOut* outVisual);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_usage_compute_card_summary(
            int state, int windowCount, byte hasUpdatedAt, long updatedAtUtcTicks, long nowUtcTicks,
            VnAiProviderCardSummaryOut* outSummary);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_usage_resolve_claude_setup_state(
            int usageState, byte hasSettingsFile, byte hasStatusLine, byte matchesBridgeCommand, byte hasCustomApiEndpoint,
            byte* outActionKind, int* outPromptMode);

        [LibraryImport(NativeDll)]
        internal static partial int vn_ai_usage_resolve_account_windows(
            VnAiUsageWindowEntry* entries, int count, int* outShortIdx, int* outLongIdx);

        // Weather
        [LibraryImport(NativeDll)]
        internal static partial int vn_weather_service_clean_city(
            char* cityPtr, int cityLen, char* outBuf, int outCap, int* outLen, byte* outHasValue);

        [LibraryImport(NativeDll)]
        internal static partial int vn_weather_service_describe_code(int code, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_weather_service_round_temperature(double value, int* outRounded);

        [LibraryImport(NativeDll)]
        internal static partial int vn_weather_get_localization_key(int weatherCode, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_weather_can_refresh(
            byte enableWeather, byte localOnly, byte allowOnline, byte isFetching, byte* outCanRefresh);

        [LibraryImport(NativeDll)]
        internal static partial int vn_weather_decide_settings_change(
            VnWeatherSettingsInput* input, char* prevCity, int prevLen, char* newCity, int newLen,
            int* outAction, byte* outShouldClear);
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
            int start = -1;
            fixed (char* pId = id)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_extract_name_start(pId, id.Length, &start));
            }
            Assert.Equal(item.GetProperty("expectedStart").GetInt32(), start);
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
        VnSystemPowerStatus sps = default;
        VnSystemBatteryState sbs = default;
        VnBatteryStateOut state = default;

        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_battery_apply_system_power_status(null, &state));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_battery_apply_system_power_status(&sps, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_battery_apply_nt_battery_state(null, &state));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_battery_apply_nt_battery_state(&sbs, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_battery_query_all(null));
        Assert.Equal(VnOk, NativeBoundary.vn_battery_query_all(&state));

        // 0-capacity / overflow rate edge
        sbs.BatteryPresent = 1;
        sbs.MaxCapacity = 0;
        sbs.RemainingCapacity = 100;
        sbs.Rate = int.MinValue;
        state.Percentage = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_battery_apply_nt_battery_state(&sbs, &state));
        Assert.Equal(-1, state.Percentage);
        Assert.Equal(0, state.HasPowerRate);
        Assert.Equal(0.0, state.PowerWatts);

        // Bluetooth ABI invalid args
        int outVal = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_monitor_detect_device_type(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_monitor_extract_name_start(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_battery_parse_percentage(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_battery_parse_percentage(null, 1, &outVal));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_battery_parse_percentage(null, -1, &outVal));

        int btCount = -1;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_battery_read_devices(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_battery_read_devices(null, 1, &btCount));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bluetooth_battery_read_devices(null, -1, &btCount));

        // Synthetic buffer parsing & monitor name/type checks without enumerating live PnP Bluetooth radios
        int parsedPct = -99;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_battery_parse_percentage(null, 0, &parsedPct));
        Assert.Equal(-1, parsedPct);

        byte[] validZero = [0];
        byte[] validMax = [100];
        byte[] outOfRange = [101];
        byte[] twoBytes = [50, 0];
        byte[] hugeBytes = new byte[256];
        hugeBytes[0] = 75;
        fixed (byte* pZero = validZero, pMax = validMax, pOor = outOfRange, pTwo = twoBytes, pHuge = hugeBytes)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_battery_parse_percentage(pZero, validZero.Length, &parsedPct));
            Assert.Equal(0, parsedPct);
            Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_battery_parse_percentage(pMax, validMax.Length, &parsedPct));
            Assert.Equal(100, parsedPct);
            Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_battery_parse_percentage(pOor, outOfRange.Length, &parsedPct));
            Assert.Equal(-1, parsedPct);
            Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_battery_parse_percentage(pTwo, twoBytes.Length, &parsedPct));
            Assert.Equal(-1, parsedPct);
            Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_battery_parse_percentage(pHuge, hugeBytes.Length, &parsedPct));
            Assert.Equal(-1, parsedPct);
        }

        int btType = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_detect_device_type(null, 1, &btType));
        Assert.Equal((int)BluetoothDeviceType.Unknown, btType);
        btType = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_detect_device_type(null, -1, &btType));
        Assert.Equal((int)BluetoothDeviceType.Unknown, btType);
        btType = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_detect_device_type(null, 0, &btType));
        Assert.Equal((int)BluetoothDeviceType.Unknown, btType);

        int nameStart = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_extract_name_start(null, 1, &nameStart));
        Assert.Equal(0, nameStart);
        nameStart = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_extract_name_start(null, -1, &nameStart));
        Assert.Equal(0, nameStart);
        nameStart = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_bluetooth_monitor_extract_name_start(null, 0, &nameStart));
        Assert.Equal(0, nameStart);
    }

    // =========================================================================
    // 2. Privacy Indicators, Process Snapshot, Recorder & Mic Probes
    // =========================================================================

    [Fact]
    public unsafe void PrivacyAndRecorders_GoldenBehavior()
    {
        using var doc = LoadGolden("privacy-and-recorders.json");
        var root = doc.RootElement;

        // Bandicam output path probe
        foreach (var item in root.GetProperty("bandicamPathCases").EnumerateArray())
        {
            string path = item.GetProperty("path").GetString()!;
            byte supported = 99;
            fixed (char* pPath = path)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_bandicam_is_supported_output_path(pPath, path.Length, &supported));
            }
            Assert.Equal(item.GetProperty("expected").GetBoolean(), supported != 0);
        }

        // FFmpeg command probe
        foreach (var item in root.GetProperty("ffmpegCommandCases").EnumerateArray())
        {
            string cmd = item.GetProperty("command").GetString()!;
            byte isCapture = 99;
            fixed (char* pCmd = cmd)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_ffmpeg_is_screen_capture_command(pCmd, cmd.Length, &isCapture));
            }
            Assert.Equal(item.GetProperty("expected").GetBoolean(), isCapture != 0);
        }

        // Ignored mic process
        foreach (var item in root.GetProperty("ignoredMicProcessCases").EnumerateArray())
        {
            string name = item.GetProperty("name").GetString()!;
            byte ignored = 99;
            fixed (char* pName = name)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_indicator_is_ignored_mic_process(pName, name.Length, &ignored));
            }
            Assert.Equal(item.GetProperty("expected").GetBoolean(), ignored != 0);
        }

        // Normalize app name slice
        foreach (var item in root.GetProperty("normalizeAppNameSliceCases").EnumerateArray())
        {
            string raw = item.GetProperty("raw").GetString()!;
            int start = -1, len = -1;
            fixed (char* pRaw = raw)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_indicator_normalize_app_name_slice(pRaw, raw.Length, &start, &len));
            }
            Assert.Equal(item.GetProperty("expected").GetString(), raw.Substring(start, len));
        }

        // Minimum active duration
        foreach (var item in root.GetProperty("minActiveDurationCases").EnumerateArray())
        {
            long startFt = item.GetProperty("startFileTime").GetInt64();
            long nowTicks = item.GetProperty("utcNowTicks").GetInt64();
            long minTicks = item.GetProperty("minimumTicks").GetInt64();
            byte active = 99;
            Assert.Equal(VnOk, NativeBoundary.vn_privacy_indicator_has_min_active_duration(startFt, nowTicks, minTicks, &active));
            Assert.Equal(item.GetProperty("expected").GetBoolean(), active != 0);
        }

        // Microphone activity gate hold/release sequence (legacy native parity)
        const float sigThresh = 0.0125f;
        long holdTicks = TimeSpan.FromMilliseconds(1400).Ticks;
        long lastSignalUtcTicks = 0;
        DateTime baseUtc = new(2026, 1, 1, 12, 0, 0, DateTimeKind.Utc);
        foreach (var step in root.GetProperty("micGateSequence").EnumerateArray())
        {
            byte active = 0;
            Assert.Equal(VnOk, NativeBoundary.vn_privacy_indicator_evaluate_mic_gate(
                step.GetProperty("hasCandidate").GetBoolean() ? (byte)1 : (byte)0,
                step.GetProperty("hasActiveSession").GetBoolean() ? (byte)1 : (byte)0,
                (float)step.GetProperty("peakLevel").GetDouble(),
                sigThresh,
                holdTicks,
                baseUtc.AddMilliseconds(step.GetProperty("deltaMs").GetInt32()).Ticks,
                &lastSignalUtcTicks,
                &active));
            Assert.Equal(step.GetProperty("expectedActive").GetBoolean(), active != 0);
        }

        // Merge active apps (dedup latest & sorted by name via legacy native shim)
        var mergeObj = root.GetProperty("mergeActiveAppsCases");
        static int[] MergeViaNative(JsonElement arr, bool sortByName)
        {
            var items = arr.EnumerateArray().ToArray();
            var pool = new StringBuilder();
            var slices = new VnActiveAppSlice[items.Length];
            for (int i = 0; i < items.Length; i++)
            {
                string name = items[i].GetProperty("name").GetString()!;
                slices[i] = new VnActiveAppSlice
                {
                    NameOffset = pool.Length,
                    NameLen = name.Length,
                    LastStartFileTime = items[i].GetProperty("fileTime").GetInt64(),
                };
                pool.Append(name);
            }

            string poolStr = pool.ToString();
            int[] outIdx = new int[items.Length];
            int outCount = 0;
            fixed (VnActiveAppSlice* pSlices = slices)
            fixed (char* pPool = poolStr)
            fixed (int* pOut = outIdx)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_indicator_merge_active_apps(
                    pSlices, slices.Length, pPool, poolStr.Length, sortByName ? (byte)1 : (byte)0, pOut, outIdx.Length, &outCount));
            }
            return outIdx[..outCount];
        }

        int[] expectedUnsorted = mergeObj.GetProperty("expectedUnsortedIndices").EnumerateArray().Select(e => e.GetInt32()).ToArray();
        Assert.Equal(expectedUnsorted, MergeViaNative(mergeObj.GetProperty("unsortedDedupLatest"), sortByName: false));

        int[] expectedSorted = mergeObj.GetProperty("expectedSortedIndices").EnumerateArray().Select(e => e.GetInt32()).ToArray();
        Assert.Equal(expectedSorted, MergeViaNative(mergeObj.GetProperty("sortedByName"), sortByName: true));

        // ScreenCaptureActivity overlay rules
        foreach (var item in root.GetProperty("captureOverlayCases").EnumerateArray())
        {
            bool actual = ScreenCaptureActivity.IsCaptureOverlay(
                item.GetProperty("className").GetString()!,
                item.GetProperty("processName").GetString()!,
                item.GetProperty("borderlessFullscreen").GetBoolean());
            Assert.Equal(item.GetProperty("expected").GetBoolean(), actual);
        }
    }

    [Fact]
    public unsafe void PrivacyAndRecorders_ErrorBoundaryHugeAndRepeatedLifecycle()
    {
        // Invalid args on privacy exports
        byte flag = 0;
        int i1 = 0, i2 = 0;
        long lastSignal = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_has_min_active_duration(1, 1, 1, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_is_ignored_mic_process(null, -1, &flag));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_is_ignored_mic_process(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_normalize_app_name_slice(null, -1, &i1, &i2));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_normalize_app_name_slice(null, 0, null, &i2));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_evaluate_mic_gate(1, 1, 1f, 0.1f, 100, 100, null, &flag));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_evaluate_mic_gate(1, 1, 1f, 0.1f, 100, 100, &lastSignal, null));

        // NaN peak should not trigger signal
        lastSignal = 0;
        Assert.Equal(VnOk, NativeBoundary.vn_privacy_indicator_evaluate_mic_gate(1, 1, float.NaN, 0.01f, 1000, 5000, &lastSignal, &flag));
        Assert.Equal(0, flag);
        Assert.Equal(0, lastSignal);

        // Consent store scan export is not exported from VNotch.Native.dll (vnotch_system.h omits VN_EXPORT)
        Assert.True(NativeLibrary.TryLoad(NativeAbi.LibraryName, typeof(M05_PowerPrivacyNotifyBaselineTests).Assembly, null, out nint nativeModule));
        try
        {
            Assert.False(NativeLibrary.TryGetExport(nativeModule, "vn_privacy_indicator_scan_consent_store", out _));
        }
        finally
        {
            NativeLibrary.Free(nativeModule);
        }

        // Merge active apps error & buffer too small
        VnActiveAppSlice badSlice = new() { NameOffset = 5, NameLen = 2, LastStartFileTime = 1 };
        int outIdx = 0;
        string pool = "ab";
        fixed (char* pPool = pool)
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_indicator_merge_active_apps(&badSlice, 1, pPool, pool.Length, 0, &outIdx, 1, &i1));
        }
        VnActiveAppSlice[] two = [new() { NameOffset = 0, NameLen = 1 }, new() { NameOffset = 1, NameLen = 1 }];
        fixed (VnActiveAppSlice* pTwo = two)
        fixed (char* pPool = pool)
        {
            Assert.Equal(VnErrBufferTooSmall, NativeBoundary.vn_privacy_indicator_merge_active_apps(pTwo, 2, pPool, 2, 0, &outIdx, 1, &i1));
            Assert.Equal(2, i1);
        }

        // Bandicam & FFmpeg huge / null / invalid args
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_bandicam_is_supported_output_path(null, 0, null));
        Assert.Equal(VnOk, NativeBoundary.vn_bandicam_is_supported_output_path(null, 0, &flag));
        Assert.Equal(0, flag);
        string hugePath = @"C:\" + new string('a', 32800) + ".mp4";
        fixed (char* pHuge = hugePath)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_bandicam_is_supported_output_path(pHuge, hugePath.Length, &flag));
            Assert.Equal(0, flag);
        }

        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ffmpeg_is_screen_capture_command(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ffmpeg_read_process_command_line(0, null, 0, &i1));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ffmpeg_read_process_command_line(1, null, 1, &i1));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ffmpeg_read_process_command_line(1, null, 0, null));

        // Process snapshot ABI invalid args
        int written = 0, total = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_snapshot(null, 1, &written, &total));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_snapshot(null, -1, &written, &total));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_snapshot(null, 0, null, &total));
        Assert.Equal(VnOk, NativeBoundary.vn_process_snapshot(null, 0, &written, &total));
        Assert.Equal(0, written);
        Assert.True(total > 0);

        // Package cache + consumers create/close + consent cache create/close repeated lifecycle
        Assert.Equal(VnOk, NativeBoundary.vn_privacy_consumers_clear_package_cache());
        try
        {
            string family = "Test.Package_12345";
            fixed (char* pFam = family)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_consumers_cache_package(4242, pFam, family.Length, 1000, 100));
            }
            int pkgCount = 0;
            byte contains = 0;
            Assert.Equal(VnOk, NativeBoundary.vn_privacy_consumers_query_package_cache(4242, &pkgCount, &contains));
            Assert.Equal(1, pkgCount);
            Assert.Equal(1, contains);

            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_consumers_create(null, 1, &lastSignal));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_consumers_create(null, -1, &lastSignal));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_consumers_close(999999999));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_consent_cache_close(999999999));

            for (int iter = 0; iter < 15; iter++)
            {
                long cHandle = 0;
                long cacheHandle = 0;
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_consumers_create(null, 0, &cHandle));
                Assert.True(cHandle > 0);
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_consent_cache_create(&cacheHandle));
                Assert.True(cacheHandle > 0);
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_consent_cache_refresh(cacheHandle, 1));

                string missingApp = "NonExistentApp_999";
                fixed (char* pMissing = missingApp)
                {
                    Assert.Equal(VnOk, NativeBoundary.vn_privacy_consumers_match(cHandle, pMissing, missingApp.Length, 0, &flag));
                    Assert.Equal(0, flag);
                }

                Assert.Equal(VnOk, NativeBoundary.vn_privacy_consumers_close(cHandle));
                Assert.Equal(VnOk, NativeBoundary.vn_privacy_consent_cache_close(cacheHandle));
            }
        }
        finally
        {
            _ = NativeBoundary.vn_privacy_consumers_clear_package_cache();
        }

        // Recorder polling with empty entry list (no capture)
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_poll_recorders(null, 1, 0, &flag));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_privacy_poll_recorders(null, 0, 0, null));
        Assert.Equal(VnOk, NativeBoundary.vn_privacy_poll_recorders(null, 0, 0, &flag));
        Assert.Equal(0, flag);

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

    [Fact]
    public unsafe void MicProbe_InvalidArgsAndRepeatedCreateDestroy()
    {
        long handle = 0;
        int hr = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_create(0, 0, &handle, &hr));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_create(1, 0, null, &hr));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_create(1, 0, &handle, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_destroy(0));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_destroy(-5));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_clear(999999999));

        int count = 0;
        byte hasActive = 0, anyInvalid = 0;
        float peak = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_rebuild(999999999, &count, &hr));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_sample(999999999, &hasActive, &peak, &anyInvalid));

        delegate* unmanaged[Stdcall]<long, void> cb = &NoOpMicInvalidated;
        for (int i = 0; i < 10; i++)
        {
            handle = 0;
            hr = 0;
            int rc = NativeBoundary.vn_mic_probe_create((nint)cb, i, &handle, &hr);
            if (rc == VnOk)
            {
                Assert.True(handle > 0);
                Assert.Equal(VnOk, NativeBoundary.vn_mic_probe_clear(handle));
                Assert.Equal(VnOk, NativeBoundary.vn_mic_probe_keep(handle, null, 0, &count));
                Assert.Equal(0, count);
                Assert.Equal(VnOk, NativeBoundary.vn_mic_probe_sample(handle, &hasActive, &peak, &anyInvalid));
                uint pid = 0;
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_get_process_id(handle, 0, &pid));
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mic_probe_get_process_id(handle, -1, &pid));
                Assert.Equal(VnOk, NativeBoundary.vn_mic_probe_destroy(handle));
            }
            else
            {
                // Headless machines without audio endpoint service return VN_ERR_FAIL with failed HRESULT.
                Assert.Equal(VnErrFail, rc);
                Assert.Equal(0, handle);
                Assert.True(hr < 0);
            }
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(System.Runtime.CompilerServices.CallConvStdcall)])]
    private static void NoOpMicInvalidated(long context) { }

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
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_evaluate_and_format(
            1, 0, 0, null, 0, null, 0, null, 0, null, 0, null, 0, null, 0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_compute_banner_metrics(
            230, 34, 580, 8, 20, 0, 0, 5000, 1, 1, 0, null));

        char[] smallBuf = new char[4];
        int outLen = 0;
        fixed (char* pSmall = smallBuf)
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_extract_initials(null, 0, null, 0, pSmall, 4, null));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_extract_initials(null, 0, null, 0, null, 4, &outLen));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_extract_initials(null, 0, null, 0, pSmall, 0, &outLen));
        }

        VnIconCropRect crop = default;
        byte hasOpaque = 0, shouldCrop = 0;
        byte[] dummy = new byte[16];
        fixed (byte* pDummy = dummy)
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_compute_icon_crop_bounds(pDummy, 2, 2, 8, 8, null, &hasOpaque, &shouldCrop));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_compute_icon_crop_bounds(null, 2, 2, 8, 8, &crop, &hasOpaque, &shouldCrop));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_compute_icon_crop_bounds(pDummy, 0, 2, 8, 8, &crop, &hasOpaque, &shouldCrop));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_compute_icon_crop_bounds(pDummy, 2, 2, 4, 8, &crop, &hasOpaque, &shouldCrop));
        }

        // Surrogate-safe truncation when caller buffer cuts through UTF-16 surrogate pair
        AppNotificationService.ResetNativeState();
        try
        {
            string app = "Mail";
            string title = "A\U0001F680B"; // 'A' + high surrogate + low surrogate + 'B'
            char[] outApp = new char[16];
            char[] outTitle = new char[2]; // cap=2 would land between high and low surrogate -> backs up to 1 ('A')
            char[] outBody = new char[16];
            VnAppNotificationFilterResult res = default;
            fixed (char* pApp = app, pTitle = title, pOutApp = outApp, pOutTitle = outTitle, pOutBody = outBody)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_appnotify_evaluate_and_format(
                    9001, 1000, 1000, null, 0, pApp, app.Length, pTitle, title.Length, null, 0,
                    pOutApp, outApp.Length, pOutTitle, outTitle.Length, pOutBody, outBody.Length, &res));
            }
            Assert.Equal(1, res.Accepted);
            Assert.Equal(1, res.NormalizedTitleLen);
            Assert.Equal("A", new string(outTitle, 0, res.NormalizedTitleLen));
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

        // Window visual computation (ABI 2.1 legacy shim parity + ABI 2.2)
        foreach (var item in root.GetProperty("windowVisualCases").EnumerateArray())
        {
            long resetTicks = item.GetProperty("hasResetsAt").GetBoolean()
                ? now.AddSeconds(item.GetProperty("resetOffsetSeconds").GetInt64()).UtcTicks : 0;
            long updatedTicks = item.GetProperty("hasUpdatedAt").GetBoolean()
                ? now.AddSeconds(item.GetProperty("updatedOffsetSeconds").GetInt64()).UtcTicks : 0;
            VnAiQuotaWindowVisualOut visual = default;
            Assert.Equal(VnOk, NativeBoundary.vn_ai_usage_compute_window_visual(
                item.GetProperty("usedPercent").GetDouble(),
                item.GetProperty("durationMinutes").GetInt32(),
                item.GetProperty("hasResetsAt").GetBoolean() ? (byte)1 : (byte)0,
                resetTicks,
                item.GetProperty("hasUpdatedAt").GetBoolean() ? (byte)1 : (byte)0,
                updatedTicks,
                now.UtcTicks,
                &visual));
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

        // Quota alert sequences (legacy native tracker parity)
        foreach (var seq in root.GetProperty("quotaAlertSequences").EnumerateArray())
        {
            nint tracker = 0;
            Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_create(&tracker));
            try
            {
                const string acct = "acct@example.test";
                const string bucket = "codex";
                const string lbl = "aiUsage.primary";
                fixed (char* pAcct = acct, pBucket = bucket, pLbl = lbl)
                {
                    foreach (var step in seq.GetProperty("steps").EnumerateArray())
                    {
                        DateTimeOffset stepNow = now.AddMinutes(step.GetProperty("nowOffsetMinutes").GetInt32());
                        DateTimeOffset updated = now.AddMinutes(step.GetProperty("updatedOffsetMinutes").GetInt32());
                        bool hasReset = step.GetProperty("hasReset").GetBoolean();
                        long resetTicks = hasReset
                            ? now.AddMinutes(step.GetProperty("resetOffsetMinutes").GetInt32()).UtcTicks
                            : 0L;
                        int threshold = -1;
                        Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_evaluate(
                            tracker,
                            0,
                            step.GetProperty("state").GetInt32(),
                            pAcct,
                            acct.Length,
                            pBucket,
                            bucket.Length,
                            pLbl,
                            lbl.Length,
                            300,
                            step.GetProperty("usedPercent").GetDouble(),
                            resetTicks,
                            updated.UtcTicks,
                            stepNow.UtcTicks,
                            &threshold));
                        Assert.Equal(step.GetProperty("expectedThreshold").GetInt32(), threshold);
                    }
                }
            }
            finally
            {
                Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_destroy(tracker));
            }
        }

        // Claude bridge command encoding
        const string cmdPrefix = "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ";
        foreach (var item in root.GetProperty("claudeBridgeCommandCases").EnumerateArray())
        {
            string script = item.GetProperty("script").GetString()!;
            int needed = 0;
            char[] buf = new char[1024];
            fixed (char* pScript = script, pBuf = buf)
            {
                Assert.Equal(VnErrBufferTooSmall, NativeBoundary.vn_claude_bridge_build_command(pScript, script.Length, null, 0, &needed));
                Assert.Equal(VnOk, NativeBoundary.vn_claude_bridge_build_command(pScript, script.Length, pBuf, buf.Length, &needed));
            }
            string actual = new string(buf, 0, needed);
            if (item.TryGetProperty("expectedCommand", out var expCmd))
            {
                Assert.Equal(expCmd.GetString(), actual);
            }
            Assert.StartsWith(cmdPrefix, actual, StringComparison.Ordinal);
            string decoded = Encoding.Unicode.GetString(Convert.FromBase64String(actual[cmdPrefix.Length..]));
            Assert.Equal(item.GetProperty("expectedPayload").GetString(), decoded);
        }
    }

    [Fact]
    public unsafe void AiUsage_InvalidArgsHugeBoundaryAndRepeatedCreateDestroy()
    {
        // Claude bridge invalid args
        int len = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_claude_bridge_build_command(null, 0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_claude_bridge_build_command(null, 1, null, 0, &len));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_claude_bridge_build_command(null, -1, null, 0, &len));

        // Quota notifications create/destroy & 256-entry cap & invalid args
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_notifications_create(null));
        Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_destroy(0));

        nint tracker = 0;
        int threshold = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_notifications_evaluate(
            0, 0, 3, null, 0, null, 0, null, 0, 300, 50, 0, 100, 100, &threshold));
        Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_create(&tracker));
        try
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_notifications_evaluate(
                tracker, 0, 3, null, 0, null, 0, null, 0, 300, 50, 0, 100, 100, null));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_notifications_evaluate(
                tracker, 0, 3, null, 1, null, 0, null, 0, 300, 50, 0, 100, 100, &threshold));
            string hugeText = new string('x', 1025);
            fixed (char* pHuge = hugeText)
            {
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_notifications_evaluate(
                    tracker, 0, 3, pHuge, hugeText.Length, null, 0, null, 0, 300, 50, 0, 100, 100, &threshold));
            }
        }
        finally
        {
            Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_destroy(tracker));
        }

        // Repeated create/destroy cycle (25x)
        long nowTicks = DateTimeOffset.FromUnixTimeSeconds(1800000000).UtcTicks;
        for (int i = 0; i < 25; i++)
        {
            nint h = 0;
            Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_create(&h));
            Assert.NotEqual(0, h);
            string lbl = $"win-{i}";
            fixed (char* pLbl = lbl)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_evaluate(
                    h, 0, 3, null, 0, null, 0, pLbl, lbl.Length, 300, 20.0, nowTicks + 600_000_000L, nowTicks, nowTicks, &threshold));
                Assert.Equal(0, threshold);
                Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_evaluate(
                    h, 0, 3, null, 0, null, 0, pLbl, lbl.Length, 300, 60.0, nowTicks + 600_000_000L, nowTicks + 1, nowTicks + 1, &threshold));
                Assert.Equal(50, threshold);
            }
            Assert.Equal(VnOk, NativeBoundary.vn_ai_quota_notifications_destroy(h));
        }

        // Quota preview invalid args
        string badThresh = "99", goodProv = "Codex", badProv = "OpenAI";
        fixed (char* pBadT = badThresh, pGoodP = goodProv, pBadP = badProv)
        {
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_preview_send(pBadT, badThresh.Length, pGoodP, goodProv.Length));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_preview_send(null, 2, pGoodP, goodProv.Length));
            string t50 = "50";
            fixed (char* p50 = t50)
            {
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_preview_send(p50, 2, pBadP, badProv.Length));
            }
        }
        uint msg = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_preview_register(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_quota_preview_register(0, &msg));

        // Account windows resolution + card summary + claude setup state
        int shortIdx = -99, longIdx = -99;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_ai_usage_resolve_account_windows(null, 1, null, &longIdx));
        Assert.Equal(VnOk, NativeBoundary.vn_ai_usage_resolve_account_windows(null, 0, &shortIdx, &longIdx));
        Assert.Equal(-1, shortIdx);
        Assert.Equal(-1, longIdx);

        VnAiUsageWindowEntry[] entries =
        [
            new() { IsCodexBucket = 0, MatchesFirstBucket = 1, HasDuration = 1, DurationMinutes = 300 },
            new() { IsCodexBucket = 1, MatchesFirstBucket = 0, HasDuration = 1, DurationMinutes = 10080 },
            new() { IsCodexBucket = 1, MatchesFirstBucket = 0, HasDuration = 1, DurationMinutes = 300 },
        ];
        fixed (VnAiUsageWindowEntry* pEntries = entries)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_ai_usage_resolve_account_windows(pEntries, entries.Length, &shortIdx, &longIdx));
            Assert.Equal(2, shortIdx);
            Assert.Equal(1, longIdx);
        }

        VnAiProviderCardSummaryOut summary = default;
        Assert.Equal(VnOk, NativeBoundary.vn_ai_usage_compute_card_summary((int)AiUsageState.Ready, 5, 1, nowTicks, nowTicks, &summary));
        Assert.Equal(1, summary.ShowQuotaRows);
        Assert.Equal(2, summary.VisibleWindowCount);
        Assert.Equal(0, summary.IsStale);
        Assert.Equal(0, summary.ActionKind);

        byte actionKind = 0;
        int promptMode = 0;
        Assert.Equal(VnOk, NativeBoundary.vn_ai_usage_resolve_claude_setup_state(
            (int)AiUsageState.Waiting, 1, 1, 0, 0, &actionKind, &promptMode));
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

        foreach (var item in root.GetProperty("roundTemperatureCases").EnumerateArray())
        {
            int rounded = 0;
            Assert.Equal(VnOk, NativeBoundary.vn_weather_service_round_temperature(item.GetProperty("value").GetDouble(), &rounded));
            Assert.Equal(item.GetProperty("expected").GetInt32(), rounded);
        }

        foreach (var item in root.GetProperty("weatherSettingsDecisionCases").EnumerateArray())
        {
            var input = new VnWeatherSettingsInput
            {
                PreviousEnableWeather = item.GetProperty("prevEnable").GetByte(),
                PreviousLocalOnly = item.GetProperty("prevLocalOnly").GetByte(),
                PreviousAllowOnline = item.GetProperty("prevAllowOnline").GetByte(),
                EnableWeather = item.GetProperty("enable").GetByte(),
                LocalOnly = item.GetProperty("localOnly").GetByte(),
                AllowOnline = item.GetProperty("allowOnline").GetByte(),
                IsRunning = item.GetProperty("isRunning").GetByte(),
                IsFetching = item.GetProperty("isFetching").GetByte(),
            };
            string prevCity = item.GetProperty("prevCity").GetString()!;
            string newCity = item.GetProperty("newCity").GetString()!;
            int action = -1;
            byte shouldClear = 99;
            fixed (char* pPrev = prevCity, pNew = newCity)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_weather_decide_settings_change(
                    &input, pPrev, prevCity.Length, pNew, newCity.Length, &action, &shouldClear));
            }
            Assert.Equal(item.GetProperty("expectedAction").GetInt32(), action);
            Assert.Equal(item.GetProperty("expectedShouldClear").GetByte(), shouldClear);
        }
    }

    private static unsafe void AssertWeatherNativeInvalidArgsAndEdges()
    {
        int len = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_service_clean_city(null, 0, null, 0, &len, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_service_describe_code(0, null, 0, null));
        Assert.Equal(VnErrBufferTooSmall, NativeBoundary.vn_weather_service_describe_code(0, null, 0, &len));
        Assert.Equal(5, len); // "Clear"
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_service_round_temperature(1.0, null));

        int rounded = -1;
        Assert.Equal(VnOk, NativeBoundary.vn_weather_service_round_temperature(double.NaN, &rounded));
        Assert.Equal(0, rounded);
        Assert.Equal(VnOk, NativeBoundary.vn_weather_service_round_temperature(double.PositiveInfinity, &rounded));
        Assert.Equal(0, rounded);

        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_get_localization_key(0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_can_refresh(1, 0, 1, 0, null));
        byte canRefresh = 99;
        Assert.Equal(VnOk, NativeBoundary.vn_weather_can_refresh(1, 0, 1, 0, &canRefresh));
        Assert.Equal(1, canRefresh);
        Assert.Equal(VnOk, NativeBoundary.vn_weather_can_refresh(1, 1, 1, 0, &canRefresh));
        Assert.Equal(0, canRefresh);

        int action = 0;
        byte clear = 0;
        VnWeatherSettingsInput input = default;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_decide_settings_change(null, null, 0, null, 0, &action, &clear));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_decide_settings_change(&input, null, 1, null, 0, &action, &clear));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_weather_decide_settings_change(&input, null, 0, null, -1, &action, &clear));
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

                // Privacy stateless probes
                string recPath = $@"C:\Videos\clip_{i}.mp4";
                byte ok = 0;
                fixed (char* pRec = recPath)
                {
                    Assert.Equal(VnOk, NativeBoundary.vn_bandicam_is_supported_output_path(pRec, recPath.Length, &ok));
                }
                Assert.Equal(1, ok);

                string ffCmd = $"ffmpeg.exe -f gdigrab -i desktop out_{i}.mp4";
                fixed (char* pFf = ffCmd)
                {
                    Assert.Equal(VnOk, NativeBoundary.vn_ffmpeg_is_screen_capture_command(pFf, ffCmd.Length, &ok));
                }
                Assert.Equal(1, ok);

                // AppNotify stateless metrics & initials
                var metrics = AppNotificationService.ComputeBannerMetrics(230, 34, 580, 8, 20, i % 2 == 0, false, 5000, "Title", $"Body {i}");
                Assert.True(metrics.TargetWidth >= 388.0);
                Assert.Equal("AG", AppNotificationService.ExtractInitials("Hi", "Antigravity"));

                // AI Usage bridge & window visual
                string script = $@"C:\Users\u{i}\claude-statusline.ps1";
                char[] cmdBuf = new char[512];
                int cmdLen = 0;
                fixed (char* pScript = script, pCmdBuf = cmdBuf)
                {
                    Assert.Equal(VnOk, NativeBoundary.vn_claude_bridge_build_command(pScript, script.Length, pCmdBuf, cmdBuf.Length, &cmdLen));
                }
                Assert.True(cmdLen > 84);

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

    [Fact]
    public unsafe void DualBackend_AbiV2_MatchesCppBaseline()
    {
        if (!NativeBackendRouter.IsDualBackendRequested)
        {
            return;
        }

        using var router = new NativeBackendRouter();
        var cppBtType = (delegate* unmanaged[Stdcall]<char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_bluetooth_monitor_detect_device_type");
        var cppBtPct = (delegate* unmanaged[Stdcall]<byte*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_bluetooth_battery_parse_percentage");
        var cppNotifyInitials = (delegate* unmanaged[Stdcall]<char*, int, char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_appnotify_extract_initials");
        var cppAiVisual = (delegate* unmanaged[Stdcall]<double, int, byte, long, byte, long, long, VnAiQuotaWindowVisualOut*, int>)
            router.GetExportPointer(router.CppModule, "vn_ai_usage_compute_window_visual");
        var cppAiSummary = (delegate* unmanaged[Stdcall]<int, int, byte, long, long, VnAiProviderCardSummaryOut*, int>)
            router.GetExportPointer(router.CppModule, "vn_ai_usage_compute_card_summary");
        var cppClaudeSetup = (delegate* unmanaged[Stdcall]<int, byte, byte, byte, byte, byte*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_ai_usage_resolve_claude_setup_state");
        var cppCleanCity = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_weather_service_clean_city");
        var cppDescribeWeather = (delegate* unmanaged[Stdcall]<int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_weather_service_describe_code");
        var cppWeatherDecide = (delegate* unmanaged[Stdcall]<VnWeatherSettingsInput*, char*, int, char*, int, int*, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_weather_decide_settings_change");
        var cppCalendarClamp = (delegate* unmanaged[Stdcall]<int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_calendar_clamp_index");

        // Bluetooth detect + parse %
        int cppBt = 0;
        const string btName = "AirPods Pro";
        fixed (char* pBt = btName)
        {
            NativeBackendRouter.CompareStatus("M05", "bt_detect", cppBtType(pBt, btName.Length, &cppBt), VnOk);
        }
        Assert.Equal(cppBt, M05Native.DetectBtDeviceType(btName));

        byte[] pctBytes = [73];
        int cppPct = -1;
        fixed (byte* pPct = pctBytes)
        {
            NativeBackendRouter.CompareStatus("M05", "bt_pct", cppBtPct(pPct, pctBytes.Length, &cppPct), VnOk);
        }
        Assert.Equal(cppPct, M05Native.ParseBtBatteryPercentage(pctBytes));

        // Notify initials
        const string title = "Hello World";
        const string app = "App";
        char[] initBuf = new char[8];
        int initLen = 0;
        fixed (char* pT = title, pA = app, pOut = initBuf)
        {
            NativeBackendRouter.CompareStatus("M05", "notify_initials", cppNotifyInitials(pT, title.Length, pA, app.Length, pOut, initBuf.Length, &initLen), VnOk);
        }
        Assert.Equal(new string(initBuf, 0, initLen), M05Native.ExtractNotifyInitials(title, app));

        // AI Usage visual, summary, Claude setup
        long nowTicks = 638500000000000000L;
        VnAiQuotaWindowVisualOut cppVisual = default;
        NativeBackendRouter.CompareStatus("M05", "ai_visual", cppAiVisual(62.5, 300, 1, nowTicks + 7200_0000000L, 1, nowTicks, nowTicks, &cppVisual), VnOk);
        var rustVisual = M05Native.ComputeAiWindowVisual(new M05Native.VnAiWindowVisualRequest
        {
            UsedPercent = 62.5,
            DurationMinutes = 300,
            ResetsAtUtcTicks = nowTicks + 7200_0000000L,
            UpdatedAtUtcTicks = nowTicks,
            NowUtcTicks = nowTicks,
            Flags = 3u,
        });
        Assert.Equal(cppVisual.ClampedUsedPercent, rustVisual.ClampedUsedPercent, 6);
        Assert.Equal(cppVisual.ClampedRemainingPercent, rustVisual.ClampedRemainingPercent, 6);
        Assert.Equal(cppVisual.SeverityTier, rustVisual.SeverityTier);
        Assert.Equal(cppVisual.ResetMode, rustVisual.ResetMode);

        VnAiProviderCardSummaryOut cppSummary = default;
        NativeBackendRouter.CompareStatus("M05", "ai_summary", cppAiSummary((int)AiUsageState.Ready, 4, 1, nowTicks, nowTicks, &cppSummary), VnOk);
        var rustSummary = M05Native.ComputeAiCardSummary(new M05Native.VnAiCardSummaryRequest
        {
            UpdatedAtUtcTicks = nowTicks,
            NowUtcTicks = nowTicks,
            State = (int)AiUsageState.Ready,
            WindowCount = 4,
            HasUpdatedAt = 1,
        });
        Assert.Equal(cppSummary.ShowQuotaRows, rustSummary.ShowQuotaRows);
        Assert.Equal(cppSummary.VisibleWindowCount, rustSummary.VisibleWindowCount);
        Assert.Equal(cppSummary.ActionKind, rustSummary.ActionKind);

        byte cppAction = 0;
        int cppPrompt = 0;
        NativeBackendRouter.CompareStatus("M05", "claude_setup", cppClaudeSetup((int)AiUsageState.Waiting, 1, 1, 0, 0, &cppAction, &cppPrompt), VnOk);
        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, 1u | 2u, out byte rustAction, out int rustPrompt);
        Assert.Equal(cppAction, rustAction);
        Assert.Equal(cppPrompt, rustPrompt);

        // Weather clean city, code formatting, module decision
        const string rawCity = "  Đà Nẵng\t ";
        char[] cityBuf = new char[64];
        int cityLen = 0;
        byte hasCity = 0;
        fixed (char* pIn = rawCity, pOut = cityBuf)
        {
            NativeBackendRouter.CompareStatus("M05", "weather_clean", cppCleanCity(pIn, rawCity.Length, pOut, cityBuf.Length, &cityLen, &hasCity), VnOk);
        }
        Assert.Equal(new string(cityBuf, 0, cityLen), M05Native.CleanWeatherCity(rawCity));

        char[] descBuf = new char[64];
        int descLen = 0;
        fixed (char* pDesc = descBuf)
        {
            NativeBackendRouter.CompareStatus("M05", "weather_desc", cppDescribeWeather(2, pDesc, descBuf.Length, &descLen), VnOk);
        }
        Assert.Equal(new string(descBuf, 0, descLen), M05Native.FormatWeatherCode(2, M05Native.WeatherFormatDescription));

        var wInput = new VnWeatherSettingsInput
        {
            PreviousEnableWeather = 1,
            PreviousLocalOnly = 0,
            PreviousAllowOnline = 1,
            EnableWeather = 1,
            LocalOnly = 0,
            AllowOnline = 1,
            IsRunning = 1,
            IsFetching = 0,
        };
        int cppWAction = 0;
        byte cppWClear = 0;
        const string cityA = "Hanoi", cityB = "Da Nang";
        fixed (char* pA = cityA, pB = cityB)
        {
            NativeBackendRouter.CompareStatus("M05", "weather_decide", cppWeatherDecide(&wInput, pA, cityA.Length, pB, cityB.Length, &cppWAction, &cppWClear), VnOk);
        }
        var modDec = M05Native.EvaluateWeatherModule(cityA, cityB, 5, 5, isRunning: true, isFetching: false);
        Assert.Equal(cppWAction, modDec.Action);
        Assert.Equal(cppWClear, modDec.ShouldClear);

        // Countdown & Calendar
        int cppClamped = 0;
        NativeBackendRouter.CompareStatus("M05", "cal_clamp", cppCalendarClamp(9999, &cppClamped), VnOk);
        Assert.Equal(cppClamped, M05Native.ClampCalendarIndex(9999));
        Assert.True(M05Native.TryParseCountdownDuration("15:30", out long parsedTicks));
        Assert.Equal("15:30", M05Native.FormatCountdownRemaining(parsedTicks));
    }
}
