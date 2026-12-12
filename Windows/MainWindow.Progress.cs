using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;
using static VNotch.Services.Win32Interop;
using POINT = VNotch.Services.Win32Interop.POINT;
namespace VNotch;

public partial class MainWindow
{
    private DateTime _suppressOutsideClickUntilUtc = DateTime.MinValue;
    private DateTime _suppressHoverCollapseUntilUtc = DateTime.MinValue;
    private ProgressEngine _progressEngine => MediaPlayback.Progress;
    private void StartProgressCatchUpAnimation() => MediaPlayback.StartProgressCatchUpAnimation();
    private void RenderProgressBar() => MediaPlayback.RenderProgressBar();
    private void UpdateProgressTracking(MediaInfo info)
    {
        MediaPlayback.UpdateProgressTracking(info);
        if (_isExpanded && !_isMusicExpanded && _isLyricsActive)
        {
            UpdateLyricsDisplay();
        }
    }

    private void LyricsTimer_Tick(object? sender, EventArgs e)
    {
        if (_isExpanded && !_isMusicExpanded && _isLyricsActive)
        {
            UpdateLyricsDisplay();
        }
    }

    private void VolumeSyncTimer_Tick(object? sender, EventArgs e)
    {
        // The audio endpoint query is a COM call; keep it off the UI thread (guarded against overlap).
        if (_isExpanded && _isMusicExpanded && !_isDraggingVolume && DateTime.UtcNow >= _volumeScrollSyncAfterUtc)
            _ = SyncVolumeFromActiveSession();
    }

    private readonly Queue<OutsideClickSnapshot> _outsideClicks = new();
    private Action? _drainOutsideClicks;
    private bool _outsideClickDrainPending;
    private readonly record struct OutsideClickSnapshot(InputMonitorService.POINT Point);

    private void GlobalMouseHook_MouseLeftButtonDown(object? sender, InputMonitorService.POINT pt)
    {
        // Check at mouse-down as well as drain time: completing a region capture
        // can close its overlay before this queued input is processed.
        if (IsScreenCaptureActive) return;
        if (IsGreetingInteractionBlocked) return;
        if (_cleanedUp || _spotlightMorphSessionActive || _spotlightMorphOwnsNotchVisibility ||
            (!_isExpanded && !_isMusicExpanded)) return;
        // Capture against the visible shell at mouse-down, before queued layout
        // or animation work can move/resize it under this click.
        _outsideClicks.Enqueue(new OutsideClickSnapshot(pt));
        if (_outsideClickDrainPending) return;
        _outsideClickDrainPending = true;
        Dispatcher.BeginInvoke(DispatcherPriority.Input, _drainOutsideClicks ??= DrainOutsideClicks);
    }

    private void DrainOutsideClicks()
    {
        try
        {
            while (_outsideClicks.TryDequeue(out var click))
            {
                if (_cleanedUp) { _outsideClicks.Clear(); break; }
                HandleOutsideClick(click);
            }
        }
        finally { _outsideClickDrainPending = false; }
    }

    private void HandleOutsideClick(OutsideClickSnapshot click)
    {
        if (IsScreenCaptureActive) return;
        var pt = click.Point;
        var screenPt = new Point(pt.x, pt.y);
        if (ContainsMenuVisualPoint(NetworkStatusButton, screenPt) || ContainsMenuVisualPoint(DisplayStatusButton, screenPt)
            || ContainsMenuVisualPoint(BatterySection, screenPt)
            || (_wirelessDevicesButton != null && ContainsMenuVisualPoint(_wirelessDevicesButton, screenPt))) return;
        if (_clipboardHistory?.IsDragging == true ||
            _clipboardTrayView?.IsContextMenuOpen == true ||
            _clipboardTrayView?.ContainsMenuPoint(screenPt) == true ||
            ContainsStatusMenuPoint(screenPt) || ContainsNetworkMenuPoint(screenPt) || ContainsDisplayMenuPoint(screenPt) || ContainsBatteryMenuPoint(screenPt) || ContainsBluetoothMenuPoint(screenPt)) return;
        if (_batteryPopup?.PlacementTarget is FrameworkElement batteryAnchor
            && !ContainsMenuVisualPoint(batteryAnchor, screenPt)) CloseBatteryMenu();
        if (_bluetoothPopup?.PlacementTarget is FrameworkElement bluetoothAnchor
            && !ContainsMenuVisualPoint(bluetoothAnchor, screenPt)) CloseBluetoothMenu();
        if (!ContainsMenuVisualPoint(DisplayStatusButton, screenPt)) CloseDisplayConfigMenu();
        // Clicks inside Spotlight window must not collapse MainWindow's hidden
        // state while Spotlight temporarily owns the notch surface.
        if (_spotlightMorphSessionActive || _spotlightMorphOwnsNotchVisibility) return;



        if ((_isExpanded || _isMusicExpanded) && !_isAnimating)
        {
            IntPtr hWndAtPoint = WindowFromPoint(new POINT { X = pt.x, Y = pt.y });

            if (!IsScreenPointInsideNotchVisual(pt))
            {
                if (DateTime.UtcNow < _suppressOutsideClickUntilUtc)
                {
                    RuntimeLog.Log("COLLAPSE-BLOCKED",
                        $"Suppressed during thumbnail animation grace: pt=({pt.x},{pt.y}) " +
                        $"hWndAtPoint=0x{hWndAtPoint:X} remaining={((_suppressOutsideClickUntilUtc - DateTime.UtcNow).TotalMilliseconds):F0}ms");
                    return;
                }

                RuntimeLog.Log("COLLAPSE-TRIGGER",
                    $"Outside click detected: pt=({pt.x},{pt.y}) hWndAtPoint=0x{hWndAtPoint:X} _hwnd=0x{_hwnd:X} " +
                    $"isExpanded={_isExpanded} isMusicExpanded={_isMusicExpanded} isSecondary={_isSecondaryView} " +
                    $"isAnimating={_isAnimating}");

                CloseNetworkConfigMenu();
                CollapseAll();
            }
        }
    }



