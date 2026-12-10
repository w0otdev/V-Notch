using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.Win32Interop;

namespace VNotch.Controllers;

public sealed class OverlayWindowController : IDisposable
{
    private const double HorizontalPadding = 96;
    private const double VerticalPadding = 80;
    private readonly Window _window;
    private readonly NotchShellState _state;
    private readonly Func<bool> _isVisible;
    private readonly Func<bool> _stayBehindWindows;
    private readonly Action _ensureTopmost;
    private readonly Action _onAppDeactivated;
    private readonly Action _onDisplayChanged;
    private readonly Action _onClipboardUpdated;
    private HwndSource? _source;
    private bool _displayUpdatePending;
    private System.Drawing.Rectangle _screenBounds;
    private double _placementScale;
    private double _windowWidthDip;
    private double _windowHeightDip;
    public Func<System.Windows.Forms.Screen>? TargetScreen { get; set; }
    public Func<bool>? IsZOrderSuspended { get; set; }

#pragma warning disable S107 // Component wiring constructor delegates lifecycle and placement actions
    public OverlayWindowController(
        Window window,
        NotchShellState state,
        Func<bool> isVisible,
        Func<bool> stayBehindWindows,
        Action ensureTopmost,
        Action onAppDeactivated,
        Action onDisplayChanged,
        Action onClipboardUpdated)
    {
        _window = window;
        _state = state;
        _isVisible = isVisible;
        _stayBehindWindows = stayBehindWindows;
        _ensureTopmost = ensureTopmost;
        _onAppDeactivated = onAppDeactivated;
        _onDisplayChanged = onDisplayChanged;
        _onClipboardUpdated = onClipboardUpdated;
    }
#pragma warning restore S107

    public void Initialize()
    {
        if (_source != null) return;
        _state.Hwnd = new WindowInteropHelper(_window).Handle;
        _source = HwndSource.FromHwnd(_state.Hwnd);
        _source?.AddHook(WndProc);
    }

    public void ConfigureOverlay()
    {
        var exStyle = GetWindowLong(_state.Hwnd, GWL_EXSTYLE);
        var desiredStyle = exStyle | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;

        // Use SetWindowPos instead of SetWindowLong to toggle topmost bands, preventing
        // DWM duplicate surface flashes during desktop-edge reveal.
        if (desiredStyle != exStyle)
            SetWindowLong(_state.Hwnd, GWL_EXSTYLE, desiredStyle);

        _ensureTopmost();
    }

    public bool IsKeyboardInputEnabled { get; private set; }

    public void SetKeyboardInput(bool enabled)
    {
        IsKeyboardInputEnabled = enabled;
        if (_state.Hwnd == IntPtr.Zero) return;
        var exStyle = GetWindowLong(_state.Hwnd, GWL_EXSTYLE);
        SetWindowLong(_state.Hwnd, GWL_EXSTYLE,
            enabled ? exStyle & ~WS_EX_NOACTIVATE : exStyle | WS_EX_NOACTIVATE);
        if (enabled) _window.Activate();
    }

    public void PositionAtTop(double surfaceWidth, double expandedHeight) =>
        PositionOnScreen(surfaceWidth, expandedHeight, null, default);

    internal void PositionOnScreen(double surfaceWidth, double expandedHeight, NotchPosition? position, Size notchSize)
    {
        var screen = TargetScreen?.Invoke() ?? System.Windows.Forms.Screen.FromHandle(_state.Hwnd);
        double dpiScale = MonitorSelection.GetScale(screen);
        double widthDip = surfaceWidth + HorizontalPadding;
        double heightDip = expandedHeight + VerticalPadding;
        if (!double.IsFinite(widthDip) || widthDip <= 0) throw new ArgumentOutOfRangeException(nameof(surfaceWidth));
        if (!double.IsFinite(heightDip) || heightDip <= 0) throw new ArgumentOutOfRangeException(nameof(expandedHeight));
        int screenLeft = screen.Bounds.Left;
        int screenWidth = screen.Bounds.Width;

        var bounds = CalculateCenteredBounds(
            screenLeft, screenWidth, widthDip, heightDip, dpiScale);

        _state.FixedX = bounds.X;
        _state.FixedY = screen.Bounds.Top;
        _state.WindowWidth = bounds.Width;
        _state.WindowHeight = bounds.Height;
        _screenBounds = screen.Bounds;
        _placementScale = dpiScale;
        _windowWidthDip = widthDip;
        _windowHeightDip = heightDip;
        if (position != null) SetCustomOrigin(position, notchSize);
        _state.HasFixedBounds = true;
        // WM_SIZE synchronizes both WPF dimensions after the single native resize.
        if (_state.Hwnd == IntPtr.Zero)
        {
            _window.Width = widthDip;
            _window.Height = heightDip;
        }

        // Decouple geometry from desktop anchor to avoid placement rejections
        // when Explorer rebuilds WorkerW/Progman windows during sign-in.
        ApplyFixedBounds();
        ApplyPreferredZOrder();
    }

