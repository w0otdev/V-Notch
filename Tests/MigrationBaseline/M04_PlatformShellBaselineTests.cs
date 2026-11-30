using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using Microsoft.Win32;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;
using DrawingPoint = System.Drawing.Point;
using WpfPoint = System.Windows.Point;
using WpfSize = System.Windows.Size;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M04_PlatformShellBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    private readonly string _tempRoot;

    public M04_PlatformShellBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m04-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of isolated temp directory.
            }
        }
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m04-platform-shell", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }

            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m04-platform-shell.");
    }

    private static JsonDocument LoadGolden(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnRoundedWindowRegion
    {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
        public int CornerDiameter;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnNavTabTokenSlice
    {
        public int Offset;
        public int Length;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnNotchGeometryOut
    {
        public double NotchLeft;
        public double NotchTop;
        public double NotchWidth;
        public double NotchHeight;
        public double SafeLeft;
        public double SafeTop;
        public double SafeWidth;
        public double SafeHeight;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnAppNotifyDragState
    {
        public double LastX;
        public double LastY;
        public long LastTimestamp;
        public double Velocity;
        public byte IsDragging;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnVolumeWheelState
    {
        public double Accumulator;
        public long LastWheelUtcTicks;
        public long SuppressUntilUtcTicks;
        public byte IsWheelActive;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnFileIconExtensionFlags
    {
        public byte IsImage;
        public byte IsVideo;
        public byte IsSvg;
        public byte IsExeOrLnk;
        public byte IsMsc;
        public byte IsLnk;
    }

    private static unsafe partial class NativeBoundary
    {
        private const string NativeDll = "VNotch.Native.dll";

        [LibraryImport(NativeDll)]
        internal static partial int vn_window_screen_geometry_compute_position(
            double originX, double originY, double localX, double localY,
            double dpiScaleX, double dpiScaleY,
            double* outX, double* outY, byte* outFinite);

        [LibraryImport(NativeDll)]
        internal static partial int vn_translation_clamp_placement(
            double selLeft, double selTop, double selBottom,
            double workLeft, double workTop, double workRight, double workBottom,
            double width, double height,
            double* outX, double* outY);

        [LibraryImport(NativeDll)]
        internal static partial int vn_window_calc_rounded_region(
            double widthDip, double heightDip, double marginDip, double cornerRadiusDip,
            double dpiScale, VnRoundedWindowRegion* outRegion);

        [LibraryImport(NativeDll)]
        internal static partial int vn_translation_compute_popup_limits(
            double workHeight, double dpiScaleY,
            double* outMaxHeight, double* outPanelMaxHeight);

        [LibraryImport(NativeDll)]
        internal static partial int vn_translation_compute_viewport_height(
            double panelMaxHeight, double chromeHeight, double currentMaxHeight,
            double* outHeight, byte* outChanged);

        [LibraryImport(NativeDll)]
        internal static partial int vn_translation_compute_drag_position(
            double originX, double originY, double startX, double startY, double screenX, double screenY,
            int* outX, int* outY);

        [LibraryImport(NativeDll)]
        internal static partial int vn_nav_tabs_calculate_target_slot_hysteresis(
            int currentTarget, double visualPos, double pitch, int totalSlots, int* outSlot);

        [LibraryImport(NativeDll)]
        internal static partial int vn_nav_tabs_calculate_neighbor_offset(
            int index, int initialSlot, int targetSlot, double pitch, double* outOffset);

        [LibraryImport(NativeDll)]
        internal static partial int vn_nav_tabs_parse_unique_tokens(
            char* rawPtr, int rawLen, VnNavTabTokenSlice* outSlices, int sliceCap, int* outWritten);

        [LibraryImport(NativeDll)]
        internal static partial int vn_monitor_get_scale(int centerX, int centerY, double* outScale);

        [LibraryImport(NativeDll)]
        internal static partial int vn_monitor_get_device_id(
            char* devNamePtr, int devNameLen, char* outBuf, int outCap, int* outLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_notch_manager_compute_geometry(
            int screenLeft, int screenTop, int screenWidth,
            double settingsWidth, double settingsHeight, double scale, double margin,
            VnNotchGeometryOut* outGeom);

        [LibraryImport(NativeDll)]
        internal static partial int vn_notchshell_is_effectively_visible(
            byte isNotchVisible, byte isHiddenByFullscreen, byte isHiddenByIdle, byte* outVisible);

        [LibraryImport(NativeDll)]
        internal static partial int vn_notchshell_compute_expanded_width(
            byte isNoWidgetMode, byte isLyricsActive, byte isMusicExpanded, double* outWidth);

        [LibraryImport(NativeDll)]
        internal static partial int vn_zorder_manager_should_throttle_assert(
            byte force, long nowTick, long lastTick, long throttleMs, byte* outThrottle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_zorder_manager_compute_burst_delays(
            long durationMs, byte aggressive, long* outFirstDelayMs, long* outRemainingMs);

        [LibraryImport(NativeDll)]
        internal static partial int vn_zorder_manager_should_process_foreground(
            uint eventType, long hwnd, long selfHwnd, byte* outProcess);

        [LibraryImport(NativeDll)]
        internal static partial int vn_fullscreen_detect_type(
            nint hwnd, nint notchHwnd, nint notchMonitor, int* outType);

        [LibraryImport(NativeDll)]
        internal static partial int vn_fullscreen_get_window_monitor(
            nint hwnd, nint* outMonitor);

        [LibraryImport(NativeDll)]
        internal static partial int vn_fullscreen_is_blocked_class(
            nint hwnd, byte* outBlocked);

        [LibraryImport(NativeDll)]
        internal static partial int vn_fullscreen_is_blocked_class_name(
            char* namePtr, int nameLen, byte* outBlocked);

        [LibraryImport(NativeDll)]
        internal static partial int vn_fullscreen_should_hide_for_hwnd(
            nint hwnd, nint notchHwnd, byte hideOnExclusive, byte hideOnWindowed, byte* outShouldHide);

        [LibraryImport(NativeDll)]
        internal static partial int vn_desktop_edge_probe_notch_obscured(
            nint selfHwnd, byte* outObscured);

        [LibraryImport(NativeDll)]
        internal static partial int vn_compact_pill_try_acquire(
            int requestedSlot, int* ioActiveSlot, int* ioActiveToken, int* ioNextToken, long* ioRevision,
            byte* outWon, int* outPreempted, int* outToken);

        [LibraryImport(NativeDll)]
        internal static partial int vn_gesture_evaluate_move(
            double startX, double startY, double currentX, double currentY, double elapsedMs,
            double* outDeltaX, double* outDeltaY, int* outGestureKind);

        [LibraryImport(NativeDll)]
        internal static partial int vn_gesture_evaluate_end(
            double startX, double startY, double endX, double endY, double elapsedTapMs,
            byte* outIsTap, byte* outIsDoubleTap);

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_step_drag_interaction(
            VnAppNotifyDragState* ioState, double pointX, double pointY, double originX, double originY, long timestamp,
            double* outTranslateX, double* outTranslateY, double* outOpacity, byte* outMoved, byte* outStartedDragging);

        [LibraryImport(NativeDll)]
        internal static partial int vn_appnotify_eval_drag_release(
            double pointX, double originX, long lastTimestamp, long timestamp, double velocity, byte isDragging,
            byte* outDismiss, int* outDismissDirection, byte* outIsClick);

        [LibraryImport(NativeDll)]
        internal static partial int vn_mainwindow_step_volume_wheel(
            VnVolumeWheelState* ioState, int rawDelta, long nowUtcTicks, byte isIndicatorActive,
            int* outVolumeDelta, byte* outAccepted, byte* outSuppressed);

        [LibraryImport(NativeDll)]
        internal static partial int vn_spotlight_is_alt_space_key(uint vkCode, uint flags, byte* outMatch);

        [LibraryImport(NativeDll)]
        internal static partial int vn_spotlight_is_escape_key(uint vkCode, byte* outMatch);

        [LibraryImport(NativeDll)]
        internal static partial int vn_spotlight_should_dispatch_fallback_toggle(
            byte spaceAlreadyDown, uint lastSpaceTime, uint currentTime, byte* outDispatch);

        [LibraryImport(NativeDll)]
        internal static partial int vn_spotlight_kbd_process(
            byte enabled, byte fallback, byte open, int escapeSession,
            byte* ioHasObserved, byte* ioObsEnabled, byte* ioObsFallback, int* ioObsEscapeSession,
            byte* ioSpaceDown, byte* ioEscapeDown, uint* ioLastSpaceTime,
            uint vkCode, uint flags, uint time, int message, int* outAction);

        [LibraryImport(NativeDll)]
        internal static partial int vn_hotkey_parse_modifiers(
            char* text, int textLen, uint* outModifiers, int* outKeyStart, int* outKeyLen, byte* outValid);

        [LibraryImport(NativeDll)]
        internal static partial int vn_hotkey_is_os_reserved(uint modifiers, uint vk, byte* outReserved);

        [LibraryImport(NativeDll)]
        internal static partial int vn_hover_is_in_top_edge_reveal_zone(
            double notchLeft, double notchTop, double notchWidth, double notchHeight,
            int hoverZoneMargin, double px, double py, byte* outInZone);

        [LibraryImport(NativeDll)]
        internal static partial int vn_process_resolver_get_name_and_exec(
            uint processId, char* nameBuf, int nameCap, int* outNameLen,
            char* execBuf, int execCap, int* outExecLen);

        [LibraryImport(NativeDll)]
        internal static partial int vn_process_priority_is_high(char* priority, int priorityLen, byte* outIsHigh);

        [LibraryImport(NativeDll)]
        internal static partial int vn_startup_is_enabled(byte* outEnabled);

        [LibraryImport(NativeDll)]
        internal static partial int vn_startup_set_enabled(
            byte enable, char* exePath, int exePathLen, int* outWin32Error);

        [LibraryImport(NativeDll)]
        internal static partial int vn_startup_greeting_uses_vietnamese(char* langPtr, int langLen, byte* outResult);

        [LibraryImport(NativeDll)]
        internal static partial int vn_startup_greeting_uses_english_handwriting(char* langPtr, int langLen, byte* outResult);

        [LibraryImport(NativeDll)]
        internal static partial int vn_file_icon_can_probe_local_path(char* path, int len, byte* outCanProbe);

        [LibraryImport(NativeDll)]
        internal static partial int vn_file_icon_provider_classify_extension(
            char* ext, int extLen, VnFileIconExtensionFlags* outFlags);

        [LibraryImport(NativeDll)]
        internal static partial int vn_file_icon_provider_parse_msc_icon_xml(
            char* xml, int xmlLen, int* outIndex, int* outFileStart, int* outFileLen, byte* outMatched);

        [LibraryImport(NativeDll)]
        internal static partial int vn_file_icon_provider_compute_evict_count(
            int currentCount, int maxCacheSize, int* outRemoveCount);

        [LibraryImport(NativeDll)]
        internal static partial int vn_registry_watch_create(
            nint hive, char* path, int length, nint signal, long* outHandle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_registry_watch_consume(long handle, byte* changed);

        [LibraryImport(NativeDll)]
        internal static partial int vn_registry_watch_close(long handle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_foreground_window(long* outHwnd);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_window_rect(long hwnd, Win32Interop.RECT* outRect);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_cursor_pos(Win32Interop.POINT* outPoint);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_system_metrics(int index, int* outValue);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_display_frequency(char* deviceName, int len, uint* outHz);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_enum_top_level_windows(long* buffer, int capacity, int* outWritten);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_enum_child_windows(long parent, long* buffer, int capacity, int* outWritten);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_window_text(long hwnd, char* buffer, int capacity, int* outWritten);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_class_name(long hwnd, char* buffer, int capacity, int* outWritten);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_current_process(long* outHandle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_current_thread_id(uint* outThreadId);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_system_times(
            Win32Interop.FILETIME_METRICS* idle,
            Win32Interop.FILETIME_METRICS* kernel,
            Win32Interop.FILETIME_METRICS* user);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_current_thread_times(
            Win32Interop.FILETIME_METRICS* kernel,
            Win32Interop.FILETIME_METRICS* user);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_process_times(
            long process,
            Win32Interop.FILETIME_METRICS* kernel,
            Win32Interop.FILETIME_METRICS* user);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_process_memory_info(
            long process,
            Win32Interop.PROCESS_MEMORY_COUNTERS_EX* outCounters);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_create_high_resolution_timer(long* outHandle);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_wait_for_any_of_two(long first, long second, uint timeoutMs, int* outResult);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_screen_dc(long* outDc);

        [LibraryImport(NativeDll)]
        internal static partial int vn_gdi_create_dib_surface(
            long screenDc, int width, int height, Win32Interop.VnDibSurface* outSurface);

        [LibraryImport(NativeDll)]
        internal static partial int vn_gdi_destroy_dib_surface(Win32Interop.VnDibSurface* surface);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_is_window_directly_above_desktop(
            long window, byte* outIsAbove, long* outRequiredAnchor);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_get_desktop_layer_insert_after(long window, long* outInsertAfter);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_keyboard_hook_install(nint callback, long context, int* outSlot, int* outLastError);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_keyboard_hook_uninstall(int slotIndex);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_win_event_hook_install(
            uint eventMin, uint eventMax, nint callback, long context, int* outSlot);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_win_event_hook_uninstall(int slotIndex);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_create_hard_link(
            char* dest, int destLen, char* existing, int existingLen, int* outLastError);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_send_unicode_text(
            char* text, int length, int* outSent, int* outExpected);

        [LibraryImport(NativeDll)]
        internal static partial int vn_process_snapshot(
            Win32Interop.VnProcessEntry* buffer, int capacity, int* outWritten, int* outTotal);

        [LibraryImport(NativeDll)]
        internal static partial int vn_process_image_path_equals(
            uint processId, char* expected, int expectedLength, byte* outEqual);

        [LibraryImport(NativeDll)]
        internal static partial int vn_process_app_user_model_id_equals(
            long processHandle, char* expected, int expectedLength, byte* outEqual);

        [LibraryImport(NativeDll)]
        internal static partial int vn_file_create_delete_on_close(
            char* path, int pathLength, long* outHandle, int* outLastError);

        [LibraryImport(NativeDll)]
        internal static partial int vn_update_verify_authenticode(
            char* path, int pathLength, byte* outTrusted);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_find_window(
            char* className, int classLength, long* outHwnd);

        [LibraryImport(NativeDll)]
        internal static partial int vn_win32_send_message_timeout(
            long hwnd, uint message, long wparam, long lparam, uint flags, uint timeoutMs,
            long* outResult, int* outLastError);

        [LibraryImport(NativeDll)]
        internal static partial int vn_shell_get_file_info_icon(
            char* path, int pathLength, uint fileAttributes, uint flags, long* outIcon);
    }

    // =========================================================================
    // 1. Window Placement, Screen Geometry, Rounded Region, Notch & Overlay Math
    // =========================================================================

    [Fact]
    public unsafe void WindowPlacementAndGeometry_GoldenCasesAndInvalidArgs_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("window-placement-geometry.json");
        JsonElement root = doc.RootElement;

        // WindowScreenGeometry
        double gx, gy;
        byte finite;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_window_screen_geometry_compute_position(0, 0, 0, 0, 1, 1, null, &gy, &finite));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_window_screen_geometry_compute_position(0, 0, 0, 0, 1, 1, &gx, null, &finite));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_window_screen_geometry_compute_position(0, 0, 0, 0, 1, 1, &gx, &gy, null));
        Assert.Equal(VnOk, NativeBoundary.vn_window_screen_geometry_compute_position(double.NaN, 0, 1, 1, 1, 1, &gx, &gy, &finite));
        Assert.Equal(0, finite);
        Assert.Equal(VnOk, NativeBoundary.vn_window_screen_geometry_compute_position(0, 0, double.PositiveInfinity, 1, 1, 1, &gx, &gy, &finite));
        Assert.Equal(0, finite);

        foreach (JsonElement item in root.GetProperty("windowScreenGeometry").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_window_screen_geometry_compute_position(
                item.GetProperty("originX").GetDouble(),
                item.GetProperty("originY").GetDouble(),
                item.GetProperty("localX").GetDouble(),
                item.GetProperty("localY").GetDouble(),
                item.GetProperty("dpiScaleX").GetDouble(),
                item.GetProperty("dpiScaleY").GetDouble(),
                &gx, &gy, &finite));
            Assert.Equal(item.GetProperty("expectedX").GetDouble(), gx, 12);
            Assert.Equal(item.GetProperty("expectedY").GetDouble(), gy, 12);
            Assert.Equal(item.GetProperty("expectedFinite").GetBoolean(), finite != 0);
        }

        // Translation clamp placement
        double cx, cy;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_clamp_placement(0, 0, 0, 0, 0, 100, 100, 10, 10, null, &cy));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_clamp_placement(0, 0, 0, 0, 0, 100, 100, 10, 10, &cx, null));
        foreach (JsonElement item in root.GetProperty("translationClampPlacement").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_translation_clamp_placement(
                item.GetProperty("selLeft").GetDouble(),
                item.GetProperty("selTop").GetDouble(),
                item.GetProperty("selBottom").GetDouble(),
                item.GetProperty("workLeft").GetDouble(),
                item.GetProperty("workTop").GetDouble(),
                item.GetProperty("workRight").GetDouble(),
                item.GetProperty("workBottom").GetDouble(),
                item.GetProperty("width").GetDouble(),
                item.GetProperty("height").GetDouble(),
                &cx, &cy));
            Assert.Equal(item.GetProperty("expectedX").GetDouble(), cx, 12);
            Assert.Equal(item.GetProperty("expectedY").GetDouble(), cy, 12);
        }

        // Rounded window region
        VnRoundedWindowRegion region;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_window_calc_rounded_region(100, 100, 10, 8, 1.0, null));
        foreach (JsonElement item in root.GetProperty("roundedWindowRegion").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_window_calc_rounded_region(
                item.GetProperty("widthDip").GetDouble(),
                item.GetProperty("heightDip").GetDouble(),
                item.GetProperty("marginDip").GetDouble(),
                item.GetProperty("cornerRadiusDip").GetDouble(),
                item.GetProperty("dpiScale").GetDouble(),
                &region));
            Assert.Equal(item.GetProperty("left").GetInt32(), region.Left);
            Assert.Equal(item.GetProperty("top").GetInt32(), region.Top);
            Assert.Equal(item.GetProperty("right").GetInt32(), region.Right);
            Assert.Equal(item.GetProperty("bottom").GetInt32(), region.Bottom);
            Assert.Equal(item.GetProperty("cornerDiameter").GetInt32(), region.CornerDiameter);
        }
        // NaN dpiScale falls back to 1.0; huge/NaN dimensions produce INT32_MIN bounded safely
        Assert.Equal(VnOk, NativeBoundary.vn_window_calc_rounded_region(100, 100, 10, 8, double.NaN, &region));
        Assert.Equal(10, region.Left);
        Assert.Equal(16, region.CornerDiameter);

        // Translation popup limits
        double maxH, panelMaxH;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_popup_limits(1000, 0.0, &maxH, &panelMaxH));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_popup_limits(1000, -1.0, &maxH, &panelMaxH));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_popup_limits(double.NaN, 1.0, &maxH, &panelMaxH));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_popup_limits(1000, double.PositiveInfinity, &maxH, &panelMaxH));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_popup_limits(1000, 1.0, null, &panelMaxH));
        foreach (JsonElement item in root.GetProperty("translationPopupLimits").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_translation_compute_popup_limits(
                item.GetProperty("workHeight").GetDouble(),
                item.GetProperty("dpiScaleY").GetDouble(),
                &maxH, &panelMaxH));
            Assert.Equal(item.GetProperty("maxHeight").GetDouble(), maxH, 12);
            Assert.Equal(item.GetProperty("panelMaxHeight").GetDouble(), panelMaxH, 12);
        }

        // Translation viewport height
        double vpH;
        byte vpChanged;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_viewport_height(double.NaN, 10, 10, &vpH, &vpChanged));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_viewport_height(100, double.NaN, 10, &vpH, &vpChanged));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_viewport_height(100, 10, 10, null, &vpChanged));
        foreach (JsonElement item in root.GetProperty("translationViewportHeight").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_translation_compute_viewport_height(
                item.GetProperty("panelMaxHeight").GetDouble(),
                item.GetProperty("chromeHeight").GetDouble(),
                item.GetProperty("currentMaxHeight").GetDouble(),
                &vpH, &vpChanged));
            Assert.Equal(item.GetProperty("expectedHeight").GetDouble(), vpH, 12);
            Assert.Equal(item.GetProperty("expectedChanged").GetBoolean(), vpChanged != 0);
        }

        // Translation drag position
        int dx, dy;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_drag_position(double.NaN, 0, 0, 0, 0, 0, &dx, &dy));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_drag_position(0, 0, 0, 0, 0, double.PositiveInfinity, &dx, &dy));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_translation_compute_drag_position(0, 0, 0, 0, 0, 0, null, &dy));
        foreach (JsonElement item in root.GetProperty("translationDragPosition").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_translation_compute_drag_position(
                item.GetProperty("originX").GetDouble(),
                item.GetProperty("originY").GetDouble(),
                item.GetProperty("startX").GetDouble(),
                item.GetProperty("startY").GetDouble(),
                item.GetProperty("screenX").GetDouble(),
                item.GetProperty("screenY").GetDouble(),
                &dx, &dy));
            Assert.Equal(item.GetProperty("expectedX").GetInt32(), dx);
            Assert.Equal(item.GetProperty("expectedY").GetInt32(), dy);
        }

        // NotchPosition managed model
        foreach (JsonElement item in root.GetProperty("notchPosition").EnumerateArray())
        {
            var screen = new Rectangle(
                item.GetProperty("screenX").GetInt32(),
                item.GetProperty("screenY").GetInt32(),
                item.GetProperty("screenW").GetInt32(),
                item.GetProperty("screenH").GetInt32());
            var pos = new NotchPosition(
                item.GetProperty("xFraction").GetDouble(),
                item.GetProperty("yFraction").GetDouble());
            DrawingPoint resolved = pos.Resolve(
                screen,
                item.GetProperty("notchW").GetInt32(),
                item.GetProperty("notchH").GetInt32());
            Assert.Equal(item.GetProperty("expectedX").GetInt32(), resolved.X);
            Assert.Equal(item.GetProperty("expectedY").GetInt32(), resolved.Y);
        }

        var nanPos = new NotchPosition(double.NaN, double.NegativeInfinity);
        Assert.Equal(new DrawingPoint(960, 0), nanPos.Resolve(new Rectangle(0, 0, 1920, 1080), 200, 32));
        NotchPosition fromAnchor = NotchPosition.FromAnchor(new Rectangle(0, 0, 1920, 1080), new DrawingPoint(960, 0));
        Assert.Equal(0.5, fromAnchor.XFraction, 12);
        Assert.Equal(0.0, fromAnchor.YFraction, 12);
        NotchPosition clampedAnchor = NotchPosition.FromAnchor(new Rectangle(0, 0, 1920, 1080), new DrawingPoint(-100, 2000));
        Assert.Equal(0.0, clampedAnchor.XFraction, 12);
        Assert.Equal(1.0, clampedAnchor.YFraction, 12);

        // NotchManager native geometry
        VnNotchGeometryOut notchGeom;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_notch_manager_compute_geometry(0, 0, 1920, 220, 32, 1.0, 4.0, null));
        foreach (JsonElement item in root.GetProperty("notchManagerGeometry").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_notch_manager_compute_geometry(
                item.GetProperty("screenLeft").GetInt32(),
                item.GetProperty("screenTop").GetInt32(),
                item.GetProperty("screenWidth").GetInt32(),
                item.GetProperty("settingsWidth").GetDouble(),
                item.GetProperty("settingsHeight").GetDouble(),
                item.GetProperty("scale").GetDouble(),
                item.GetProperty("margin").GetDouble(),
                &notchGeom));
            Assert.Equal(item.GetProperty("notchLeft").GetDouble(), notchGeom.NotchLeft, 12);
            Assert.Equal(item.GetProperty("notchTop").GetDouble(), notchGeom.NotchTop, 12);
            Assert.Equal(item.GetProperty("notchWidth").GetDouble(), notchGeom.NotchWidth, 12);
            Assert.Equal(item.GetProperty("notchHeight").GetDouble(), notchGeom.NotchHeight, 12);
            Assert.Equal(item.GetProperty("safeLeft").GetDouble(), notchGeom.SafeLeft, 12);
            Assert.Equal(item.GetProperty("safeTop").GetDouble(), notchGeom.SafeTop, 12);
            Assert.Equal(item.GetProperty("safeWidth").GetDouble(), notchGeom.SafeWidth, 12);
            Assert.Equal(item.GetProperty("safeHeight").GetDouble(), notchGeom.SafeHeight, 12);
        }

        // OverlayWindowController.CalculateCenteredBounds & TryApplyDesktopLayerZOrder
        foreach (JsonElement item in root.GetProperty("overlayCenteredBounds").EnumerateArray())
        {
            (int X, int Width, int Height) bounds = OverlayWindowController.CalculateCenteredBounds(
                item.GetProperty("screenLeft").GetInt32(),
                item.GetProperty("screenWidth").GetInt32(),
                item.GetProperty("widthDip").GetDouble(),
                item.GetProperty("heightDip").GetDouble(),
                item.GetProperty("dpiScale").GetDouble());
            Assert.Equal(item.GetProperty("expectedX").GetInt32(), bounds.X);
            Assert.Equal(item.GetProperty("expectedWidth").GetInt32(), bounds.Width);
            Assert.Equal(item.GetProperty("expectedHeight").GetInt32(), bounds.Height);
        }

        int anchorCalls = 0;
        Assert.True(OverlayWindowController.TryApplyDesktopLayerZOrder(
            () => new IntPtr(++anchorCalls),
            anchor => anchor.ToInt64() == 2));
        Assert.Equal(2, anchorCalls);
        Assert.False(OverlayWindowController.TryApplyDesktopLayerZOrder(() => IntPtr.Zero, _ => false));
    }

    // =========================================================================
    // 2. Monitor Selection & Display Metrics
    // =========================================================================

    [Fact]
    public unsafe void MonitorSelection_NativeAndManagedResolution_HandlesEdgeCases()
    {
        double scale;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_monitor_get_scale(0, 0, null));
        Assert.Equal(VnOk, NativeBoundary.vn_monitor_get_scale(0, 0, &scale));
        Assert.True(double.IsFinite(scale) && scale > 0.0);
        // Far offscreen coordinates resolve via MONITOR_DEFAULTTONEAREST
        Assert.Equal(VnOk, NativeBoundary.vn_monitor_get_scale(int.MaxValue / 2, int.MinValue / 2, &scale));
        Assert.True(double.IsFinite(scale) && scale > 0.0);

        int outLen;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_monitor_get_device_id(null, 0, null, 0, null));
        Span<char> emptyBuf = stackalloc char[4];
        fixed (char* pEmpty = emptyBuf)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_monitor_get_device_id(null, 0, pEmpty, emptyBuf.Length, &outLen));
            Assert.Equal(0, outLen);

            string fakeDev = @"\\.\DISPLAY_NONEXISTENT_M04";
            fixed (char* pFake = fakeDev)
            {
                Assert.Equal(VnErrBufferTooSmall, NativeBoundary.vn_monitor_get_device_id(pFake, fakeDev.Length, pEmpty, 2, &outLen));
                Assert.Equal(fakeDev.Length, outLen);

                Span<char> largeBuf = stackalloc char[64];
                fixed (char* pLarge = largeBuf)
                {
                    Assert.Equal(VnOk, NativeBoundary.vn_monitor_get_device_id(pFake, fakeDev.Length, pLarge, largeBuf.Length, &outLen));
                    Assert.Equal(fakeDev, new string(largeBuf[..outLen]));
                }
            }
        }

        // Managed MonitorSelection.Resolve & GetChoices
        var settings = new NotchSettings { MonitorDeviceId = @"\\?\MISSING_DEVICE_ID", MonitorIndex = 9999 };
        var screens = System.Windows.Forms.Screen.AllScreens;
        if (screens.Length > 0)
        {
            var resolvedFallback = MonitorSelection.Resolve(settings);
            Assert.NotNull(resolvedFallback);
            Assert.True(MonitorSelection.GetScale(resolvedFallback) > 0.0);

            var indexSettings = new NotchSettings { MonitorDeviceId = string.Empty, MonitorIndex = 0 };
            Assert.Equal(screens[0].DeviceName, MonitorSelection.Resolve(indexSettings).DeviceName);
            var choices = MonitorSelection.GetChoices();
            Assert.Equal(screens.Length, choices.Length);
        }
    }

    // =========================================================================
    // 3. Navigation Tab Ordering
    // =========================================================================

    [Fact]
    public unsafe void NavTabOrdering_GoldenHysteresisNeighborAndTokens_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("nav-tab-ordering.json");
        JsonElement root = doc.RootElement;

        // Hysteresis invalid args
        int slot;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(0, 0, 44, 6, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(0, 0, 44, 0, &slot));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(0, 0, 0, 6, &slot));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(0, 0, -10, 6, &slot));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(0, double.NaN, 44, 6, &slot));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(0, 0, double.PositiveInfinity, 6, &slot));

        foreach (JsonElement item in root.GetProperty("hysteresisCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_nav_tabs_calculate_target_slot_hysteresis(
                item.GetProperty("currentTarget").GetInt32(),
                item.GetProperty("visualPos").GetDouble(),
                item.GetProperty("pitch").GetDouble(),
                item.GetProperty("totalSlots").GetInt32(),
                &slot));
            Assert.Equal(item.GetProperty("expectedSlot").GetInt32(), slot);
        }

        // Neighbor offset invalid args + golden
        double offset;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_neighbor_offset(0, 0, 1, 44, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_calculate_neighbor_offset(0, 0, 1, double.NaN, &offset));
        foreach (JsonElement item in root.GetProperty("neighborOffsetCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_nav_tabs_calculate_neighbor_offset(
                item.GetProperty("index").GetInt32(),
                item.GetProperty("initialSlot").GetInt32(),
                item.GetProperty("targetSlot").GetInt32(),
                item.GetProperty("pitch").GetDouble(),
                &offset));
            Assert.Equal(item.GetProperty("expectedOffset").GetDouble(), offset, 12);
        }

        // Token parsing invalid args + buffer too small + huge + golden
        int written;
        VnNavTabTokenSlice slice;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_parse_unique_tokens(null, 0, null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_parse_unique_tokens(null, -1, &slice, 1, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_parse_unique_tokens(null, 3, &slice, 1, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_parse_unique_tokens(null, 0, null, -1, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_nav_tabs_parse_unique_tokens(null, 0, null, 2, &written));

        string twoTokens = "Media,Timer";
        fixed (char* pTwo = twoTokens)
        {
            Assert.Equal(VnErrBufferTooSmall, NativeBoundary.vn_nav_tabs_parse_unique_tokens(pTwo, twoTokens.Length, &slice, 1, &written));
        }

        foreach (JsonElement item in root.GetProperty("parseUniqueTokenCases").EnumerateArray())
        {
            string raw = item.GetProperty("raw").GetString()!;
            string[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            List<string> actual = SettingsWindow.ParseUniqueTabTokens(raw);
            Assert.Equal(expected, actual);
        }

        // Large CSV with >32 unique tokens triggers fallback heap path in SettingsWindow.ParseUniqueTabTokens
        string hugeCsv = string.Join(',', Enumerable.Range(0, 64).Select(i => $"Tab{i}"));
        List<string> hugeParsed = SettingsWindow.ParseUniqueTabTokens(hugeCsv);
        Assert.Equal(64, hugeParsed.Count);
        Assert.Equal("Tab0", hugeParsed[0]);
        Assert.Equal("Tab63", hugeParsed[63]);

        foreach (JsonElement item in root.GetProperty("resolveFullOrderCases").EnumerateArray())
        {
            string? raw = item.GetProperty("rawOrder").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("rawOrder").GetString();
            string[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Equal(expected, SettingsWindow.ResolveFullNavTabOrder(raw));
        }
    }

    // =========================================================================
    // 4. CompactPillArbiter
    // =========================================================================

    [Fact]
    public unsafe void CompactPillArbiter_GoldenSequencesInvalidArgsAndConcurrency_MatchBaseline()
    {
        int activeSlot = 0, activeToken = 0, nextToken = 1, preempted, token;
        long revision = 0;
        byte won;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_compact_pill_try_acquire(
            1, null, &activeToken, &nextToken, &revision, &won, &preempted, &token));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_compact_pill_try_acquire(
            1, &activeSlot, &activeToken, &nextToken, &revision, null, &preempted, &token));

        using JsonDocument doc = LoadGolden("compact-pill-arbiter.json");
        foreach (JsonElement seq in doc.RootElement.GetProperty("sequences").EnumerateArray())
        {
            using var arbiter = new CompactPillArbiter();
            Assert.Equal(CompactPillSlot.None, arbiter.ActiveSlot);
            Assert.Equal(0, arbiter.ActiveToken);
            Assert.Equal(0, arbiter.Revision);
            Assert.False(arbiter.CanAcquire(CompactPillSlot.None));
            Assert.False(arbiter.IsTokenCurrent(0));
            Assert.True(arbiter.CanRestoreMedia(0));

            foreach (JsonElement step in seq.GetProperty("steps").EnumerateArray())
            {
                string op = step.GetProperty("op").GetString()!;
                switch (op)
                {
                    case "tryAcquire":
                        var requested = Enum.Parse<CompactPillSlot>(step.GetProperty("slot").GetString()!);
                        var res = arbiter.TryAcquire(requested);
                        Assert.Equal(step.GetProperty("expectedWon").GetBoolean(), res.Won);
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedPreempted").GetString()!), res.Preempted);
                        Assert.Equal(step.GetProperty("expectedToken").GetInt32(), res.Token);
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedActiveSlot").GetString()!), arbiter.ActiveSlot);
                        Assert.Equal(step.GetProperty("expectedActiveToken").GetInt32(), arbiter.ActiveToken);
                        Assert.Equal(step.GetProperty("expectedRevision").GetInt64(), arbiter.Revision);
                        if (res.Won)
                        {
                            Assert.True(arbiter.IsActive(res.Won ? arbiter.ActiveSlot : CompactPillSlot.None));
                            Assert.True(arbiter.IsTokenCurrent(res.Token));
                        }
                        break;
                    case "release":
                        arbiter.Release(step.GetProperty("token").GetInt32());
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedActiveSlot").GetString()!), arbiter.ActiveSlot);
                        Assert.Equal(step.GetProperty("expectedActiveToken").GetInt32(), arbiter.ActiveToken);
                        Assert.Equal(step.GetProperty("expectedRevision").GetInt64(), arbiter.Revision);
                        break;
                    case "forceClear":
                        arbiter.ForceClear();
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedActiveSlot").GetString()!), arbiter.ActiveSlot);
                        Assert.Equal(step.GetProperty("expectedActiveToken").GetInt32(), arbiter.ActiveToken);
                        Assert.Equal(step.GetProperty("expectedRevision").GetInt64(), arbiter.Revision);
                        break;
                    case "canRestoreMedia":
                        Assert.Equal(step.GetProperty("expectedCanRestore").GetBoolean(),
                            arbiter.CanRestoreMedia(step.GetProperty("revision").GetInt64()));
                        break;
                }
            }
        }

        // Concurrent acquisition & release invariants
        using var sharedArbiter = new CompactPillArbiter();
        Parallel.For(0, 64, i =>
        {
            var slot = (CompactPillSlot)((i % 5) + 1);
            var acquired = sharedArbiter.TryAcquire(slot);
            if (acquired.Won)
            {
                Assert.True(acquired.Token > 0);
                sharedArbiter.Release(acquired.Token);
            }
        });
        sharedArbiter.ForceClear();
        Assert.Equal(CompactPillSlot.None, sharedArbiter.ActiveSlot);
        Assert.Equal(0, sharedArbiter.ActiveToken);
    }

    // =========================================================================
    // 5. Gesture, Notification Drag, Volume Wheel, Hotkey & Hover Policies
    // =========================================================================

    [Fact]
    public unsafe void InputPolicies_GoldenGestureDragWheelHotkeyHover_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("gesture-drag-wheel-hotkey-hover.json");
        JsonElement root = doc.RootElement;

        // Gesture move & end
        double gdx, gdy;
        int gkind;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gesture_evaluate_move(0, 0, 10, 10, 500, null, &gdy, &gkind));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gesture_evaluate_move(0, 0, 10, 10, 500, &gdx, &gdy, null));
        foreach (JsonElement item in root.GetProperty("gestureMoveCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_gesture_evaluate_move(
                item.GetProperty("startX").GetDouble(),
                item.GetProperty("startY").GetDouble(),
                item.GetProperty("currentX").GetDouble(),
                item.GetProperty("currentY").GetDouble(),
                item.GetProperty("elapsedMs").GetDouble(),
                &gdx, &gdy, &gkind));
            Assert.Equal(item.GetProperty("expectedDx").GetDouble(), gdx, 12);
            Assert.Equal(item.GetProperty("expectedDy").GetDouble(), gdy, 12);
            Assert.Equal(item.GetProperty("expectedKind").GetInt32(), gkind);
        }

        byte isTap, isDoubleTap;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gesture_evaluate_end(0, 0, 0, 0, 100, null, &isDoubleTap));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gesture_evaluate_end(0, 0, 0, 0, 100, &isTap, null));
        foreach (JsonElement item in root.GetProperty("gestureEndCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_gesture_evaluate_end(
                item.GetProperty("startX").GetDouble(),
                item.GetProperty("startY").GetDouble(),
                item.GetProperty("endX").GetDouble(),
                item.GetProperty("endY").GetDouble(),
                item.GetProperty("elapsedTapMs").GetDouble(),
                &isTap, &isDoubleTap));
            Assert.Equal(item.GetProperty("expectedIsTap").GetBoolean(), isTap != 0);
            Assert.Equal(item.GetProperty("expectedIsDoubleTap").GetBoolean(), isDoubleTap != 0);
        }

        // Managed GestureController lifecycle
        var gestureController = new GestureController();
        int swipeRightCount = 0;
        int doubleTapCount = 0;
        gestureController.SwipeRight += () => swipeRightCount++;
        gestureController.DoubleTap += () => doubleTapCount++;
        Assert.False(gestureController.UpdateTracking(new WpfPoint(100, 0)));
        Assert.False(gestureController.EndTracking(new WpfPoint(0, 0)));
        gestureController.BeginTracking(new WpfPoint(10, 10));
        Assert.True(gestureController.IsTracking);
        Assert.True(gestureController.UpdateTracking(new WpfPoint(70, 10)));
        Assert.True(gestureController.GestureTriggered);
        Assert.False(gestureController.EndTracking(new WpfPoint(70, 10)));
        Assert.Equal(1, swipeRightCount);
        gestureController.BeginTracking(new WpfPoint(20, 20));
        Assert.False(gestureController.EndTracking(new WpfPoint(21, 21)));
        gestureController.BeginTracking(new WpfPoint(20, 20));
        Assert.True(gestureController.EndTracking(new WpfPoint(21, 21)));
        Assert.Equal(1, doubleTapCount);

        // Notification drag step & release
        VnAppNotifyDragState dragState = new() { LastX = 100, LastY = 100, LastTimestamp = 90 };
        double tx, ty, opacity;
        byte moved, started;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_step_drag_interaction(
            null, 0, 0, 0, 0, 100, &tx, &ty, &opacity, &moved, &started));
        foreach (JsonElement item in root.GetProperty("notificationDragSteps").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_appnotify_step_drag_interaction(
                &dragState,
                item.GetProperty("pointX").GetDouble(),
                item.GetProperty("pointY").GetDouble(),
                item.GetProperty("originX").GetDouble(),
                item.GetProperty("originY").GetDouble(),
                item.GetProperty("timestamp").GetInt64(),
                &tx, &ty, &opacity, &moved, &started));
            Assert.Equal(item.GetProperty("expectedMoved").GetBoolean(), moved != 0);
            Assert.Equal(item.GetProperty("expectedStarted").GetBoolean(), started != 0);
            Assert.Equal(item.GetProperty("expectedTx").GetDouble(), tx, 10);
            Assert.Equal(item.GetProperty("expectedTy").GetDouble(), ty, 10);
            Assert.Equal(item.GetProperty("expectedOpacity").GetDouble(), opacity, 10);
            Assert.Equal(item.GetProperty("expectedDragging").GetBoolean(), dragState.IsDragging != 0);
        }

        byte dismiss, isClick;
        int dismissDir;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_appnotify_eval_drag_release(0, 0, 0, 0, 0, 0, null, &dismissDir, &isClick));
        foreach (JsonElement item in root.GetProperty("notificationDragReleases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_appnotify_eval_drag_release(
                item.GetProperty("pointX").GetDouble(),
                item.GetProperty("originX").GetDouble(),
                item.GetProperty("lastTimestamp").GetInt64(),
                item.GetProperty("timestamp").GetInt64(),
                item.GetProperty("velocity").GetDouble(),
                item.GetProperty("isDragging").GetBoolean() ? (byte)1 : (byte)0,
                &dismiss, &dismissDir, &isClick));
            Assert.Equal(item.GetProperty("expectedDismiss").GetBoolean(), dismiss != 0);
            Assert.Equal(item.GetProperty("expectedDir").GetInt32(), dismissDir);
            Assert.Equal(item.GetProperty("expectedIsClick").GetBoolean(), isClick != 0);
        }

        // Volume wheel sequence
        VnVolumeWheelState wheelState = default;
        int volDelta;
        byte accepted, suppressed;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_mainwindow_step_volume_wheel(
            null, 120, 1000, 0, &volDelta, &accepted, &suppressed));
        foreach (JsonElement item in root.GetProperty("volumeWheelSequence").EnumerateArray())
        {
            wheelState.SuppressUntilUtcTicks = item.GetProperty("suppressUntilMs").GetInt64() * TimeSpan.TicksPerMillisecond;
            Assert.Equal(VnOk, NativeBoundary.vn_mainwindow_step_volume_wheel(
                &wheelState,
                item.GetProperty("rawDelta").GetInt32(),
                item.GetProperty("nowMs").GetInt64() * TimeSpan.TicksPerMillisecond,
                item.GetProperty("indicatorActive").GetBoolean() ? (byte)1 : (byte)0,
                &volDelta, &accepted, &suppressed));
            Assert.Equal(item.GetProperty("expectedDelta").GetInt32(), volDelta);
            Assert.Equal(item.GetProperty("expectedAccepted").GetBoolean(), accepted != 0);
            Assert.Equal(item.GetProperty("expectedSuppressed").GetBoolean(), suppressed != 0);
            Assert.Equal(item.GetProperty("expectedWheelActive").GetBoolean(), wheelState.IsWheelActive != 0);
        }

        // Hotkey parsing & OS reserved checks
        uint mods;
        int keyStart, keyLen;
        byte valid;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_hotkey_parse_modifiers(null, 0, null, &keyStart, &keyLen, &valid));
        Assert.Equal(VnOk, NativeBoundary.vn_hotkey_parse_modifiers(null, 0, &mods, &keyStart, &keyLen, &valid));
        Assert.Equal(0, valid);
        string tooManyTokens = "Ctrl+Alt+Shift+Win+A+B+C+D+E";
        fixed (char* pMany = tooManyTokens)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_hotkey_parse_modifiers(pMany, tooManyTokens.Length, &mods, &keyStart, &keyLen, &valid));
            Assert.Equal(0, valid);
        }

        foreach (JsonElement item in root.GetProperty("hotkeyParseCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            fixed (char* pText = text)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_hotkey_parse_modifiers(
                    pText, text.Length, &mods, &keyStart, &keyLen, &valid));
            }
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();
            Assert.Equal(expectedValid, valid != 0);
            if (expectedValid)
            {
                Assert.Equal(item.GetProperty("expectedModifiers").GetUInt32(), mods);
                Assert.Equal(item.GetProperty("expectedKey").GetString(), text.Substring(keyStart, keyLen));
            }
        }

        // Managed ClipboardHotkeyController.TryParse
        Assert.True(ClipboardHotkeyController.TryParse("Ctrl+Shift+V", out uint parsedMods, out uint parsedVk));
        Assert.Equal(6u, parsedMods);
        Assert.Equal(0x56u, parsedVk);
        Assert.False(ClipboardHotkeyController.TryParse("Ctrl+NotARealKeyName_M04", out _, out _));
        Assert.False(ClipboardHotkeyController.TryParse("   ", out _, out _));

        byte reserved;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_hotkey_is_os_reserved(8, 0x56, null));
        foreach (JsonElement item in root.GetProperty("hotkeyOsReservedCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_hotkey_is_os_reserved(
                item.GetProperty("modifiers").GetUInt32(),
                item.GetProperty("vk").GetUInt32(),
                &reserved));
            Assert.Equal(item.GetProperty("expectedReserved").GetBoolean(), reserved != 0);
        }

        // Hover top-edge reveal zone
        byte inZone;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_hover_is_in_top_edge_reveal_zone(0, 0, 100, 32, 50, 50, 1, null));
        foreach (JsonElement item in root.GetProperty("hoverTopEdgeCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_hover_is_in_top_edge_reveal_zone(
                item.GetProperty("notchLeft").GetDouble(),
                item.GetProperty("notchTop").GetDouble(),
                item.GetProperty("notchWidth").GetDouble(),
                item.GetProperty("notchHeight").GetDouble(),
                item.GetProperty("margin").GetInt32(),
                item.GetProperty("px").GetDouble(),
                item.GetProperty("py").GetDouble(),
                &inZone));
            Assert.Equal(item.GetProperty("expectedInZone").GetBoolean(), inZone != 0);
        }
    }

    [Fact]
    public unsafe void SpotlightKeyboardState_AllTransitionsAndInvalidArgs_MatchBaseline()
    {
        byte match;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_spotlight_is_alt_space_key(0x20, 0x20, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_spotlight_is_escape_key(0x1B, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_spotlight_should_dispatch_fallback_toggle(0, 0, 0, null));

        Assert.Equal(VnOk, NativeBoundary.vn_spotlight_is_alt_space_key(Win32Interop.VK_SPACE, Win32Interop.LLKHF_ALTDOWN, &match));
        Assert.Equal(1, match);
        Assert.Equal(VnOk, NativeBoundary.vn_spotlight_is_alt_space_key(Win32Interop.VK_SPACE, 0, &match));
        Assert.Equal(0, match);
        Assert.Equal(VnOk, NativeBoundary.vn_spotlight_is_escape_key(0x1B, &match));
        Assert.Equal(1, match);
        Assert.Equal(VnOk, NativeBoundary.vn_spotlight_should_dispatch_fallback_toggle(1, 100, 600, &match));
        Assert.Equal(0, match);
        Assert.Equal(VnOk, NativeBoundary.vn_spotlight_should_dispatch_fallback_toggle(1, 100, 601, &match));
        Assert.Equal(1, match);
        // Unsigned wrap-around on uint32 timestamps
        Assert.Equal(VnOk, NativeBoundary.vn_spotlight_should_dispatch_fallback_toggle(1, uint.MaxValue - 10, 500, &match));
        Assert.Equal(1, match);

        int action;
        byte oe = 0, ofb = 0, sd = 0, ed = 0;
        int oes = 0;
        uint lst = 0;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_spotlight_kbd_process(
            1, 1, 1, 0, null, &oe, &ofb, &oes, &sd, &ed, &lst, 0x20, 0x20, 10, Win32Interop.WM_KEYDOWN, &action));

        // Direct native state-machine sequence via ABI 2.1
        byte kbdEnabled = 0, kbdFallback = 0, kbdOpen = 0;
        int kbdEscSession = 0;
        byte hasObs = 0;
        oe = 0; ofb = 0; oes = 0; sd = 0; ed = 0; lst = 0;

        static int StepKbd(
            byte en, byte fb, byte op, int escSession,
            ref byte rHasObs, ref byte rOe, ref byte rOfb, ref int rOes,
            ref byte rSd, ref byte rEd, ref uint rLst,
            Win32Interop.KBDLLHOOKSTRUCT ev, int msg)
        {
            fixed (byte* pHo = &rHasObs, pOe = &rOe, pOfb = &rOfb, pSd = &rSd, pEd = &rEd)
            fixed (int* pOes = &rOes)
            fixed (uint* pLst = &rLst)
            {
                int act = 0;
                Assert.Equal(VnOk, NativeBoundary.vn_spotlight_kbd_process(
                    en, fb, op, escSession,
                    pHo, pOe, pOfb, pOes, pSd, pEd, pLst,
                    ev.vkCode, ev.flags, ev.time, msg, &act));
                return act;
            }
        }

        static void ConfigureKbd(ref byte cEn, ref byte cFb, ref byte cOp, ref int cEsc, bool en, bool fb, bool op)
        {
            byte nextEn = en ? (byte)1 : (byte)0;
            byte nextFb = fb ? (byte)1 : (byte)0;
            byte nextOp = op ? (byte)1 : (byte)0;
            if (cEn == nextEn && cFb == nextFb && cOp == nextOp) return;
            if (cOp != nextOp || cEn != nextEn) cEsc++;
            cEn = nextEn;
            cFb = nextFb;
            cOp = nextOp;
        }

        var altSpace = new Win32Interop.KBDLLHOOKSTRUCT { vkCode = Win32Interop.VK_SPACE, flags = Win32Interop.LLKHF_ALTDOWN, time = 1000 };
        var escape = new Win32Interop.KBDLLHOOKSTRUCT { vkCode = 0x1B, flags = 0, time = 1100 };

        // Disabled -> None (0)
        Assert.Equal(0, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, altSpace, Win32Interop.WM_SYSKEYDOWN));

        // Enabled + fallback -> Toggle (2) on first Alt+Space down, Suppress (1) on repeat <= 500ms, Suppress on keyup
        ConfigureKbd(ref kbdEnabled, ref kbdFallback, ref kbdOpen, ref kbdEscSession, en: true, fb: true, op: false);
        Assert.Equal(2, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, altSpace, Win32Interop.WM_SYSKEYDOWN));
        altSpace.time = 1200;
        Assert.Equal(1, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, altSpace, Win32Interop.WM_SYSKEYDOWN));
        altSpace.time = 1701;
        Assert.Equal(2, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, altSpace, Win32Interop.WM_SYSKEYDOWN));
        Assert.Equal(1, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, altSpace, Win32Interop.WM_SYSKEYUP));

        // Escape when open -> Escape (3) on down, Suppress (1) on repeat/up; re-configuring open=false resets escape session
        ConfigureKbd(ref kbdEnabled, ref kbdFallback, ref kbdOpen, ref kbdEscSession, en: true, fb: true, op: true);
        Assert.Equal(3, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, escape, Win32Interop.WM_KEYDOWN));
        Assert.Equal(1, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, escape, Win32Interop.WM_KEYDOWN));
        Assert.Equal(1, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, escape, Win32Interop.WM_KEYUP));

        ConfigureKbd(ref kbdEnabled, ref kbdFallback, ref kbdOpen, ref kbdEscSession, en: true, fb: true, op: false);
        Assert.Equal(0, StepKbd(kbdEnabled, kbdFallback, kbdOpen, kbdEscSession, ref hasObs, ref oe, ref ofb, ref oes, ref sd, ref ed, ref lst, escape, Win32Interop.WM_KEYDOWN));
    }

    // =========================================================================
    // 6. StartupGreeting, NotchShellState, ZOrderManager & FullscreenDetector
    // =========================================================================

    [Fact]
    public unsafe void StartupGreetingShellStateZOrderAndFullscreen_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("startup-greeting-shell-state.json");
        JsonElement root = doc.RootElement;

        // StartupGreeting
        byte greetingRes;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_greeting_uses_vietnamese(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_greeting_uses_english_handwriting(null, 0, null));
        foreach (JsonElement item in root.GetProperty("greetingLanguageCases").EnumerateArray())
        {
            string? lang = item.GetProperty("language").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("language").GetString();
            Assert.Equal(item.GetProperty("usesVietnamese").GetBoolean(), StartupGreeting.UsesVietnamese(lang));
            Assert.Equal(item.GetProperty("usesEnglishHandwriting").GetBoolean(), StartupGreeting.UsesEnglishHandwriting(lang));
        }

        string hugeLang = new string('x', 8192);
        Assert.False(StartupGreeting.UsesVietnamese(hugeLang));
        Assert.True(StartupGreeting.UsesEnglishHandwriting(hugeLang));
        fixed (char* pHuge = hugeLang)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_startup_greeting_uses_vietnamese(pHuge, hugeLang.Length, &greetingRes));
            Assert.Equal(0, greetingRes);
        }

        // NotchShellState
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_notchshell_is_effectively_visible(1, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_notchshell_compute_expanded_width(1, 0, 0, null));

        var shell = new NotchShellState();
        foreach (JsonElement item in root.GetProperty("notchShellVisibilityCases").EnumerateArray())
        {
            shell.IsNotchVisible = item.GetProperty("isNotchVisible").GetBoolean();
            shell.IsHiddenByFullscreen = item.GetProperty("isHiddenByFullscreen").GetBoolean();
            shell.IsHiddenByIdle = item.GetProperty("isHiddenByIdle").GetBoolean();
            Assert.Equal(item.GetProperty("expected").GetBoolean(), shell.IsEffectivelyNotchVisible);
        }

        foreach (JsonElement item in root.GetProperty("notchShellExpandedWidthCases").EnumerateArray())
        {
            double updated = shell.UpdateExpandedWidth(
                item.GetProperty("isNoWidgetMode").GetBoolean(),
                item.GetProperty("isLyricsActive").GetBoolean(),
                item.GetProperty("isMusicExpanded").GetBoolean());
            Assert.Equal(item.GetProperty("expectedWidth").GetDouble(), updated, 12);
            Assert.Equal(updated, shell.ExpandedWidth, 12);
        }

        // ZOrderManager policy exports
        byte throttle, processFg;
        long firstMs, remMs;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_zorder_manager_should_throttle_assert(0, 0, 0, 80, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_zorder_manager_compute_burst_delays(500, 1, null, &remMs));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_zorder_manager_should_process_foreground(3, 1, 2, null));

        foreach (JsonElement item in root.GetProperty("zOrderThrottleCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_zorder_manager_should_throttle_assert(
                item.GetProperty("force").GetBoolean() ? (byte)1 : (byte)0,
                item.GetProperty("nowTick").GetInt64(),
                item.GetProperty("lastTick").GetInt64(),
                item.GetProperty("throttleMs").GetInt64(),
                &throttle));
            Assert.Equal(item.GetProperty("expectedThrottle").GetBoolean(), throttle != 0);
        }

        foreach (JsonElement item in root.GetProperty("zOrderBurstCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_zorder_manager_compute_burst_delays(
                item.GetProperty("durationMs").GetInt64(),
                item.GetProperty("aggressive").GetBoolean() ? (byte)1 : (byte)0,
                &firstMs, &remMs));
            Assert.Equal(item.GetProperty("expectedFirstMs").GetInt64(), firstMs);
            Assert.Equal(item.GetProperty("expectedRemainingMs").GetInt64(), remMs);
        }

        foreach (JsonElement item in root.GetProperty("zOrderForegroundCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_zorder_manager_should_process_foreground(
                item.GetProperty("eventType").GetUInt32(),
                item.GetProperty("hwnd").GetInt64(),
                item.GetProperty("selfHwnd").GetInt64(),
                &processFg));
            Assert.Equal(item.GetProperty("expectedProcess").GetBoolean(), processFg != 0);
        }

        // FullscreenDetector invalid args, null/zero hwnds, and blocked classes
        byte blocked;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_fullscreen_detect_type(0, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_fullscreen_get_window_monitor(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_fullscreen_is_blocked_class(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_fullscreen_is_blocked_class_name(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_fullscreen_should_hide_for_hwnd(0, 0, 1, 1, null));

        Assert.Equal(FullscreenType.None, FullscreenDetector.DetectFullscreenType(IntPtr.Zero, IntPtr.Zero));
        Assert.Equal(IntPtr.Zero, FullscreenDetector.GetWindowMonitor(IntPtr.Zero));
        Assert.Equal(string.Empty, FullscreenDetector.TryGetProcessName(IntPtr.Zero));
        Assert.False(FullscreenDetector.IsBlockedClass(IntPtr.Zero));
        Assert.False(FullscreenDetector.ShouldHideForFullscreen(IntPtr.Zero, IntPtr.Zero, true, true));

        Assert.Equal(VnOk, NativeBoundary.vn_fullscreen_is_blocked_class_name(null, 0, &blocked));
        Assert.Equal(0, blocked);

        foreach (JsonElement item in root.GetProperty("fullscreenBlockedClassCases").EnumerateArray())
        {
            string className = item.GetProperty("className").GetString()!;
            Assert.Equal(item.GetProperty("expectedBlocked").GetBoolean(), FullscreenDetector.IsBlockedClassName(className));
        }

        // DesktopObscuration safe zero-HWND & invalid-arg checks
        byte obscured;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_desktop_edge_probe_notch_obscured(0, null));
        Assert.Equal(VnOk, NativeBoundary.vn_desktop_edge_probe_notch_obscured(0, &obscured));
        Assert.Equal(0, obscured);

        // Concurrent read-only native policy evaluation
        Parallel.For(0, 32, i =>
        {
            byte locBlocked;
            string cls = i % 2 == 0 ? "Progman" : "Chrome_WidgetWin_1";
            fixed (char* pCls = cls)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_fullscreen_is_blocked_class_name(pCls, cls.Length, &locBlocked));
                Assert.Equal(i % 2 == 0 ? (byte)1 : (byte)0, locBlocked);
            }
            double w;
            Assert.Equal(VnOk, NativeBoundary.vn_notchshell_compute_expanded_width(1, 0, (byte)(i % 2), &w));
            Assert.Equal(i % 2 == 0 ? 328.0 : 480.0, w, 12);
        });
    }

    // =========================================================================
    // 7. NotchTransitionCoordinator State Machine
    // =========================================================================

    [Fact]
    public void NotchTransitionCoordinator_LifecycleSpotlightCancelAndConcurrency_MatchBaseline()
    {
        using var coordinator = new NotchTransitionCoordinator();
        var snapshots = new List<NotchTransitionSnapshot>();
        var requests = new List<TransitionRequestEventArgs>();
        coordinator.StateChanged += (_, snap) => snapshots.Add(snap);
        coordinator.TransitionRequested += (_, req) => requests.Add(req);

        Assert.Equal(NotchView.Compact, coordinator.CurrentView);
        Assert.Equal(NotchView.Compact, coordinator.TargetView);
        Assert.Equal(NotchShapeState.Collapsed, coordinator.ShapeState);
        Assert.False(coordinator.IsExpanded);
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(DisplayOwnership.Notch, coordinator.Ownership);

        // Requesting already-stable view is ignored
        Assert.False(coordinator.RequestCollapse("AlreadyCompact"));

        // Predicate rejection
        coordinator.CanInitiateTransition = (_, _) => false;
        Assert.False(coordinator.RequestView(NotchView.Media, "Blocked"));
        coordinator.CanInitiateTransition = null;

        // Open Media in music mode
        Assert.True(coordinator.RequestView(NotchView.Media, "OpenMusic", isMusic: true));
        Assert.True(coordinator.IsExpanded);
        Assert.True(coordinator.IsTransitionActive);
        Assert.Equal(NotchShapeState.MusicExpanding, coordinator.ShapeState);
        long firstId = coordinator.ActiveTransitionId;

        // Duplicate in-flight request is ignored
        Assert.False(coordinator.RequestView(NotchView.Media, "DuplicateOpenMusic", isMusic: true));

        // Stale completion ignored
        coordinator.CompleteTransition(firstId + 99);
        Assert.True(coordinator.IsTransitionActive);

        // Valid completion
        coordinator.CompleteTransition(firstId);
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(NotchView.Media, coordinator.CurrentView);
        Assert.Equal(NotchShapeState.MusicExpanded, coordinator.ShapeState);

        // Switching from MusicExpanded -> non-music Media uses MusicCollapsing
        Assert.True(coordinator.RequestView(NotchView.Media, "ExitMusicMode", isMusic: false));
        Assert.Equal(NotchShapeState.MusicCollapsing, coordinator.ShapeState);
        long cancelId = coordinator.ActiveTransitionId;
        coordinator.CancelTransition(cancelId, "Aborted");
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(NotchShapeState.MusicExpanded, coordinator.ShapeState);
        Assert.Equal(NotchView.Media, coordinator.CurrentView);

        // Spotlight handoff settles active transition, defers CountdownCompletion, and restores on completion
        Assert.True(coordinator.RequestView(NotchView.Timer, "StartTimer"));
        long sessionId = coordinator.BeginSpotlightHandoff("OpenSpotlight");
        Assert.Equal(DisplayOwnership.Spotlight, coordinator.Ownership);
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(NotchView.Timer, coordinator.CurrentView);

        coordinator.NotifyCountdownCompleted();
        Assert.True(coordinator.Snapshot.HasPendingCountdownCompletion);
        Assert.False(coordinator.RequestView(NotchView.Secondary, "DeferredBySpotlight"));

        // Stale session ignored
        coordinator.CompleteSpotlightHandoff(sessionId + 1, restorePreviousView: true);
        Assert.Equal(DisplayOwnership.Spotlight, coordinator.Ownership);

        // Completing Spotlight handoff triggers deferred CountdownCompletion to Timer
        coordinator.CompleteSpotlightHandoff(sessionId, restorePreviousView: true);
        Assert.Equal(DisplayOwnership.Notch, coordinator.Ownership);
        Assert.Equal(NotchView.Timer, coordinator.TargetView);
        coordinator.CompleteTransition(coordinator.ActiveTransitionId);

        // Visibility & ForceState
        coordinator.SetEffectivelyVisible(false, "HiddenTest");
        coordinator.SetEffectivelyVisible(false, "NoOp");
        Assert.False(coordinator.Snapshot.IsEffectivelyVisible);
        coordinator.ForceState(NotchView.Compact, NotchShapeState.Collapsed, "Reset");
        Assert.Equal(NotchView.Compact, coordinator.CurrentView);

        // Repeated create/dispose & concurrent safety
        for (int cycle = 0; cycle < 10; cycle++)
        {
            using var transient = new NotchTransitionCoordinator();
            Assert.True(transient.RequestView(NotchView.Secondary, $"Cycle{cycle}"));
            transient.Dispose();
            Assert.False(transient.RequestView(NotchView.Media, "AfterDispose"));
        }

        using var concurrentCoord = new NotchTransitionCoordinator();
        Parallel.For(0, 32, i =>
        {
            var view = (NotchView)(i % 6);
            concurrentCoord.RequestView(view, $"Parallel{i}", isMusic: i % 2 == 0);
            concurrentCoord.CompleteTransition(concurrentCoord.ActiveTransitionId);
            _ = concurrentCoord.Snapshot;
        });
    }

    // =========================================================================
    // 8. Process Resolver, Process Priority, FileIcon Policy, Startup & SingleInstance
    // =========================================================================

    [Fact]
    public unsafe void ProcessResolverPriorityAndFileIconPolicy_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("path-process-priority-rules.json");
        JsonElement root = doc.RootElement;

        // ProcessPriorityPolicy
        byte isHigh;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_priority_is_high(null, 0, null));
        foreach (JsonElement item in root.GetProperty("processPriorityCases").EnumerateArray())
        {
            string? input = item.GetProperty("input").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("input").GetString();
            string expectedNorm = item.GetProperty("expectedNormalized").GetString()!;
            bool expectedHigh = item.GetProperty("expectedIsHigh").GetBoolean();

            Assert.Equal(expectedNorm, ProcessPriorityPolicy.Normalize(input));
            Assert.Equal(expectedHigh ? ProcessPriorityClass.High : ProcessPriorityClass.Normal,
                ProcessPriorityPolicy.Resolve(input));
        }

        string hugePriority = new string('H', 4096);
        fixed (char* pHugePrio = hugePriority)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_process_priority_is_high(pHugePrio, hugePriority.Length, &isHigh));
            Assert.Equal(0, isHigh);
        }

        // ProcessNameResolver on current process + invalid PIDs
        int nameLen, execLen;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_resolver_get_name_and_exec(0, null, 0, null, null, 0, &execLen));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_resolver_get_name_and_exec(0, null, 0, &nameLen, null, 0, null));
        Assert.Equal(("", ""), ProcessNameResolver.TryGetNameAndExecutable(0));
        Assert.Null(ProcessNameResolver.TryGetName(uint.MaxValue));

        uint currentPid = (uint)Environment.ProcessId;
        var (procName, procExec) = ProcessNameResolver.TryGetNameAndExecutable(currentPid);
        Assert.False(string.IsNullOrWhiteSpace(procName));
        Assert.False(string.IsNullOrWhiteSpace(procExec));
        Assert.True(Win32Interop.ProcessImagePathEquals(currentPid, procExec));
        Assert.False(Win32Interop.ProcessImagePathEquals(currentPid, procExec + ".missing"));

        Span<char> tinyBuf = stackalloc char[2];
        fixed (char* pTiny = tinyBuf)
        {
            Assert.Equal(VnErrBufferTooSmall, NativeBoundary.vn_process_resolver_get_name_and_exec(
                currentPid, pTiny, tinyBuf.Length, &nameLen, pTiny, tinyBuf.Length, &execLen));
            Assert.True(nameLen > 0 && execLen >= nameLen);
        }

        // FileIconProvider local path probe, extension classification, MSC XML, eviction
        byte canProbe;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_can_probe_local_path(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_can_probe_local_path(null, -1, &canProbe));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_can_probe_local_path(null, 3, &canProbe));
        string embeddedNullPath = "C:\\test\0file.txt";
        fixed (char* pNullPath = embeddedNullPath)
        {
            Assert.Equal(VnOk, NativeBoundary.vn_file_icon_can_probe_local_path(pNullPath, embeddedNullPath.Length, &canProbe));
            Assert.Equal(0, canProbe);
        }

        foreach (JsonElement item in root.GetProperty("fileIconLocalProbeCases").EnumerateArray())
        {
            string? path = item.GetProperty("path").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("path").GetString();
            Assert.Equal(item.GetProperty("expectedCanProbe").GetBoolean(), FileIconProvider.CanProbeLocalFilesystemPath(path));
        }

        VnFileIconExtensionFlags extFlags;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_provider_classify_extension(null, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_provider_classify_extension(null, -1, &extFlags));
        foreach (JsonElement item in root.GetProperty("fileIconExtCases").EnumerateArray())
        {
            string ext = item.GetProperty("ext").GetString()!;
            fixed (char* pExt = ext)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_file_icon_provider_classify_extension(pExt, ext.Length, &extFlags));
            }
            Assert.Equal(item.GetProperty("isImage").GetBoolean(), extFlags.IsImage != 0);
            Assert.Equal(item.GetProperty("isVideo").GetBoolean(), extFlags.IsVideo != 0);
            Assert.Equal(item.GetProperty("isSvg").GetBoolean(), extFlags.IsSvg != 0);
            Assert.Equal(item.GetProperty("isExeOrLnk").GetBoolean(), extFlags.IsExeOrLnk != 0);
            Assert.Equal(item.GetProperty("isMsc").GetBoolean(), extFlags.IsMsc != 0);
            Assert.Equal(item.GetProperty("isLnk").GetBoolean(), extFlags.IsLnk != 0);
        }

        int mscIdx, fileStart, fileLen;
        byte mscMatched;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_provider_parse_msc_icon_xml(null, 0, null, &fileStart, &fileLen, &mscMatched));
        foreach (JsonElement item in root.GetProperty("fileIconMscXmlCases").EnumerateArray())
        {
            string xml = item.GetProperty("xml").GetString()!;
            fixed (char* pXml = xml)
            {
                Assert.Equal(VnOk, NativeBoundary.vn_file_icon_provider_parse_msc_icon_xml(
                    pXml, xml.Length, &mscIdx, &fileStart, &fileLen, &mscMatched));
            }
            bool expectedMatched = item.GetProperty("matched").GetBoolean();
            Assert.Equal(expectedMatched, mscMatched != 0);
            if (expectedMatched)
            {
                Assert.Equal(item.GetProperty("index").GetInt32(), mscIdx);
                Assert.Equal(item.GetProperty("file").GetString(), xml.Substring(fileStart, fileLen));
            }
        }

        int removeCount;
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_icon_provider_compute_evict_count(0, 64, null));
        foreach (JsonElement item in root.GetProperty("fileIconEvictCases").EnumerateArray())
        {
            Assert.Equal(VnOk, NativeBoundary.vn_file_icon_provider_compute_evict_count(
                item.GetProperty("currentCount").GetInt32(),
                item.GetProperty("maxCacheSize").GetInt32(),
                &removeCount));
            Assert.Equal(item.GetProperty("expectedRemoveCount").GetInt32(), removeCount);
        }
    }

    [Fact]
    public async Task StartupManagerGuardsAndSingleInstanceGuard_SafeReadOnlyAndIsolated_MatchBaseline()
    {
        // StartupManager: read-only probe & invalid-arg guards (never mutates HKCU Run key)
        static unsafe void VerifyStartupManagerGuards()
        {
            byte enabled;
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_is_enabled(null));
            Assert.Equal(VnOk, NativeBoundary.vn_startup_is_enabled(&enabled));
            Assert.True(enabled == 0 || enabled == 1);

            int win32Err;
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(0, null, 0, null));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(2, null, 0, &win32Err));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(1, null, -1, &win32Err));
            Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(1, null, 4, &win32Err));
            string blankPath = "   ";
            fixed (char* pBlank = blankPath)
            {
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(1, pBlank, blankPath.Length, &win32Err));
            }
            string quotedPath = "\"C:\\App\\V-Notch.exe\"";
            fixed (char* pQuoted = quotedPath)
            {
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(1, pQuoted, quotedPath.Length, &win32Err));
            }
            string embeddedNullExe = "C:\\App\0.exe";
            fixed (char* pNullExe = embeddedNullExe)
            {
                Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_startup_set_enabled(1, pNullExe, embeddedNullExe.Length, &win32Err));
            }
        }

        VerifyStartupManagerGuards();

        WindowsStartupManager.EnsureChangeSucceeded(0, 0);
        Assert.Throws<System.ComponentModel.Win32Exception>(() => WindowsStartupManager.EnsureChangeSucceeded(VnErrFail, 5));
        Assert.Throws<InvalidOperationException>(() => WindowsStartupManager.EnsureChangeSucceeded(VnErrFail, 0));

        // SingleInstanceGuard: run owner on a dedicated thread and probe from a distinct OS thread
        // because Windows named Mutex ownership is reentrant per OS thread.
        string currentUserMutex = SingleInstanceGuard.GetCurrentUserMutexName();
        Assert.StartsWith(@"Local\VNotch_SingleInstance_S-1-", currentUserMutex, StringComparison.Ordinal);

        await Task.Factory.StartNew(() =>
        {
            string isolatedMutex = $@"Local\VNotch_M04_Test_{Guid.NewGuid():N}";
            for (int cycle = 0; cycle < 3; cycle++)
            {
                using var guard1 = new SingleInstanceGuard(isolatedMutex);
                Assert.Equal(isolatedMutex, guard1.MutexName);
                Assert.False(guard1.IsOwned);
                Assert.False(guard1.TryWaitForPreviousInstance(TimeSpan.Zero));
                Assert.True(guard1.TryAcquire());
                Assert.True(guard1.IsOwned);

                bool secondOwned = false;
                var secondThread = new Thread(() =>
                {
                    using var guard2 = new SingleInstanceGuard(isolatedMutex);
                    secondOwned = guard2.TryAcquire()
                        || guard2.TryWaitForPreviousInstance(TimeSpan.FromMilliseconds(20));
                })
                {
                    IsBackground = true
                };
                secondThread.Start();
                Assert.True(secondThread.Join(TimeSpan.FromSeconds(5)));
                Assert.False(secondOwned);

                guard1.Release();
                Assert.False(guard1.IsOwned);
                guard1.Dispose();
            }
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
    }

    // =========================================================================
    // 9. RegistryChangeMonitor & Native Watch Handles (Isolated HKCU Subkey)
    // =========================================================================

    [Fact]
    public unsafe void RegistryWatch_RepeatedCreateConsumeMutateClose_InIsolatedHkcuSubkey()
    {
        byte changed;
        long handle;
        using var signal = new AutoResetEvent(false);
        nint signalPtr = signal.SafeWaitHandle.DangerousGetHandle();

        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_registry_watch_create(0, null, 0, signalPtr, &handle));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_registry_watch_create(0, null, 3, signalPtr, &handle));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_registry_watch_consume(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_registry_watch_consume(999_999_999, &changed));
        Assert.Equal(VnOk, NativeBoundary.vn_registry_watch_close(0));

        string subkeyPath = $@"Software\VNotchTests\M04_{Guid.NewGuid():N}";
        using (RegistryKey created = Registry.CurrentUser.CreateSubKey(subkeyPath))
        {
            created.SetValue("Seed", 1);
        }

        try
        {
            nint hkcuHandle = Registry.CurrentUser.Handle.DangerousGetHandle();
            fixed (char* pPath = subkeyPath)
            {
                for (int cycle = 0; cycle < 8; cycle++)
                {
                    Assert.Equal(VnOk, NativeBoundary.vn_registry_watch_create(
                        hkcuHandle, pPath, subkeyPath.Length, signalPtr, &handle));
                    Assert.NotEqual(0, handle);

                    // Initial consume reports changed=true once, then false
                    Assert.Equal(VnOk, NativeBoundary.vn_registry_watch_consume(handle, &changed));
                    Assert.Equal(1, changed);
                    Assert.Equal(VnOk, NativeBoundary.vn_registry_watch_consume(handle, &changed));
                    Assert.Equal(0, changed);

                    Assert.Equal(VnOk, NativeBoundary.vn_registry_watch_close(handle));
                    Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_registry_watch_consume(handle, &changed));
                }
            }

            // Managed RegistryChangeMonitor end-to-end notification + retry backoff
            int callbackCount = 0;
            using var callbackEvent = new ManualResetEventSlim(false);
            long fakeTick = 1000;
            using var monitor = new RegistryChangeMonitor(
                Registry.CurrentUser,
                subkeyPath,
                () => fakeTick,
                () =>
                {
                    Interlocked.Increment(ref callbackCount);
                    callbackEvent.Set();
                });

            Assert.True(monitor.ConsumeChange());
            Assert.False(monitor.ConsumeChange());

            using (RegistryKey key = Registry.CurrentUser.OpenSubKey(subkeyPath, writable: true)!)
            {
                key.SetValue("Cycle", 42);
            }

            Assert.True(callbackEvent.Wait(TimeSpan.FromSeconds(5)));
            Assert.True(Volatile.Read(ref callbackCount) >= 1);
            Assert.True(monitor.ConsumeChange());
            Assert.False(monitor.ConsumeChange());

            monitor.Dispose();
            Assert.False(monitor.ConsumeChange());

            // Nonexistent key enters 30s retry backoff
            long missingTick = 10_000;
            using var missingMonitor = new RegistryChangeMonitor(
                Registry.CurrentUser,
                subkeyPath + "_Missing",
                () => missingTick);
            Assert.True(missingMonitor.ConsumeChange());
            missingTick = 20_000;
            Assert.False(missingMonitor.ConsumeChange());
        }
        finally
        {
            Registry.CurrentUser.DeleteSubKeyTree(subkeyPath, throwOnMissingSubKey: false);
            try
            {
                using RegistryKey? parent = Registry.CurrentUser.OpenSubKey(@"Software\VNotchTests", writable: true);
                if (parent != null && parent.SubKeyCount == 0 && parent.ValueCount == 0)
                {
                    Registry.CurrentUser.DeleteSubKey(@"Software\VNotchTests", throwOnMissingSubKey: false);
                }
            }
            catch
            {
                // Ignore if concurrent test key exists under Software\VNotchTests.
            }
        }
    }

    // =========================================================================
    // 10. Win32Interop, SystemInterop, GDI DIB, Timers & Controllers (Headless)
    // =========================================================================

    [Fact]
    public unsafe void Win32AndSystemInterop_InvalidArgsTempFilesDibAndTimers_WorkHeadlessly()
    {
        // Invalid args across Win32Interop & SystemInterop
        long hwndOut;
        int written, total, lastErr;
        uint hz, threadId;
        Win32Interop.RECT rect;
        Win32Interop.POINT pt;
        Win32Interop.FILETIME_METRICS ft1, ft2, ft3;
        Win32Interop.PROCESS_MEMORY_COUNTERS_EX mem;
        byte dummyByte = 0;

        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_foreground_window(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_window_rect(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_cursor_pos(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_system_metrics(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_display_frequency(null, -1, &hz));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_enum_top_level_windows(null, 4, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_enum_child_windows(0, null, 4, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_window_text(0, null, 4, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_class_name(0, null, 4, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_current_process(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_current_thread_id(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_system_times(null, &ft2, &ft3));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_current_thread_times(null, &ft2));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_process_times(0, null, &ft2));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_process_memory_info(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_create_high_resolution_timer(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_wait_for_any_of_two(0, 0, 0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_screen_dc(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_is_window_directly_above_desktop(0, null, &hwndOut));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_get_desktop_layer_insert_after(0, null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_keyboard_hook_install(0, 0, &written, &lastErr));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_keyboard_hook_uninstall(-1));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_keyboard_hook_uninstall(99));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_win_event_hook_install(3, 3, 0, 0, &written));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_win_event_hook_uninstall(-1));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_win_event_hook_uninstall(99));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_send_unicode_text(null, 0, &written, &total));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_snapshot(null, 4, &written, &total));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_image_path_equals(0, null, 0, &dummyByte));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_process_app_user_model_id_equals(0, null, 0, &dummyByte));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_file_create_delete_on_close(null, 0, &hwndOut, &lastErr));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_update_verify_authenticode(null, 0, &dummyByte));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_find_window(null, 0, &hwndOut));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_win32_send_message_timeout(0, 0, 0, 0, 0, 10, null, &lastErr));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_shell_get_file_info_icon(null, 0, 0, 0, null));

        // Safe live Win32 / process queries on self
        Assert.Equal(VnOk, NativeBoundary.vn_win32_get_current_thread_id(&threadId));
        Assert.True(threadId > 0);
        IntPtr selfProc = Win32Interop.GetCurrentProcess();
        Assert.NotEqual(IntPtr.Zero, selfProc);
        Assert.True(Win32Interop.GetProcessMemoryInfo(selfProc, out mem));
        Assert.True(mem.WorkingSetSize > 0);
        Assert.True(Win32Interop.GetSystemTimes(out ft1, out ft2, out ft3));
        Assert.True(Win32Interop.GetCurrentThreadTimes(out ft1, out ft2));
        Assert.True(Win32Interop.GetProcessTimes(selfProc, out _, out _, out ft1, out ft2));
        // GetCursorPos returns VN_OK on interactive desktops and VN_ERR_FAIL (-3) on locked/headless desktops.
        int cursorRc = NativeBoundary.vn_win32_get_cursor_pos(&pt);
        Assert.True(cursorRc == VnOk || cursorRc == VnErrFail);
        Assert.Equal(VnOk, NativeBoundary.vn_win32_get_foreground_window(&hwndOut));
        Assert.Equal(VnErrFail, NativeBoundary.vn_win32_get_window_rect(0, &rect));
        Assert.Throws<ArgumentException>(() => WindowAnimationPolicy.ApplyCaptureAffinity(IntPtr.Zero));
        Assert.False(Win32Interop.IsWindowDirectlyAboveDesktop(IntPtr.Zero, out _));
        Assert.NotEqual(IntPtr.Zero, Win32Interop.GetDesktopLayerInsertAfter(IntPtr.Zero));

        var snapBuf = new Win32Interop.VnProcessEntry[16];
        int snapWritten = Win32Interop.CaptureProcessSnapshot(snapBuf, out int snapTotal);
        Assert.True(snapTotal > 0);
        Assert.True(snapWritten > 0 && snapWritten <= snapBuf.Length);

        // Delete-on-close temp file + hard link inside isolated temp dir
        string deleteOnClosePath = Path.Combine(_tempRoot, "ephemeral.tmp");
        using (var handle = Win32Interop.CreateDeleteOnCloseFile(deleteOnClosePath))
        {
            Assert.NotNull(handle);
            Assert.True(File.Exists(deleteOnClosePath));
        }
        Assert.False(File.Exists(deleteOnClosePath));

        string existingFile = Path.Combine(_tempRoot, "source.txt");
        string hardLinkPath = Path.Combine(_tempRoot, "link.txt");
        File.WriteAllText(existingFile, "m04-hardlink");
        Assert.True(Win32Interop.CreateHardLink(hardLinkPath, existingFile));
        Assert.Equal("m04-hardlink", File.ReadAllText(hardLinkPath));

        // Authenticode on unsigned temp file returns false cleanly
        Assert.False(Win32Interop.HasValidAuthenticodeSignature(existingFile));

        // High-res waitable timer + WaitForAnyOfTwo
        using var timer = Win32Interop.CreateHighResolutionTimer();
        Assert.NotNull(timer);
        Assert.True(Win32Interop.SetWaitableTimerRelative(timer, 1.0));
        using var ev = new ManualResetEventSlim(false);
        int waitRes = Win32Interop.WaitForAnyOfTwo(
            timer.DangerousGetHandle(),
            ev.WaitHandle.SafeWaitHandle.DangerousGetHandle(),
            2000);
        Assert.Equal(0, waitRes);
        Assert.True(Win32Interop.CancelWaitableTimer(timer));

        // GDI DIB surface repeated create/destroy
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gdi_destroy_dib_surface(null));
        Assert.Equal(VnErrInvalidArg, NativeBoundary.vn_gdi_create_dib_surface(0, 0, 10, null));
        for (int i = 0; i < 5; i++)
        {
            Assert.True(Win32Interop.CreateDibSurface(IntPtr.Zero, 32, 24, out var surface));
            Assert.NotEqual(0, surface.MemoryDc);
            Assert.NotEqual(0, surface.Bitmap);
            Assert.NotEqual(0, surface.Bits);
            Win32Interop.DestroyDibSurface(ref surface);
            Assert.Equal(0, surface.MemoryDc);
            Assert.Equal(0, surface.Bitmap);
        }

        // LowLevelKeyboardHook disposed before install refuses installation cleanly
        var hook = new Win32Interop.LowLevelKeyboardHook((_, _) => false);
        hook.Dispose();
        Assert.False(hook.Install());
    }

    [Fact]
    public async Task StaControllers_IdleFullscreenOverlayHoverNotchManagerAndInvisibleMode_BehaveDeterministically()
    {
        // InvisibleModeController (pure async coordinator)
        var settings = new NotchSettings { InvisibleMode = false };
        int applyCount = 0;
        NotchSettings? savedClone = null;
        var invisibleShortCircuit = new InvisibleModeController(
            () => settings,
            () => applyCount++,
            s => { savedClone = s; return Task.CompletedTask; },
            () => Task.FromResult(true));
        await invisibleShortCircuit.ToggleAsync();
        Assert.False(settings.InvisibleMode);
        Assert.Equal(0, applyCount);

        var tcs = new TaskCompletionSource();
        var invisibleFallback = new InvisibleModeController(
            () => settings,
            () => applyCount++,
            async s => { savedClone = s; await tcs.Task; },
            () => Task.FromResult(false));
        Task firstToggle = invisibleFallback.ToggleAsync();
        Task reentrantToggle = invisibleFallback.ToggleAsync();
        Assert.True(settings.InvisibleMode);
        Assert.Equal(1, applyCount);
        Assert.NotNull(savedClone);
        Assert.True(savedClone!.InvisibleMode);
        tcs.SetResult();
        await Task.WhenAll(firstToggle, reentrantToggle);
        Assert.Equal(1, applyCount);

        // STA-bound controllers: IdleAutoHideController, FullscreenAutoHideController, OverlayWindowController
        SharedStaTestRunner.Run(() =>
        {
            var shellState = new NotchShellState { IsNotchVisible = true };
            var idleSettings = new NotchSettings { EnableIdleAutoHide = true, IdleAutoHideDelay = 500 };
            bool isIdle = true;
            bool frozen = false;
            int visibilityApplied = 0, hoverStopped = 0, revealed = 0;

            using var idle = new IdleAutoHideController(
                shellState,
                () => idleSettings,
                () => isIdle,
                () => visibilityApplied++,
                () => hoverStopped++,
                () => revealed++,
                () => frozen);

            idle.EvaluateIdleState(1000);
            Assert.False(shellState.IsHiddenByIdle);
            idle.EvaluateIdleState(1499);
            Assert.False(shellState.IsHiddenByIdle);
            idle.EvaluateIdleState(1500);
            Assert.True(shellState.IsHiddenByIdle);
            Assert.Equal(1, visibilityApplied);
            Assert.Equal(1, hoverStopped);

            // Wake reveals notch
            idle.Wake();
            Assert.False(shellState.IsHiddenByIdle);
            Assert.Equal(1, revealed);

            // Frozen suppresses idle hiding
            frozen = true;
            idle.EvaluateIdleState(5000);
            Assert.False(shellState.IsHiddenByIdle);

            // Disabling EnableIdleAutoHide restores visibility
            frozen = false;
            idle.EvaluateIdleState(6000);
            idle.EvaluateIdleState(7000);
            Assert.True(shellState.IsHiddenByIdle);
            idleSettings.EnableIdleAutoHide = false;
            idle.ApplySettings();
            Assert.False(shellState.IsHiddenByIdle);
            Assert.Equal(2, revealed);

            // FullscreenAutoHideController
            Assert.Throws<ArgumentNullException>(() => new FullscreenAutoHideController(null!, idleSettings));
            Assert.Throws<ArgumentNullException>(() => new FullscreenAutoHideController(() => IntPtr.Zero, null!));

            using var fs = new FullscreenAutoHideController(
                () => IntPtr.Zero,
                new NotchSettings { HideOnExclusiveFullscreen = false, HideOnWindowedFullscreen = false });
            Assert.False(fs.IsHiddenByFullscreen);
            Assert.False(fs.Evaluate(force: true));
            fs.Reset();
            Assert.False(fs.IsHiddenByFullscreen);

            // OverlayWindowController with unshown offscreen Window
            var window = new Window { ShowInTaskbar = false, ShowActivated = false, Opacity = 0 };
            try
            {
                var hwnd = new WindowInteropHelper(window).EnsureHandle();
                using var overlay = new OverlayWindowController(
                    window,
                    shellState,
                    () => false,
                    () => false,
                    () => { },
                    () => { },
                    () => { },
                    () => { });
                overlay.Initialize();
                Assert.Equal(hwnd, shellState.Hwnd);

                overlay.SetInitialSize(480, 32);
                Assert.Equal(480 + 96, window.Width, 6);
                Assert.Equal(32 + 80, window.Height, 6);

                if (System.Windows.Forms.Screen.AllScreens.Length > 0)
                {
                    overlay.TargetScreen = () => System.Windows.Forms.Screen.PrimaryScreen ?? System.Windows.Forms.Screen.AllScreens[0];
                    overlay.PositionOnScreen(480, 147, new NotchPosition(0.5, 0.0), new WpfSize(220, 32));
                    Assert.True(shellState.HasFixedBounds);
                    var notchRect = overlay.GetNotchScreenRect(220, 32, 16);
                    Assert.Equal(220, notchRect.Width, 6);
                    Assert.Equal(32, notchRect.Height, 6);
                    Assert.Equal(16, notchRect.CornerRadius, 6);

                    Assert.Throws<ArgumentOutOfRangeException>(() => overlay.ResizeHeight(0));
                    Assert.Throws<ArgumentOutOfRangeException>(() => overlay.ResizeHeight(double.NaN));

                    // Managed NotchManager with synthetic anchor
                    using var notchMgr = new NotchManager(new NotchSettings { Width = 220, Height = 32 });
                    int posUpdated = 0, safeChanged = 0;
                    notchMgr.PositionUpdated += (_, _) => posUpdated++;
                    notchMgr.SafeAreaChanged += (_, _) => safeChanged++;
                    notchMgr.GetAnchor = () => new DrawingPoint(500, 10);
                    notchMgr.UpdatePosition();
                    Assert.Equal(1, notchMgr.GeometryComputeCount);
                    Assert.Equal(1, posUpdated);
                    Assert.Equal(1, safeChanged);
                    Assert.Equal(10.0, notchMgr.SafeArea.Top, 6);
                }

                // HoverDetectionService with far-offscreen bounds for deterministic headless timing
                using var hover = new HoverDetectionService(hoverZoneMargin: 50);
                int enters = 0, leaves = 0;
                hover.HoverEnter += (_, _) => enters++;
                hover.HoverLeave += (_, _) => leaves++;
                hover.UpdateNotchBounds(100_000, 100_000, 200, 32);
                Assert.True(hover.IsPointOverNotch(new WpfPoint(100_100, 100_010)));
                Assert.True(hover.IsPointInHoverZone(new WpfPoint(99_960, 100_050)));
                Assert.True(hover.IsPointInTopEdgeRevealZone(new WpfPoint(99_950, 100_002)));
                Assert.False(hover.IsPointInTopEdgeRevealZone(new WpfPoint(99_950, 100_005)));

                hover.Start();
                long t0 = Stopwatch.GetTimestamp();
                hover.ProcessMousePosition(new WpfPoint(100_100, 100_010), t0);
                Assert.False(hover.IsHovering);
                hover.ProcessMousePosition(new WpfPoint(100_100, 100_010), t0 + Stopwatch.Frequency);
                Assert.True(hover.IsHovering);
                Assert.Equal(1, enters);
                hover.ProcessMousePosition(new WpfPoint(0, 0), t0 + 2 * Stopwatch.Frequency);
                Assert.True(hover.IsHovering);
                hover.ProcessMousePosition(new WpfPoint(0, 0), t0 + 3 * Stopwatch.Frequency);
                Assert.False(hover.IsHovering);
                Assert.Equal(1, leaves);
                hover.ResetHoverState();
                hover.Stop();
            }
            finally
            {
                window.Close();
            }
        });
    }

    [Fact]
    public unsafe void DualBackendRouter_M04RepresentativeExports_MatchCppAndRust()
    {
        using var router = new NativeBackendRouter();

        // 1. Compact pill arbitration
        var cppPill = (delegate* unmanaged[Stdcall]<int, int*, int*, int*, long*, byte*, int*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_compact_pill_try_acquire");
        var rustPill = (delegate* unmanaged[Stdcall]<int, int*, int*, int*, long*, byte*, int*, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_compact_pill_try_acquire");
        int sC = 1, tC = 10, nC = 11, pC = 0, tkC = 0;
        int sR = 1, tR = 10, nR = 11, pR = 0, tkR = 0;
        long revC = 5, revR = 5;
        byte wonC = 0, wonR = 0;
        NativeBackendRouter.CompareStatus("m04", "vn_compact_pill_try_acquire",
            cppPill(4, &sC, &tC, &nC, &revC, &wonC, &pC, &tkC),
            rustPill(4, &sR, &tR, &nR, &revR, &wonR, &pR, &tkR));
        Assert.Equal((sC, tC, nC, revC, wonC, pC, tkC), (sR, tR, nR, revR, wonR, pR, tkR));

        // 2. Nav tab hysteresis & neighbor offset
        var cppHyst = (delegate* unmanaged[Stdcall]<int, double, double, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_nav_tabs_calculate_target_slot_hysteresis");
        var rustHyst = (delegate* unmanaged[Stdcall]<int, double, double, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_nav_tabs_calculate_target_slot_hysteresis");
        int slotC = 0, slotR = 0;
        NativeBackendRouter.CompareStatus("m04", "vn_nav_tabs_calculate_target_slot_hysteresis",
            cppHyst(1, 79.2, 44.0, 6, &slotC),
            rustHyst(1, 79.2, 44.0, 6, &slotR));
        Assert.Equal(slotC, slotR);

        var cppNbr = (delegate* unmanaged[Stdcall]<int, int, int, double, double*, int>)
            router.GetExportPointer(router.CppModule, "vn_nav_tabs_calculate_neighbor_offset");
        var rustNbr = (delegate* unmanaged[Stdcall]<int, int, int, double, double*, int>)
            router.GetExportPointer(router.RustModule, "vn_nav_tabs_calculate_neighbor_offset");
        double offC = 0, offR = 0;
        NativeBackendRouter.CompareStatus("m04", "vn_nav_tabs_calculate_neighbor_offset",
            cppNbr(2, 0, 3, 44.0, &offC),
            rustNbr(2, 0, 3, 44.0, &offR));
        Assert.Equal(offC, offR, 12);

        // 3. Hotkey parsing & reserved lookup
        var cppHotkey = (delegate* unmanaged[Stdcall]<char*, int, uint*, int*, int*, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_hotkey_parse_modifiers");
        var rustHotkey = (delegate* unmanaged[Stdcall]<char*, int, uint*, int*, int*, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_hotkey_parse_modifiers");
        string hk = "Ctrl+Alt+V";
        uint modsC = 0, modsR = 0;
        int ksC = 0, klC = 0, ksR = 0, klR = 0;
        byte hvC = 0, hvR = 0;
        fixed (char* pHk = hk)
        {
            NativeBackendRouter.CompareStatus("m04", "vn_hotkey_parse_modifiers",
                cppHotkey(pHk, hk.Length, &modsC, &ksC, &klC, &hvC),
                rustHotkey(pHk, hk.Length, &modsR, &ksR, &klR, &hvR));
        }
        Assert.Equal((modsC, ksC, klC, hvC), (modsR, ksR, klR, hvR));

        var cppReserved = (delegate* unmanaged[Stdcall]<uint, uint, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_hotkey_is_os_reserved");
        var rustReserved = (delegate* unmanaged[Stdcall]<uint, uint, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_hotkey_is_os_reserved");
        byte resC = 0, resR = 0;
        NativeBackendRouter.CompareStatus("m04", "vn_hotkey_is_os_reserved",
            cppReserved(8, 0x56, &resC),
            rustReserved(8, 0x56, &resR));
        Assert.Equal(resC, resR);
        Assert.Equal(1, resR);

        // 4. Priority, greeting, shell state, eviction & blocked classes
        var cppPrio = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_process_priority_is_high");
        var rustPrio = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_process_priority_is_high");
        string prioText = "HIGH";
        byte hpC = 0, hpR = 0;
        fixed (char* pPrio = prioText)
        {
            NativeBackendRouter.CompareStatus("m04", "vn_process_priority_is_high",
                cppPrio(pPrio, prioText.Length, &hpC),
                rustPrio(pPrio, prioText.Length, &hpR));
        }
        Assert.Equal(hpC, hpR);
        Assert.Equal(1, hpR);

        var cppGreetVi = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_startup_greeting_uses_vietnamese");
        var rustGreetVi = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_startup_greeting_uses_vietnamese");
        string viLang = "  vI\t";
        byte gC = 0, gR = 0;
        fixed (char* pLang = viLang)
        {
            NativeBackendRouter.CompareStatus("m04", "vn_startup_greeting_uses_vietnamese",
                cppGreetVi(pLang, viLang.Length, &gC),
                rustGreetVi(pLang, viLang.Length, &gR));
        }
        Assert.Equal(gC, gR);
        Assert.Equal(1, gR);

        var cppEvict = (delegate* unmanaged[Stdcall]<int, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_file_icon_provider_compute_evict_count");
        var rustEvict = (delegate* unmanaged[Stdcall]<int, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_file_icon_provider_compute_evict_count");
        int evC = 0, evR = 0;
        NativeBackendRouter.CompareStatus("m04", "vn_file_icon_provider_compute_evict_count",
            cppEvict(64, 64, &evC),
            rustEvict(64, 64, &evR));
        Assert.Equal(evC, evR);

        var cppBlocked = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_fullscreen_is_blocked_class_name");
        var rustBlocked = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_fullscreen_is_blocked_class_name");
        string clsName = "Progman";
        byte blC = 0, blR = 0;
        fixed (char* pCls = clsName)
        {
            NativeBackendRouter.CompareStatus("m04", "vn_fullscreen_is_blocked_class_name",
                cppBlocked(pCls, clsName.Length, &blC),
                rustBlocked(pCls, clsName.Length, &blR));
        }
        Assert.Equal(blC, blR);
        Assert.Equal(1, blR);

        // 5. Verify all M04 ABI 2.2 exports exist on router.RustModule
        string[] abi22Exports =
        [
            "vn_shell_events_create",
            "vn_shell_events_poll",
            "vn_shell_events_destroy",
            "vn_input_hook_create_keyboard",
            "vn_input_hook_set_spotlight_config",
            "vn_input_hook_create_raw_mouse",
            "vn_input_hook_create_foreground",
            "vn_input_hook_destroy",
            "vn_registry_watch_create_utf8",
            "vn_registry_watch_consume",
            "vn_registry_watch_destroy",
            "vn_single_instance_acquire",
            "vn_single_instance_wait",
            "vn_single_instance_destroy",
            "vn_shell_coordinator_create",
            "vn_shell_coordinator_destroy",
            "vn_shell_coordinator_dispatch",
            "vn_shell_coordinator_snapshot",
            "vn_shell_compact_pill_command",
            "vn_shell_hover_configure",
            "vn_shell_step_hover",
            "vn_shell_step_idle_hide",
            "vn_shell_eval_fullscreen",
            "vn_shell_calc_centered_bounds_v2",
            "vn_shell_calc_scaled_pixels_v2",
            "vn_notch_position_from_anchor_v2",
            "vn_shell_compute_expanded_width_v2",
            "vn_shell_is_effectively_visible_v2",
            "vn_shell_zorder_should_throttle_topmost_v2",
            "vn_shell_zorder_compute_burst_delays_v2",
            "vn_shell_zorder_should_process_foreground_v2",
            "vn_win32_is_window_directly_above_desktop_v2",
            "vn_monitor_from_window_v2",
            "vn_shell_fullscreen_is_blocked_window",
            "vn_shell_fullscreen_is_blocked_class_utf8",
            "vn_file_icon_can_probe_local_path_v2",
            "vn_file_icon_compute_evict_count_v2",
            "vn_input_hook_set_raw_mouse_excluded_hwnd",
            "vn_shell_calc_screen_geometry_v2",
            "vn_shell_notch_compute_geometry_v2",
            "vn_notch_position_resolve",
            "vn_shell_calc_rounded_region_v2",
            "vn_shell_translation_clamp_placement_v2",
            "vn_shell_translation_compute_popup_limits_v2",
            "vn_shell_translation_compute_viewport_height_v2",
            "vn_shell_translation_compute_drag_position_v2",
            "vn_shell_nav_tabs_target_slot_hysteresis_v2",
            "vn_shell_nav_tabs_neighbor_offset_v2",
            "vn_shell_nav_tabs_parse_unique_tokens_v2",
            "vn_shell_gesture_evaluate_move_v2",
            "vn_shell_gesture_evaluate_end_v2",
            "vn_shell_appnotify_step_drag_v2",
            "vn_shell_appnotify_eval_release_v2",
            "vn_shell_step_volume_wheel_v2",
            "vn_shell_is_top_edge_reveal_v2",
            "vn_hotkey_parse_modifiers_utf8",
            "vn_hotkey_is_os_reserved",
            "vn_monitor_get_scale",
            "vn_monitor_get_device_id_utf8",
            "vn_shell_fullscreen_should_hide_v2",
            "vn_shell_fullscreen_detect_type_v2",
            "vn_desktop_edge_probe_notch_obscured",
            "vn_win32_get_desktop_layer_insert_after",
            "vn_win32_invalidate_desktop_host_cache",
            "vn_process_snapshot",
            "vn_process_resolver_get_name_and_exec_utf8",
            "vn_process_priority_is_high_utf8",
            "vn_startup_is_enabled",
            "vn_startup_set_enabled_utf8",
            "vn_startup_greeting_policy_utf8",
            "vn_file_icon_classify_extension_utf8",
            "vn_file_icon_parse_msc_icon_xml_utf8",
            "vn_shell_get_icon_or_thumbnail_utf8",
            "vn_win32_send_unicode_text_utf8"
        ];
        foreach (string export in abi22Exports)
        {
            Assert.NotEqual(0, router.GetExportPointer(router.RustModule, export));
        }
    }

    [Fact]
    public unsafe void M04SafeHandles_RepeatedCreateDestroy1000CyclesAndErrorPaths_DoNotLeak()
    {
        // Exact layout checks matching rust/crates/vnotch-ffi/src/exports/m04/pods.rs
        Assert.Equal(528, sizeof(Win32Interop.VnProcessEntry));
        Assert.Equal(32, sizeof(PlatformShellNative.VnTransitionSnapshotPod));
        Assert.Equal(32, sizeof(PlatformShellNative.VnTransitionPlanPod));
        Assert.Equal(16, sizeof(PlatformShellNative.VnShellIconHeader));
        Assert.Equal(20, sizeof(PlatformShellNative.VnRoundedWindowRegionV2));
        Assert.Equal(8, sizeof(PlatformShellNative.VnNavTabTokenSliceV2));
        Assert.Equal(64, sizeof(PlatformShellNative.VnNotchGeometryV2));
        Assert.Equal(40, sizeof(PlatformShellNative.VnAppNotifyDragStateV2));
        Assert.Equal(32, sizeof(PlatformShellNative.VnVolumeWheelStateV2));
        Assert.Equal(8, sizeof(PlatformShellNative.VnFileIconExtensionFlagsV2));
        Assert.Equal(32, sizeof(PlatformShellNative.VnRegistryWatchCreateRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnSingleInstanceAcquireReq));
        Assert.Equal(24, sizeof(PlatformShellNative.VnShellDispatchRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnCompactPillRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnCompactPillOut));
        Assert.Equal(24, sizeof(PlatformShellNative.VnHoverStepRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnHoverStepOut));
        Assert.Equal(24, sizeof(PlatformShellNative.VnIdleHideStepRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnIdleHideStepOut));
        Assert.Equal(32, sizeof(PlatformShellNative.VnFullscreenEvalRequest));
        Assert.Equal(4, sizeof(PlatformShellNative.VnFullscreenEvalOut));
        Assert.Equal(48, sizeof(PlatformShellNative.VnScreenPosRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnScreenPosOut));
        Assert.Equal(48, sizeof(PlatformShellNative.VnNotchGeometryRequest));
        Assert.Equal(40, sizeof(PlatformShellNative.VnNotchPositionRequest));
        Assert.Equal(40, sizeof(PlatformShellNative.VnRoundedRegionRequest));
        Assert.Equal(72, sizeof(PlatformShellNative.VnTranslationClampRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnViewportHeightRequest));
        Assert.Equal(48, sizeof(PlatformShellNative.VnDragPositionRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnNavSlotHysteresisRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnNavNeighborOffsetRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnNavTokenSliceBuffer));
        Assert.Equal(40, sizeof(PlatformShellNative.VnGestureMoveRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnGestureMoveOut));
        Assert.Equal(40, sizeof(PlatformShellNative.VnGestureEndRequest));
        Assert.Equal(40, sizeof(PlatformShellNative.VnDragStepRequest));
        Assert.Equal(32, sizeof(PlatformShellNative.VnDragStepOut));
        Assert.Equal(48, sizeof(PlatformShellNative.VnDragReleaseRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnDragReleaseOut));
        Assert.Equal(16, sizeof(PlatformShellNative.VnVolumeWheelStepRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnVolumeWheelStepOut));
        Assert.Equal(56, sizeof(PlatformShellNative.VnTopEdgeZoneRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnHotkeyParseOut));
        Assert.Equal(32, sizeof(PlatformShellNative.VnProcessInfoOut));
        Assert.Equal(16, sizeof(PlatformShellNative.VnMscIconParseOut));
        Assert.Equal(24, sizeof(PlatformShellNative.VnShellIconRequest));
        Assert.Equal(32, sizeof(PlatformShellNative.VnCenteredBoundsRequest));
        Assert.Equal(32, Marshal.SizeOf<PlatformShellNative.VnCenteredBoundsRequest>());
        Assert.Equal(12, sizeof(PlatformShellNative.VnCenteredBoundsOut));
        Assert.Equal(12, Marshal.SizeOf<PlatformShellNative.VnCenteredBoundsOut>());
        Assert.Equal(32, sizeof(PlatformShellNative.VnZOrderThrottleRequest));
        Assert.Equal(32, Marshal.SizeOf<PlatformShellNative.VnZOrderThrottleRequest>());
        Assert.Equal(40, sizeof(PlatformShellNative.VnHoverConfigureRequest));
        Assert.Equal(40, Marshal.SizeOf<PlatformShellNative.VnHoverConfigureRequest>());

        string mutexName = $"Local\\vnotch-m04-leak-{Guid.NewGuid():N}";
        for (int i = 0; i < 1000; i++)
        {
            using var events = ShellEventsSafeHandle.Create(IntPtr.Zero);
            Assert.False(events.IsInvalid);
            Assert.Empty(events.PollEvents());

            using var coord = ShellCoordinatorSafeHandle.Create((long)events.DangerousGetHandle());
            Assert.False(coord.IsInvalid);
            var pill = coord.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                Op = 0,
                SlotOrToken = 2
            });
            Assert.Equal((byte)1, pill.Ok);
            _ = coord.GetSnapshot();
            coord.ConfigureHover(new PlatformShellNative.VnHoverConfigureRequest
            {
                NotchLeft = 100,
                NotchTop = 0,
                NotchWidth = 220,
                NotchHeight = 32,
                HoverZoneMargin = 50,
                Flags = 5u
            });
            _ = coord.StepHover(new PlatformShellNative.VnHoverStepRequest { Px = 10, Py = 10, NowMs = i });
            _ = coord.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest { DelayMs = 1000, NowMs = i, Flags = 5 });
            _ = coord.EvaluateFullscreen(new PlatformShellNative.VnFullscreenEvalRequest { NowMs = i, Flags = 1 });

            var (mutex, isOwner) = SingleInstanceSafeHandle.Acquire(mutexName, 0);
            using (mutex)
            {
                Assert.False(mutex.IsInvalid);
                Assert.True(isOwner);
                Assert.True(mutex.Wait(0));
            }

            using var reg = RegistryWatchSafeHandle.Create(0, "Environment", (long)events.DangerousGetHandle(), (ulong)i);
            Assert.False(reg.IsInvalid);
            Assert.True(reg.ConsumeChanged());
            Assert.False(reg.ConsumeChanged());
        }

        // Raw destroy error-path checks
        Assert.Equal(VnOk, ShellEventsSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, ShellEventsSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, ShellCoordinatorSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, ShellCoordinatorSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, InputHookSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, InputHookSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, RegistryWatchSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, RegistryWatchSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, SingleInstanceSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, SingleInstanceSafeHandle.DestroyRaw(-1));

        // ObjectDisposedException checks after explicit disposal
        using (var events = ShellEventsSafeHandle.Create(IntPtr.Zero))
        {
            events.Dispose();
            Assert.Throws<ObjectDisposedException>(() => events.PollEvents());
        }

        using (var coord = ShellCoordinatorSafeHandle.Create())
        {
            coord.Dispose();
            Assert.Throws<ObjectDisposedException>(() => coord.GetSnapshot());
            Assert.Throws<ObjectDisposedException>(() => coord.ExecuteCompactPillCommand(default));
            Assert.Throws<ObjectDisposedException>(() => coord.ConfigureHover(default));
            Assert.Throws<ObjectDisposedException>(() => coord.StepHover(default));
            Assert.Throws<ObjectDisposedException>(() => coord.StepIdleHide(default));
            Assert.Throws<ObjectDisposedException>(() => coord.EvaluateFullscreen(default));
        }

        using (var reg = RegistryWatchSafeHandle.Create(0, "Environment"))
        {
            reg.Dispose();
            Assert.Throws<ObjectDisposedException>(() => reg.ConsumeChanged());
        }

        var (singleHandle, _) = SingleInstanceSafeHandle.Acquire(mutexName, 0);
        using (singleHandle)
        {
            singleHandle.Dispose();
            Assert.Throws<ObjectDisposedException>(() => singleHandle.Wait(0));
        }

        // ABI 2.2 null/invalid-arg error paths
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_screen_geometry_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_notch_compute_geometry_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_notch_position_resolve(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_rounded_region_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_clamp_placement_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_popup_limits_v2(100, 0, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_viewport_height_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_drag_position_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_nav_tabs_target_slot_hysteresis_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_nav_tabs_neighbor_offset_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_nav_tabs_parse_unique_tokens_v2(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_gesture_evaluate_move_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_gesture_evaluate_end_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_appnotify_step_drag_v2(null, null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_appnotify_eval_release_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_step_volume_wheel_v2(null, null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_is_top_edge_reveal_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_hotkey_parse_modifiers_utf8(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_monitor_get_device_id_utf8(null, 1, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_win32_get_desktop_layer_insert_after(0, out long desktopAnchor));
        Assert.NotEqual(0, desktopAnchor);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_process_resolver_get_name_and_exec_utf8(0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_process_priority_is_high_utf8(null, 1, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_startup_set_enabled_utf8(2, null, 0, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_startup_greeting_policy_utf8(null, 1, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_file_icon_classify_extension_utf8(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_file_icon_parse_msc_icon_xml_utf8(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_get_icon_or_thumbnail_utf8(null, null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_win32_send_unicode_text_utf8(null, 0, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_centered_bounds_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_scaled_pixels_v2(double.NaN, 1.0, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_calc_scaled_pixels_v2(100.0, 1.5, out int scaledPx));
        Assert.Equal(150, scaledPx);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_notch_position_from_anchor_v2(double.NaN, 0, 1920, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_notch_position_from_anchor_v2(960.0, 0, 1920, out double anchorRatio));
        Assert.Equal(0.5, anchorRatio, 6);
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_compute_expanded_width_v2(1u, out double expandedWidth));
        Assert.Equal(328.0, expandedWidth);
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_is_effectively_visible_v2(1u, out byte visibleOk));
        Assert.Equal(1, visibleOk);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_zorder_should_throttle_topmost_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_zorder_compute_burst_delays_v2(-1, 0, out _, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_zorder_should_process_foreground_v2(0, 0, 0, out byte shouldProcess));
        Assert.Equal(0, shouldProcess);
        Assert.Equal(VnOk, PlatformShellNative.vn_win32_is_window_directly_above_desktop_v2(0, out byte aboveDesktop, out _));
        Assert.Equal(0, aboveDesktop);
        Assert.Equal(VnOk, PlatformShellNative.vn_monitor_from_window_v2(0, out nint monZero));
        Assert.Equal(0, monZero);
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_fullscreen_is_blocked_window(0, out byte blockedZero));
        Assert.Equal(0, blockedZero);
        byte emptyClassByte = 0;
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_fullscreen_is_blocked_class_utf8(null, 1, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_fullscreen_is_blocked_class_utf8(&emptyClassByte, 0, out byte blockedEmpty));
        Assert.Equal(0, blockedEmpty);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_file_icon_can_probe_local_path_v2(null, 1, out _));
        byte emptyPathByte = 0;
        Assert.Equal(VnOk, PlatformShellNative.vn_file_icon_can_probe_local_path_v2(&emptyPathByte, 0, out byte probeEmpty));
        Assert.Equal(0, probeEmpty);
        Assert.Equal(VnOk, PlatformShellNative.vn_file_icon_compute_evict_count_v2(63, 64, out int evictZero));
        Assert.Equal(0, evictZero);
        Assert.Equal(VnErrInvalidArg, InputHookSafeHandle.SetRawMouseExcludedHwndRaw(0, 0));
        Assert.Equal(VnErrInvalidArg, ShellCoordinatorSafeHandle.ConfigureHoverRaw(0, default));
    }

    [Fact]
    public void NavTabOrdering_ParseUniqueNavTabTokens_MoreThan64UniqueTokens_UsesArrayPoolRetry()
    {
        var expected = Enumerable.Range(0, 75).Select(i => $"tab{i:D2}").ToArray();
        string raw = string.Join(",", expected);
        IReadOnlyList<string> parsed = PlatformShellNative.ParseUniqueNavTabTokens(raw);
        Assert.Equal(expected, parsed);
    }
}
