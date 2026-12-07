using System.Windows;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.AiUsage;

namespace VNotch;

public partial class MainWindow
{
    private bool _aiUsageLayoutQueued;
    private AiUsageNotchView? _aiUsageView;
    private readonly List<AiQuotaAlert> _pendingAiQuotaAlerts = [];
    private UiScheduledTimer? _aiQuotaNotificationTimer;
    private AiQuotaAlert? _aiQuotaPreview;

    internal void PreviewAiQuotaNotification(int threshold, string provider)
    {
        if (_cleanedUp) return;
        _aiQuotaPreview = new(provider,
            new AiQuotaWindow("aiUsage.primary", 101 - threshold, 300, DateTimeOffset.UtcNow.AddHours(1)), threshold);
        EnsureAiQuotaNotificationTimer();
        TryPresentAiQuotaNotification();
    }

    private void EnsureAiQuotaNotificationTimer() =>
        _aiQuotaNotificationTimer ??= new UiScheduledTimer(TimeSpan.FromSeconds(1), DispatcherPriority.Background,
            (_, _) => TryPresentAiQuotaNotification(), Dispatcher);

    private void OnAiQuotaLow(IReadOnlyList<AiQuotaAlert> alerts)
    {
        if (_cleanedUp) return;
        Dispatcher.BeginInvoke(() =>
        {
            if (_cleanedUp || !_settings.EnableAiUsageMonitoring) return;
            _pendingAiQuotaAlerts.AddRange(alerts);
            EnsureAiQuotaNotificationTimer();
            TryPresentAiQuotaNotification();
        });
    }

    private void TryPresentAiQuotaNotification()
    {
        if (_cleanedUp || (!_settings.EnableAiUsageMonitoring && _aiQuotaPreview == null))
        {
            DisposeAiQuotaNotifications();
            return;
        }
        // Wait for the notch to be free instead of interrupting an open view or losing the alert.
        if (!IsLoaded || !_isNotchVisible || _isGreetingActive || _isExpanded || _isAnimating ||
            IsCountdownCompletionVisualActive || _isAppNotificationBannerVisible || _isAppNotificationBannerExiting) return;

        var visibleAlerts = new List<AiQuotaAlert>();
        if (_aiQuotaPreview is { } preview) visibleAlerts.Add(preview);
        foreach (var alert in _pendingAiQuotaAlerts)
        {
            if (!_settings.EnableAiUsageMonitoring || alert.Window.IsExpired(DateTimeOffset.UtcNow)) continue;
            if (alert.Provider == "Codex" && (!_settings.TrackCodexUsage || _settings.EnableLocalOnlyMode || !_settings.AllowOnlineAi)) continue;
            if (alert.Provider == "Claude" && !_settings.TrackClaudeUsage) continue;
            visibleAlerts.Add(alert);
        }
        DisposeAiQuotaNotifications();
        if (visibleAlerts.Count == 0) return;
        PresentAppNotificationBanner(new AppNotificationInfo
        {
            AppName = "V-Notch",
            AppIcon = Icon,
        }, isQuotaAlert: true, quotaAlerts: visibleAlerts);
    }

    private void DisposeAiQuotaNotifications()
    {
        _aiQuotaNotificationTimer?.Dispose();
        _aiQuotaNotificationTimer = null;
        _pendingAiQuotaAlerts.Clear();
        _aiQuotaPreview = null;
    }

    private double MeasureAiUsageViewHeight()
    {
        if (_aiUsageView == null)
        {
            _aiUsageView = new AiUsageNotchView();
            _aiUsageView.ContentSizeChanged += ScheduleAiUsageLayout;
            _aiUsageView.OpenSettingsRequested += () =>
            {
                OpenAppSettings();
                SettingsPreparation.Active?.NavigateToAiUsage();
            };
            AiUsageContent.Children.Add(_aiUsageView);
        }
        _aiUsageView.PrepareForDisplay();
        double contentWidth = Math.Max(0, AiUsageViewWidth - AiUsageContent.Margin.Left - AiUsageContent.Margin.Right);
        _aiUsageView.Measure(new Size(contentWidth, double.PositiveInfinity));
        return Math.Ceiling(Math.Max(_expandedHeight,
            _aiUsageView.DesiredSize.Height + AiUsageContent.Margin.Top + AiUsageContent.Margin.Bottom));
    }

    private void FitAiUsageView(bool animate = true)
    {
        double height = MeasureAiUsageViewHeight();
        AiUsageContent.Width = AiUsageViewWidth - AiUsageContent.Margin.Left - AiUsageContent.Margin.Right;
        AiUsageContent.Height = Math.Max(0, height - AiUsageContent.Margin.Top - AiUsageContent.Margin.Bottom);
        ResizeHostWindowHeight(height);

        double currentHeight = NotchBorder.ActualHeight > 0 ? NotchBorder.ActualHeight : NotchBorder.Height;
        if (!animate || AnimationConfig.ReduceMotion || !double.IsFinite(currentHeight) ||
            currentHeight <= 0 || Math.Abs(currentHeight - height) < 0.5)
        {
            NotchBorder.BeginAnimation(HeightProperty, null);
            NotchBorder.Height = height;
            return;
        }

        NotchBorder.BeginAnimation(HeightProperty, null);
        NotchBorder.Height = currentHeight;
        var heightAnim = new System.Windows.Media.Animation.DoubleAnimation(
            currentHeight, height, TimeSpan.FromMilliseconds(240))
        {
            EasingFunction = AnimationPrimitives._easeExpOut6
        };
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(heightAnim, AnimationConfig.TargetFps);
        heightAnim.Completed += (_, _) =>
        {
            if (_isAiUsageView && !_isAnimating)
            {
                NotchBorder.BeginAnimation(HeightProperty, null);
                NotchBorder.Height = height;
            }
        };
        NotchBorder.BeginAnimation(HeightProperty, heightAnim, System.Windows.Media.Animation.HandoffBehavior.SnapshotAndReplace);
    }

    private void ScheduleAiUsageLayout()
    {
        if (_aiUsageLayoutQueued || _cleanedUp) return;
        _aiUsageLayoutQueued = true;
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () =>
        {
            _aiUsageLayoutQueued = false;
            if (!_cleanedUp && _isExpanded && _isAiUsageView && !_isAnimating) FitAiUsageView(animate: true);
        });
    }
}
