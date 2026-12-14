using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// Stateless C ABI 2.2 POD structs and UTF-8 / POD wrappers backed by <c>vnotch_rust.dll</c> for M04.
/// </summary>
internal static unsafe partial class PlatformShellNative
{
    private const int Utf8StackThreshold = 512;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTransitionSnapshotPod
    {
        internal long ActiveTransitionId;
        internal int CurrentView;
        internal int TargetView;
        internal int ShapeState;
        internal int Ownership;
        internal int RestoreViewOnSpotlight;
        internal byte IsTransitionActive;
        internal byte HasPendingCountdown;
        internal byte IsEffectivelyVisible;
        internal byte Won;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTransitionPlanPod
    {
        internal long TransitionId;
        internal int FromView;
        internal int FromShape;
        internal int TargetView;
        internal int TargetShape;
        internal byte ShouldDispatch;
        internal byte IsDeferredCountdown;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnShellIconHeader
    {
        internal uint Width;
        internal uint Height;
        internal uint Stride;
        internal uint Format;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnRoundedWindowRegionV2
    {
        internal int Left;
        internal int Top;
        internal int Right;
        internal int Bottom;
        internal int CornerDiameter;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNavTabTokenSliceV2
    {
        internal int Offset;
        internal int Length;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNotchGeometryV2
    {
        internal double NotchLeft;
        internal double NotchTop;
        internal double NotchWidth;
        internal double NotchHeight;
        internal double SafeLeft;
        internal double SafeTop;
        internal double SafeWidth;
        internal double SafeHeight;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAppNotifyDragStateV2
    {
        internal double LastX;
        internal double LastY;
        internal long LastTimestamp;
        internal double Velocity;
        internal byte IsDragging;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVolumeWheelStateV2
    {
        internal double Accumulator;
        internal long LastWheelUtcTicks;
        internal long SuppressUntilUtcTicks;
        internal byte IsWheelActive;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnFileIconExtensionFlagsV2
    {
        internal byte IsImage;
        internal byte IsVideo;
        internal byte IsSvg;
        internal byte IsExeOrLnk;
        internal byte IsMsc;
        internal byte IsLnk;
        internal byte Reserved0;
        internal byte Reserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnRegistryWatchCreateRequest
    {
        internal nint SubkeyUtf8;
        internal long Session;
        internal ulong WatchTag;
        internal uint HiveId;
        internal uint SubkeyLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSingleInstanceAcquireReq
    {
        internal nint MutexNameUtf8;
        internal uint NameLen;
        internal uint WaitForRestartMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnShellDispatchRequest
    {
        internal long IdArg;
        internal uint Op;
        internal uint Flags;
        internal int View;
        internal int Shape;
    }

    internal const uint CompactPillOpTryAcquire = 0;
    internal const uint CompactPillOpRelease = 1;
    internal const uint CompactPillOpForceClear = 2;
    internal const uint CompactPillOpCanRestoreMedia = 3;
    internal const uint CompactPillOpCanAcquire = 4;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCompactPillRequest
    {
        internal long ExpectedRev;
        internal uint Op;
        internal int SlotOrToken;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCompactPillOut
    {
        internal long Rev;
        internal int Preempted;
        internal int Token;
        internal byte Ok;
        internal byte _pad0;
        internal byte _pad1;
        internal byte _pad2;
        internal int ActiveSlot;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnHoverStepRequest
    {
        internal double Px;
        internal double Py;
        internal long NowMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnHoverStepOut
    {
        internal int NextDelayMs;
        internal byte Hovering;
        internal byte EnterEdge;
        internal byte LeaveEdge;
        internal byte Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnIdleHideStepRequest
    {
        internal long DelayMs;
        internal long NowMs;
        internal uint Flags;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnIdleHideStepOut
    {
        internal int NextPollMs;
        internal byte Hidden;
        internal byte Changed;
        internal byte Reserved0;
        internal byte Reserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnFullscreenEvalRequest
    {
        internal nint FgHwnd;
        internal nint NotchHwnd;
        internal long NowMs;
        internal uint Flags;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnFullscreenEvalOut
    {
        internal byte Hidden;
        internal byte Changed;
        internal byte RecheckNeeded;
        internal byte Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnScreenPosRequest
    {
        internal double OriginX;
        internal double OriginY;
        internal double LocalX;
        internal double LocalY;
        internal double DpiScaleX;
        internal double DpiScaleY;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnScreenPosOut
    {
        internal double X;
        internal double Y;
        internal byte Finite;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNotchGeometryRequest
    {
        internal double SettingsWidth;
        internal double SettingsHeight;
        internal double Scale;
        internal double Margin;
        internal int ScreenLeft;
        internal int ScreenTop;
        internal int ScreenWidth;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNotchPositionRequest
    {
        internal double XFrac;
        internal double YFrac;
        internal int ScrX;
        internal int ScrY;
        internal int ScrW;
        internal int ScrH;
        internal int NotchW;
        internal int NotchH;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnRoundedRegionRequest
    {
        internal double WidthDip;
        internal double HeightDip;
        internal double MarginDip;
        internal double CornerRadiusDip;
        internal double DpiScale;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTranslationClampRequest
    {
        internal double SelLeft;
        internal double SelTop;
        internal double SelBottom;
        internal double WorkLeft;
        internal double WorkTop;
        internal double WorkRight;
        internal double WorkBottom;
        internal double Width;
        internal double Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnViewportHeightRequest
    {
        internal double PanelMaxHeight;
        internal double ChromeHeight;
        internal double CurrentMaxHeight;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDragPositionRequest
    {
        internal double OriginX;
        internal double OriginY;
        internal double StartX;
        internal double StartY;
        internal double ScreenX;
        internal double ScreenY;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNavSlotHysteresisRequest
    {
        internal double VisualPos;
        internal double Pitch;
        internal int CurrentTarget;
        internal int TotalSlots;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNavNeighborOffsetRequest
    {
        internal double Pitch;
        internal int Index;
        internal int InitialSlot;
        internal int TargetSlot;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNavTokenSliceBuffer
    {
        internal nint Slices;
        internal uint Cap;
        internal uint Written;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGestureMoveRequest
    {
        internal double StartX;
        internal double StartY;
        internal double CurrentX;
        internal double CurrentY;
        internal double ElapsedMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGestureMoveOut
    {
        internal double Dx;
        internal double Dy;
        internal int GestureKind;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnGestureEndRequest
    {
        internal double StartX;
        internal double StartY;
        internal double EndX;
        internal double EndY;
        internal double ElapsedTapMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDragStepRequest
    {
        internal double PointX;
        internal double PointY;
        internal double OriginX;
        internal double OriginY;
        internal long Timestamp;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDragStepOut
    {
        internal double Tx;
        internal double Ty;
        internal double Opacity;
        internal byte Moved;
        internal byte Started;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDragReleaseRequest
    {
        internal double PointX;
        internal double OriginX;
        internal double Velocity;
        internal long LastTs;
        internal long Ts;
        internal byte IsDragging;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDragReleaseOut
    {
        internal int Dir;
        internal byte Dismiss;
        internal byte IsClick;
        internal byte Reserved0;
        internal byte Reserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVolumeWheelStepRequest
    {
        internal long NowUtcTicks;
        internal int RawDelta;
        internal byte IndicatorActive;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVolumeWheelStepOut
    {
        internal int VolumeDelta;
        internal byte Accepted;
        internal byte Suppressed;
        internal byte Reserved0;
        internal byte Reserved1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTopEdgeZoneRequest
    {
        internal double NotchLeft;
        internal double NotchTop;
        internal double NotchWidth;
        internal double NotchHeight;
        internal double Px;
        internal double Py;
        internal int HoverZoneMargin;
        internal int Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnHotkeyParseOut
    {
        internal uint Mods;
        internal uint KeyStart;
        internal uint KeyLen;
        internal byte Valid;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnProcessInfoOut
    {
        internal VnOwnedBytes NameUtf8;
        internal VnOwnedBytes ExecUtf8;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMscIconParseOut
    {
        internal int Index;
        internal uint FileStart;
        internal uint FileLen;
        internal byte Matched;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnShellIconRequest
    {
        internal nint PathUtf8;
        internal uint PathLen;
        internal uint Kind;
        internal int SizeOrIndex;
        internal uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCenteredBoundsRequest
    {
        internal double WidthDip;
        internal double HeightDip;
        internal double DpiScale;
        internal int ScreenLeft;
        internal int ScreenWidth;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCenteredBoundsOut
    {
        internal int X;
        internal int Width;
        internal int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnZOrderThrottleRequest
    {
        internal long NowTick;
        internal long LastTick;
        internal long ThrottleMs;
        internal byte Force;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnHoverConfigureRequest
    {
        internal double NotchLeft;
        internal double NotchTop;
        internal double NotchWidth;
        internal double NotchHeight;
        internal int HoverZoneMargin;
        internal uint Flags;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_calc_centered_bounds_v2(
        VnCenteredBoundsRequest* req,
        VnCenteredBoundsOut* outBounds);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_calc_scaled_pixels_v2(
        double dip,
        double scale,
        out int outPx);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_notch_position_from_anchor_v2(
        double anchorX,
        int screenLeft,
        int screenWidth,
        out double outRatio);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_compute_expanded_width_v2(
        uint flags,
        out double outWidth);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_is_effectively_visible_v2(
        uint flags,
        out byte outVisible);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_zorder_should_throttle_topmost_v2(
        VnZOrderThrottleRequest* req,
        out byte outThrottle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_zorder_compute_burst_delays_v2(
        long durationMs,
        byte aggressive,
        out long outFirstDelayMs,
        out long outRemainingMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_zorder_should_process_foreground_v2(
        uint eventType,
        long hwnd,
        long selfHwnd,
        out byte outProcess);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_win32_is_window_directly_above_desktop_v2(
        long window,
        out byte outAbove,
        out long outAnchor);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_monitor_from_window_v2(
        nint hwnd,
        out nint outMonitor);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_fullscreen_is_blocked_window(
        nint hwnd,
        out byte outBlocked);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_fullscreen_is_blocked_class_utf8(
        byte* nameUtf8,
        uint nameLen,
        out byte outBlocked);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_file_icon_can_probe_local_path_v2(
        byte* pathUtf8,
        uint pathLen,
        out byte outCanProbe);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_file_icon_compute_evict_count_v2(
        int currentCount,
        int maxCacheSize,
        out int outRemoveCount);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_calc_screen_geometry_v2(
        VnScreenPosRequest* req,
        VnScreenPosOut* outPos);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_notch_compute_geometry_v2(
        VnNotchGeometryRequest* req,
        VnNotchGeometryV2* outGeom);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_notch_position_resolve(
        VnNotchPositionRequest* req,
        out int outX,
        out int outY);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_calc_rounded_region_v2(
        VnRoundedRegionRequest* req,
        VnRoundedWindowRegionV2* outRegion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_translation_clamp_placement_v2(
        VnTranslationClampRequest* req,
        out double outX,
        out double outY);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_translation_compute_popup_limits_v2(
        double workHeight,
        double dpiScaleY,
        out double outMaxHeight,
        out double outPanelMaxHeight);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_translation_compute_viewport_height_v2(
        VnViewportHeightRequest* req,
        out double outHeight,
        out byte outChanged);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_translation_compute_drag_position_v2(
        VnDragPositionRequest* req,
        out int outX,
        out int outY);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_nav_tabs_target_slot_hysteresis_v2(
        VnNavSlotHysteresisRequest* req,
        out int outSlot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_nav_tabs_neighbor_offset_v2(
        VnNavNeighborOffsetRequest* req,
        out double outOffset);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_nav_tabs_parse_unique_tokens_v2(
        byte* rawUtf8,
        uint rawLen,
        VnNavTokenSliceBuffer* ioBuf);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_gesture_evaluate_move_v2(
        VnGestureMoveRequest* req,
        VnGestureMoveOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_gesture_evaluate_end_v2(
        VnGestureEndRequest* req,
        out byte outIsTap,
        out byte outIsDoubleTap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_appnotify_step_drag_v2(
        VnAppNotifyDragStateV2* ioState,
        VnDragStepRequest* req,
        VnDragStepOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_appnotify_eval_release_v2(
        VnDragReleaseRequest* req,
        VnDragReleaseOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_step_volume_wheel_v2(
        VnVolumeWheelStateV2* ioState,
        VnVolumeWheelStepRequest* req,
        VnVolumeWheelStepOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_is_top_edge_reveal_v2(
        VnTopEdgeZoneRequest* req,
        out byte outInZone);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_hotkey_parse_modifiers_utf8(
        byte* textUtf8,
        uint textLen,
        VnHotkeyParseOut* outParsed);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_hotkey_is_os_reserved(
        uint modifiers,
        uint vk,
        out byte outReserved);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_monitor_get_scale(
        int centerX,
        int centerY,
        out double outScale);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_monitor_get_device_id_utf8(
        byte* devNameUtf8,
        uint devLen,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_fullscreen_should_hide_v2(
        nint hwnd,
        nint notchHwnd,
        uint hideFlags,
        out byte outHide);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_fullscreen_detect_type_v2(
        nint hwnd,
        nint notchHwnd,
        nint notchMonitor,
        out int outType);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_desktop_edge_probe_notch_obscured(
        nint selfHwnd,
        out byte outObscured);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_desktop_edge_probe_notch_rect_obscured(
        nint selfHwnd,
        in Win32Interop.RECT notchRect,
        out byte outObscured);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_win32_get_desktop_layer_insert_after(
        long window,
        out long outInsertAfter);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_win32_invalidate_desktop_host_cache();

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_process_snapshot(
        Win32Interop.VnProcessEntry* buffer,
        int capacity,
        out int outWritten,
        out int outTotal);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_process_resolver_get_name_and_exec_utf8(
        uint pid,
        VnProcessInfoOut* outInfo);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_process_priority_is_high_utf8(
        byte* priorityUtf8,
        uint len,
        out byte outIsHigh);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_startup_is_enabled(out byte outEnabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_startup_set_enabled_utf8(
        byte enable,
        byte* exePathUtf8,
        uint pathLen,
        out int outWin32Err);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_startup_greeting_policy_utf8(
        byte* langUtf8,
        uint langLen,
        out byte outUsesVi,
        out byte outUsesEnHandwriting);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_file_icon_classify_extension_utf8(
        byte* extUtf8,
        uint extLen,
        VnFileIconExtensionFlagsV2* outFlags);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_file_icon_parse_msc_icon_xml_utf8(
        byte* xmlUtf8,
        uint xmlLen,
        VnMscIconParseOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_shell_get_icon_or_thumbnail_utf8(
        VnShellIconRequest* req,
        VnShellIconHeader* outHeader,
        VnOwnedBytes* outBgra8);

    internal static string? GetMonitorDeviceId(string deviceName)
    {
        if (string.IsNullOrEmpty(deviceName))
        {
            return null;
        }

        VnOwnedBytes owned = default;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(deviceName, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pDev = utf8)
            {
                byte dummy = 0;
                int rc = vn_monitor_get_device_id_utf8(
                    utf8.IsEmpty ? &dummy : pDev,
                    (uint)utf8.Length,
                    out owned);
                if (rc != (int)NativeStatus.Ok || owned.Len == 0)
                {
                    return null;
                }

                return Encoding.UTF8.GetString(owned.AsSpan());
            }
        }
        finally
        {
            owned.Free();
            ReturnBuffer(rented);
        }
    }

    internal static (string Name, string ExecPath)? ResolveProcessNameAndExec(uint pid)
    {
        VnProcessInfoOut info = default;
        try
        {
            if (vn_process_resolver_get_name_and_exec_utf8(pid, &info) != (int)NativeStatus.Ok)
            {
                return null;
            }

            string name = info.NameUtf8.Len > 0 ? Encoding.UTF8.GetString(info.NameUtf8.AsSpan()) : string.Empty;
            string exec = info.ExecUtf8.Len > 0 ? Encoding.UTF8.GetString(info.ExecUtf8.AsSpan()) : string.Empty;
            return (name, exec);
        }
        finally
        {
            info.NameUtf8.FreeBestEffort();
            info.ExecUtf8.FreeBestEffort();
        }
    }

    internal static bool IsHighProcessPriority(string? priority)
    {
        if (string.IsNullOrEmpty(priority))
        {
            return false;
        }

        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(priority, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pText = utf8)
            {
                byte dummy = 0;
                int rc = vn_process_priority_is_high_utf8(utf8.IsEmpty ? &dummy : pText, (uint)utf8.Length, out byte isHigh);
                return rc == (int)NativeStatus.Ok && isHigh != 0;
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static (bool UsesVietnamese, bool UsesEnglishHandwriting) EvaluateStartupGreetingPolicy(string? language)
    {
        string value = language ?? string.Empty;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(value, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pLang = utf8)
            {
                byte dummy = 0;
                int rc = vn_startup_greeting_policy_utf8(
                    utf8.IsEmpty ? &dummy : pLang,
                    (uint)utf8.Length,
                    out byte usesVi,
                    out byte usesEn);
                if (rc != (int)NativeStatus.Ok)
                {
                    return (false, false);
                }

                return (usesVi != 0, usesEn != 0);
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static VnFileIconExtensionFlagsV2 ClassifyFileIconExtension(string extension)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(extension, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pExt = utf8)
            {
                byte dummy = 0;
                VnFileIconExtensionFlagsV2 flags = default;
                int rc = vn_file_icon_classify_extension_utf8(
                    utf8.IsEmpty ? &dummy : pExt,
                    (uint)utf8.Length,
                    &flags);
                NativeResult.RequireSuccess(rc, nameof(vn_file_icon_classify_extension_utf8));
                return flags;
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static bool TryParseMscIconXml(string xml, out int index, out string fileAttribute)
    {
        index = 0;
        fileAttribute = string.Empty;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(xml, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pXml = utf8)
            {
                byte dummy = 0;
                VnMscIconParseOut parsed = default;
                int rc = vn_file_icon_parse_msc_icon_xml_utf8(
                    utf8.IsEmpty ? &dummy : pXml,
                    (uint)utf8.Length,
                    &parsed);
                if (rc != (int)NativeStatus.Ok || parsed.Matched == 0)
                {
                    return false;
                }

                index = parsed.Index;
                int start = checked((int)parsed.FileStart);
                int len = checked((int)parsed.FileLen);
                if (start >= 0 && len > 0 && start + len <= utf8.Length)
                {
                    fileAttribute = Encoding.UTF8.GetString(utf8.Slice(start, len));
                }

                return !string.IsNullOrEmpty(fileAttribute);
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static bool TryGetShellIconBgra8(
        string path,
        uint kind,
        int sizeOrIndex,
        uint flags,
        out VnShellIconHeader header,
        out byte[]? pixels)
    {
        header = default;
        pixels = null;
        if (string.IsNullOrEmpty(path))
        {
            return false;
        }

        VnOwnedBytes owned = default;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(path, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pPath = utf8)
            {
                VnShellIconRequest req = new()
                {
                    PathUtf8 = (nint)pPath,
                    PathLen = (uint)utf8.Length,
                    Kind = kind,
                    SizeOrIndex = sizeOrIndex,
                    Flags = flags,
                };
                VnShellIconHeader hdr = default;
                int rc = vn_shell_get_icon_or_thumbnail_utf8(&req, &hdr, &owned);
                if (rc != (int)NativeStatus.Ok || owned.Len == 0)
                {
                    return false;
                }

                header = hdr;
                pixels = owned.AsSpan().ToArray();
                return true;
            }
        }
        finally
        {
            owned.Free();
            ReturnBuffer(rented);
        }
    }

    internal static System.Windows.Media.Imaging.BitmapSource? TryCreateShellIconBitmap(
        string path,
        uint kind,
        int sizeOrIndex,
        uint flags)
    {
        if (string.IsNullOrEmpty(path))
        {
            return null;
        }

        VnOwnedBytes owned = default;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(path, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pPath = utf8)
            {
                VnShellIconRequest req = new()
                {
                    PathUtf8 = (nint)pPath,
                    PathLen = (uint)utf8.Length,
                    Kind = kind,
                    SizeOrIndex = sizeOrIndex,
                    Flags = flags,
                };
                VnShellIconHeader hdr = default;
                int rc = vn_shell_get_icon_or_thumbnail_utf8(&req, &hdr, &owned);
                if (rc != (int)NativeStatus.Ok || owned.Len == 0 || hdr.Width == 0 || hdr.Height == 0 || hdr.Stride == 0)
                {
                    return null;
                }

                int width = checked((int)hdr.Width);
                int height = checked((int)hdr.Height);
                int stride = checked((int)hdr.Stride);
                int byteLen = checked(stride * height);
                var span = owned.AsSpan();
                if (span.Length < byteLen)
                {
                    return null;
                }

                fixed (byte* pPixels = span)
                {
                    var source = System.Windows.Media.Imaging.BitmapSource.Create(
                        width,
                        height,
                        96.0,
                        96.0,
                        System.Windows.Media.PixelFormats.Bgra32,
                        null,
                        (nint)pPixels,
                        byteLen,
                        stride);
                    source.Freeze();
                    return source;
                }
            }
        }
        finally
        {
            owned.Free();
            ReturnBuffer(rented);
        }
    }

    internal static bool TryParseHotkeyModifiers(string text, out uint mods, out string keyToken)
    {
        mods = 0;
        keyToken = string.Empty;
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(text, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pText = utf8)
            {
                byte dummy = 0;
                VnHotkeyParseOut parsed = default;
                int rc = vn_hotkey_parse_modifiers_utf8(
                    utf8.IsEmpty ? &dummy : pText,
                    (uint)utf8.Length,
                    &parsed);
                if (rc != (int)NativeStatus.Ok || parsed.Valid == 0)
                {
                    return false;
                }

                mods = parsed.Mods;
                int start = checked((int)parsed.KeyStart);
                int len = checked((int)parsed.KeyLen);
                if (start >= 0 && len > 0 && start + len <= utf8.Length)
                {
                    keyToken = Encoding.UTF8.GetString(utf8.Slice(start, len));
                }

                return !string.IsNullOrEmpty(keyToken);
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static bool IsBlockedWindowClass(ReadOnlySpan<char> className)
    {
        if (className.IsEmpty)
        {
            return false;
        }

        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(className, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pName = utf8)
            {
                byte dummy = 0;
                return vn_shell_fullscreen_is_blocked_class_utf8(
                    utf8.IsEmpty ? &dummy : pName,
                    (uint)utf8.Length,
                    out byte blocked) == (int)NativeStatus.Ok && blocked != 0;
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static bool CanProbeLocalPath(string? path)
    {
        if (string.IsNullOrEmpty(path))
        {
            return false;
        }

        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(path, stackalloc byte[Utf8StackThreshold], out rented);
            fixed (byte* pPath = utf8)
            {
                byte dummy = 0;
                return vn_file_icon_can_probe_local_path_v2(
                    utf8.IsEmpty ? &dummy : pPath,
                    (uint)utf8.Length,
                    out byte canProbe) == (int)NativeStatus.Ok && canProbe != 0;
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static IReadOnlyList<string> ParseUniqueNavTabTokens(string raw)
    {
        if (string.IsNullOrWhiteSpace(raw))
        {
            return Array.Empty<string>();
        }

        byte[]? rentedUtf8 = null;
        VnNavTabTokenSliceV2[]? rentedSlices = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(raw, stackalloc byte[Utf8StackThreshold], out rentedUtf8);
            Span<VnNavTabTokenSliceV2> stackSlices = stackalloc VnNavTabTokenSliceV2[64];
            fixed (byte* pRaw = utf8)
            {
                fixed (VnNavTabTokenSliceV2* pStack = stackSlices)
                {
                    VnNavTokenSliceBuffer buf = new()
                    {
                        Slices = (nint)pStack,
                        Cap = (uint)stackSlices.Length,
                        Written = 0,
                    };
                    int rc = vn_shell_nav_tabs_parse_unique_tokens_v2(pRaw, (uint)utf8.Length, &buf);
                    if (rc == (int)NativeStatus.Ok)
                    {
                        return DecodeNavSlices(utf8, stackSlices[..checked((int)buf.Written)]);
                    }

                    if (rc != (int)NativeStatus.BufferTooSmall)
                    {
                        NativeResult.RequireSuccess(rc, nameof(vn_shell_nav_tabs_parse_unique_tokens_v2));
                    }

                    int needed = checked((int)Math.Max(buf.Written, (uint)stackSlices.Length + 1));
                    rentedSlices = ArrayPool<VnNavTabTokenSliceV2>.Shared.Rent(needed);
                }

                fixed (VnNavTabTokenSliceV2* pRented = rentedSlices)
                {
                    VnNavTokenSliceBuffer retryBuf = new()
                    {
                        Slices = (nint)pRented,
                        Cap = (uint)rentedSlices.Length,
                        Written = 0,
                    };
                    int retryRc = vn_shell_nav_tabs_parse_unique_tokens_v2(pRaw, (uint)utf8.Length, &retryBuf);
                    NativeResult.RequireSuccess(retryRc, nameof(vn_shell_nav_tabs_parse_unique_tokens_v2));
                    return DecodeNavSlices(utf8, rentedSlices.AsSpan(0, checked((int)retryBuf.Written)));
                }
            }
        }
        finally
        {
            if (rentedSlices != null)
            {
                ArrayPool<VnNavTabTokenSliceV2>.Shared.Return(rentedSlices);
            }

            ReturnBuffer(rentedUtf8);
        }
    }

    private static string[] DecodeNavSlices(
        ReadOnlySpan<byte> utf8,
        ReadOnlySpan<VnNavTabTokenSliceV2> slices)
    {
        if (slices.IsEmpty)
        {
            return Array.Empty<string>();
        }

        string[] result = new string[slices.Length];
        for (int i = 0; i < slices.Length; i++)
        {
            VnNavTabTokenSliceV2 slice = slices[i];
            result[i] = Encoding.UTF8.GetString(utf8.Slice(slice.Offset, slice.Length));
        }

        return result;
    }

    internal static ReadOnlySpan<byte> EncodeUtf8(string text, Span<byte> stackBuffer, out byte[]? rented) =>
        Utf8Interop.Encode(text, stackBuffer, out rented);

    internal static ReadOnlySpan<byte> EncodeUtf8(ReadOnlySpan<char> text, Span<byte> stackBuffer, out byte[]? rented) =>
        Utf8Interop.Encode(text, stackBuffer, out rented);

    internal static void ReturnBuffer(byte[]? rented) =>
        Utf8Interop.ReturnBuffer(rented);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_file_icon_cache_op_v2(
        uint packedOp,
        ReadOnlySpan<byte> rawUtf8,
        uint rawLen,
        out int outSlot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_file_icon_cache_invalidate_v2(
        ReadOnlySpan<byte> pathUtf8,
        uint pathLen,
        int* outSlots3);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_file_icon_cache_trim_v2(
        int maxEntries,
        ulong* outMask4);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_file_icon_resolve_msc_target_v2(
        ReadOnlySpan<byte> mscUtf8,
        uint mscLen,
        out int outIndex,
        out VnOwnedBytes outPathUtf8);

    internal static int IconCacheOp(uint op, uint kind, string? raw)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(raw ?? string.Empty, stackalloc byte[512], out rented);
            uint packed = (op & 0xFFu) | ((kind & 0xFFu) << 8);
            NativeResult.RequireSuccess(
                vn_file_icon_cache_op_v2(packed, utf8, (uint)utf8.Length, out int slot),
                nameof(vn_file_icon_cache_op_v2));
            return slot;
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static void IconCacheInvalidate(string path, Span<int> outSlots3)
    {
        if (outSlots3.Length < 3)
        {
            throw new ArgumentException("outSlots3 must have length >= 3.", nameof(outSlots3));
        }

        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(path, stackalloc byte[512], out rented);
            fixed (int* pSlots = outSlots3)
            {
                NativeResult.RequireSuccess(
                    vn_file_icon_cache_invalidate_v2(utf8, (uint)utf8.Length, pSlots),
                    nameof(vn_file_icon_cache_invalidate_v2));
            }
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static void IconCacheTrim(int maxEntries, Span<ulong> outMask4)
    {
        if (outMask4.Length < 4)
        {
            throw new ArgumentException("outMask4 must have length >= 4.", nameof(outMask4));
        }

        fixed (ulong* pMask = outMask4)
        {
            NativeResult.RequireSuccess(
                vn_file_icon_cache_trim_v2(maxEntries, pMask),
                nameof(vn_file_icon_cache_trim_v2));
        }
    }

    internal static bool TryResolveMscIconTarget(string mscPath, out string targetFile, out int iconIndex)
    {
        targetFile = string.Empty;
        iconIndex = 0;
        byte[]? rented = null;
        VnOwnedBytes owned = default;
        try
        {
            ReadOnlySpan<byte> utf8 = EncodeUtf8(mscPath, stackalloc byte[512], out rented);
            if (vn_file_icon_resolve_msc_target_v2(utf8, (uint)utf8.Length, out iconIndex, out owned) != 0)
            {
                return false;
            }

            ReadOnlySpan<byte> span = owned.AsSpan();
            if (span.IsEmpty)
            {
                return false;
            }

            targetFile = Encoding.UTF8.GetString(span);
            return true;
        }
        finally
        {
            owned.Free();
            ReturnBuffer(rented);
        }
    }
}
