using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private readonly Queue<PinnedAnnouncementDto> _repoAnnouncementsQueue = new();
    private CancellationTokenSource? _repoAnnouncementsCts;
    private PinnedAnnouncementDto? _activeRepoAnnouncement;
    private bool _isRepoAnnouncementBannerVisible;
    private int _repoAnnouncementTotalCount;
    private int _repoAnnouncementShownIndex;

    private async Task LoadRepoAnnouncementsAsync()
    {
        if (_isClosing || _settings.EnableLocalOnlyMode || RepoAnnouncementBanner == null)
        {
            return;
        }

        CancelRepoAnnouncementsFetch();
        var cts = new CancellationTokenSource();
        _repoAnnouncementsCts = cts;

        try
        {
            IReadOnlyList<PinnedAnnouncementDto> unseen =
                await RepoAnnouncementService.FetchUnseenAsync(forceRefresh: false, cts.Token);
            if (_isClosing || cts.IsCancellationRequested || unseen.Count == 0)
            {
                return;
            }

            await Dispatcher.InvokeAsync(() =>
            {
                if (_isClosing || cts.IsCancellationRequested) return;
                _repoAnnouncementsQueue.Clear();
                foreach (var item in unseen)
                {
                    if (!string.IsNullOrWhiteSpace(item.Id) && !string.IsNullOrWhiteSpace(item.Title))
                    {
                        _repoAnnouncementsQueue.Enqueue(item);
                    }
                }

                _repoAnnouncementTotalCount = _repoAnnouncementsQueue.Count;
                _repoAnnouncementShownIndex = 0;
                ShowNextRepoAnnouncement();
            }, DispatcherPriority.Normal);
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn(LogCategory, $"Failed loading pinned announcements: {ex.Message}");
        }
    }

    private void ShowNextRepoAnnouncement()
    {
        if (RepoAnnouncementBanner == null || _isClosing)
        {
            return;
        }

        if (_repoAnnouncementsQueue.Count == 0)
        {
            _activeRepoAnnouncement = null;
            HideRepoAnnouncementBanner();
            return;
        }

        PinnedAnnouncementDto next = _repoAnnouncementsQueue.Dequeue();
        _activeRepoAnnouncement = next;
        _repoAnnouncementShownIndex++;

        RepoAnnouncementTitle.Text = next.Title;
        RepoAnnouncementMessage.Text = !string.IsNullOrWhiteSpace(next.Summary)
            ? next.Summary
            : "Pinned announcement on GitHub Discussions.";
        RepoAnnouncementDetailsButton.Content = Loc.Get("settings.cpp26Banner.details");
        RepoAnnouncementDismissButton.Content = Loc.Get("settings.cpp26Banner.dismiss");

        if (_repoAnnouncementTotalCount > 1)
        {
            RepoAnnouncementBadgeText.Text = $"{_repoAnnouncementShownIndex}/{_repoAnnouncementTotalCount}";
            RepoAnnouncementBadge.Visibility = Visibility.Visible;
        }
        else
        {
            RepoAnnouncementBadge.Visibility = Visibility.Collapsed;
        }

        if (_isRepoAnnouncementBannerVisible && RepoAnnouncementBanner.Visibility == Visibility.Visible)
        {
            return;
        }

        _isRepoAnnouncementBannerVisible = true;
        RepoAnnouncementBanner.Visibility = Visibility.Visible;

        int fps = AnimationConfig.TargetFps;
        var ease = new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 6 };

        RepoAnnouncementBanner.BeginAnimation(OpacityProperty, null);
        RepoAnnouncementTranslate.BeginAnimation(TranslateTransform.YProperty, null);

        var fade = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(350)) { EasingFunction = ease };
        var slide = new DoubleAnimation(20, 0, TimeSpan.FromMilliseconds(350)) { EasingFunction = ease };

        Timeline.SetDesiredFrameRate(fade, fps);
        Timeline.SetDesiredFrameRate(slide, fps);

        RepoAnnouncementBanner.BeginAnimation(OpacityProperty, fade);
        RepoAnnouncementTranslate.BeginAnimation(TranslateTransform.YProperty, slide);
    }

    private void HideRepoAnnouncementBanner()
    {
        if (RepoAnnouncementBanner == null || !_isRepoAnnouncementBannerVisible)
        {
            return;
        }

        _isRepoAnnouncementBannerVisible = false;
        int fps = AnimationConfig.TargetFps;
        var ease = new ExponentialEase { EasingMode = EasingMode.EaseIn, Exponent = 5 };

        var fade = new DoubleAnimation(RepoAnnouncementBanner.Opacity, 0, TimeSpan.FromMilliseconds(250)) { EasingFunction = ease };
        var slide = new DoubleAnimation(RepoAnnouncementTranslate.Y, 20, TimeSpan.FromMilliseconds(250)) { EasingFunction = ease };

        Timeline.SetDesiredFrameRate(fade, fps);
        Timeline.SetDesiredFrameRate(slide, fps);

        fade.Completed += (_, _) =>
        {
            if (!_isRepoAnnouncementBannerVisible)
            {
                RepoAnnouncementBanner.BeginAnimation(OpacityProperty, null);
                RepoAnnouncementTranslate.BeginAnimation(TranslateTransform.YProperty, null);
                RepoAnnouncementBanner.Opacity = 0;
                RepoAnnouncementTranslate.Y = 20;
                RepoAnnouncementBanner.Visibility = Visibility.Collapsed;
            }
        };

        RepoAnnouncementBanner.BeginAnimation(OpacityProperty, fade);
        RepoAnnouncementTranslate.BeginAnimation(TranslateTransform.YProperty, slide);
    }

    private void RepoAnnouncementDetails_Click(object sender, RoutedEventArgs e)
    {
        var current = _activeRepoAnnouncement;
        if (current != null)
        {
            string seenId = current.Id;
            _ = Task.Run(() => RepoAnnouncementService.MarkSeen(seenId));
            SafeLauncher.TryOpenUrl(current.Url);
        }

        ShowNextRepoAnnouncement();
    }

    private void RepoAnnouncementDismiss_Click(object sender, RoutedEventArgs e)
    {
        var current = _activeRepoAnnouncement;
        if (current != null)
        {
            string seenId = current.Id;
            _ = Task.Run(() => RepoAnnouncementService.MarkSeen(seenId));
        }

        ShowNextRepoAnnouncement();
    }

    private void CancelRepoAnnouncementsFetch()
    {
        var cts = Interlocked.Exchange(ref _repoAnnouncementsCts, null);
        if (cts != null)
        {
            try { cts.Cancel(); }
            catch (Exception ex)
            {
                RuntimeLog.Warn(LogCategory, $"Failed cancelling announcement fetch: {ex.Message}");
            }
            finally { cts.Dispose(); }
        }
    }
}
