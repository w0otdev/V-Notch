using System.Diagnostics;
using System.Windows;
using System.Windows.Input;
using System.Windows.Threading;
using Microsoft.Win32;
using VNotch.Interop;

namespace VNotch.Services;

public sealed unsafe class HoverDetectionService : IDisposable
{
    private const int OutsideWindowIntervalMs = 125;
    private const int ResponsiveIntervalMs = 50;
    private const int KeepCurrentMargin = -1;
    private const uint FlagResponsive = 1u;
    private const uint FlagResetState = 2u;
    private const uint FlagUpdateBounds = 4u;

    private readonly ShellCoordinatorSafeHandle _coordinator = ShellCoordinatorSafeHandle.Create();
    private readonly Dispatcher _dispatcher;
    private readonly UiScheduledTimer _pollTimer;
    private readonly UiScheduledTimer _hoverDelayTimer;
    private readonly Window? _inputWindow;
    private readonly MouseEventHandler _mousePositionHandler;
    private readonly int _hoverZoneMargin;
    private Rect _notchBounds;
    private Rect _hoverZone;
    private bool _isHovering;
    private bool _isResponsive;
    private bool _started;
    private volatile bool _isSessionLocked;
    private bool _disposed;
    private int _lastPolledX = int.MinValue;
    private int _lastPolledY = int.MinValue;

    public event EventHandler? HoverEnter;

    public event EventHandler? HoverLeave;

    public event EventHandler<Point>? MousePositionChanged;

    public bool IsHovering => _isHovering;

    public HoverDetectionService(int hoverZoneMargin = 50, Window? inputWindow = null)
    {
        _hoverZoneMargin = hoverZoneMargin;
        _inputWindow = inputWindow;
        _mousePositionHandler = InputWindow_MousePositionChanged;
        _dispatcher = inputWindow?.Dispatcher ?? Dispatcher.CurrentDispatcher;
        var dispatcher = _dispatcher;

        _coordinator.ConfigureHover(new PlatformShellNative.VnHoverConfigureRequest
        {
            HoverZoneMargin = hoverZoneMargin,
            Flags = 0u
        });

        // WPF cannot receive mouse events outside its HWND, including the reveal
        // strip when the notch is hidden or behind other windows.
        _pollTimer = new UiScheduledTimer(DispatcherPriority.Input, dispatcher)
        {
            Interval = TimeSpan.FromMilliseconds(OutsideWindowIntervalMs)
        };
        _pollTimer.Tick += PollTimer_Tick;
        _hoverDelayTimer = new UiScheduledTimer(DispatcherPriority.Background, dispatcher);
        _hoverDelayTimer.Tick += HoverDelayTimer_Tick;

        if (_inputWindow != null)
        {
            _inputWindow.AddHandler(Mouse.MouseMoveEvent, _mousePositionHandler, handledEventsToo: true);
            _inputWindow.AddHandler(Mouse.MouseEnterEvent, _mousePositionHandler, handledEventsToo: true);
            _inputWindow.AddHandler(Mouse.MouseLeaveEvent, _mousePositionHandler, handledEventsToo: true);
        }

        SystemEvents.SessionSwitch += OnSessionSwitch;
    }

    public void UpdateNotchBounds(double left, double top, double width, double height)
    {
        _notchBounds = new Rect(left, top, width, height);
        _hoverZone = new Rect(
            left - _hoverZoneMargin,
            top,
            width + _hoverZoneMargin * 2,
            height + _hoverZoneMargin);
        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;

        if (!_disposed)
        {
            _coordinator.ConfigureHover(new PlatformShellNative.VnHoverConfigureRequest
            {
                NotchLeft = left,
                NotchTop = top,
                NotchWidth = width,
                NotchHeight = height,
                HoverZoneMargin = KeepCurrentMargin,
                Flags = FlagUpdateBounds | (_isResponsive ? FlagResponsive : 0u)
            });
        }
    }

    public void Start()
    {
        if (_disposed)
        {
            return;
        }

        _started = true;
        if (_isSessionLocked || _pollTimer.IsEnabled)
        {
            return;
        }

        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;
        _pollTimer.Start();
        PollTimer_Tick(this, EventArgs.Empty);
    }

    public void Stop()
    {
        _started = false;
        _pollTimer.Stop();
        _hoverDelayTimer.Stop();
        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;
    }

    public void SetResponsivePolling(bool enabled)
    {
        if (_disposed)
        {
            return;
        }

        _isResponsive = enabled;
        var interval = TimeSpan.FromMilliseconds(enabled ? ResponsiveIntervalMs : OutsideWindowIntervalMs);
        if (_pollTimer.Interval != interval)
        {
            _pollTimer.Interval = interval;
        }

        _coordinator.ConfigureHover(new PlatformShellNative.VnHoverConfigureRequest
        {
            HoverZoneMargin = KeepCurrentMargin,
            Flags = enabled ? FlagResponsive : 0u
        });
    }

    public bool IsPointInTopEdgeRevealZone(Point point)
    {
        if (_notchBounds.IsEmpty || _notchBounds.Width <= 0)
        {
            return false;
        }

        var req = new PlatformShellNative.VnTopEdgeZoneRequest
        {
            NotchLeft = _notchBounds.Left,
            NotchTop = _notchBounds.Top,
            NotchWidth = _notchBounds.Width,
            NotchHeight = _notchBounds.Height,
            Px = point.X,
            Py = point.Y,
            HoverZoneMargin = _hoverZoneMargin
        };
        return PlatformShellNative.vn_shell_is_top_edge_reveal_v2(&req, out byte inZone) == (int)NativeStatus.Ok && inZone != 0;
    }

