using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public sealed partial class ClipboardTray
{
    // Shared duration scale: input, state changes, and entrance travel.
    private const int MotionFast = 120;
    private const int MotionStandard = 180;
    private const int MotionEntrance = 380;
    private const int MotionReflow = 240;
    private static readonly CubicEase TrayEase = CreateTrayEase();
    private static CubicEase CreateTrayEase()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        ease.Freeze();
        return ease;
    }

    internal bool AnimateResults { get => _animateResults; set => _animateResults = value; }
    private bool _animateResults = true;
    private int _motionVersion;
    internal bool IsLeaving => _trayLeaving;
    internal int EntranceStaggerVersion => _entranceStaggerVersion;
    private bool _trayLeaving;
    private bool _entranceWasHidden = true;
    private int _entranceStaggerVersion;
    private int _entranceBaseDelay = 60;
    private readonly HashSet<ListBoxItem> _entranceAnimatedContainers = [];
    private readonly Dictionary<FrameworkElement, object> _dismissingLayers = [];
    private bool _trayDropBorderVisible = true;
    private int _trayDropBorderMotionVersion;

    private void InitializeComponentMotion()
    {
        foreach (var panel in new FrameworkElement[] { LockPanel, ApprovalPanel, DetailPanel, EmptyText, EmptyDropSilhouette, StatusPanel, DeleteConfirmationPanel, LabelEditorPanel })
            panel.IsVisibleChanged += (_, _) =>
            {
                if (panel.IsVisible && !_disposed && !_trayLeaving)
                {
                    bool fullScrim = IsFullBleedScrim(panel);
                    AnimateLayer(panel, true, 0, true, driftY: fullScrim ? 0 : 6);
                    if (panel == DeleteConfirmationPanel) AnimateModalCardDrift(DeleteConfirmationBorder, entering: true, fresh: true);
                }
                if (panel == LockPanel && panel.IsVisible) QueuePasscodeFocus();
            };
    }

    private static bool IsFullBleedScrim(FrameworkElement element)
        => element.Name is "DeleteConfirmationPanel" or "LabelEditorPanel";

    private static void AnimateModalCardDrift(FrameworkElement card, bool entering, bool fresh, int delay = 0, int customDuration = 0)
    {
        if (AnimationConfig.ReduceMotion)
        {
            card.RenderTransform = Transform.Identity;
            return;
        }
        double fromY = fresh ? (entering ? 6 : 0) : (card.RenderTransform?.Value.OffsetY ?? 0);
        double toY = entering ? 0 : 6;
        var translate = new TranslateTransform(0, toY);
        card.RenderTransform = translate;
        if (Math.Abs(fromY - toY) <= 1e-6) return;
        int duration = customDuration > 0 ? customDuration : (entering ? MotionEntrance : MotionStandard);
        translate.BeginAnimation(TranslateTransform.YProperty, CreateLayerAnimation(fromY, toY, delay, duration), HandoffBehavior.SnapshotAndReplace);
    }

    private void QueuePasscodeFocus()
    {
        Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Input, new Action(() =>
        {
            if (_disposed || _trayLeaving || !IsLoaded || !IsVisible || _category != "Personal" ||
                _controller?.Store.IsPersonalUnlocked == true || !LockPanel.IsHitTestVisible ||
                !PasscodeBox.IsVisible || DetailPanel.IsVisible || ApprovalPanel.IsVisible) return;
            Window.GetWindow(this)?.Activate();
            PasscodeBox.Focus();
            Keyboard.Focus(PasscodeBox);
        }));
    }

    private bool _searchHasText;

    private void UpdateSearchMotion()
    {
        bool hasText = SearchBox.Text.Length != 0;
        bool changed = hasText != _searchHasText;
        _searchHasText = hasText;
        if (hasText) ShowTransientLayer(ClearSearchButton);
        else DismissTransientLayer(ClearSearchButton);
        if (!changed || !IsLoaded || !IsVisible || _trayLeaving) return;
        // Keep the input and caret steady when a query starts or clears.
        if (hasText) AnimateLayer(ClearSearchButton, true, 0, true, MotionStandard, 3);
    }

    private void UpdateEmptyMessage(bool visible, string message)
    {
        if (!visible)
        {
            DismissTransientLayer(EmptyText);
            return;
        }
        bool changed = EmptyText.Text != message;
        bool alreadyVisible = EmptyText.IsVisible;
        EmptyText.Text = message;
        ShowTransientLayer(EmptyText);
        // IsVisibleChanged handles first appearance; changing the query while
        // results stay empty needs its own transition.
        if (changed && alreadyVisible && !_trayLeaving && !_disposed)
            AnimateLayer(EmptyText, true, 0, true, MotionStandard, 4);
    }

    public void BeginEntrance() => BeginEntrance(null);

    internal void BeginEntrance(Action? searchEntranceCompleted)
    {
        bool reversing = _trayLeaving && !_entranceWasHidden && IsVisible && Opacity > 0.01;
        _entranceWasHidden = false;
        _trayLeaving = false;
        ++_motionVersion;
        DeferEntranceWork();
        // The view entrance already owns the row fade; do not restart it when
        // the initial asynchronous search finishes.
        _animateResults = false;

        // Fluid, organic Apple waterfall fade:
        // Header components land first with subtle upward drift.
        AnimateLayer(SearchSurface, true, 0, !reversing, 300, 6, searchEntranceCompleted);
        if (ToolbarSurface.Visibility == Visibility.Visible) AnimateLayer(ToolbarSurface, true, 20, !reversing, 300, 6);
        // Category pill track slides in right after the header.
        AnimateLayer(CategoryScroll, true, 40, !reversing, 320, 8);

        // Stagger individual cards for a premium cascading entrance instead of
        // fading the entire ListBox as a single block. Each realized card will
        // pick up a progressive delay in CardContainer_Loaded / StaggerEntranceCards.
        if (!reversing && !AnimationConfig.ReduceMotion)
        {
            _entranceStaggerVersion = _motionVersion;
            _entranceAnimatedContainers.Clear();
            // Make the container itself visible immediately so individual items
            // can control their own opacity independently.
            Cards.BeginAnimation(OpacityProperty, null);
            Cards.Opacity = 1;
            Cards.RenderTransform = Transform.Identity;
            StaggerEntranceCards();

            int version = _motionVersion;
            if (_entranceAnimatedContainers.Count == 0 && _cards.Count > 0)
            {
                Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Loaded, new Action(() =>
                {
                    if (!_disposed && !_trayLeaving && _entranceStaggerVersion == version)
                        StaggerEntranceCards();
                }));
            }
            _ = SafeAsync(async () =>
            {
                await Task.Delay(800, _contentLifetime.Token);
                if (_entranceStaggerVersion == version)
                {
                    _entranceStaggerVersion = 0;
                    _entranceAnimatedContainers.Clear();
                }
            });
        }
        else
        {
            _entranceStaggerVersion = 0;
            _entranceAnimatedContainers.Clear();
            AnimateLayer(Cards, true, 60, !reversing, 360, 10);
        }

        foreach (var panel in new FrameworkElement[] { LockPanel, ApprovalPanel, DetailPanel, EmptyText, EmptyDropSilhouette, StatusPanel, DeleteConfirmationPanel, LabelEditorPanel })
            if (panel.IsVisible)
            {
                bool fullScrim = IsFullBleedScrim(panel);
                AnimateLayer(panel, true, 60, !reversing, 360, driftY: fullScrim ? 0 : 10);
                if (panel == DeleteConfirmationPanel) AnimateModalCardDrift(DeleteConfirmationBorder, entering: true, fresh: !reversing, delay: 60, customDuration: 360);
            }
        if (LockPanel.IsVisible) QueuePasscodeFocus();
        if (_trayDropBorderVisible) AnimateTrayDropBorder(true, !reversing);
        UpdateEdgeFade(Cards);
    }

    /// <summary>
    /// Lightweight entrance path when switching from another already-expanded notch tab:
    /// <see cref="VNotch.Presenters.NotchContentTransitionPresenter"/> already slides and cross-fades
    /// <c>SecondaryContent</c> as a single flat layer, so we settle inner layers at resting state
    /// instead of stacking 20+ nested push-opacity clocks and vertical spring animations.
    /// </summary>
    internal void PrepareForViewSwitchEntrance()
    {
        _entranceWasHidden = false;
        _trayLeaving = false;
        ++_motionVersion;
        _entranceStaggerVersion = 0;
        _entranceAnimatedContainers.Clear();
        DeferEntranceWork();
        _animateResults = false;

        ResetLayerForViewSwitch(SearchSurface);
        if (ToolbarSurface.Visibility == Visibility.Visible) ResetLayerForViewSwitch(ToolbarSurface);
        ResetLayerForViewSwitch(CategoryScroll);
        ResetLayerForViewSwitch(Cards);

        foreach (var item in _selectionContainers)
            ResetCardMotion(item);
        foreach (var element in _realizedCardElements)
            RefreshCardViewportVisibility(element, IsCardInViewport(element), instant: true);

        foreach (var panel in new FrameworkElement[] { LockPanel, ApprovalPanel, DetailPanel, EmptyText, EmptyDropSilhouette, StatusPanel, DeleteConfirmationPanel, LabelEditorPanel })
        {
            if (panel.IsVisible)
            {
                ResetLayerForViewSwitch(panel);
                if (panel == DeleteConfirmationPanel) DeleteConfirmationBorder.RenderTransform = Transform.Identity;
            }
        }

        if (LockPanel.IsVisible) QueuePasscodeFocus();
        if (_trayDropBorderVisible && TrayDropBorder != null)
        {
            ++_trayDropBorderMotionVersion;
            TrayDropBorder.BeginAnimation(OpacityProperty, null);
            TrayDropBorder.Opacity = 1;
            TrayDropBorder.Visibility = Visibility.Visible;
        }

        UpdateEdgeFade(Cards);
    }

    private static void ResetLayerForViewSwitch(FrameworkElement element)
    {
        bool ownsOpacity = element.ReadLocalValue(OpacityProperty) is double;
        element.BeginAnimation(OpacityProperty, null);
        if (ownsOpacity) element.Opacity = 1;
        element.RenderTransform = Transform.Identity;
    }

    public void BeginExit()
    {
        CancelCategoryReorder();
        CloseLabelEditor(immediately: true);
        CancelPendingPersonalDrop(); ResolveDeleteConfirmation(false, immediately: true); ClearStatus(immediately: true);
        CancelCardPositionAnimation();
        _trayLeaving = true;
        StopEntranceWork();
        CancelThumbnailLoads();
        AnimateTrayDropBorder(false);
        _entranceStaggerVersion = 0;
        _entranceAnimatedContainers.Clear();
        ++_motionVersion;
        AnimateLayer(Cards, false, 0);
        AnimateLayer(CategoryScroll, false, 20);
        AnimateLayer(SearchSurface, false, 40);
        if (ToolbarSurface.Visibility == Visibility.Visible) AnimateLayer(ToolbarSurface, false, 40);
        foreach (var panel in new FrameworkElement[] { LockPanel, ApprovalPanel, DetailPanel, EmptyText, EmptyDropSilhouette })
            if (panel.IsVisible) AnimateLayer(panel, false, 0);
    }

    private void ShowTransientLayer(FrameworkElement element)
    {
        bool reversing = _dismissingLayers.Remove(element);
        element.IsHitTestVisible = true;
        if (element == LockPanel) element.IsEnabled = true;
        if (element.Visibility != Visibility.Visible) element.Visibility = Visibility.Visible;
        else if (reversing)
        {
            AnimateLayer(element, true, 0, driftY: IsFullBleedScrim(element) ? 0 : 6);
            if (element == DeleteConfirmationPanel) AnimateModalCardDrift(DeleteConfirmationBorder, entering: true, fresh: false);
        }
        if (element == LockPanel && reversing) QueuePasscodeFocus();
    }

    private void DismissTransientLayer(FrameworkElement element, Action? completed = null, bool immediately = false)
    {
        if (immediately || _disposed || !element.IsVisible || _trayLeaving)
        {
            _dismissingLayers.Remove(element);
            element.Visibility = Visibility.Collapsed;
            ResetCardMotion(element);
            completed?.Invoke();
            return;
        }
        if (_dismissingLayers.ContainsKey(element)) return;
        var dismissal = new object();
        _dismissingLayers[element] = dismissal;
        element.IsHitTestVisible = false;
        if (element == LockPanel) element.IsEnabled = false;
        if (element == DeleteConfirmationPanel) AnimateModalCardDrift(DeleteConfirmationBorder, entering: false, fresh: false);
        AnimateLayer(element, false, 0, driftY: IsFullBleedScrim(element) ? 0 : 6, completed: () =>
        {
            // A newer message or confirmation may have reversed this fade.
            if (!_dismissingLayers.TryGetValue(element, out var current) || !ReferenceEquals(current, dismissal)) return;
            _dismissingLayers.Remove(element);
            element.Visibility = Visibility.Collapsed;
            ResetCardMotion(element);
            completed?.Invoke();
        });
    }

    internal static void AnimateLayer(FrameworkElement element, bool entering, int delay, bool fresh = false, int customDuration = 0, double driftY = 6, Action? completed = null)
    {
        // PIN entry responds immediately; exits retain the panel until the fade finishes.
        bool personalLock = element.Name == "LockPanel";
        if (personalLock) { delay = 0; customDuration = entering ? 380 : 280; driftY = 6; }
        else if (IsFullBleedScrim(element)) { driftY = 0; }
        var rendered = element.RenderTransform?.Value ?? Matrix.Identity;
        double opacity = fresh ? 0 : element.Opacity;
        double x = fresh ? 0 : rendered.OffsetX;
        double y = fresh ? driftY : rendered.OffsetY;
        // Explicit local values belong to the layer lifecycle. Leave styles and
        // bindings in control of stateful surfaces such as the disabled search box.
        bool ownsOpacity = element.ReadLocalValue(OpacityProperty) is double;
        double restingOpacity = ownsOpacity ? 1 : (double)element.GetAnimationBaseValue(OpacityProperty);
        double targetOpacity = entering ? restingOpacity : 0;
        double targetY = entering || AnimationConfig.ReduceMotion ? 0 : driftY;
        element.BeginAnimation(OpacityProperty, null);
        // Base values always describe the settled layout. Detaching or replacing
        // any clock must never restore a stale entrance offset.
        if (ownsOpacity) element.Opacity = targetOpacity;
        var translate = new TranslateTransform(0, targetY);
        element.RenderTransform = translate;
        int defaultDuration = entering ? MotionEntrance : MotionStandard;
        int fullDuration = customDuration > 0 ? customDuration : defaultDuration;
        int duration = AnimationConfig.ReduceMotion ? 80 : fullDuration;
        var fade = CreateLayerAnimation(opacity, targetOpacity, AnimationConfig.ReduceMotion ? 0 : delay, duration);
        if (!entering && !ownsOpacity) fade.FillBehavior = FillBehavior.HoldEnd;
        if (personalLock)
        {
            for (int i = 0; i < fade.KeyFrames.Count; i++)
            {
                if (fade.KeyFrames[i] is EasingDoubleKeyFrame frame)
                    frame.EasingFunction = TrayMotion.EaseOut;
            }
        }
        if (completed != null) fade.Completed += (_, _) => completed();
        element.BeginAnimation(OpacityProperty, fade, HandoffBehavior.SnapshotAndReplace);
        if (AnimationConfig.ReduceMotion)
        {
            return;
        }
        if (x != 0)
            translate.BeginAnimation(TranslateTransform.XProperty, CreateLayerAnimation(x, 0, delay, duration), HandoffBehavior.SnapshotAndReplace);
        if (Math.Abs(y - targetY) > 1e-6)
            translate.BeginAnimation(TranslateTransform.YProperty, CreateLayerAnimation(y, targetY, delay, duration), HandoffBehavior.SnapshotAndReplace);
    }

    private static DoubleAnimationUsingKeyFrames CreateLayerAnimation(double from, double to, int delay, int duration)
    {
        var animation = new DoubleAnimationUsingKeyFrames { FillBehavior = FillBehavior.Stop };
        animation.KeyFrames.Add(new DiscreteDoubleKeyFrame(from, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        if (delay > 0)
            animation.KeyFrames.Add(new DiscreteDoubleKeyFrame(from, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(delay))));
        animation.KeyFrames.Add(new EasingDoubleKeyFrame(to, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(delay + duration)),
            TrayEase));
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        return animation;
    }

    private static void AnimateValue(Animatable target, DependencyProperty property, double value, int milliseconds)
    {
        double current = (double)target.GetValue(property);
        target.BeginAnimation(property, null);
        target.SetValue(property, value);
        if (AnimationConfig.ReduceMotion || Math.Abs(current - value) < 0.001) return;
        var animation = new DoubleAnimation(current, value, TimeSpan.FromMilliseconds(milliseconds))
        {
            EasingFunction = TrayEase,
            FillBehavior = FillBehavior.Stop
        };
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        target.BeginAnimation(property, animation, HandoffBehavior.SnapshotAndReplace);
    }

    private void Button_PointerDown(object sender, MouseButtonEventArgs e) => SetButtonScale(sender, 0.96, MotionFast);
    private void Button_PointerUp(object sender, MouseButtonEventArgs e) => SetButtonScale(sender, 1, MotionStandard);
    private void Button_PointerLeave(object sender, MouseEventArgs e) => SetButtonScale(sender, 1, MotionStandard);
    private void Button_KeyDown(object sender, KeyEventArgs e)
    {
        if (!e.IsRepeat && e.Key is Key.Space or Key.Enter) SetButtonScale(sender, 0.96, MotionFast);
    }
    private void Button_KeyUp(object sender, KeyEventArgs e)
    {
        if (e.Key is Key.Space or Key.Enter) SetButtonScale(sender, 1, MotionStandard);
    }
    private void Button_Reset(object sender, RoutedEventArgs e) => SetButtonScale(sender, 1, MotionStandard);
    private void GroupChoice_Motion(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement { IsLoaded: true } element) return;
        AnimateCardPress(element, false);
        if (!AnimationConfig.ReduceMotion && element.RenderTransform is ScaleTransform scale)
        {
            scale.ScaleX = scale.ScaleY = 0.96;
            AnimateValue(scale, ScaleTransform.ScaleXProperty, 1, MotionStandard);
            AnimateValue(scale, ScaleTransform.ScaleYProperty, 1, MotionStandard);
        }
    }
    private static void SetButtonScale(object sender, double value, int duration)
    {
        if (sender is not Button button) return;
        if (AnimationConfig.ReduceMotion) value = 1;
        ScaleTransform scale;
        if (button.RenderTransform is ScaleTransform single)
        {
            scale = single.IsFrozen ? single.CloneCurrentValue() : single;
            if (!ReferenceEquals(scale, single)) button.RenderTransform = scale;
        }
        else if (button.RenderTransform is TransformGroup group)
        {
            if (group.IsFrozen) button.RenderTransform = group = group.CloneCurrentValue();
            ScaleTransform? foundScale = null;
            for (int i = 0; i < group.Children.Count; i++)
            {
                if (group.Children[i] is ScaleTransform candidate)
                {
                    foundScale = candidate;
                    break;
                }
            }
            scale = foundScale ?? new ScaleTransform(1, 1);
            if (!group.Children.Contains(scale)) group.Children.Insert(0, scale);
            else if (scale.IsFrozen)
            {
                int index = group.Children.IndexOf(scale);
                group.Children[index] = scale = scale.CloneCurrentValue();
            }
        }
        else
        {
            // Header/clear buttons can still be translating in from their entrance.
            var existing = button.RenderTransform;
            scale = new ScaleTransform(1, 1);
            var transforms = new TransformGroup { Children = { scale } };
            if (existing != null && !ReferenceEquals(existing, Transform.Identity)) transforms.Children.Add(existing);
            button.RenderTransform = transforms;
            button.RenderTransformOrigin = new Point(0.5, 0.5);
        }
        if (!button.IsLoaded || !button.IsVisible || !button.IsEnabled || !SystemParameters.ClientAreaAnimation)
        {
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            scale.ScaleX = scale.ScaleY = 1;
            return;
        }
        AnimateValue(scale, ScaleTransform.ScaleXProperty, value, duration);
        AnimateValue(scale, ScaleTransform.ScaleYProperty, value, duration);
    }

    private readonly HashSet<Guid> _arrivingCards = [];
    internal Dictionary<Guid, double>? PendingCardPositions => _pendingCardPositions;
    private Dictionary<Guid, double>? _pendingCardPositions;
    private Dictionary<Guid, (double X, Transform Motion)>? _capturedCardLayouts;
    private Dictionary<Guid, (double X, Transform Motion)>? _pendingCardLayouts;

    // Recycled containers can be detached from Cards or from any
    // PresentationSource; TranslatePoint throws in that state.
    private bool TryGetPositionInCards(UIElement element, out Point point)
    {
        point = default;
        if (!Cards.IsAncestorOf(element) || PresentationSource.FromVisual(element) == null) return false;
        try { point = element.TranslatePoint(new Point(), Cards); return true; }
        catch (InvalidOperationException) { return false; }
    }

    internal Dictionary<Guid, double> CaptureCardPositions()
    {
        var positions = new Dictionary<Guid, double>();
        _capturedCardLayouts = null;
        if (_animateResults || AnimationConfig.ReduceMotion || !Cards.IsLoaded) return positions;
        _capturedCardLayouts = [];
        double scrollOffset = FindScrollViewer(Cards)?.HorizontalOffset ?? 0;
        foreach (var item in _selectionContainers)
            if (item.IsVisible && item.DataContext is VNotch.ViewModels.ClipboardCardViewModel card &&
                TryGetPositionInCards(item, out var origin))
            {
                positions[card.Entry.Id] = origin.X + scrollOffset;
                _capturedCardLayouts[card.Entry.Id] =
                    (positions[card.Entry.Id] - item.RenderTransform.Value.OffsetX, item.RenderTransform);
            }
        return positions;
    }

    internal void AnimateCardPositions(Dictionary<Guid, double> positions)
    {
        var layouts = _capturedCardLayouts;
        CancelCardPositionAnimation();
        if (positions.Count == 0 || _disposed || _trayLeaving || !IsLoaded) return;
        _pendingCardPositions = positions;
        _pendingCardLayouts = layouts;
        Cards.LayoutUpdated += ApplyCardPositionsAfterLayout;
    }

    private void ApplyCardPositionsAfterLayout(object? sender, EventArgs e)
    {
        if (!Cards.IsMeasureValid || !Cards.IsArrangeValid) return;
        // The ListBox can be valid while its virtualizing items host still has
        // the old slot positions. Wait for that host before measuring the move.
        foreach (var item in _selectionContainers)
            if (item.IsVisible && VisualTreeHelper.GetParent(item) is UIElement host &&
                (!host.IsMeasureValid || !host.IsArrangeValid)) return;
        var positions = _pendingCardPositions;
        var layouts = _pendingCardLayouts;
        CancelCardPositionAnimation();
        if (positions == null || _disposed || _trayLeaving || !IsVisible || AnimationConfig.ReduceMotion) return;
        double scrollOffset = FindScrollViewer(Cards)?.HorizontalOffset ?? 0;
        foreach (var item in _selectionContainers)
        {
            if (!item.IsVisible || item.DataContext is not VNotch.ViewModels.ClipboardCardViewModel card ||
                !positions.TryGetValue(card.Entry.Id, out double previous) ||
                !TryGetPositionInCards(item, out var origin)) continue;
            var rendered = item.RenderTransform.Value;
            (double X, Transform Motion) previousLayout = default;
            bool hasPrevLayout = layouts != null && layouts.TryGetValue(card.Entry.Id, out previousLayout);
            byte sameTransform = hasPrevLayout && ReferenceEquals(item.RenderTransform, previousLayout.Motion) ? (byte)1 : (byte)0;

            var reflowReq = new M08Native.VnClipboardReflowRequest
            {
                OriginX = origin.X,
                RenderedOffsetX = rendered.OffsetX,
                ScrollOffset = scrollOffset,
                PreviousX = previous,
                PreviousLayoutX = hasPrevLayout ? previousLayout.X : 0.0,
                HasPreviousLayout = hasPrevLayout ? (byte)1 : (byte)0,
                SameTransform = sameTransform,
            };
            var reflowOut = M08Native.EvalMotionReflow(ref reflowReq);

            // Metadata-only refreshes must not restart an in-flight slide.
            if (reflowOut.ShouldAnimate == 0) continue;

            var translate = new TranslateTransform(reflowOut.OffsetX, rendered.OffsetY);
            item.RenderTransform = translate;
            AnimateCardValue(translate, TranslateTransform.XProperty, reflowOut.OffsetX, 0, MotionReflow);
            AnimateCardValue(translate, TranslateTransform.YProperty, rendered.OffsetY, 0, MotionReflow);
        }
    }

    private void CancelCardPositionAnimation()
    {
        Cards.LayoutUpdated -= ApplyCardPositionsAfterLayout;
        _pendingCardPositions = null;
        _pendingCardLayouts = null;
        _capturedCardLayouts = null;
    }

    private void RecordArrivingCards(IReadOnlyList<VNotch.Models.ClipboardEntry> entries)
    {
        var existing = _cards.ById;
        Span<Guid> arriving = stackalloc Guid[33];
        int arrivingCount = 0;
        for (int i = 0; i < entries.Count; i++)
        {
            var id = entries[i].Id;
            if (!existing.ContainsKey(id))
            {
                arriving[arrivingCount++] = id;
                if (arrivingCount > 32) break;
            }
        }
        if (arrivingCount <= 32)
        {
            for (int i = 0; i < arrivingCount; i++)
                _arrivingCards.Add(arriving[i]);
        }
    }

    private async Task AnimateCollectionChangesAsync(IReadOnlyList<VNotch.Models.ClipboardEntry> entries, CancellationToken cancellation)
    {
        if (_animateResults || _trayLeaving || AnimationConfig.ReduceMotion) return;
        // Large replacements and later viewport arrivals already have a content
        // entrance. Keep the extra insertion animation for small live updates.
        RecordArrivingCards(entries);

        List<(ListBoxItem Item, Guid EntryId)>? removing = null;
        foreach (var item in _selectionContainers)
        {
            if (!item.IsVisible || item.DataContext is not VNotch.ViewModels.ClipboardCardViewModel card || ContainsEntryId(entries, card.Entry.Id)) continue;
            AnimateCardLifecycle(item, entering: false);
            removing ??= new List<(ListBoxItem Item, Guid EntryId)>();
            removing.Add((item, card.Entry.Id));
        }
        if (removing is { Count: > 0 })
        {
            try
            {
                // Survivors move once, after reconciliation, from their last
                // rendered positions. Moving them before layout creates a second
                // slide when the actual item slots change.
                await Task.Delay(160, cancellation);
            }
            catch (OperationCanceledException)
            {
                foreach (var (item, entryId) in removing)
                    if (item.DataContext is VNotch.ViewModels.ClipboardCardViewModel card && card.Entry.Id == entryId)
                    {
                        // Reverse from the rendered state instead of flashing back to opaque.
                        AnimateCardLifecycle(item, entering: true);
                    }
                throw;
            }
            // Keep completed exits hidden until reconciliation removes them.
            // Container cleanup resets motion before a recycled card is reused.
        }
    }

    private static void AnimateCardLifecycle(FrameworkElement element, bool entering, bool fresh = false)
    {
        var rendered = element.RenderTransform.Value;
        double opacity = fresh ? 0 : element.Opacity;
        double targetOpacity = entering ? 1 : 0;
        int activeDuration = entering ? 260 : 160;
        int duration = AnimationConfig.ReduceMotion ? 80 : activeDuration;
        element.BeginAnimation(OpacityProperty, null);
        element.Opacity = targetOpacity;
        var fade = new DoubleAnimation(opacity, targetOpacity, TimeSpan.FromMilliseconds(duration))
        { EasingFunction = TrayMotion.EaseOut, FillBehavior = FillBehavior.Stop };
        Timeline.SetDesiredFrameRate(fade, AnimationConfig.TargetFps);
        element.BeginAnimation(OpacityProperty, fade);
        if (AnimationConfig.ReduceMotion)
        {
            element.RenderTransform = Transform.Identity;
            return;
        }

        double targetScale = entering ? 1 : 0.96;
        double targetY = entering ? 0 : 6;
        var scale = new ScaleTransform(targetScale, targetScale);
        var translate = new TranslateTransform(0, targetY);
        element.RenderTransformOrigin = new Point(0.5, 0.5);
        element.RenderTransform = new TransformGroup { Children = { scale, translate } };
        AnimateCardValue(scale, ScaleTransform.ScaleXProperty, fresh ? 0.96 : rendered.M11, targetScale, duration);
        AnimateCardValue(scale, ScaleTransform.ScaleYProperty, fresh ? 0.96 : rendered.M22, targetScale, duration);
        AnimateCardValue(translate, TranslateTransform.XProperty, fresh ? 0 : rendered.OffsetX, 0, duration);
        AnimateCardValue(translate, TranslateTransform.YProperty, fresh ? 8 : rendered.OffsetY, targetY, duration);
    }

    private static void AnimateCardValue(Animatable target, DependencyProperty property, double from, double to, int duration)
    {
        target.SetValue(property, to);
        if (AnimationConfig.ReduceMotion || Math.Abs(from - to) < 1e-6)
        {
            target.BeginAnimation(property, null);
            return;
        }
        var animation = new DoubleAnimation(from, to, TimeSpan.FromMilliseconds(duration))
        { EasingFunction = TrayMotion.EaseOut, FillBehavior = FillBehavior.Stop };
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        target.BeginAnimation(property, animation, HandoffBehavior.SnapshotAndReplace);
    }

    private static readonly BackEase CardJumpSpring = CreateCardJumpSpring();
    private static BackEase CreateCardJumpSpring()
    {
        var ease = new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.28 };
        ease.Freeze();
        return ease;
    }

    private static void AnimateCardJumpEntrance(FrameworkElement element, int delay)
    {
        element.BeginAnimation(OpacityProperty, null);
        element.Opacity = 1;
        var translate = new TranslateTransform(0, 0);
        element.RenderTransform = translate;
        int fadeDuration = AnimationConfig.ReduceMotion ? 80 : 280;
        int jumpDuration = AnimationConfig.ReduceMotion ? 80 : 400;
        int actualDelay = AnimationConfig.ReduceMotion ? 0 : delay;
        var fade = CreateLayerAnimation(0, 1, actualDelay, fadeDuration);
        element.BeginAnimation(OpacityProperty, fade, HandoffBehavior.SnapshotAndReplace);
        if (AnimationConfig.ReduceMotion) return;

        var jump = new DoubleAnimationUsingKeyFrames { FillBehavior = FillBehavior.Stop };
        jump.KeyFrames.Add(new DiscreteDoubleKeyFrame(18, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        if (actualDelay > 0)
            jump.KeyFrames.Add(new DiscreteDoubleKeyFrame(18, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(actualDelay))));
        jump.KeyFrames.Add(new EasingDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(actualDelay + jumpDuration)), CardJumpSpring));
        Timeline.SetDesiredFrameRate(jump, AnimationConfig.TargetFps);
        translate.BeginAnimation(TranslateTransform.YProperty, jump, HandoffBehavior.SnapshotAndReplace);
    }

    private void StaggerEntranceCards(int baseDelay = 60)
    {
        _entranceBaseDelay = baseDelay;
        // Animate cards that are already realized in the virtualizing panel from left to right.
        // Cards loaded later during this entrance will be caught by CardContainer_Loaded.
        var candidateSet = new HashSet<ListBoxItem>();
        var candidateList = new List<ListBoxItem>(16);
        foreach (var item in _selectionContainers)
        {
            if ((item.IsLoaded || item.IsVisible) && candidateSet.Add(item))
                candidateList.Add(item);
        }
        int count = Math.Min(_cards.Count, 16);
        for (int i = 0; i < count; i++)
        {
            if (Cards.ItemContainerGenerator.ContainerFromIndex(i) is ListBoxItem generated && candidateSet.Add(generated))
                candidateList.Add(generated);
        }

        foreach (var element in _realizedCardElements)
            RefreshCardViewportVisibility(element, true);

        int candidateCount = candidateList.Count;
        if (candidateCount == 0) return;

        Span<int> candidateIndices = candidateCount <= 64 ? stackalloc int[candidateCount] : new int[candidateCount];
        Span<int> sortedPositions = candidateCount <= 64 ? stackalloc int[candidateCount] : new int[candidateCount];
        Span<int> delaysMs = candidateCount <= 64 ? stackalloc int[candidateCount] : new int[candidateCount];

        for (int i = 0; i < candidateCount; i++)
        {
            var item = candidateList[i];
            int idx = Cards.ItemContainerGenerator.IndexFromContainer(item);
            if (idx < 0)
                idx = item.DataContext is VNotch.ViewModels.ClipboardCardViewModel card ? _cards.IndexOf(card) : int.MaxValue;
            candidateIndices[i] = idx;
        }

        M08Native.EvalMotionStagger(candidateIndices, baseDelay, sortedPositions, delaysMs);

        for (int i = 0; i < candidateCount; i++)
        {
            var item = candidateList[sortedPositions[i]];
            if (_entranceAnimatedContainers.Add(item))
            {
                ResetCardMotion(item);
                AnimateCardJumpEntrance(item, delaysMs[i]);
            }
        }
    }

    private void CardContainer_Loaded(object sender, RoutedEventArgs e)
    {
        if (sender is not ListBoxItem item) return;
        RegisterSelectionContainer(item);
        if (_entranceStaggerVersion == _motionVersion && _entranceStaggerVersion > 0)
        {
            // Realization can prepare the entrance before WPF raises Loaded.
            // Keep that clock rather than resetting an already animated card.
            if (_entranceAnimatedContainers.Add(item))
            {
                ResetCardMotion(item);
                int itemIndex = Cards.ItemContainerGenerator.IndexFromContainer(item);
                if (itemIndex < 0 && item.DataContext is VNotch.ViewModels.ClipboardCardViewModel card)
                    itemIndex = _cards.IndexOf(card);
                int delay = M08Native.EvalMotionCardDelay(itemIndex, _entranceAnimatedContainers.Count, _entranceBaseDelay);
                AnimateCardJumpEntrance(item, delay);
            }
        }
        else
        {
            ResetCardMotion(item);
            if (item.DataContext is VNotch.ViewModels.ClipboardCardViewModel card && _arrivingCards.Remove(card.Entry.Id))
                AnimateCardLifecycle(item, entering: true, fresh: true);
        }
    }

    private void CardContainer_Unloaded(object sender, RoutedEventArgs e)
    {
        if (sender is ListBoxItem item)
        {
            UnregisterSelectionContainer(item);
            _entranceAnimatedContainers.Remove(item);
        }
        if (sender is FrameworkElement element) ResetCardMotion(element);
    }

    private async Task PrepareResultsAsync(CancellationToken cancellation)
    {
        if (!_animateResults || _trayLeaving || !Cards.IsVisible || AnimationConfig.ReduceMotion) return;
        double current = Cards.Opacity;
        Cards.BeginAnimation(OpacityProperty, null);
        Cards.Opacity = 0;
        Cards.BeginAnimation(OpacityProperty, null);
        Cards.Opacity = 0;
        await Task.Yield();
    }

    private void RevealResults()
    {
        if (!_animateResults || _trayLeaving) return;
        _animateResults = false;
        if (!IsVisible) return;
        // Swap while hidden, then reveal cards sequentially from left to right with a springy jump.
        Cards.BeginAnimation(OpacityProperty, null);
        Cards.Opacity = 1;
        Cards.RenderTransform = Transform.Identity;
        if (AnimationConfig.ReduceMotion) return;

        int version = ++_motionVersion;
        _entranceStaggerVersion = version;
        _entranceAnimatedContainers.Clear();
        StaggerEntranceCards(baseDelay: 0);
        if (_entranceAnimatedContainers.Count == 0 && _cards.Count > 0)
        {
            Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Loaded, new Action(() =>
            {
                if (!_disposed && !_trayLeaving && _entranceStaggerVersion == version)
                    StaggerEntranceCards(baseDelay: 0);
            }));
        }
        _ = SafeAsync(async () =>
        {
            await Task.Delay(750, _contentLifetime.Token);
            if (_entranceStaggerVersion == version)
            {
                _entranceStaggerVersion = 0;
                _entranceAnimatedContainers.Clear();
            }
        });
    }

    private static void ResetCardMotion(FrameworkElement element)
    {
        element.RenderTransform = Transform.Identity;
        element.BeginAnimation(OpacityProperty, null);
        if (element.ReadLocalValue(OpacityProperty) is double) element.Opacity = 1;
    }

    private static void AnimateCardPress(FrameworkElement element, bool pressed)
    {
        if (AnimationConfig.ReduceMotion) pressed = false;
        if (element.RenderTransform is not ScaleTransform scale)
        {
            scale = new ScaleTransform(1, 1);
            element.RenderTransform = scale;
            element.RenderTransformOrigin = new Point(0.5, 0.5);
        }
        AnimateValue(scale, ScaleTransform.ScaleXProperty, pressed ? 0.95 : 1, pressed ? MotionFast : MotionStandard);
        AnimateValue(scale, ScaleTransform.ScaleYProperty, pressed ? 0.95 : 1, pressed ? MotionFast : MotionStandard);
    }

    private void Card_MouseLeave(object sender, MouseEventArgs e)
    {
        if (sender is FrameworkElement element) AnimateCardPress(element, false);
    }

    private void SetTrayDropBorderVisible(bool visible)
    {
        if (_trayDropBorderVisible == visible) return;
        _trayDropBorderVisible = visible;
        if (!IsLoaded || !IsVisible || _trayLeaving || _disposed)
        {
            ++_trayDropBorderMotionVersion;
            TrayDropBorder.BeginAnimation(OpacityProperty, null);
            TrayDropBorder.Opacity = visible ? 1 : 0;
            TrayDropBorder.Visibility = visible ? Visibility.Visible : Visibility.Collapsed;
            return;
        }
        AnimateTrayDropBorder(visible, collapseOnExit: !visible);
    }

    private void AnimateTrayDropBorder(bool entering, bool fresh = false, bool collapseOnExit = false)
    {
        if (TrayDropBorder == null || _disposed) return;
        int version = ++_trayDropBorderMotionVersion;
        // Capture the rendered value before removing the clock so rapid reversals
        // continue from the current fade rather than jumping to its old target.
        double fromOpacity = fresh || TrayDropBorder.Visibility != Visibility.Visible ? 0 : TrayDropBorder.Opacity;
        double targetOpacity = entering ? 1 : 0;
        TrayDropBorder.BeginAnimation(OpacityProperty, null);
        TrayDropBorder.Opacity = targetOpacity;
        if (entering) TrayDropBorder.Visibility = Visibility.Visible;

        if (Math.Abs(fromOpacity - targetOpacity) < 1e-6)
        {
            if (collapseOnExit) TrayDropBorder.Visibility = Visibility.Collapsed;
            return;
        }

        var fade = new DoubleAnimation(fromOpacity, targetOpacity,
            TimeSpan.FromMilliseconds(AnimationConfig.ReduceMotion ? 80 : MotionStandard))
        {
            EasingFunction = TrayMotion.EaseOut,
            FillBehavior = FillBehavior.Stop
        };
        if (collapseOnExit)
            fade.Completed += (_, _) =>
            {
                if (!_disposed && version == _trayDropBorderMotionVersion && !_trayDropBorderVisible)
                    TrayDropBorder.Visibility = Visibility.Collapsed;
            };
        Timeline.SetDesiredFrameRate(fade, AnimationConfig.TargetFps);
        TrayDropBorder.BeginAnimation(OpacityProperty, fade, HandoffBehavior.SnapshotAndReplace);
    }
}
