using System.Windows;
using VNotch.Interop;

namespace VNotch.Controllers;

public sealed unsafe class GestureController
{
    private const int GestureLeft = 1;
    private const int GestureRight = 2;
    private const int GestureDown = 3;

    private bool _isTracking;
    private Point _startPoint;
    private double _accumulatedX;
    private DateTime _lastSwipeTime = DateTime.MinValue;
    private DateTime _lastTapTime = DateTime.MinValue;
    private bool _gestureTriggered;

    public event Action? SwipeLeft;
    public event Action? SwipeRight;
    public event Action? SwipeDown;
    public event Action? DoubleTap;

    public void BeginTracking(Point position)
    {
        _isTracking = true;
        _startPoint = position;
        _accumulatedX = 0;
        _gestureTriggered = false;
    }

    public bool UpdateTracking(Point currentPosition)
    {
        if (!_isTracking || _gestureTriggered)
        {
            return false;
        }

        var req = new PlatformShellNative.VnGestureMoveRequest
        {
            StartX = _startPoint.X,
            StartY = _startPoint.Y,
            CurrentX = currentPosition.X,
            CurrentY = currentPosition.Y,
            ElapsedMs = (DateTime.UtcNow - _lastSwipeTime).TotalMilliseconds
        };
        PlatformShellNative.VnGestureMoveOut res = default;
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_gesture_evaluate_move_v2(&req, &res),
            nameof(PlatformShellNative.vn_shell_gesture_evaluate_move_v2));

        _accumulatedX = res.Dx;
        if (res.GestureKind == 0)
        {
            return false;
        }

        _gestureTriggered = true;
        _lastSwipeTime = DateTime.UtcNow;
        DispatchSwipe(res.GestureKind);
        return true;
    }

    public bool EndTracking(Point position)
    {
        if (!_isTracking)
        {
            return false;
        }

        _isTracking = false;
        if (_gestureTriggered)
        {
            return false;
        }

        var now = DateTime.UtcNow;
        var req = new PlatformShellNative.VnGestureEndRequest
        {
            StartX = _startPoint.X,
            StartY = _startPoint.Y,
            EndX = position.X,
            EndY = position.Y,
            ElapsedTapMs = (now - _lastTapTime).TotalMilliseconds
        };
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_gesture_evaluate_end_v2(&req, out byte isTap, out byte isDoubleTap),
            nameof(PlatformShellNative.vn_shell_gesture_evaluate_end_v2));

        if (isTap == 0)
        {
            return false;
        }

        if (isDoubleTap != 0)
        {
            _lastTapTime = DateTime.MinValue;
            DoubleTap?.Invoke();
            return true;
        }

        _lastTapTime = now;
        return false;
    }

    private void DispatchSwipe(int gestureKind)
    {
        switch (gestureKind)
        {
            case GestureLeft:
                SwipeLeft?.Invoke();
                break;
            case GestureRight:
                SwipeRight?.Invoke();
                break;
            case GestureDown:
                SwipeDown?.Invoke();
                break;
        }
    }

    public bool IsTracking => _isTracking;

    public bool IsGestureActive { get; set; }

    public bool GestureTriggered => _gestureTriggered;

    public double AccumulatedX => _accumulatedX;
}
