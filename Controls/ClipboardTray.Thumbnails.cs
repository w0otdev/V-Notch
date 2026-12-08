using System.Windows;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using VNotch.ViewModels;

namespace VNotch.Controls;

public sealed partial class ClipboardTray
{
    internal sealed record ThumbnailLoad(ClipboardCardViewModel Card, CancellationTokenSource Cancellation)
    {
        public Task Completion { get; set; } = Task.CompletedTask;
    }
    internal Dictionary<FrameworkElement, ThumbnailLoad> ThumbnailLoads => _thumbnailLoads;
    private readonly Dictionary<FrameworkElement, ThumbnailLoad> _thumbnailLoads = [];
    // Remember unsuccessful lookups too. Missing icons/corrupt images must not
    // enqueue disk/decode work on every pixel of scrolling.
    private readonly Dictionary<FrameworkElement, ClipboardCardViewModel> _completedContentLoads = [];
    private DispatcherOperation? _cardContentRefresh;
    private UiScheduledTimer? _entranceWorkTimer;

    private bool IsEntranceWorkDeferred => _entranceWorkTimer?.IsEnabled == true;

    private void DeferEntranceWork()
    {
        StopEntranceWork();
        if (AnimationConfig.ReduceMotion) return;
        // Visibility/Loaded can queue work before BeginEntrance. Cancel that work
        // as well so decoding and result reconciliation cannot interrupt the reveal.
        _cardContentRefresh?.Abort();
        _cardContentRefresh = null;
        CancelThumbnailLoads();
        CancelSearch();
        _searchTimer.Stop();
        _entranceWorkTimer ??= CreateEntranceWorkTimer();
        // Wait until the 320-400ms shell expansion / cross-fade settles before spawning
        // bitmap decodes, Win32 shell icon extraction, or dirty store reconciliation.
        _entranceWorkTimer.Interval = TimeSpan.FromMilliseconds(_cards.Count == 0 ? 340 : 420);
        _entranceWorkTimer.Start();
    }

    private UiScheduledTimer CreateEntranceWorkTimer()
    {
        var timer = new UiScheduledTimer(DispatcherPriority.Background);
        timer.Tick += (_, _) =>
        {
            timer.Stop();
            if (_disposed || _trayLeaving || !IsLoaded || !IsVisible) return;
            QueueCardContentRefresh();
            if (_queryDirty) _ = SafeAsync(RefreshAsync);
        };
        return timer;
    }

    private void StopEntranceWork() => _entranceWorkTimer?.Stop();

    private const double ViewportHysteresisMargin = 230.0;

    private bool IsCardInViewport(FrameworkElement element) => IsCardInViewportWithMargin(element, 0);

    private bool IsCardInViewportWithMargin(FrameworkElement element, double horizontalMargin)
    {
        if (_disposed || _trayLeaving || !element.IsLoaded || !element.IsVisible ||
            !Cards.IsLoaded || !Cards.IsVisible || element.ActualWidth <= 0 || element.ActualHeight <= 0)
            return false;
        if (!TryGetPositionInCards(element, out var origin)) return false;
        var viewport = new Rect(Cards.RenderSize);
        if (horizontalMargin > 0)
        {
            viewport = new Rect(
                viewport.X - horizontalMargin,
                viewport.Y,
                viewport.Width + horizontalMargin * 2,
                viewport.Height);
        }
        return new Rect(origin, element.RenderSize).IntersectsWith(viewport);
    }

    private void RefreshRealizedCardViewportVisibility()
    {
        if (_disposed || _trayLeaving || !IsLoaded || !IsVisible) return;
        foreach (var element in _realizedCardElements)
        {
            RefreshCardViewportVisibility(element, IsCardInViewport(element));
        }
    }