    private bool IsScreenPointInsideNotchVisual(InputMonitorService.POINT pt)
    {
        if (_hwnd == IntPtr.Zero || NotchWrapper == null || NotchWrapper.ActualWidth <= 0 || NotchWrapper.ActualHeight <= 0)
            return false;

        if (!GetWindowRect(_hwnd, out var windowRect))
            return false;

        try
        {
            var bounds = NotchWrapper.TransformToAncestor(this)
                .TransformBounds(new Rect(0, 0, NotchWrapper.ActualWidth, NotchWrapper.ActualHeight));
            var dpi = VisualTreeHelper.GetDpi(this);
            double padX = 8 * dpi.DpiScaleX;
            double padY = 8 * dpi.DpiScaleY;
            double left = windowRect.Left + bounds.Left * dpi.DpiScaleX - padX;
            double top = windowRect.Top + bounds.Top * dpi.DpiScaleY - padY;
            double right = windowRect.Left + bounds.Right * dpi.DpiScaleX + padX;
            double bottom = windowRect.Top + bounds.Bottom * dpi.DpiScaleY + padY;

            return pt.x >= left && pt.x <= right &&
                   pt.y >= top && pt.y <= bottom;
        }
        catch
        {
            return false;
        }
    }

    private bool IsCursorInsideNotchVisual()
    {
        if (_hwnd == IntPtr.Zero) return false;
        if (!GetCursorPos(out var cursorPt)) return false;
        return IsScreenPointInsideNotchVisual(new InputMonitorService.POINT { x = cursorPt.X, y = cursorPt.Y });
    }


    private void UpdateLyricsTimerState()
    {
        if (_cleanedUp || _lyricsTimer == null) return;
        var snapshot = _transitionCoordinator.Snapshot;
        bool shouldRun = snapshot.CurrentView == NotchView.Media && snapshot.TargetView == NotchView.Media &&
            snapshot.ShapeState == NotchShapeState.Expanded && _isLyricsActive &&
            !_isLyricsSearchVisible && _currentLyrics is { Count: > 0 };
        if (shouldRun && !_lyricsTimer.IsEnabled)
            _lyricsTimer.Interval = TimeSpan.FromMilliseconds(33);
        SetTimerEnabled(_lyricsTimer, shouldRun);
    }

    private void UpdateExpandedInputAndTimers(NotchTransitionSnapshot snapshot)
    {
        if (_volumeSyncTimer == null) return;
        UpdateLyricsTimerState();
        if (snapshot.IsTransitionActive) return;

        bool expanded = snapshot.CurrentView != NotchView.Compact;
        bool music = snapshot.ShapeState == NotchShapeState.MusicExpanded;
        if (snapshot.CurrentView != NotchView.Media || music) _lyricWords.Suspend();
        SetTimerEnabled(_volumeSyncTimer, expanded && music);
        if (expanded)
            InputMonitorService.Start(_hwnd);
        else
            InputMonitorService.Stop();
    }

    private static void SetTimerEnabled(UiScheduledTimer timer, bool shouldRun)
    {
        if (shouldRun == timer.IsEnabled) return;

        if (shouldRun)
            timer.Start();
        else
            timer.Stop();
    }


}
