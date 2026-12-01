using System;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using VNotch.Interop;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private bool _appNotificationPointerDown;
    private bool _appNotificationDragging;
    private Point _appNotificationPointerOrigin;
    private Point _appNotificationLastPointer;
    private long _appNotificationLastPointerTime;
    private double _appNotificationPointerVelocity;

    internal void BeginAppNotificationInteraction(Point point, long timestamp)
    {
        if (!_isAppNotificationBannerVisible || _isAppNotificationBannerExiting || _appNotificationPointerDown)
        {
            return;
        }

        _appNotificationPointerDown = true;
        _appNotificationDragging = false;
        _appNotificationPointerOrigin = _appNotificationLastPointer = point;
        _appNotificationLastPointerTime = timestamp;
        _appNotificationPointerVelocity = 0;
        PauseAppNotificationDismiss();
        AnimateAppNotificationHoverFeedback();
    }

    internal unsafe void UpdateAppNotificationInteraction(Point point, long timestamp)
    {
        if (!_appNotificationPointerDown)
        {
            return;
        }

        var dragState = new PlatformShellNative.VnAppNotifyDragStateV2
        {
            LastX = _appNotificationLastPointer.X,
            LastY = _appNotificationLastPointer.Y,
            LastTimestamp = _appNotificationLastPointerTime,
            Velocity = _appNotificationPointerVelocity,
            IsDragging = _appNotificationDragging ? (byte)1 : (byte)0
        };
        var req = new PlatformShellNative.VnDragStepRequest
        {
            PointX = point.X,
            PointY = point.Y,
            OriginX = _appNotificationPointerOrigin.X,
            OriginY = _appNotificationPointerOrigin.Y,
            Timestamp = timestamp
        };
        PlatformShellNative.VnDragStepOut res = default;
        if (PlatformShellNative.vn_shell_appnotify_step_drag_v2(&dragState, &req, &res) != (int)NativeStatus.Ok || res.Moved == 0)
        {
            return;
        }

        if (res.Started != 0)
        {
            _appNotificationDragging = true;
            SetAppNotificationValue(AppNotificationBannerTranslate, TranslateTransform.YProperty, AppNotificationBannerTranslate.Y);
            AnimateAppNotificationHoverFeedback();
        }
        else
        {
            _appNotificationDragging = dragState.IsDragging != 0;
        }

        _appNotificationPointerVelocity = dragState.Velocity;
        _appNotificationLastPointer = new Point(dragState.LastX, dragState.LastY);
        _appNotificationLastPointerTime = dragState.LastTimestamp;
        SetAppNotificationValue(AppNotificationShellTranslate, TranslateTransform.XProperty, res.Tx);
        SetAppNotificationValue(AppNotificationShadowTranslate, TranslateTransform.XProperty, res.Tx);
        SetAppNotificationValue(AppNotificationShellTranslate, TranslateTransform.YProperty, res.Ty);
        SetAppNotificationValue(AppNotificationShadowTranslate, TranslateTransform.YProperty, res.Ty);
        SetAppNotificationOpacity(AppNotificationBanner, res.Opacity);
        _liquidGlass?.SetLiveRegion(GetGlassCaptureRegion());
    }

    internal unsafe bool EndAppNotificationInteraction(Point point, long timestamp)
    {
        if (!_appNotificationPointerDown)
        {
            return false;
        }

        var req = new PlatformShellNative.VnDragReleaseRequest
        {
            PointX = point.X,
            OriginX = _appNotificationPointerOrigin.X,
            Velocity = _appNotificationPointerVelocity,
            LastTs = _appNotificationLastPointerTime,
            Ts = timestamp,
            IsDragging = _appNotificationDragging ? (byte)1 : (byte)0
        };
        PlatformShellNative.VnDragReleaseOut res = default;
        _ = PlatformShellNative.vn_shell_appnotify_eval_release_v2(&req, &res);

        ResetAppNotificationPointer();
        if (res.Dismiss != 0)
        {
            BeginAppNotificationDismiss(res.Dir);
        }
        else
        {
            SnapAppNotificationBack();
            if (!_isAppNotificationHovered && AutoDismissAppNotification)
            {
                ScheduleAppNotificationDismiss(_appNotificationRemainingMs, _appNotificationGeneration);
            }
        }

        return res.IsClick != 0;
    }

    private void SnapAppNotificationBack()
    {
        foreach (var translate in new[] { AppNotificationShellTranslate, AppNotificationShadowTranslate })
        {
            AnimateAppNotificationValue(translate, TranslateTransform.XProperty, 0, NotificationTransitionMs);
            AnimateAppNotificationValue(translate, TranslateTransform.YProperty, 0, NotificationTransitionMs);
        }
        AnimateAppNotificationValue(AppNotificationBannerTranslate, TranslateTransform.YProperty, 0, NotificationTransitionMs);
        AnimateAppNotificationOpacity(AppNotificationBanner, 1, 180);
        AnimateAppNotificationHoverFeedback();
        BeginGlassHoverMotion(MakeAnim(0, TimeSpan.FromMilliseconds(NotificationTransitionMs), _easeSineInOut));
    }

    private void ResetAppNotificationPointer()
    {
        _appNotificationPointerDown = false;
        _appNotificationDragging = false;
        if (AppNotificationBanner.IsMouseCaptured) AppNotificationBanner.ReleaseMouseCapture();
    }

    private void AppNotificationBanner_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (!_isAppNotificationBannerVisible || _isAppNotificationBannerExiting) return;
        e.Handled = true;
        if (!_isAiQuotaNotification) AppNotificationBanner.Focus();
        BeginAppNotificationInteraction(e.GetPosition(this), Environment.TickCount64);
        if (!AppNotificationBanner.CaptureMouse())
        {
            CancelAppNotificationInteraction();
        }
    }

    private void AppNotificationBanner_MouseMove(object sender, MouseEventArgs e)
    {
        if (!_appNotificationPointerDown) return;
        if (e.LeftButton != MouseButtonState.Pressed) { CancelAppNotificationInteraction(); return; }
        e.Handled = true;
        UpdateAppNotificationInteraction(e.GetPosition(this), Environment.TickCount64);
    }

    private void AppNotificationBanner_MouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (!_appNotificationPointerDown) return;
        e.Handled = true;
        if (EndAppNotificationInteraction(e.GetPosition(this), Environment.TickCount64)) ActivateAppNotification();
    }

    private void AppNotificationBanner_LostMouseCapture(object sender, MouseEventArgs e)
    {
        if (_appNotificationPointerDown) CancelAppNotificationInteraction();
    }

    private void CancelAppNotificationInteraction()
    {
        ResetAppNotificationPointer();
        if (!_isAppNotificationBannerVisible || _isAppNotificationBannerExiting) return;
        SnapAppNotificationBack();
        if (!_isAppNotificationHovered && AutoDismissAppNotification)
            ScheduleAppNotificationDismiss(_appNotificationRemainingMs, _appNotificationGeneration);
    }

    private void ActivateAppNotification(bool keyboard = false)
    {
        var active = _activeAppNotification;
        bool activateApp = !_isAiQuotaNotification;
        BeginAppNotificationDismiss(0, keyboard);
        if (activateApp && active != null)
        {
            if (!string.IsNullOrWhiteSpace(active.ActionUrl))
            {
                _ = SafeLauncher.TryOpenUrl(active.ActionUrl);
            }
            else
            {
                _ = AppNotificationService.TryActivateApp(active.AppId, active.AppName);
            }
        }
    }

    private void AppNotificationBanner_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape) { e.Handled = true; BeginAppNotificationDismiss(0, immediate: true); }
        else if (e.Key is Key.Enter or Key.Space)
        {
            e.Handled = true;
            if (!e.IsRepeat) ActivateAppNotification(keyboard: true);
        }
    }
}