    private void QueueCardContentRefresh()
    {
        if (_disposed || _trayLeaving || IsEntranceWorkDeferred || _cardContentRefresh?.Status == DispatcherOperationStatus.Pending) return;
        _cardContentRefresh = Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() =>
        {
            _cardContentRefresh = null;
            if (_disposed || _trayLeaving || IsEntranceWorkDeferred || !IsLoaded || !IsVisible) return;
            // Cached containers remain IsVisible outside the clip. Only the
            // viewport should compete for the two decoding slots.
            foreach (var element in _realizedCardElements)
            {
                bool visible = IsCardInViewport(element);
                RefreshCardViewportVisibility(element, visible);
                if (visible && element.DataContext is ClipboardCardViewModel card && NeedsCardContent(element, card))
                    _ = SafeAsync(() => LoadCardContentAsync(element));
                else if (!visible && !IsCardInViewportWithMargin(element, ViewportHysteresisMargin))
                    CancelThumbnailLoad(element);
            }
        }));
    }

    protected override void OnDpiChanged(DpiScale oldDpi, DpiScale newDpi)
    {
        base.OnDpiChanged(oldDpi, newDpi);
        QueueCardContentRefresh();
    }

    private static (int Width, int Height) CardPixelTarget(FrameworkElement element)
    {
        var dpi = System.Windows.Media.VisualTreeHelper.GetDpi(element);
        return ((int)Math.Ceiling(element.ActualWidth * dpi.DpiScaleX), (int)Math.Ceiling(element.ActualHeight * dpi.DpiScaleY));
    }

    private static bool NeedsCardContent(FrameworkElement element, ClipboardCardViewModel card) =>
        card.NeedsMaskedPreviewSize ||
        (card.Entry.Kind == ClipboardKind.Image && (card.Image == null || card.PreviewTarget != CardPixelTarget(element))) ||
        (card.Entry.Kind == ClipboardKind.File && card.PreferredFileIcon == null && card.FileIcon == null) ||
        (card.PreferredSourceIcon == null && card.SourceIcon == null && card.Entry.SourceExecutable.Length != 0);

    private static (bool NeedsSourceIcon, bool NeedsFileIcon) TrySatisfyCachedIcons(ClipboardCardViewModel card)
    {
        bool needsSource = false;
        if (card.PreferredSourceIcon == null && card.SourceIcon == null && card.Entry.SourceExecutable.Length != 0)
        {
            if (FileIconProvider.TryGetCachedAppIcon(card.Entry.SourceExecutable, small: true, out var cachedSource))
            {
                if (cachedSource != null) card.SourceIcon = cachedSource;
            }
            else
            {
                needsSource = true;
            }
        }

        bool needsFile = false;
        if (card.Entry.Kind == ClipboardKind.File && card.PreferredFileIcon == null && card.FileIcon == null && !string.IsNullOrEmpty(card.FileExtension))
        {
            if (FileIconProvider.TryGetCachedExtensionIcon(card.FileExtension, small: false, out var cachedFile))
            {
                if (cachedFile != null) card.FileIcon = cachedFile;
            }
            else
            {
                needsFile = true;
            }
        }

        return (needsSource, needsFile);
    }

    private Task LoadCardContentAsync(FrameworkElement element)
    {
        if (_disposed || _trayLeaving || IsEntranceWorkDeferred) return Task.CompletedTask;
        if (element.DataContext is not ClipboardCardViewModel card || !_realizedCardElements.Contains(element) ||
            !IsCardInViewport(element)) return Task.CompletedTask;
        var controller = _controller;
        if (controller == null || card.Entry.IsPersonal && !controller.Store.IsPersonalUnlocked) return Task.CompletedTask;
        if (!NeedsCardContent(element, card)) return Task.CompletedTask;
        if (_completedContentLoads.TryGetValue(element, out var completed) && ReferenceEquals(completed, card) &&
            (card.Entry.Kind != ClipboardKind.Image || card.PreviewTarget == CardPixelTarget(element)))
            return Task.CompletedTask;
        var (needsSourceIcon, needsFileIcon) = TrySatisfyCachedIcons(card);
        bool needsImageDecode = card.Entry.Kind == ClipboardKind.Image && (card.Image == null || card.PreviewTarget != CardPixelTarget(element));
        if (!card.NeedsMaskedPreviewSize && !needsImageDecode && !needsSourceIcon && !needsFileIcon)
        {
            _completedContentLoads[element] = card;
            return Task.CompletedTask;
        }
        if (_thumbnailLoads.TryGetValue(element, out var existing) && ReferenceEquals(existing.Card, card)) return existing.Completion;
        CancelThumbnailLoad(element);
        CancellationTokenSource linkedCts;
        try { linkedCts = CancellationTokenSource.CreateLinkedTokenSource(_contentLifetime.Token); }
        catch (ObjectDisposedException) { return Task.CompletedTask; }
        var load = new ThumbnailLoad(card, linkedCts);
        _thumbnailLoads.Add(element, load);
        load.Completion = LoadThumbnailAsync(element, load, controller);
        return load.Completion;
    }

    private async Task LoadThumbnailAsync(FrameworkElement element, ThumbnailLoad load, ClipboardHistoryController controller)
    {
        var card = load.Card;
        var cancellation = load.Cancellation.Token;
        bool acquired = false;
        (int Width, int Height)? attemptedTarget = null;
        bool IsCurrent() => !_disposed && !cancellation.IsCancellationRequested && IsCardInViewport(element)
            && _realizedCardElements.Contains(element) && ReferenceEquals(element.DataContext, card)
            && (!card.Entry.IsPersonal || controller.Store.IsPersonalUnlocked);
        try
        {
            await _thumbnailSlots.WaitAsync(cancellation);
            acquired = true;
            if (!IsCurrent()) return;
            await card.PrepareMaskedPreviewAsync(controller.Store, cancellation);
            if (!IsCurrent()) return;
            var (needsSourceIcon, needsFileIcon) = TrySatisfyCachedIcons(card);
            if (needsSourceIcon)
            {
                var icon = await Task.Run(() => FileIconProvider.GetAppIcon(card.Entry.SourceExecutable), cancellation);
                if (!IsCurrent()) return;
                if (icon != null) card.SourceIcon = icon;
            }
            if (needsFileIcon)
            {
                var icon = await Task.Run(() => FileIconProvider.GetExtensionIcon(card.FileExtension, small: false), cancellation);
                if (!IsCurrent()) return;
                if (icon != null) card.FileIcon = icon;
            }
            if (card.Entry.Kind != ClipboardKind.Image || !IsCurrent()) return;
            var target = CardPixelTarget(element);
            if (card.Image != null && card.PreviewTarget == target) return;
            attemptedTarget = target;
            var image = await controller.Store.GetImagePreviewAsync(card.Entry.Id, cancellation, target);
            if (IsCurrent()) card.Image = image;
        }
        catch (Exception ex) when (ex is OperationCanceledException or ObjectDisposedException) { /* Intentionally ignored. */ }
        catch (Exception ex) when (IsContentError(ex)) { /* Intentionally ignored. */ }
        finally
        {
            if (IsCurrent())
            {
                _completedContentLoads[element] = card;
                if (attemptedTarget is { } target)
                {
                    card.PreviewTarget = target;
                    if (target != CardPixelTarget(element)) QueueCardContentRefresh();
                }
            }
            if (_thumbnailLoads.TryGetValue(element, out var current) && ReferenceEquals(current, load))
                _thumbnailLoads.Remove(element);
            if (acquired)
            {
                try { _thumbnailSlots.Release(); }
                catch (ObjectDisposedException) { /* Intentionally ignored. */ }
            }
            load.Cancellation.Dispose();
        }
    }

    internal static BitmapSource CreateBitmap(byte[] bytes)
    {
        const int MaxPreviewEdge = 420;
        using var stream = new System.IO.MemoryStream(bytes, writable: false);
        var probe = BitmapDecoder.Create(stream, BitmapCreateOptions.DelayCreation, BitmapCacheOption.None);
        int decodeWidth = 0;
        int decodeHeight = 0;
        if (probe.Frames.Count > 0)
        {
            int pw = probe.Frames[0].PixelWidth;
            int ph = probe.Frames[0].PixelHeight;
            if (pw > MaxPreviewEdge || ph > MaxPreviewEdge)
            {
                if (pw >= ph) decodeWidth = MaxPreviewEdge;
                else decodeHeight = MaxPreviewEdge;
            }
        }
        stream.Position = 0;
        var image = new System.Windows.Media.Imaging.BitmapImage();
        image.BeginInit();
        image.CacheOption = System.Windows.Media.Imaging.BitmapCacheOption.OnLoad;
        if (decodeWidth > 0) image.DecodePixelWidth = decodeWidth;
        else if (decodeHeight > 0) image.DecodePixelHeight = decodeHeight;
        image.StreamSource = stream;
        image.EndInit();
        image.Freeze();
        return image;
    }

    private void CancelThumbnailLoad(FrameworkElement element)
    {
        _completedContentLoads.Remove(element);
        if (_thumbnailLoads.Remove(element, out var load))
        {
            try { load.Cancellation.Cancel(); }
            catch (ObjectDisposedException) { /* Intentionally ignored. */ }
        }
        // The task owns disposal until its worker has released the slot and wiped private bytes.
    }

    private void CancelThumbnailLoads(bool personalOnly = false)
    {
        foreach (var pair in _completedContentLoads.ToArray())
            if (!personalOnly || pair.Value.Entry.IsPersonal) _completedContentLoads.Remove(pair.Key);
        foreach (var pair in _thumbnailLoads.ToArray())
            if (!personalOnly || pair.Value.Card.Entry.IsPersonal) CancelThumbnailLoad(pair.Key);
    }

}