    private void SetCustomOrigin(NotchPosition position, Size notchSize)
    {
        var anchor = position.Resolve(_screenBounds,
            (int)Math.Ceiling(notchSize.Width * _placementScale),
            (int)Math.Ceiling(notchSize.Height * _placementScale));
        _state.FixedX = anchor.X - _state.WindowWidth / 2;
        _state.FixedY = anchor.Y;
    }

    internal bool FitCustomPosition(NotchPosition position, Size notchSize)
    {
        if (!_state.HasFixedBounds || _screenBounds.IsEmpty) return false;
        var previous = (_state.FixedX, _state.FixedY);
        SetCustomOrigin(position, notchSize);
        if (previous == (_state.FixedX, _state.FixedY)) return false;
        ApplyFixedBounds();
        return true;
    }

    public void SetInitialSize(double surfaceWidth, double notchHeight)
    {
        _windowWidthDip = surfaceWidth + HorizontalPadding;
        _windowHeightDip = notchHeight + VerticalPadding;
        _window.Width = _windowWidthDip;
        _window.Height = _windowHeightDip;
    }

    public void ResizeHeight(double heightDip)
    {
        if (!double.IsFinite(heightDip) || heightDip <= 0) throw new ArgumentOutOfRangeException(nameof(heightDip));
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_calc_scaled_pixels_v2(heightDip, GetDpiScale(), out int scaledHeight),
            nameof(PlatformShellNative.vn_shell_calc_scaled_pixels_v2));
        _windowHeightDip = heightDip;
        _state.WindowHeight = scaledHeight;
        if (_state.Hwnd == IntPtr.Zero || !_state.HasFixedBounds) _window.Height = heightDip;
        ReassertBounds();
    }

    public void MoveFixedPosition(int newX, int newY)
    {
        _state.FixedX = newX;
        _state.FixedY = newY;
        ApplyFixedBounds();
    }

    public void ReassertBounds()
    {
        if (!_state.HasFixedBounds || _state.WindowWidth <= 0 || _state.WindowHeight <= 0)
            return;

        ApplyFixedBounds();
        ApplyPreferredZOrder();
    }

    private void ApplyFixedBounds()
    {
        if (_state.Hwnd == IntPtr.Zero)
            return;

        bool positioned = SetWindowPos(
            _state.Hwnd,
            IntPtr.Zero,
            _state.FixedX,
            _state.FixedY,
            _state.WindowWidth,
            _state.WindowHeight,
            SWP_NOZORDER | SWP_NOACTIVATE);

        if (!positioned)
        {
            RuntimeLog.Warn("OVERLAY-POSITION",
                $"Failed to apply fixed bounds ({_state.FixedX},{_state.FixedY},{_state.WindowWidth}x{_state.WindowHeight}); Win32 error {Marshal.GetLastWin32Error()}");
        }
    }

    private void ApplyPreferredZOrder()
    {
        if (_state.Hwnd == IntPtr.Zero || IsZOrderSuspended?.Invoke() == true)
            return;

        bool positioned = _stayBehindWindows()
            ? TryApplyDesktopLayerZOrder(
                () => GetDesktopLayerInsertAfter(_state.Hwnd),
                anchor => SetWindowPos(_state.Hwnd, anchor, 0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW))
            : SetWindowPos(_state.Hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);

        if (!positioned)
        {
            RuntimeLog.Warn("OVERLAY-ZORDER",
                $"Failed to apply the preferred z-order; Win32 error {Marshal.GetLastWin32Error()}");
        }
    }

    // Explorer may replace its desktop host between resolving the insertion point
    // and SetWindowPos. Resolve once more before giving up on a desktop-layer move.
    internal static bool TryApplyDesktopLayerZOrder(
        Func<IntPtr> getDesktopAnchor,
        Func<IntPtr, bool> applyZOrder)
    {
        if (applyZOrder(getDesktopAnchor()))
            return true;

        return applyZOrder(getDesktopAnchor());
    }

    private IntPtr PreferredZOrder => _stayBehindWindows()
        ? GetDesktopLayerInsertAfter(_state.Hwnd)
        : HWND_TOPMOST;

    public static IntPtr GetForegroundWindowHandle() => GetForegroundWindow();

    public double DpiScale => GetDpiScale();

    public (double Left, double Top, double Width, double Height, double CornerRadius) GetNotchScreenRect(
        double notchWidth, double notchHeight, double cornerRadius)
    {
        double dpiScale = GetDpiScale();
        double windowLeft = _state.FixedX / dpiScale;
        double windowTop = _state.FixedY / dpiScale;
        double windowWidth = _state.WindowWidth / dpiScale;
        return (windowLeft + (windowWidth - notchWidth) / 2.0,
            windowTop, notchWidth, notchHeight, cornerRadius);
    }

    internal static unsafe (int X, int Width, int Height) CalculateCenteredBounds(
        int screenLeft, int screenWidth, double widthDip, double heightDip, double dpiScale)
    {
        var req = new PlatformShellNative.VnCenteredBoundsRequest
        {
            WidthDip = widthDip,
            HeightDip = heightDip,
            DpiScale = dpiScale,
            ScreenLeft = screenLeft,
            ScreenWidth = screenWidth
        };
        PlatformShellNative.VnCenteredBoundsOut bounds;
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_calc_centered_bounds_v2(&req, &bounds),
            nameof(PlatformShellNative.vn_shell_calc_centered_bounds_v2));
        return (bounds.X, bounds.Width, bounds.Height);
    }

    private double GetDpiScale()
    {
        if (_state.Hwnd != IntPtr.Zero)
        {
            double scale = MonitorSelection.GetScale(System.Windows.Forms.Screen.FromHandle(_state.Hwnd));
            if (scale > 0)
            {
                return scale;
            }
        }

        if (_window != null)
        {
            var dpi = System.Windows.Media.VisualTreeHelper.GetDpi(_window);
            return dpi.DpiScaleX > 0 ? dpi.DpiScaleX : 1.0;
        }

        return 1.0;
    }

    public Func<Point, bool>? IsPointInteractive { get; set; }

    private IntPtr HandleNcHitTest(IntPtr lParam, ref bool handled)
    {
        if (IsPointInteractive == null || !_isVisible())
            return IntPtr.Zero;

        try
        {
            short screenX = (short)(lParam.ToInt64() & 0xFFFF);
            short screenY = (short)((lParam.ToInt64() >> 16) & 0xFFFF);
            double dpiScale = GetDpiScale();
            if (dpiScale <= 0) dpiScale = 1.0;

            Point windowPt;
            try
            {
                windowPt = _window.PointFromScreen(new Point(screenX, screenY));
            }
            catch (Exception)
            {
                double windowLeftDip = _state.FixedX / dpiScale;
                double windowTopDip = _state.FixedY / dpiScale;
                windowPt = new Point((screenX / dpiScale) - windowLeftDip, (screenY / dpiScale) - windowTopDip);
            }

            if (!IsPointInteractive(windowPt))
            {
                handled = true;
                return new IntPtr(HTTRANSPARENT);
            }
        }
        catch (Exception)
        {
            handled = true;
            return new IntPtr(HTTRANSPARENT);
        }

        return IntPtr.Zero;
    }

    private void HandleWindowPosChanging(IntPtr lParam)
    {
        var pos = Marshal.PtrToStructure<WINDOWPOS>(lParam);

        if ((pos.flags & SWP_NOMOVE) == 0)
        {
            pos.y = _state.FixedY;
            pos.x = _state.FixedX;
        }

        if ((pos.flags & SWP_NOSIZE) == 0 && _state.WindowWidth > 0 && _state.WindowHeight > 0)
        {
            pos.cx = _state.WindowWidth;
            pos.cy = _state.WindowHeight;
        }

        // Popup promotion can reposition its owner too. Keep geometry fixed without
        // putting the notch back above its open context menu or submenu.
        if (IsZOrderSuspended?.Invoke() == true)
            pos.flags |= SWP_NOZORDER;
        else if ((pos.flags & SWP_NOZORDER) == 0)
            pos.hwndInsertAfter = PreferredZOrder;

        Marshal.StructureToPtr(pos, lParam, false);
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        switch (msg)
        {
            case WM_NCHITTEST:
                return HandleNcHitTest(lParam, ref handled);
            case WM_WINDOWPOSCHANGING when lParam != IntPtr.Zero && _state.HasFixedBounds:
                HandleWindowPosChanging(lParam);
                break;
            case WM_ACTIVATE when _isVisible() && IsZOrderSuspended?.Invoke() != true:
                SetWindowPos(_state.Hwnd, PreferredZOrder, 0, 0, 0, 0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                break;
            case WM_ACTIVATEAPP when wParam == IntPtr.Zero:
                _window.Dispatcher.BeginInvoke(_onAppDeactivated);
                break;
            case WM_DPICHANGED:
                RescaleFixedBoundsForDpi(wParam);
                QueueDisplayChanged(System.Windows.Threading.DispatcherPriority.Render);
                break;
            case WM_DISPLAYCHANGE:
                QueueDisplayChanged(System.Windows.Threading.DispatcherPriority.Background);
                break;
            case WM_CLIPBOARDUPDATE:
                _onClipboardUpdated();
                break;
        }
        return IntPtr.Zero;
    }

    private void QueueDisplayChanged(System.Windows.Threading.DispatcherPriority priority)
    {
        if (_displayUpdatePending) return;
        _displayUpdatePending = true;
        _window.Dispatcher.BeginInvoke(new Action(() =>
        {
            _displayUpdatePending = false;
            if (_source != null) _onDisplayChanged();
        }), priority);
    }

    private void RescaleFixedBoundsForDpi(IntPtr wParam)
    {
        if (!_state.HasFixedBounds || _state.WindowWidth <= 0 || _state.WindowHeight <= 0)
            return;

        int newDpi = (int)(wParam.ToInt64() & 0xFFFF);
        double newScale = newDpi > 0 ? newDpi / 96.0 : GetDpiScale();
        if (!double.IsFinite(newScale) || newScale <= 0)
            return;

        double prevScale = _placementScale > 0 ? _placementScale : GetDpiScale();
        double widthDip = _windowWidthDip > 0
            ? _windowWidthDip
            : (prevScale > 0 ? _state.WindowWidth / prevScale : _window.Width);
        double heightDip = _windowHeightDip > 0
            ? _windowHeightDip
            : (prevScale > 0 ? _state.WindowHeight / prevScale : _window.Height);
        if (!double.IsFinite(widthDip) || widthDip <= 0 || !double.IsFinite(heightDip) || heightDip <= 0)
            return;

        if (PlatformShellNative.vn_shell_calc_scaled_pixels_v2(widthDip, newScale, out int newWidthPx) != (int)NativeStatus.Ok ||
            PlatformShellNative.vn_shell_calc_scaled_pixels_v2(heightDip, newScale, out int newHeightPx) != (int)NativeStatus.Ok)
            return;

        if (newWidthPx <= 0 || newHeightPx <= 0)
            return;

        int centerX = _state.FixedX + _state.WindowWidth / 2;
        _state.WindowWidth = newWidthPx;
        _state.WindowHeight = newHeightPx;
        _state.FixedX = centerX - newWidthPx / 2;
        _placementScale = newScale;
        ApplyFixedBounds();
    }

    public void Dispose()
    {
        _source?.RemoveHook(WndProc);
        _source = null;
    }
}
