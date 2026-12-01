using VNotch.Interop;

namespace VNotch.Services;

public sealed class NotchShellState
{
    private const double DefaultExpandedWidth = 480.0;
    private const uint VisibilityFlagVisible = 1u;
    private const uint VisibilityFlagFullscreenHidden = 2u;
    private const uint VisibilityFlagIdleHidden = 4u;
    private const uint WidthFlagNoWidget = 1u;
    private const uint WidthFlagLyrics = 2u;
    private const uint WidthFlagMusicExpanded = 4u;

    public IntPtr Hwnd { get; set; }

    public bool IsNotchVisible { get; set; } = true;

    public bool IsHiddenByFullscreen { get; set; }

    public bool IsHiddenByIdle { get; set; }

    public bool IsTrayMenuOpen { get; set; }

    public DateTime SuspendTopmostUntilUtc { get; set; } = DateTime.MinValue;

    public double CollapsedWidth { get; set; }

    public double CollapsedHeight { get; set; }

    public double ExpandedWidth { get; set; } = DefaultExpandedWidth;

    public double ExpandedHeight { get; set; } = 147;

    public double CornerRadiusCollapsed { get; set; }

    public double CornerRadiusExpanded { get; set; } = 24;

    public int FixedX { get; set; }

    public int FixedY { get; set; }

    public int WindowWidth { get; set; }

    public int WindowHeight { get; set; }

    public bool HasFixedBounds { get; set; }

    public bool IsEffectivelyNotchVisible
    {
        get
        {
            uint flags = (IsNotchVisible ? VisibilityFlagVisible : 0u)
                | (IsHiddenByFullscreen ? VisibilityFlagFullscreenHidden : 0u)
                | (IsHiddenByIdle ? VisibilityFlagIdleHidden : 0u);
            NativeResult.RequireSuccess(
                PlatformShellNative.vn_shell_is_effectively_visible_v2(flags, out byte visible),
                nameof(PlatformShellNative.vn_shell_is_effectively_visible_v2));
            return visible != 0;
        }
    }

    public double UpdateExpandedWidth(bool isNoWidgetMode, bool isLyricsActive, bool isMusicExpanded)
    {
        uint flags = (isNoWidgetMode ? WidthFlagNoWidget : 0u)
            | (isLyricsActive ? WidthFlagLyrics : 0u)
            | (isMusicExpanded ? WidthFlagMusicExpanded : 0u);
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_compute_expanded_width_v2(flags, out double width),
            nameof(PlatformShellNative.vn_shell_compute_expanded_width_v2));
        ExpandedWidth = width;
        return width;
    }
}
