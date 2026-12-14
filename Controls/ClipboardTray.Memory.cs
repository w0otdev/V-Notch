using VNotch.Services;
using VNotch.ViewModels;

namespace VNotch.Controls;

public partial class ClipboardTray
{
    private const int IdleRetainedCardCap = 100;
    private const int IdleRetainedIconCap = 48;
    private UiScheduledTimer? _cacheReleaseTimer;
    private CancellationTokenSource? _cacheReleaseCancellation;

    private void ScheduleCacheRelease()
    {
        if (_disposed || IsVisible || _controller == null) return;
        CancelCacheRelease();
        _cacheReleaseTimer ??= CreateCacheReleaseTimer();
        _cacheReleaseTimer.Start();
    }

    private UiScheduledTimer CreateCacheReleaseTimer()
    {
        var timer = new UiScheduledTimer { Interval = TimeSpan.FromSeconds(60) };
        timer.Tick += async (_, _) =>
        {
            timer.Stop();
            if (_disposed || IsVisible || _controller == null) return;
            using var cancellation = new CancellationTokenSource();
            _cacheReleaseCancellation = cancellation;
            try
            {
                ReleaseIdleCardBitmaps();
                TrimPagedCardsOnIdle();
                FileIconProvider.TrimCache(IdleRetainedIconCap);
                await _controller.Store.TrimMemoryCachesAsync(cancellation.Token);
                ServicePrewarmer.ScheduleWorkingSetTrim();
            }
            catch (OperationCanceledException)
            {
                VNotch.Services.RuntimeLog.Debug("CLIPBOARD-TRAY", "Idle cache release cancelled.");
            }
            catch (ObjectDisposedException)
            {
                VNotch.Services.RuntimeLog.Debug("CLIPBOARD-TRAY", "Idle cache release skipped after disposal.");
            }
            catch (Exception ex)
            {
                VNotch.Services.RuntimeLog.Error("CLIPBOARD-TRAY", ex, "Idle cache release failed");
            }
            finally
            {
                if (ReferenceEquals(_cacheReleaseCancellation, cancellation))
                    _cacheReleaseCancellation = null;
            }
        };
        return timer;
    }

    private void TrimPagedCardsOnIdle()
    {
        if (_cards.Count <= IdleRetainedCardCap || _loadingMoreResults || _pendingSelectAll != null || _groupEntryId != null)
            return;
        if (Cards.SelectedItems.Count > 0)
            return;
        var scroll = FindScrollViewer(Cards);
        if (scroll != null && scroll.HorizontalOffset > 2400)
            return;

        for (int i = IdleRetainedCardCap; i < _cards.Count; i++)
            ReleaseRemovedCard(_cards[i], removeSelection: false);

        var kept = new ClipboardCardViewModel[IdleRetainedCardCap];
        for (int i = 0; i < IdleRetainedCardCap; i++)
            kept[i] = _cards[i];

        _cards.ReplaceAll(kept);
        _hasMoreResults = true;
        _nextSearchOffset = IdleRetainedCardCap;
    }

    private void ReleaseIdleCardBitmaps()
    {
        for (int i = 0; i < _cards.Count; i++)
        {
            var card = _cards[i];
            if (card.Entry.IsPersonal || card.Entry.IsSensitive)
            {
                ReleaseCardPreview(card);
            }
            else if (i >= 6)
            {
                card.Image = null;
            }
        }
    }

    private void CancelCacheRelease()
    {
        _cacheReleaseTimer?.Stop();
        _cacheReleaseCancellation?.Cancel();
        _cacheReleaseCancellation = null;
    }
}
