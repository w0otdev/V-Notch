using System;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private const int NotificationFeedbackMs = 90;
    private const int NotificationTransitionMs = 240;
    private const int NotificationHoverLiftMs = 420;
    // Match Control Center's 30/42 motion and opacity rates at its 200/350 playback speed.
    // The Rust-backed critical spring covers 12 time constants over one WPF animation.
    private const int NotificationOpenMs = 700;
    private const int NotificationFadeInMs = 500;
    private const int NotificationCloseMs = 280;
    private const int NotificationAxisLeadMs = 32;
    private const double NotificationTuckedScale = .96;
    private const double NotificationEntranceY = -4;
    private const double NotificationTuckedY = -8;

    private static DoubleAnimationUsingKeyFrames AppNotificationMotion(double from, double to, int milliseconds,
        int delay = 0, bool linear = false, IEasingFunction? easing = null)
    {
        var motion = new DoubleAnimationUsingKeyFrames { FillBehavior = FillBehavior.HoldEnd };
        motion.KeyFrames.Add(new DiscreteDoubleKeyFrame(from, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        if (delay > 0) motion.KeyFrames.Add(new DiscreteDoubleKeyFrame(from, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(delay))));
        var end = KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(delay + Math.Max(1, milliseconds)));
        if (linear) motion.KeyFrames.Add(new LinearDoubleKeyFrame(to, end));
        else motion.KeyFrames.Add(new EasingDoubleKeyFrame(to, end, easing ?? _easeAppleOut));
        Timeline.SetDesiredFrameRate(motion, AnimationConfig.TargetFps);
        return motion;
    }

    private static void SetAppNotificationValue(Animatable target, DependencyProperty property, double value)
    {
        target.BeginAnimation(property, null);
        target.SetValue(property, value);
    }

    private static void AnimateAppNotificationValue(Animatable target, DependencyProperty property, double to,
        int milliseconds, int delay = 0, bool linear = false, IEasingFunction? easing = null)
    {
        double from = (double)target.GetValue(property);
        if (from == to || AnimationConfig.ReduceMotion || milliseconds <= 0)
        {
            SetAppNotificationValue(target, property, to);
            return;
        }
        SetAppNotificationValue(target, property, from);
        target.BeginAnimation(property, AppNotificationMotion(from, to, milliseconds, delay, linear, easing));
    }

    private static void SetAppNotificationOpacity(UIElement target, double value)
    {
        target.BeginAnimation(OpacityProperty, null);
        target.Opacity = value;
    }

    private static void AnimateAppNotificationOpacity(UIElement target, double to, int milliseconds, int delay = 0, IEasingFunction? easing = null)
    {
        double from = target.Opacity;
        if (from == to || milliseconds <= 0)
        {
            SetAppNotificationOpacity(target, to);
            return;
        }
        SetAppNotificationOpacity(target, from);
        if (AnimationConfig.ReduceMotion) { milliseconds = Math.Min(milliseconds, 90); delay = 0; }
        target.BeginAnimation(OpacityProperty, AppNotificationMotion(from, to, milliseconds, delay, easing: easing));
    }

    private void PresentAppNotification(bool replacing)
    {
        if (!replacing)
        {
            SetAppNotificationOpacity(AppNotificationBanner, 0);
            if (!AnimationConfig.ReduceMotion)
            {
                SetAppNotificationValue(AppNotificationBannerTranslate, TranslateTransform.YProperty, NotificationEntranceY);
                SetAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleXProperty, NotificationTuckedScale);
                SetAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleYProperty, NotificationTuckedScale);
            }
        }
        if (AppNotificationProgressTrack.Visibility == Visibility.Visible && !AnimationConfig.ReduceMotion)
        {
            SetAppNotificationValue(AppNotificationProgressReveal, ScaleTransform.ScaleXProperty, 0);
            AppNotificationProgressReveal.BeginAnimation(ScaleTransform.ScaleXProperty, MakeCompactNotificationEntrance(0, 1));
        }
        if (!_isAiQuotaNotification) TransitionAppNotificationBlurCover(entering: true);
        AnimateAppNotificationOpacity(AppNotificationBanner, 1, NotificationFadeInMs, easing: _easeMoveSpring);
        AnimateAppNotificationPose(1, 0, NotificationOpenMs, _easeMoveSpring);
        AppNotificationHoverSurface.Visibility = Visibility.Visible;
        AnimateAppNotificationHoverFeedback();
    }

    private void AnimateAppNotificationPose(double scale, double offsetY, int duration, IEasingFunction easing)
    {
        AnimateAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleXProperty, scale, duration, easing: easing);
        AnimateAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleYProperty, scale, duration, easing: easing);
        AnimateAppNotificationValue(AppNotificationBannerTranslate, TranslateTransform.YProperty, offsetY, duration, easing: easing);
    }

    private void FreezeAppNotificationShell()
    {
        double width = NotchBorder.Width, height = NotchBorder.Height;
        NotchBorder.BeginAnimation(WidthProperty, null);
        NotchBorder.BeginAnimation(HeightProperty, null);
        if (double.IsFinite(width)) NotchBorder.Width = width;
        if (double.IsFinite(height)) NotchBorder.Height = height;
    }

    private void AnimateAppNotificationShell(double width, double height, double radius, int milliseconds,
        Action? completed = null, bool replacing = false)
    {
        int morph = ++_appNotificationMorphGeneration;
        double fromWidth = double.IsFinite(NotchBorder.Width) ? NotchBorder.Width : GetCollapsedWidth();
        double fromHeight = double.IsFinite(NotchBorder.Height) ? NotchBorder.Height : GetCollapsedHeight();
        FreezeAppNotificationShell();
        SetAppNotificationValue(NotchScale, ScaleTransform.ScaleXProperty, 1);
        SetAppNotificationValue(NotchShadowScale, ScaleTransform.ScaleXProperty, 1);
        if (AnimationConfig.ReduceMotion || milliseconds == 0)
        {
            NotchBorder.Width = width;
            NotchBorder.Height = height;
            BeginAnimation(CurrentCornerRadiusProperty, null);
            CurrentCornerRadius = radius;
            completed?.Invoke();
            return;
        }
        // Both axes land together. Width leads on the way out of the notch and trails on the way back in.
        bool closing = _isAppNotificationBannerExiting;
        IEasingFunction easing = closing ? _easeAppleInOut : _easeMoveSpring;
        int widthDelay = closing ? NotificationAxisLeadMs : 0;
        int heightDelay = closing ? 0 : NotificationAxisLeadMs;
        // Hold the first frame inside the timeline so both axes are animated from the start.
        var widthMotion = AppNotificationMotion(fromWidth, width, milliseconds - widthDelay, widthDelay, easing: easing);
        var heightMotion = AppNotificationMotion(fromHeight, height, milliseconds - heightDelay, heightDelay, easing: easing);
        heightMotion.Completed += (_, _) =>
        {
            if (morph != _appNotificationMorphGeneration) return;
            NotchBorder.BeginAnimation(WidthProperty, null);
            NotchBorder.BeginAnimation(HeightProperty, null);
            NotchBorder.Width = width;
            NotchBorder.Height = height;
            if (!closing)
            {
                SetAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleXProperty, 1);
                SetAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleYProperty, 1);
            }
            completed?.Invoke();
        };
        BeginGlassHoverMotion(heightMotion);
        StartShellMotion(WidthProperty, widthMotion);
        StartShellMotion(HeightProperty, heightMotion);
        AnimateCornerRadius(radius, TimeSpan.FromMilliseconds(milliseconds));

        void StartShellMotion(DependencyProperty property, AnimationTimeline motion)
        {
            if (!replacing)
            {
                NotchBorder.BeginAnimation(property, motion);
                return;
            }
            var clock = motion.CreateClock();
            NotchBorder.ApplyAnimationClock(property, clock);
            // A replacement can read the current pose before the next rendering tick.
            clock.Controller!.SeekAlignedToLastTick(TimeSpan.Zero, TimeSeekOrigin.BeginTime);
        }
    }

    private void BeginAppNotificationDismiss(int direction, bool immediate = false)
    {
        if (!_isAppNotificationBannerVisible || _isAppNotificationBannerExiting) return;
        StopAppNotificationDismissTimer();
        ResetAppNotificationPointer();
        _isAppNotificationBannerExiting = true;
        _isAppNotificationHovered = false;
        int generation = ++_appNotificationGeneration;
        AppNotificationBanner.IsHitTestVisible = false;
        if (_isAiQuotaNotification) AiQuotaBannerContent.PlayExit(immediate);
        if (!immediate && !_isAiQuotaNotification) TransitionAppNotificationBlurCover(entering: false);
        AnimateAppNotificationOpacity(AppNotificationBanner, 0, immediate ? 0 : _isAiQuotaNotification ? 160 : 180,
            easing: _isAiQuotaNotification ? _easeAppleOut : _easeQuadIn);
        AnimateAppNotificationHoverFeedback();
        AnimateAppNotificationPose(NotificationTuckedScale, direction == 0 ? NotificationTuckedY : 0,
            immediate ? 0 : 180, _easeAppleInOut);
        if (direction != 0)
        {
            double travel = Math.Abs(AppNotificationShellTranslate.X) + 80;
            AnimateAppNotificationValue(AppNotificationBannerTranslate, TranslateTransform.XProperty,
                direction * travel, 180, easing: _easeQuadIn);
        }
        foreach (var translate in new[] { AppNotificationShellTranslate, AppNotificationShadowTranslate })
        {
            AnimateAppNotificationValue(translate, TranslateTransform.XProperty, 0, NotificationTransitionMs);
            AnimateAppNotificationValue(translate, TranslateTransform.YProperty, 0, NotificationTransitionMs);
        }
        AnimateAppNotificationShell(_collapsedWidth > 0 ? _collapsedWidth : GetCollapsedWidth(),
            _collapsedHeight > 0 ? _collapsedHeight : GetCollapsedHeight(), _cornerRadiusCollapsed,
            immediate ? 0 : NotificationCloseMs, () =>
            {
                if (generation != _appNotificationGeneration) return;
                ResetAppNotificationVisuals();
                AppNotificationBanner.Opacity = 0;
                AppNotificationBanner.Visibility = Visibility.Collapsed;
                _isAppNotificationBannerVisible = false;
                _isAppNotificationBannerExiting = false;
                _activeAppNotification = null;
                RecheckDesktopLayerForNotification();
                RestorePrivacyDotVisibility();
                if (_isExpanded || _isAnimating) return;
                if (_isMusicCompactMode && _currentMediaInfo != null)
                {
                    MusicCompactContent.Visibility = Visibility.Visible;
                    MusicCompactContent.BeginAnimation(OpacityProperty, MakeCompactContentRestore());
                    RestoreCompactMediaPresentation();
                }
                else
                {
                    CollapsedContent.Visibility = Visibility.Visible;
                    CollapsedContent.BeginAnimation(OpacityProperty, MakeCompactContentRestore());
                }
            });
    }

    private void ResetAppNotificationVisuals(bool preserveBannerPose = false)
    {
        ResetAppNotificationBlurCover();
        if (!preserveBannerPose)
        {
            SetAppNotificationOpacity(AppNotificationBanner, 1);
            SetAppNotificationValue(AppNotificationBannerTranslate, TranslateTransform.YProperty, 0);
            SetAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleXProperty, 1);
            SetAppNotificationValue(AppNotificationBannerScale, ScaleTransform.ScaleYProperty, 1);
        }
        RestoreAppNotificationOffset(AppNotificationBannerTranslate, TranslateTransform.XProperty, preserveBannerPose);
        foreach (var translate in new[] { AppNotificationShellTranslate, AppNotificationShadowTranslate })
        {
            RestoreAppNotificationOffset(translate, TranslateTransform.XProperty, preserveBannerPose);
            RestoreAppNotificationOffset(translate, TranslateTransform.YProperty, preserveBannerPose);
        }
        foreach (var element in new UIElement[] { AppNotificationIconHost,
                     AppNotificationAppNameText, AppNotificationTitleText, AppNotificationBodyText })
            SetAppNotificationOpacity(element, 1);
        SetAppNotificationOpacity(HoverGlow, 0);
        if (!preserveBannerPose || !_isAppNotificationHovered || _isAiQuotaNotification)
        {
            SetAppNotificationOpacity(AppNotificationHoverSurface, 0);
            SetAppNotificationOpacity(AppNotificationHoverLight, 0);
            AppNotificationLightOffset.X = AppNotificationLightOffset.Y = 0;
            AppNotificationHoverSurface.Visibility = Visibility.Collapsed;
            SetAppNotificationValue(AppNotificationIconTranslate, TranslateTransform.YProperty, 0);
            SetAppNotificationValue(AppNotificationIconScale, ScaleTransform.ScaleXProperty, 1);
            SetAppNotificationValue(AppNotificationIconScale, ScaleTransform.ScaleYProperty, 1);
            SetAppNotificationOpacity(AppNotificationProgressFill, 1);
            SetAppNotificationValue(AppNotificationProgressHover, ScaleTransform.ScaleYProperty, 1);
        }
        foreach (var translate in new[] { AppNotificationPressTranslate, AppNotificationAppNameTranslate,
                     AppNotificationTitleTranslate, AppNotificationBodyTranslate })
        {
            SetAppNotificationValue(translate, TranslateTransform.XProperty, 0);
            SetAppNotificationValue(translate, TranslateTransform.YProperty, 0);
        }
        SetAppNotificationValue(AppNotificationBadgePulse, ScaleTransform.ScaleXProperty, 1);
        SetAppNotificationValue(AppNotificationBadgePulse, ScaleTransform.ScaleYProperty, 1);
        SetAppNotificationValue(AppNotificationIconRotate, RotateTransform.AngleProperty, 0);
        SetAppNotificationValue(AppNotificationProgressReveal, ScaleTransform.ScaleXProperty, 1);
        SetAppNotificationValue(AppNotificationProgressScale, ScaleTransform.ScaleXProperty, 1);
    }

    private static void RestoreAppNotificationOffset(TranslateTransform translate, DependencyProperty axis, bool animate)
    {
        if (animate && (double)translate.GetValue(axis) != 0)
            AnimateAppNotificationValue(translate, axis, 0, NotificationTransitionMs, easing: _easeMoveSpring);
        else
            SetAppNotificationValue(translate, axis, 0);
    }
}