    public bool IsPointOverNotch(Point point) => _notchBounds.Contains(point);

    public bool IsPointInHoverZone(Point point) => !_hoverZone.IsEmpty && _hoverZone.Contains(point);

    public void ResetHoverState()
    {
        _isHovering = false;
        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;
        _hoverDelayTimer.Stop();

        if (!_disposed)
        {
            _coordinator.ConfigureHover(new PlatformShellNative.VnHoverConfigureRequest
            {
                HoverZoneMargin = KeepCurrentMargin,
                Flags = FlagResetState | (_isResponsive ? FlagResponsive : 0u)
            });
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        SystemEvents.SessionSwitch -= OnSessionSwitch;
        Stop();
        if (_inputWindow != null)
        {
            _inputWindow.RemoveHandler(Mouse.MouseMoveEvent, _mousePositionHandler);
            _inputWindow.RemoveHandler(Mouse.MouseEnterEvent, _mousePositionHandler);
            _inputWindow.RemoveHandler(Mouse.MouseLeaveEvent, _mousePositionHandler);
        }

        _pollTimer.Dispose();
        _hoverDelayTimer.Dispose();
        _coordinator.Dispose();
    }

    private void OnSessionSwitch(object? sender, SessionSwitchEventArgs e)
    {
        if (_disposed)
        {
            return;
        }

        if (e.Reason == SessionSwitchReason.SessionLock)
        {
            _isSessionLocked = true;
            if (!_dispatcher.HasShutdownStarted && !_dispatcher.HasShutdownFinished)
            {
                _dispatcher.BeginInvoke(DispatcherPriority.Normal, PausePollingForSessionLock);
            }
        }
        else if (e.Reason == SessionSwitchReason.SessionUnlock)
        {
            _isSessionLocked = false;
            if (!_dispatcher.HasShutdownStarted && !_dispatcher.HasShutdownFinished)
            {
                _dispatcher.BeginInvoke(DispatcherPriority.Normal, ResumePollingForSessionUnlock);
            }
        }
    }

    private void PausePollingForSessionLock()
    {
        _pollTimer.Stop();
        _hoverDelayTimer.Stop();
        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;
    }

    private void ResumePollingForSessionUnlock()
    {
        if (_disposed || !_started || _isSessionLocked || _pollTimer.IsEnabled)
        {
            return;
        }

        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;
        _pollTimer.Start();
        PollTimer_Tick(this, EventArgs.Empty);
    }

    internal void ProcessMousePosition(Point mousePoint, long now)
    {
        if (_disposed || !_pollTimer.IsEnabled)
        {
            return;
        }

        MousePositionChanged?.Invoke(this, mousePoint);
        if (_disposed || !_pollTimer.IsEnabled)
        {
            return;
        }

        var step = _coordinator.StepHover(new PlatformShellNative.VnHoverStepRequest
        {
            Px = mousePoint.X,
            Py = mousePoint.Y,
            NowMs = TicksToMs(now)
        });

        _isHovering = step.Hovering != 0;
        if (step.NextDelayMs > 0)
        {
            ScheduleDeadlineCheck(TimeSpan.FromMilliseconds(step.NextDelayMs));
        }
        else
        {
            _hoverDelayTimer.Stop();
        }

        if (step.EnterEdge != 0)
        {
            HoverEnter?.Invoke(this, EventArgs.Empty);
        }

        if (!_disposed && step.LeaveEdge != 0)
        {
            HoverLeave?.Invoke(this, EventArgs.Empty);
        }
    }

    private void PollTimer_Tick(object? sender, EventArgs e)
    {
        if (!Win32Interop.GetCursorPos(out Win32Interop.POINT point))
        {
            return;
        }

        if (!_hoverDelayTimer.IsEnabled && point.X == _lastPolledX && point.Y == _lastPolledY)
        {
            return;
        }

        _lastPolledX = point.X;
        _lastPolledY = point.Y;
        ProcessMousePosition(new Point(point.X, point.Y), Stopwatch.GetTimestamp());
    }

    private void InputWindow_MousePositionChanged(object sender, MouseEventArgs e)
    {
        if (_inputWindow == null || !_inputWindow.IsLoaded || !_pollTimer.IsEnabled)
        {
            return;
        }

        Point screenPt = _inputWindow.PointToScreen(e.GetPosition(_inputWindow));
        int px = (int)screenPt.X;
        int py = (int)screenPt.Y;
        if (!_hoverDelayTimer.IsEnabled && px == _lastPolledX && py == _lastPolledY)
        {
            return;
        }

        _lastPolledX = px;
        _lastPolledY = py;
        ProcessMousePosition(screenPt, Stopwatch.GetTimestamp());
    }

    private void HoverDelayTimer_Tick(object? sender, EventArgs e)
    {
        _hoverDelayTimer.Stop();
        _lastPolledX = int.MinValue;
        _lastPolledY = int.MinValue;
        PollTimer_Tick(sender, e);
    }

    private void ScheduleDeadlineCheck(TimeSpan delay)
    {
        _hoverDelayTimer.Stop();
        _hoverDelayTimer.Interval = delay;
        _hoverDelayTimer.Start();
    }

    private static long TicksToMs(long ticks) =>
        (long)((Int128)ticks * 1000 / Stopwatch.Frequency);
}
