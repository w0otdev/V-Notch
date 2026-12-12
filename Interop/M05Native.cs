using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 POD structs, UTF-8 marshalling helpers, and stateless M05 P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M05Native
{
    private const int Utf8StackThreshold = 512;

    internal const uint WeatherFormatDescription = 0;
    internal const uint WeatherFormatLocalizationKey = 1;
    internal const uint WeatherFormatNightIcon = 2;
    internal const uint WeatherFormatDayIcon = 3;

    internal const uint BtNotifyOpTryShow = 0;
    internal const uint BtNotifyOpMarkDismissed = 1;
    internal const uint BtNotifyOpSetAutoDismissMs = 2;

    internal const uint BtWatcherOpStop = 0;
    internal const uint BtWatcherOpStartOs = 1;
    internal const uint BtWatcherOpStartSynthetic = 2;
    internal const uint BtWatcherOpCompleteEnum = 3;
    internal const uint BtWatcherOpDeviceAdded = 4;
    internal const uint BtWatcherOpDeviceRemoved = 5;
    internal const uint BtWatcherOpNextRestartDelay = 6;

    internal const uint BtNotifyFlagConnected = 1u << 0;
    internal const uint BtNotifyFlagNotchVisible = 1u << 1;
    internal const uint BtNotifyFlagAnimating = 1u << 2;
    internal const uint BtNotifyFlagExpanded = 1u << 3;
    internal const uint BtNotifyFlagMusicExpanded = 1u << 4;

    internal const uint NotifyControlOpReset = 0;
    internal const uint NotifyControlOpSeedId = 1;

    internal const uint ClaudeBridgeOpInspect = 0;
    internal const uint ClaudeBridgeOpInstall = 1;
    internal const uint ClaudeBridgeOpRemove = 2;
    internal const uint ClaudeBridgeOpSample = 3;

    internal const uint CountdownOpTick = 0;
    internal const uint CountdownOpStart = 1;
    internal const uint CountdownOpPause = 2;
    internal const uint CountdownOpResume = 3;
    internal const uint CountdownOpReset = 4;
    internal const uint CountdownOpAdjustDuration = 5;
    internal const uint CountdownOpSetCustomTicks = 6;
    internal const uint CountdownOpSnapshot = 7;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBatterySnapshotPod
    {
        internal int Percentage;
        internal byte IsCharging;
        internal byte IsPluggedIn;
        internal byte IsBatterySaver;
        internal byte HasBattery;
        internal int RemainingMinutes;
        internal uint Pad0;
        internal double PowerWatts;
        internal byte HasPowerRate;
        internal fixed byte Reserved[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCountdownSnapshotPod
    {
        internal long DurationTicks;
        internal long RemainingTicks;
        internal double Progress;
        internal byte IsRunning;
        internal byte CompletedEdge;
        internal fixed byte Reserved[6];
        internal long ActiveRunId;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBtBatteryQueryRequest
    {
        internal nint DeviceIdUtf8;
        internal uint IdLen;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBtNotifyCommandRequest
    {
        internal nint DeviceJson;
        internal uint JsonLen;
        internal uint Op;
        internal uint Flags;
        internal uint AutoDismissMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBtWatcherCommandRequest
    {
        internal nint IdUtf8;
        internal nint NameUtf8;
        internal uint IdLen;
        internal uint NameLen;
        internal uint Op;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNotifyActivateRequest
    {
        internal nint AppIdUtf8;
        internal nint AppNameUtf8;
        internal uint IdLen;
        internal uint NameLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCalendarGeometryPod
    {
        internal double CellWidth;
        internal double HighlightDiameter;
        internal int TotalDays;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCalendarScrollRequest
    {
        internal double Accumulator;
        internal int Delta;
        internal int CurrentCenterIdx;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCalendarScrollResultPod
    {
        internal double Remaining;
        internal int NewIdx;
        internal int OldIdx;
        internal int StepCount;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSystemPowerStatusPod
    {
        internal byte AcLineStatus;
        internal byte BatteryFlag;
        internal byte BatteryLifePercent;
        internal byte SystemStatusFlag;
        internal int BatteryLifeTime;
        internal int BatteryFullLifeTime;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNtBatteryStatePod
    {
        internal byte AcOnLine;
        internal byte BatteryPresent;
        internal byte Charging;
        internal byte Pad0;
        internal uint MaxCapacity;
        internal uint RemainingCapacity;
        internal int Rate;
        internal uint EstimatedTime;
        internal uint Pad1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAiWindowVisualRequest
    {
        internal double UsedPercent;
        internal long ResetsAtUtcTicks;
        internal long UpdatedAtUtcTicks;
        internal long NowUtcTicks;
        internal int DurationMinutes;
        internal uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAiWindowVisualPod
    {
        internal double ClampedUsedPercent;
        internal double ClampedRemainingPercent;
        internal double RowOpacity;
        internal int ResetHours;
        internal int ResetMinutes;
        internal byte IsExpired;
        internal byte IsStale;
        internal byte SeverityTier;
        internal byte ResetMode;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAiCardSummaryRequest
    {
        internal long UpdatedAtUtcTicks;
        internal long NowUtcTicks;
        internal int State;
        internal int WindowCount;
        internal byte HasUpdatedAt;
        internal fixed byte Pad0[7];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAiCardSummaryPod
    {
        internal int VisibleWindowCount;
        internal byte ShowQuotaRows;
        internal byte IsStale;
        internal byte ActionKind;
        internal byte Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAiWindowEntryPod
    {
        internal int DurationMinutes;
        internal byte IsCodexBucket;
        internal byte MatchesFirstBucket;
        internal byte HasDuration;
        internal byte Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWeatherModuleRequest
    {
        internal byte* PrevCityUtf8;
        internal byte* NewCityUtf8;
        internal uint PrevCityLen;
        internal uint NewCityLen;
        internal byte PrevFlags;
        internal byte CurFlags;
        internal byte IsRunning;
        internal byte IsFetching;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnWeatherModuleDecisionPod
    {
        internal int Action;
        internal byte ShouldClear;
        internal byte CanRefresh;
        internal ushort Pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_m05_poll_events(long session, uint maxEvents, VnOwnedBytes* outEventsJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_m05_set_wake_hwnd(long session, nint hwnd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_power_bt_detect_device_type(byte* nameUtf8, uint nameLen, int* outType);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_power_bt_extract_name_from_id(byte* idUtf8, uint idLen, VnOwnedBytes* outNameUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_power_bt_compute_restart_delay_ms(int attempt, ulong* outDelayMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_power_apply_system_power_status_v2(
        VnSystemPowerStatusPod* input,
        VnBatterySnapshotPod* ioSnap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_power_apply_nt_battery_state_v2(
        VnNtBatteryStatePod* input,
        VnBatterySnapshotPod* ioSnap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_notify_compute_banner_metrics(
        byte* reqJson,
        uint reqLen,
        VnOwnedBytes* outMetricsJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_notify_extract_initials(
        VnNotifyActivateRequest* req,
        VnOwnedBytes* outInitialsUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_notify_resolve_app_icon_source(
        VnNotifyActivateRequest* req,
        VnOwnedBytes* outPathUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_notify_load_aumid_logo(
        byte* aumidUtf8,
        uint aumidLen,
        VnOwnedBytes* outLogoBytes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_compute_window_visual_v2(
        VnAiWindowVisualRequest* req,
        VnAiWindowVisualPod* outVisual);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_compute_card_summary_v2(
        VnAiCardSummaryRequest* req,
        VnAiCardSummaryPod* outSummary);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_resolve_claude_setup_v2(
        int usageState,
        uint flags,
        byte* outActionKind,
        int* outPromptMode);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_resolve_account_windows_v2(
        VnAiWindowEntryPod* entries,
        uint count,
        int* outShortIdx,
        int* outLongIdx);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_preview_register(nint window, uint* outMessage);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_preview_unregister(nint window);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_has_codex(byte* configuredUtf8, uint configuredLen, byte* outFound);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_claude_bridge_custom_op_v2(
        uint op,
        VnNotifyActivateRequest* paths,
        VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_ai_usage_file_op_v2(
        uint op,
        VnNotifyActivateRequest* req,
        uint maxBytes,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_weather_format_code(int code, uint kind, VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_weather_clean_city_v2(byte* cityUtf8, uint cityLen, VnOwnedBytes* outCityUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_weather_evaluate_module_v2(
        VnWeatherModuleRequest* req,
        VnWeatherModuleDecisionPod* outDecision);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_countdown_parse_duration(
        byte* textUtf8,
        uint len,
        long* outTicks,
        byte* outOk);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_countdown_format_remaining(long remainingTicks, VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_countdown_adjust_ticks_v2(
        long currentDurationTicks,
        int direction,
        long* outNextTicks,
        byte* outChanged);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_countdown_progress_v2(
        long durationTicks,
        long remainingTicks,
        double* outProgress);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_countdown_clamp_ticks_v2(long ticks, long* outClamped);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_calendar_get_geometry_v2(VnCalendarGeometryPod* outGeom);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_calendar_scroll_step(
        VnCalendarScrollRequest* req,
        VnCalendarScrollResultPod* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_calendar_clamp_index_v2(int idx, int* outClamped);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_calendar_center_index_v2(double stripX, int* outCenterIdx);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_calendar_highlight_x_v2(int centerIdx, double* outHighlightX);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_calendar_strip_x_v2(int centerIdx, double* outStripX);

    internal static string CopyOwnedUtf8AndFree(ref VnOwnedBytes owned)
    {
        try
        {
            ReadOnlySpan<byte> span = owned.AsSpan();
            return span.IsEmpty ? string.Empty : Encoding.UTF8.GetString(span);
        }
        finally
        {
            owned.Free();
        }
    }

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        if (string.IsNullOrEmpty(text))
        {
            return callback(ReadOnlySpan<byte>.Empty);
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        byte[]? rented = maxBytes > Utf8StackThreshold ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> buf = rented ?? stackalloc byte[Utf8StackThreshold];
        try
        {
            int written = Encoding.UTF8.GetBytes(text, buf);
            return callback(buf[..written]);
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal static T WithUtf8Pair<T>(string? first, string? second, Utf8PairFunc<T> callback)
    {
        byte[]? rentedFirst = null;
        byte[]? rentedSecond = null;
        try
        {
            Span<byte> bufFirst = AllocateUtf8Buf(first, ref rentedFirst, stackalloc byte[Utf8StackThreshold]);
            Span<byte> bufSecond = AllocateUtf8Buf(second, ref rentedSecond, stackalloc byte[Utf8StackThreshold]);
            return callback(bufFirst, bufSecond);
        }
        finally
        {
            if (rentedFirst is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedFirst);
            }

            if (rentedSecond is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedSecond);
            }
        }
    }

    private static Span<byte> AllocateUtf8Buf(string? text, ref byte[]? rented, Span<byte> stackBuf)
    {
        if (string.IsNullOrEmpty(text))
        {
            return Span<byte>.Empty;
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        Span<byte> buf = maxBytes > stackBuf.Length
            ? (rented = ArrayPool<byte>.Shared.Rent(maxBytes))
            : stackBuf;
        int written = Encoding.UTF8.GetBytes(text, buf);
        return buf[..written];
    }

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal delegate T Utf8PairFunc<out T>(ReadOnlySpan<byte> firstUtf8, ReadOnlySpan<byte> secondUtf8);

    internal static JsonDocument? ParseOwnedJsonDocAndFree(ref VnOwnedBytes owned)
    {
        try
        {
            ReadOnlySpan<byte> utf8 = owned.AsSpan();
            if (utf8.IsEmpty || utf8.SequenceEqual("[]"u8))
            {
                return null;
            }

            var reader = new Utf8JsonReader(utf8);
            return JsonDocument.ParseValue(ref reader);
        }
        finally
        {
            owned.Free();
        }
    }

    internal static JsonDocument? PollSessionEventsDoc(long session, uint maxEvents = 256)
    {
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            vn_m05_poll_events(session, maxEvents, &owned),
            nameof(vn_m05_poll_events));
        return ParseOwnedJsonDocAndFree(ref owned);
    }

    internal static string PollSessionEventsJson(long session, uint maxEvents = 256)
    {
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            vn_m05_poll_events(session, maxEvents, &owned),
            nameof(vn_m05_poll_events));
        return CopyOwnedUtf8AndFree(ref owned);
    }

    internal static void SetSessionWakeHwnd(long session, nint hwnd) =>
        NativeResult.RequireSuccess(
            vn_m05_set_wake_hwnd(session, hwnd),
            nameof(vn_m05_set_wake_hwnd));

    internal static int DetectBtDeviceType(string? name) =>
        WithUtf8(name, static utf8 =>
        {
            int type = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_power_bt_detect_device_type(p, (uint)utf8.Length, &type),
                    nameof(vn_power_bt_detect_device_type));
            }

            return type;
        });

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_notify_activate_notification(uint id, long creationUnixMs,
        VnNotifyActivateRequest* req, out byte activated);

    internal static bool ActivateNotification(uint id, long creationUnixMs, string appId) =>
        WithUtf8(appId, utf8 =>
        {
            fixed (byte* p = utf8)
            {
                var req = new VnNotifyActivateRequest { AppIdUtf8 = (nint)p, IdLen = (uint)utf8.Length };
                NativeResult.RequireSuccess(
                    vn_notify_activate_notification(id, creationUnixMs, &req, out byte activated),
                    nameof(vn_notify_activate_notification));
                return activated != 0;
            }
        });

    internal static string ExtractBtNameFromId(string? id) =>
        WithUtf8(id, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_power_bt_extract_name_from_id(p, (uint)utf8.Length, &owned),
                    nameof(vn_power_bt_extract_name_from_id));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

    internal static ulong ComputeBtRestartDelayMs(int attempt)
    {
        ulong delayMs = 0;
        NativeResult.RequireSuccess(
            vn_power_bt_compute_restart_delay_ms(attempt, &delayMs),
            nameof(vn_power_bt_compute_restart_delay_ms));
        return delayMs;
    }

    internal static void ApplySystemPowerStatus(in VnSystemPowerStatusPod status, ref VnBatterySnapshotPod snap)
    {
        VnSystemPowerStatusPod copy = status;
        fixed (VnBatterySnapshotPod* pSnap = &snap)
        {
            NativeResult.RequireSuccess(
                vn_power_apply_system_power_status_v2(&copy, pSnap),
                nameof(vn_power_apply_system_power_status_v2));
        }
    }

    internal static void ApplyNtBatteryState(in VnNtBatteryStatePod state, ref VnBatterySnapshotPod snap)
    {
        VnNtBatteryStatePod copy = state;
        fixed (VnBatterySnapshotPod* pSnap = &snap)
        {
            NativeResult.RequireSuccess(
                vn_power_apply_nt_battery_state_v2(&copy, pSnap),
                nameof(vn_power_apply_nt_battery_state_v2));
        }
    }

    internal static string ComputeBannerMetricsJson(string requestJson) =>
        WithUtf8(requestJson, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_notify_compute_banner_metrics(p, (uint)utf8.Length, &owned),
                    nameof(vn_notify_compute_banner_metrics));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

    internal static string ExtractNotifyInitials(string? title, string? appName) =>
        WithUtf8Pair(title, appName, static (t, a) =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* pTitle = t, pApp = a)
            {
                var req = new VnNotifyActivateRequest
                {
                    AppIdUtf8 = (nint)pTitle,
                    AppNameUtf8 = (nint)pApp,
                    IdLen = (uint)t.Length,
                    NameLen = (uint)a.Length,
                };
                NativeResult.RequireSuccess(
                    vn_notify_extract_initials(&req, &owned),
                    nameof(vn_notify_extract_initials));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

    internal static string ResolveAppIconSource(string? appId, string? appName) =>
        WithUtf8Pair(appId, appName, static (id, name) =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* pId = id, pName = name)
            {
                var req = new VnNotifyActivateRequest
                {
                    AppIdUtf8 = (nint)pId,
                    AppNameUtf8 = (nint)pName,
                    IdLen = (uint)id.Length,
                    NameLen = (uint)name.Length,
                };
                NativeResult.RequireSuccess(
                    vn_notify_resolve_app_icon_source(&req, &owned),
                    nameof(vn_notify_resolve_app_icon_source));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

    internal static byte[] LoadNotifyAumidLogoBytes(string? aumid) =>
        WithUtf8(aumid, static utf8 =>
        {
            if (utf8.IsEmpty)
            {
                return [];
            }

            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_notify_load_aumid_logo(p, (uint)utf8.Length, &owned),
                    nameof(vn_notify_load_aumid_logo));
            }

            try
            {
                ReadOnlySpan<byte> span = owned.AsSpan();
                return span.IsEmpty ? [] : span.ToArray();
            }
            finally
            {
                owned.Free();
            }
        });

    internal static VnAiWindowVisualPod ComputeAiWindowVisual(in VnAiWindowVisualRequest request)
    {
        VnAiWindowVisualRequest copy = request;
        VnAiWindowVisualPod result = default;
        NativeResult.RequireSuccess(
            vn_ai_usage_compute_window_visual_v2(&copy, &result),
            nameof(vn_ai_usage_compute_window_visual_v2));
        return result;
    }

    internal static VnAiCardSummaryPod ComputeAiCardSummary(in VnAiCardSummaryRequest request)
    {
        VnAiCardSummaryRequest copy = request;
        VnAiCardSummaryPod result = default;
        NativeResult.RequireSuccess(
            vn_ai_usage_compute_card_summary_v2(&copy, &result),
            nameof(vn_ai_usage_compute_card_summary_v2));
        return result;
    }

    internal static void ResolveClaudeSetupState(
        int usageState,
        uint flags,
        out byte actionKind,
        out int promptMode)
    {
        byte localAction = 0;
        int localPrompt = 0;
        NativeResult.RequireSuccess(
            vn_ai_usage_resolve_claude_setup_v2(usageState, flags, &localAction, &localPrompt),
            nameof(vn_ai_usage_resolve_claude_setup_v2));
        actionKind = localAction;
        promptMode = localPrompt;
    }

    internal static void ResolveAiAccountWindows(
        ReadOnlySpan<VnAiWindowEntryPod> entries,
        out int shortIdx,
        out int longIdx)
    {
        int s = -1;
        int l = -1;
        fixed (VnAiWindowEntryPod* p = entries)
        {
            NativeResult.RequireSuccess(
                vn_ai_usage_resolve_account_windows_v2(p, (uint)entries.Length, &s, &l),
                nameof(vn_ai_usage_resolve_account_windows_v2));
        }

        shortIdx = s;
        longIdx = l;
    }

    internal static bool TryRegisterAiQuotaPreview(nint window, out uint message)
    {
        uint msg = 0;
        int rc = vn_ai_usage_preview_register(window, &msg);
        message = msg;
        return rc == (int)NativeStatus.Ok;
    }

    internal static int UnregisterAiQuotaPreview(nint window) =>
        vn_ai_usage_preview_unregister(window);

    internal static bool HasCodexExecutable(string? configuredPath) =>
        WithUtf8(configuredPath, static utf8 =>
        {
            byte found = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_ai_usage_has_codex(p, (uint)utf8.Length, &found),
                    nameof(vn_ai_usage_has_codex));
            }

            return found != 0;
        });

    internal static string FormatWeatherCode(int code, uint kind)
    {
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            vn_weather_format_code(code, kind, &owned),
            nameof(vn_weather_format_code));
        return CopyOwnedUtf8AndFree(ref owned);
    }

    internal static string? CleanWeatherCity(string? city) =>
        WithUtf8(city, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_weather_clean_city_v2(p, (uint)utf8.Length, &owned),
                    nameof(vn_weather_clean_city_v2));
            }

            string cleaned = CopyOwnedUtf8AndFree(ref owned);
            return cleaned.Length == 0 ? null : cleaned;
        });

    internal static VnWeatherModuleDecisionPod EvaluateWeatherModule(
        string? prevCity,
        string? newCity,
        byte prevFlags,
        byte curFlags,
        bool isRunning,
        bool isFetching) =>
        WithUtf8Pair(prevCity, newCity, (prevUtf8, newUtf8) =>
        {
            VnWeatherModuleDecisionPod decision = default;
            fixed (byte* pPrev = prevUtf8, pNew = newUtf8)
            {
                var req = new VnWeatherModuleRequest
                {
                    PrevCityUtf8 = pPrev,
                    NewCityUtf8 = pNew,
                    PrevCityLen = (uint)prevUtf8.Length,
                    NewCityLen = (uint)newUtf8.Length,
                    PrevFlags = prevFlags,
                    CurFlags = curFlags,
                    IsRunning = isRunning ? (byte)1 : (byte)0,
                    IsFetching = isFetching ? (byte)1 : (byte)0,
                };
                NativeResult.RequireSuccess(
                    vn_weather_evaluate_module_v2(&req, &decision),
                    nameof(vn_weather_evaluate_module_v2));
            }

            return decision;
        });

    internal static bool TryParseCountdownDuration(string? text, out long ticks)
    {
        (bool ok, long parsed) = WithUtf8(text, static utf8 =>
        {
            long t = 0;
            byte valid = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_countdown_parse_duration(p, (uint)utf8.Length, &t, &valid),
                    nameof(vn_countdown_parse_duration));
            }

            return (valid != 0 && t > 0, t);
        });

        ticks = ok ? parsed : 0;
        return ok;
    }

    internal static string FormatCountdownRemaining(long remainingTicks)
    {
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            vn_countdown_format_remaining(remainingTicks, &owned),
            nameof(vn_countdown_format_remaining));
        return CopyOwnedUtf8AndFree(ref owned);
    }

    internal static bool TryAdjustCountdownTicks(long currentDurationTicks, int direction, out long nextTicks)
    {
        long next = currentDurationTicks;
        byte changed = 0;
        NativeResult.RequireSuccess(
            vn_countdown_adjust_ticks_v2(currentDurationTicks, direction, &next, &changed),
            nameof(vn_countdown_adjust_ticks_v2));
        nextTicks = next;
        return changed != 0;
    }

    internal static double ComputeCountdownProgress(long durationTicks, long remainingTicks)
    {
        double progress = 0;
        NativeResult.RequireSuccess(
            vn_countdown_progress_v2(durationTicks, remainingTicks, &progress),
            nameof(vn_countdown_progress_v2));
        return progress;
    }

    internal static long ClampCountdownTicks(long ticks)
    {
        long clamped = ticks;
        NativeResult.RequireSuccess(
            vn_countdown_clamp_ticks_v2(ticks, &clamped),
            nameof(vn_countdown_clamp_ticks_v2));
        return clamped;
    }

    internal static int ClampCalendarIndex(int idx)
    {
        int clamped = 0;
        NativeResult.RequireSuccess(
            vn_calendar_clamp_index_v2(idx, &clamped),
            nameof(vn_calendar_clamp_index_v2));
        return clamped;
    }

    internal static int GetCalendarCenterIndexFromStripX(double stripX)
    {
        int idx = 0;
        NativeResult.RequireSuccess(
            vn_calendar_center_index_v2(stripX, &idx),
            nameof(vn_calendar_center_index_v2));
        return idx;
    }

    internal static double GetCalendarHighlightX(int centerIdx)
    {
        double x = 0;
        NativeResult.RequireSuccess(
            vn_calendar_highlight_x_v2(centerIdx, &x),
            nameof(vn_calendar_highlight_x_v2));
        return x;
    }

    internal static double GetCalendarStripX(int centerIdx)
    {
        double x = 0;
        NativeResult.RequireSuccess(
            vn_calendar_strip_x_v2(centerIdx, &x),
            nameof(vn_calendar_strip_x_v2));
        return x;
    }

    internal static VnCalendarGeometryPod GetCalendarGeometry()
    {
        VnCalendarGeometryPod pod = default;
        NativeResult.RequireSuccess(
            vn_calendar_get_geometry_v2(&pod),
            nameof(vn_calendar_get_geometry_v2));
        return pod;
    }

    internal static VnCalendarScrollResultPod ComputeCalendarScrollStep(in VnCalendarScrollRequest request)
    {
        VnCalendarScrollRequest copy = request;
        VnCalendarScrollResultPod result = default;
        NativeResult.RequireSuccess(
            vn_calendar_scroll_step(&copy, &result),
            nameof(vn_calendar_scroll_step));
        return result;
    }

    internal static (int Status, string Json) RunClaudeBridgeCustomOp(uint op, string dataDir, string settingsPath) =>
        WithUtf8Pair(dataDir, settingsPath, (dirUtf8, setUtf8) =>
        {
            VnOwnedBytes owned = default;
            int rc;
            fixed (byte* pDir = dirUtf8)
            fixed (byte* pSet = setUtf8)
            {
                var req = new VnNotifyActivateRequest
                {
                    AppIdUtf8 = (nint)pDir,
                    AppNameUtf8 = (nint)pSet,
                    IdLen = (uint)dirUtf8.Length,
                    NameLen = (uint)setUtf8.Length,
                };
                rc = vn_claude_bridge_custom_op_v2(op, &req, &owned);
            }

            return (rc, CopyOwnedUtf8AndFree(ref owned));
        });

    internal static (int Status, string Content) RunAiUsageFileOp(uint op, string path, string? content = null, uint maxBytes = 0) =>
        WithUtf8Pair(path, content, (pathUtf8, contentUtf8) =>
        {
            VnOwnedBytes owned = default;
            int rc;
            fixed (byte* pPath = pathUtf8)
            fixed (byte* pContent = contentUtf8)
            {
                var req = new VnNotifyActivateRequest
                {
                    AppIdUtf8 = (nint)pPath,
                    AppNameUtf8 = (nint)pContent,
                    IdLen = (uint)pathUtf8.Length,
                    NameLen = (uint)contentUtf8.Length,
                };
                rc = vn_ai_usage_file_op_v2(op, &req, maxBytes, &owned);
            }

            return (rc, CopyOwnedUtf8AndFree(ref owned));
        });
}
