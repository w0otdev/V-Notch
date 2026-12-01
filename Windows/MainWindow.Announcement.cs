using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow
{
    private const int AnnouncementInitialDelayMs = 4500;
    private const int AnnouncementRetryDelayMs = 3500;
    private const int AnnouncementPollHours = 2;
    private const int MaxAnnouncementDeferRetries = 20;

    private readonly Queue<PinnedAnnouncementDto> _pendingAnnouncements = new();
    private readonly HashSet<string> _queuedAnnouncementIds = new(StringComparer.OrdinalIgnoreCase);
    private UiScheduledTimer? _announcementInitialTimer;
    private UiScheduledTimer? _announcementPollTimer;
    private UiScheduledTimer? _announcementFlushTimer;
    private CancellationTokenSource? _announcementCts;
    private int _announcementDeferRetries;

    private void StartRepoAnnouncementsMonitor()
    {
        DisposeRepoAnnouncementsMonitor();
        _announcementCts = new CancellationTokenSource();

        _announcementInitialTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(AnnouncementInitialDelayMs)
        };
        _announcementInitialTimer.Tick += (_, _) =>
        {
            StopAnnouncementTimer(ref _announcementInitialTimer);
            CheckRepoAnnouncementsAsync().SafeFireAndForget("ANNOUNCEMENT");
        };
        _announcementInitialTimer.Start();

        _announcementPollTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromHours(AnnouncementPollHours)
        };
        _announcementPollTimer.Tick += (_, _) =>
            CheckRepoAnnouncementsAsync().SafeFireAndForget("ANNOUNCEMENT");
        _announcementPollTimer.Start();
    }

    private void DisposeRepoAnnouncementsMonitor()
    {
        StopAnnouncementTimer(ref _announcementInitialTimer);
        StopAnnouncementTimer(ref _announcementPollTimer);
        StopAnnouncementTimer(ref _announcementFlushTimer);
        var cts = Interlocked.Exchange(ref _announcementCts, null);
        if (cts != null)
        {
            try { cts.Cancel(); } catch { }
            cts.Dispose();
        }
        _pendingAnnouncements.Clear();
        _queuedAnnouncementIds.Clear();
    }

    private async Task CheckRepoAnnouncementsAsync()
    {
        if (_cleanedUp || _settings.EnableLocalOnlyMode)
        {
            return;
        }

        var cts = _announcementCts;
        if (cts == null || cts.IsCancellationRequested)
        {
            return;
        }

        try
        {
            IReadOnlyList<PinnedAnnouncementDto> unseen =
                await RepoAnnouncementService.FetchUnseenAsync(forceRefresh: false, cts.Token);
            if (_cleanedUp || cts.IsCancellationRequested || unseen.Count == 0)
            {
                return;
            }

            await Dispatcher.InvokeAsync(() =>
            {
                if (_cleanedUp) return;
                foreach (var item in unseen)
                {
                    if (!string.IsNullOrWhiteSpace(item.Id) &&
                        !string.IsNullOrWhiteSpace(item.Title) &&
                        _queuedAnnouncementIds.Add(item.Id))
                    {
                        _pendingAnnouncements.Enqueue(item);
                    }
                }

                _announcementDeferRetries = 0;
                TryPresentNextRepoAnnouncement();
            }, DispatcherPriority.Normal);
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("ANNOUNCEMENT", $"Pinned announcements check failed: {ex.Message}");
        }
    }

    private void TryPresentNextRepoAnnouncement()
    {
        if (_cleanedUp || _pendingAnnouncements.Count == 0)
        {
            StopAnnouncementTimer(ref _announcementFlushTimer);
            return;
        }

        bool notchBusy = !_isNotchVisible || _isGreetingActive || _isExpanded || _isAnimating ||
            IsCountdownCompletionVisualActive || _isAppNotificationBannerVisible;
        if (notchBusy)
        {
            if (_announcementDeferRetries++ < MaxAnnouncementDeferRetries)
            {
                ScheduleAnnouncementFlush();
            }
            return;
        }

        StopAnnouncementTimer(ref _announcementFlushTimer);
        _announcementDeferRetries = 0;
        PinnedAnnouncementDto next = _pendingAnnouncements.Dequeue();

        string body = !string.IsNullOrWhiteSpace(next.Summary)
            ? next.Summary
            : "Pinned announcement · Click to open on GitHub";

        var info = new AppNotificationInfo
        {
            AppName = "V-Notch",
            Title = next.Title,
            Body = body,
            AppIcon = this.Icon,
            ActionUrl = next.Url,
            AnnouncementId = next.Id
        };

        ShowAppNotification(info);

        if (_isAppNotificationBannerVisible &&
            string.Equals(_activeAppNotification?.AnnouncementId, next.Id, StringComparison.Ordinal))
        {
            string seenId = next.Id;
            _ = Task.Run(() => RepoAnnouncementService.MarkSeen(seenId));
            if (_pendingAnnouncements.Count > 0)
            {
                ScheduleAnnouncementFlush();
            }
        }
    }

    private void ScheduleAnnouncementFlush()
    {
        if (_cleanedUp || _announcementFlushTimer != null)
        {
            return;
        }

        _announcementFlushTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(AnnouncementRetryDelayMs)
        };
        _announcementFlushTimer.Tick += (_, _) =>
        {
            StopAnnouncementTimer(ref _announcementFlushTimer);
            TryPresentNextRepoAnnouncement();
        };
        _announcementFlushTimer.Start();
    }

    private static void StopAnnouncementTimer(ref UiScheduledTimer? timer)
    {
        var current = timer;
        timer = null;
        current?.Stop();
        current?.Dispose();
    }
}
