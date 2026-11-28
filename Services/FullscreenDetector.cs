using VNotch.Interop;
using static VNotch.Services.Win32Interop;

namespace VNotch.Services;

internal enum FullscreenType
{
    None,
    ExclusiveFullscreen,
    WindowedFullscreen
}

internal static class FullscreenDetector
{
    private const uint FlagHideExclusive = 1u;
    private const uint FlagHideWindowed = 2u;

    public static FullscreenType DetectFullscreenType(IntPtr hwnd, IntPtr notchHwnd) =>
        DetectFullscreenType(hwnd, notchHwnd, IntPtr.Zero);

    public static FullscreenType DetectFullscreenType(IntPtr hwnd, IntPtr notchHwnd, IntPtr notchMonitor)
    {
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_fullscreen_detect_type_v2(hwnd, notchHwnd, notchMonitor, out int type),
            nameof(PlatformShellNative.vn_shell_fullscreen_detect_type_v2));
        return (FullscreenType)type;
    }

    public static bool IsForegroundWindowFullscreen(IntPtr hwnd, IntPtr notchHwnd) =>
        DetectFullscreenType(hwnd, notchHwnd) != FullscreenType.None;

    public static IntPtr GetWindowMonitor(IntPtr hwnd) =>
        PlatformShellNative.vn_monitor_from_window_v2(hwnd, out IntPtr monitor) == 0 ? monitor : IntPtr.Zero;

    public static string TryGetProcessName(IntPtr hwnd)
    {
        if (hwnd == IntPtr.Zero)
        {
            return string.Empty;
        }

        _ = GetWindowThreadProcessId(hwnd, out var processId);
        if (processId == 0)
        {
            return string.Empty;
        }

        return ProcessNameResolver.TryGetName(processId) ?? string.Empty;
    }

    internal static bool IsBlockedClass(IntPtr hwnd) =>
        PlatformShellNative.vn_shell_fullscreen_is_blocked_window(hwnd, out byte blocked) == 0 && blocked != 0;

    internal static bool IsBlockedClassName(ReadOnlySpan<char> className) =>
        PlatformShellNative.IsBlockedWindowClass(className);

    internal static bool ShouldHideForFullscreen(
        IntPtr hwnd,
        IntPtr notchHwnd,
        bool hideOnExclusive,
        bool hideOnWindowed)
    {
        uint hideFlags = (hideOnExclusive ? FlagHideExclusive : 0u) | (hideOnWindowed ? FlagHideWindowed : 0u);
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_fullscreen_should_hide_v2(hwnd, notchHwnd, hideFlags, out byte shouldHide),
            nameof(PlatformShellNative.vn_shell_fullscreen_should_hide_v2));
        return shouldHide != 0;
    }
}
