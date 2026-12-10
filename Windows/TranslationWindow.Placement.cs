using System.Windows;
using System.Windows.Interop;
using System.Windows.Media.Animation;
using VNotch.Services;

namespace VNotch;

public partial class TranslationWindow
{
    private static readonly DependencyProperty PopupPlacementProgressProperty = DependencyProperty.Register(
        "PopupPlacementProgress", typeof(double), typeof(TranslationWindow),
        new PropertyMetadata(0d, (owner, e) => ((TranslationWindow)owner).ApplyPopupPlacement((double)e.NewValue)));
    private bool _placementAnimating;
    private int _placementMotionVersion;
    private Point _placementFrom, _placementTarget;
    private HwndSource? _hitTestHwndSource;

    private void AttachHitTestHook()
    {
        if (_hitTestHwndSource != null) return;
        _hitTestHwndSource = HwndSource.FromHwnd(new WindowInteropHelper(this).Handle);
        _hitTestHwndSource?.AddHook(HitTestWndProc);
    }

    private void DetachHitTestHook()
    {
        if (_hitTestHwndSource == null) return;
        _hitTestHwndSource.RemoveHook(HitTestWndProc);
        _hitTestHwndSource = null;
    }

    private IntPtr HitTestWndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg != Win32Interop.WM_NCHITTEST || !IsVisible || _dismissing) return IntPtr.Zero;
        int packed = unchecked((int)lParam.ToInt64());
        int screenX = (short)(packed & 0xFFFF);
        int screenY = (short)((packed >> 16) & 0xFFFF);
        var bounds = ScreenBounds(PopupSurface);
        if (!bounds.IsEmpty && !bounds.Contains(new Point(screenX, screenY)))
        {
            handled = true;
            return new IntPtr(Win32Interop.HTTRANSPARENT);
        }
        return IntPtr.Zero;
    }

    private void MovePopupTo(Point target, bool animate)
    {
        var hwnd = new WindowInteropHelper(this).Handle;
        if (!Win32Interop.GetWindowRect(hwnd, out var rect)) return;
        target = new Point(Math.Round(target.X), Math.Round(target.Y));
        if (_placementAnimating && target == _placementTarget) return;
        CancelPopupPlacement();
        _placementFrom = new Point(rect.Left, rect.Top);
        _placementTarget = target;
        if (target == _placementFrom) return;
        if (!animate || AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            SetPopupPosition(target);
            return;
        }

        // Re-target from the live HWND position, matching TranslationHeightHost's
        // 220ms CubicOut duration/easing so bottom-edge repositioning never lags growth.
        SetValue(PopupPlacementProgressProperty, 1d);
        int version = _placementMotionVersion;
        _placementAnimating = true;
        var move = Motion(0, 1, 220, new CubicEase { EasingMode = EasingMode.EaseOut });
        move.FillBehavior = FillBehavior.HoldEnd;
        move.Completed += (_, _) => FinishPopupPlacement(version);
        BeginAnimation(PopupPlacementProgressProperty, move);
    }

    private void ApplyPopupPlacement(double progress)
    {
        if (!_placementAnimating || !IsVisible || _dismissing || _draggingPopup) return;
        SetPopupPosition(_placementFrom + (_placementTarget - _placementFrom) * progress);
    }

    private void SetPopupPosition(Point position)
    {
        // Physical coordinates keep the HWND and its hit targets together on mixed-DPI displays.
        Win32Interop.SetWindowPos(new WindowInteropHelper(this).Handle, IntPtr.Zero,
            (int)Math.Round(position.X), (int)Math.Round(position.Y), 0, 0,
            Win32Interop.SWP_NOACTIVATE | Win32Interop.SWP_NOSIZE | Win32Interop.SWP_NOZORDER);
    }

    private void FinishPopupPlacement(int version)
    {
        if (!_placementAnimating || version != _placementMotionVersion) return;
        var target = _placementTarget;
        CancelPopupPlacement();
        if (IsVisible && !_dismissing && !_draggingPopup) SetPopupPosition(target);
    }

    private void CancelPopupPlacement()
    {
        // Disable the callback before removing the clock, so its base value cannot move the window back.
        _placementAnimating = false;
        ++_placementMotionVersion;
        BeginAnimation(PopupPlacementProgressProperty, null);
    }
}
