using System;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private AppNotificationService? _appNotificationService;
    private bool _isAppNotificationBannerVisible;
    private bool _isAppNotificationBannerExiting;
    private bool _isAppNotificationHovered;
    private int _appNotificationGeneration;
    private int _appNotificationMorphGeneration;
    private double _appNotificationBaseWidth;
    private double _appNotificationBaseHeight;
    private double _appNotificationBaseCornerRadius;
    private AppNotificationInfo? _activeAppNotification;
    private DateTimeOffset _latestSystemNotificationTime;
    private UiScheduledTimer? _appNotificationDismissTimer;
    private long _appNotificationDismissDeadline;
    private int _appNotificationRemainingMs;
    private bool _isMusicNotification;
    private bool _isAiQuotaNotification;
    private bool AutoDismissAppNotification => _isAiQuotaNotification || _isMusicNotification || _settings.AutoDismissNotifications;

    internal bool IsAppNotificationBannerActive => _isAppNotificationBannerVisible;

    private void InitializeAppNotificationBanner()
    {
        _appNotificationService = new AppNotificationService(() => !_cleanedUp && _settings.ShowSystemNotifications);
        _appNotificationService.NotificationReceived += OnAppNotificationReceived;
        _appNotificationService.Start();
    }

    private void DisposeAppNotificationBanner()
    {
        CancelAppNotificationBannerImmediate();
        var service = _appNotificationService;
        _appNotificationService = null;
        if (service != null)
        {
            service.NotificationReceived -= OnAppNotificationReceived;
            service.Dispose();
        }
    }

    private void OnAppNotificationReceived(AppNotificationInfo notification)
    {
        if (_cleanedUp) return;
        Dispatcher.BeginInvoke(() => ShowAppNotification(notification));
    }

    internal void ShowAppNotification(AppNotificationInfo? notification)
    {
        if (notification == null || notification.CreationTime < _latestSystemNotificationTime) return;
        _latestSystemNotificationTime = notification.CreationTime;
        PresentAppNotificationBanner(notification, isQuotaAlert: false);
    }

    private void PresentAppNotificationBanner(AppNotificationInfo? notification, bool isQuotaAlert,
        System.Collections.Generic.IReadOnlyList<VNotch.Models.AiQuotaAlert>? quotaAlerts = null, bool isMusic = false)
    {
        if (notification == null || _cleanedUp || (!isQuotaAlert && !isMusic && !_settings.ShowSystemNotifications)) return;
        if (isMusic && _isAppNotificationBannerVisible && !_isMusicNotification) return;
        if (!_isNotchVisible || _isGreetingActive || _isExpanded || _isAnimating || IsCountdownCompletionVisualActive) return;

        _isAiQuotaNotification = isQuotaAlert;
        _isMusicNotification = isMusic;
        WakeFromIdle();
        int generation = ++_appNotificationGeneration;
        bool replacing = _isAppNotificationBannerVisible;
        _isAppNotificationBannerVisible = true;
        _isAppNotificationBannerExiting = false;
        _activeAppNotification = notification;
        RecheckDesktopLayerForNotification();
        StopAppNotificationDismissTimer();
        ResetAppNotificationPointer();
        ResetAppNotificationVisuals(preserveBannerPose: replacing);

        if (_compactPillArbiter.ActiveSlot != CompactPillSlot.None)
        {
            CancelCompactSlotImmediate(_compactPillArbiter.ActiveSlot);
            _compactPillArbiter.ForceClear();
        }
        if (_isCompactThumbnailHovered)
        {
            _isCompactThumbnailHovered = false;
            _compactThumbnailHoverLeaveTimer.Stop();
        }
        CompactHoverInfo.BeginAnimation(OpacityProperty, null);
        CompactHoverInfo.Opacity = 0;
        HidePrivacyIndicators();
        CollapsedContent.BeginAnimation(OpacityProperty, null);
        CollapsedContent.Opacity = 0;
        CollapsedContent.Visibility = Visibility.Collapsed;
        MusicCompactContent.BeginAnimation(OpacityProperty, null);
        MusicCompactContent.Opacity = 0;
        MusicCompactContent.Visibility = Visibility.Collapsed;

        AppNotificationContent.Visibility = isQuotaAlert ? Visibility.Collapsed : Visibility.Visible;
        AiQuotaBannerContent.Visibility = isQuotaAlert ? Visibility.Visible : Visibility.Collapsed;
        AppNotificationBanner.Focusable = !isQuotaAlert;
        AppNotificationBanner.Cursor = isQuotaAlert ? Cursors.Arrow : Cursors.Hand;
        AppNotificationBanner.Visibility = Visibility.Visible;
        AppNotificationBanner.VerticalAlignment = isQuotaAlert ? VerticalAlignment.Top : VerticalAlignment.Center;
        AppNotificationProgressTrack.Visibility = !isQuotaAlert && AutoDismissAppNotification ? Visibility.Visible : Visibility.Collapsed;
        int dismissDurationMs;
        if (isQuotaAlert)
        {
            AiQuotaBannerContent.Present(quotaAlerts ?? []);
            _appNotificationBaseWidth = Math.Max(380, GetCollapsedWidth());
            _appNotificationBaseCornerRadius = _settings.EnableDynamicIslandMode ? 22 : _cornerRadiusCollapsed;
            AppNotificationBanner.Width = _appNotificationBaseWidth - 36;
            AppNotificationBanner.Height = double.NaN;
            double top = _settings.EnableDynamicIslandMode ? 8 : Math.Max(14, GetCollapsedHeight() - 6);
            AppNotificationBanner.Margin = new Thickness(0, top, 0, 10);
            AppNotificationBanner.Measure(new Size(AppNotificationBanner.Width, double.PositiveInfinity));
            _appNotificationBaseHeight = Math.Max(GetCollapsedHeight(), AppNotificationBanner.DesiredSize.Height);
            dismissDurationMs = 5000;
        }
        else
        {
            dismissDurationMs = ApplyAppNotificationContent(notification);
        }
        if (Height < _appNotificationBaseHeight + 32) ResizeHostWindowHeight(_appNotificationBaseHeight);

        AppNotificationBanner.IsHitTestVisible = true;
        PresentAppNotification(replacing);
        AnimateAppNotificationShell(
            _appNotificationBaseWidth, _appNotificationBaseHeight,
            _appNotificationBaseCornerRadius, NotificationOpenMs, replacing: replacing);
        if (isQuotaAlert) AiQuotaBannerContent.PlayEntrance();
        _appNotificationRemainingMs = dismissDurationMs;
        if (!_isAppNotificationHovered && AutoDismissAppNotification)
            ScheduleAppNotificationDismiss(_appNotificationRemainingMs, generation);
    }

    private int ApplyAppNotificationContent(AppNotificationInfo notification)
    {
        string appName = string.IsNullOrWhiteSpace(notification.AppName) ? Loc.Get("notification.title") : notification.AppName;
        string rawTitle = notification.Title ?? string.Empty;
        string rawBody = notification.Body ?? string.Empty;

        string displayTitle;
        string displayBody;
        if (!string.IsNullOrWhiteSpace(rawBody))
        {
            displayTitle = !string.IsNullOrWhiteSpace(rawTitle) ? rawTitle : appName;
            displayBody = rawBody;
        }
        else if (!string.IsNullOrWhiteSpace(rawTitle) &&
                 !string.Equals(rawTitle, appName, StringComparison.OrdinalIgnoreCase))
        {
            displayTitle = appName;
            displayBody = rawTitle;
        }
        else
        {
            displayTitle = !string.IsNullOrWhiteSpace(rawTitle) ? rawTitle : appName;
            displayBody = string.Empty;
        }

        displayTitle = string.Equals(displayTitle, appName, StringComparison.OrdinalIgnoreCase)
            ? appName : FormatNotificationText(displayTitle);
        displayBody = FormatNotificationText(displayBody);
        AppNotificationAppNameText.Text = appName;
        AppNotificationTitleText.Text = displayTitle;
        AppNotificationBodyText.Text = displayBody;
        AppNotificationBodyText.Visibility = string.IsNullOrWhiteSpace(displayBody) ? Visibility.Collapsed : Visibility.Visible;
        AppNotificationTimeText.Text = Loc.Get("notification.now");

        ImageSource? icon = AppNotificationService.NormalizeAppIcon(notification.AppIcon)
            ?? AppNotificationService.ResolveCachedAppIcon(notification.AppId, notification.AppName);
        AppNotificationIconImage.Source = icon;
        AppNotificationIconImage.Visibility = icon != null ? Visibility.Visible : Visibility.Collapsed;
        AppNotificationDefaultIcon.Visibility = icon != null ? Visibility.Collapsed : Visibility.Visible;

        var metrics = AppNotificationService.ComputeBannerMetrics(
            _collapsedWidth > 0 ? _collapsedWidth : GetCollapsedWidth(),
            _collapsedHeight > 0 ? _collapsedHeight : GetCollapsedHeight(),
            _expandedWidth, _cornerRadiusCollapsed, _cornerRadiusExpanded,
            _settings.EnableDynamicIslandMode, AnimationConfig.ReduceMotion,
            _settings.NotificationDuration, displayTitle, displayBody);
        _appNotificationBaseCornerRadius = metrics.TargetCornerRadius;
        AppNotificationBanner.Margin = new Thickness(0, 12, 0, 12);
        var screen = MonitorSelection.Resolve(_settings);
        double scale = MonitorSelection.GetScale(screen);
        double maxWidth = Math.Min(Math.Max(metrics.TargetWidth, _expandedWidth), screen.WorkingArea.Width / scale);
        double availableHeight = (screen.WorkingArea.Bottom - Math.Max(_fixedY, screen.WorkingArea.Top)) / scale
            - (_settings.EnableDynamicIslandMode ? DynamicIslandTopMargin : 0);

        const double horizontalInset = 36;
        double preferredContentWidth = metrics.TargetWidth - horizontalInset;
        double maxContentWidth = Math.Max(0, maxWidth - horizontalInset);
        var margin = AppNotificationBanner.Margin;
        double verticalInset = margin.Top + margin.Bottom;
        var contentSize = MeasureAppNotification(preferredContentWidth, maxContentWidth);
        if (contentSize.Height + verticalInset > availableHeight || AppNotificationTextPanel.DesiredSize.Height > 260)
        {
            AppNotificationTitleText.Text = appName;
            AppNotificationBodyText.Text = Loc.Get("notification.new");
            AppNotificationBodyText.Visibility = Visibility.Visible;
            contentSize = MeasureAppNotification(preferredContentWidth, maxContentWidth);
        }

        AppNotificationBanner.Width = contentSize.Width;
        AppNotificationBanner.Height = contentSize.Height;
        _appNotificationBaseWidth = contentSize.Width + horizontalInset;
        _appNotificationBaseHeight = Math.Max(GetCollapsedHeight(), contentSize.Height + verticalInset);
        return metrics.DismissDurationMs;
    }

    private static string FormatNotificationText(string value)
    {
        string text = value.Trim().ReplaceLineEndings("\n");
        char[]? formatted = null;
        bool sentenceStart = true;
        var culture = Loc.GetCulture();
        for (int i = 0; i < text.Length; i++)
        {
            char c = text[i];
            if (c == '\n' || (c is '.' or '!' or '?' or '…' && i + 1 < text.Length && char.IsWhiteSpace(text[i + 1])))
            {
                sentenceStart = true;
                continue;
            }
            if (!sentenceStart) continue;
            if (!char.IsLetterOrDigit(c) && c is not ('@' or '#' or '/' or '\\' or '_')) continue;

            sentenceStart = false;
            if (!char.IsLower(c) || !IsPlainNotificationWord(text.AsSpan(i))) continue;
            formatted ??= text.ToCharArray();
            formatted[i] = char.ToUpper(c, culture);
        }
        return formatted == null ? text : new string(formatted);
    }

    // Keep mixed-case names, addresses and paths as the sender wrote them.
    private static bool IsPlainNotificationWord(ReadOnlySpan<char> text)
    {
        for (int i = 0; i < text.Length && !char.IsWhiteSpace(text[i]); i++)
        {
            char c = text[i];
            if (char.IsUpper(c) || c is '/' or '\\' or '@' or '_') return false;
            if (c == '.' && i + 1 < text.Length && char.IsLetterOrDigit(text[i + 1])) return false;
        }
        return true;
    }

    private Size MeasureAppNotification(double preferredWidth, double maxWidth)
    {
        // Measure natural width before wrapping. Repeating the same width in this
        // layout pass can reuse the original message's cached height for its summary.
        AppNotificationContent.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        double naturalWidth = Math.Ceiling(AppNotificationContent.DesiredSize.Width);
        double width = Math.Min(maxWidth, Math.Max(preferredWidth, naturalWidth));
        AppNotificationContent.Measure(new Size(width, double.PositiveInfinity));
        return new Size(width, Math.Ceiling(AppNotificationContent.DesiredSize.Height));
    }

    internal void AnimateAppNotificationHover(bool isHovered)
    {
        if (!_isAppNotificationBannerVisible || _isAppNotificationBannerExiting || _isAppNotificationHovered == isHovered) return;
        _isAppNotificationHovered = isHovered;
        if (isHovered)
        {
            PauseAppNotificationDismiss();
            if (NotchWrapper.IsMouseOver)
                UpdateAppNotificationHoverLight(Mouse.GetPosition(AppNotificationHoverLight));
        }
        else if (!_appNotificationPointerDown && AutoDismissAppNotification)
            ScheduleAppNotificationDismiss(_appNotificationRemainingMs, _appNotificationGeneration);

        AnimateAppNotificationHoverFeedback();
    }

    internal void UpdateAppNotificationHoverLight(Point position)
    {
        if (AnimationConfig.ReduceMotion || _isAiQuotaNotification || !_isAppNotificationHovered || _appNotificationPointerDown) return;
        var size = AppNotificationHoverLight.RenderSize;
        if (size.Width <= 0 || size.Height <= 0) return;

        // Move the brush directly so pointer events never queue animation clocks.
        AppNotificationLightOffset.X = Math.Clamp(position.X / size.Width, 0, 1) - .5;
        AppNotificationLightOffset.Y = Math.Clamp(position.Y / size.Height, 0, 1) - .5;
    }

    private void AnimateAppNotificationHoverFeedback()
    {
        bool interactive = !_isAppNotificationBannerExiting;
        bool hovered = interactive && _isAppNotificationHovered;
        bool pressed = interactive && _appNotificationPointerDown && !_appNotificationDragging;
        bool dragging = interactive && _appNotificationDragging;
        int fadeMs = pressed ? NotificationFeedbackMs : 180;
        AnimateAppNotificationOpacity(HoverGlow, 0, fadeMs);
        AnimateAppNotificationOpacity(AppNotificationHoverSurface,
            pressed ? .065 : hovered && !dragging ? .035 : 0, fadeMs);
        AnimateAppNotificationValue(AppNotificationPressTranslate, TranslateTransform.YProperty,
            pressed && !AnimationConfig.ReduceMotion ? 1 : 0, fadeMs, easing: _easeAppleOut);
        if (_isAiQuotaNotification) return;

        bool lifted = hovered && !pressed && !dragging && !AnimationConfig.ReduceMotion;
        int motionMs = pressed || dragging ? NotificationFeedbackMs : lifted ? NotificationHoverLiftMs : NotificationTransitionMs;
        IEasingFunction ease = pressed || dragging ? _easeAppleOut : lifted ? _easeThumbSpring : _easeMoveSpring;
        double lightOpacity = pressed && !AnimationConfig.ReduceMotion ? .65 : lifted ? .35 : 0;
        AnimateAppNotificationOpacity(AppNotificationHoverLight, lightOpacity, fadeMs, easing: _easeUiOut);

        if (AppNotificationProgressTrack.Visibility == Visibility.Visible)
        {
            AnimateAppNotificationOpacity(AppNotificationProgressFill, hovered || pressed || dragging ? .65 : 1, fadeMs);
            AnimateAppNotificationValue(AppNotificationProgressHover, ScaleTransform.ScaleYProperty,
                lifted ? 1.5 : 1, motionMs, easing: ease);
        }

        double iconScale = pressed && !AnimationConfig.ReduceMotion ? .94 : lifted ? 1.12 : 1;
        AnimateAppNotificationValue(AppNotificationIconScale, ScaleTransform.ScaleXProperty, iconScale, motionMs, easing: ease);
        AnimateAppNotificationValue(AppNotificationIconScale, ScaleTransform.ScaleYProperty, iconScale, motionMs, easing: ease);
        AnimateAppNotificationValue(AppNotificationIconTranslate, TranslateTransform.YProperty, lifted ? -2 : 0, motionMs, easing: ease);
        if (!dragging && AppNotificationIconRotate.Angle != 0)
            AnimateAppNotificationValue(AppNotificationIconRotate, RotateTransform.AngleProperty, 0, NotificationTransitionMs);
    }

    internal void DismissAppNotificationBanner() => BeginAppNotificationDismiss(0);

    internal void CancelAppNotificationBannerImmediate()
    {
        if (!_isAppNotificationBannerVisible && !_isAppNotificationBannerExiting) return;
        ++_appNotificationGeneration;
        ++_appNotificationMorphGeneration;
        StopAppNotificationDismissTimer();
        ResetAppNotificationPointer();
        FreezeAppNotificationShell();
        ResetAppNotificationVisuals();
        _isAppNotificationBannerVisible = false;
        _isAppNotificationBannerExiting = false;
        _isAppNotificationHovered = false;
        _activeAppNotification = null;
        AppNotificationBanner.Opacity = 0;
        AppNotificationBanner.Visibility = Visibility.Collapsed;
        AppNotificationBanner.IsHitTestVisible = false;
        RecheckDesktopLayerForNotification();
    }

    private void ScheduleAppNotificationDismiss(int durationMs, int generation)
    {
        if (!AutoDismissAppNotification || _isAppNotificationHovered || _appNotificationPointerDown ||
            _activatingNotificationGeneration == generation ||
            !_isAppNotificationBannerVisible || _isAppNotificationBannerExiting || _appNotificationDismissTimer != null) return;
        int remaining = Math.Clamp(durationMs, 1, 15000);
        _appNotificationRemainingMs = remaining;
        _appNotificationDismissDeadline = Environment.TickCount64 + remaining;
        var timer = new UiScheduledTimer { Interval = TimeSpan.FromMilliseconds(remaining) };
        _appNotificationDismissTimer = timer;
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            timer.Dispose();
            if (!ReferenceEquals(_appNotificationDismissTimer, timer) || generation != _appNotificationGeneration) return;
            _appNotificationDismissTimer = null;
            _appNotificationDismissDeadline = 0;
            DismissAppNotificationBanner();
        };
        if (!AnimationConfig.ReduceMotion && !_isAiQuotaNotification)
            AnimateAppNotificationValue(AppNotificationProgressScale, ScaleTransform.ScaleXProperty, 0, remaining, linear: true);
        timer.Start();
    }

    private void PauseAppNotificationDismiss()
    {
        if (_appNotificationDismissDeadline > 0)
            _appNotificationRemainingMs = (int)Math.Clamp(_appNotificationDismissDeadline - Environment.TickCount64, 1, 15000);
        double progress = AppNotificationProgressScale.ScaleX;
        StopAppNotificationDismissTimer();
        SetAppNotificationValue(AppNotificationProgressScale, ScaleTransform.ScaleXProperty, progress);
    }

    private void StopAppNotificationDismissTimer()
    {
        var timer = _appNotificationDismissTimer;
        _appNotificationDismissTimer = null;
        _appNotificationDismissDeadline = 0;
        timer?.Stop();
        timer?.Dispose();
    }

    private void AppNotificationBanner_MouseEnter(object sender, MouseEventArgs e) => AnimateAppNotificationHover(true);
    private void AppNotificationBanner_MouseLeave(object sender, MouseEventArgs e) => AnimateAppNotificationHover(NotchWrapper.IsMouseOver);

    private void AppNotificationBanner_MouseRightButtonUp(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        DismissAppNotificationBanner();
    }
}
