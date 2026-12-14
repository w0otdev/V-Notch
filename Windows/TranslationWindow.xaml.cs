using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.Translation;

namespace VNotch;

public partial class TranslationWindow : Window
{
    private bool _loading, _expanded;
    private int _presentationVersion;
    private bool _dismissing;
    private bool _entrancePending, _popupAnimating;
    private int _motionVersion;
    private DispatcherOperation? _presentationOperation;
    private TaskCompletionSource? _entranceCompletion;
    internal void SetEntranceGateForTest(TaskCompletionSource completion) => _entranceCompletion = completion;
    private TranslationResult? _deferredResult;
    private string? _deferredStatus, _deferredActivity;
    private bool _placementDirty;
    private Rect _presentationBounds, _workArea;
    private const int EntranceMilliseconds = 260;
    private const int ExitMilliseconds = 140;
    private TranslationSelection? _selection;
    private TranslationResult? _result;
    private bool _hasPreview;
    private bool _summaryWorking;
    internal event Action? TranslateRequested;
    internal event Action? CancelRequested;
    internal event Action? ReplaceRequested;
    internal event Action? Dismissed;
    internal event Action<string, string>? LanguagesChanged;
    internal string SourceLanguage => SourceLanguageCombo.SelectedValue as string ?? "auto";
    internal string TargetLanguage => TargetLanguageCombo.SelectedValue as string ?? "vi";
    internal bool IsExpanded => _expanded;
    internal bool IsPresentationAnimating => _popupAnimating || _placementAnimating;

    internal void ApplyWindowShadow(bool enabled)
    {
        if (PopupShadowBorder != null)
            PopupShadowBorder.Visibility = enabled ? Visibility.Visible : Visibility.Collapsed;
    }

    internal TranslationWindow(string source, string target)
    {
        WindowAnimationPolicy.Attach(this);
        InitializeComponent();
        InitializeContentMotion();
        InitializeOutsideDismissal();
        SourceInitialized += (_, _) => AttachHitTestHook();
        PopupSurface.SizeChanged += (_, _) => UpdatePopupShadowClip();
        ApplyWindowShadow(WindowAnimationPolicy.ShadowEnabled);
        ResultText.TextChanged += (_, _) =>
        {
            if (ResultText.Text.Length != 0) return;
            MarkdownResult.Document.Blocks.Clear();
            MarkdownResult.Visibility = Visibility.Collapsed;
            ResultText.Visibility = Visibility.Visible;
        };
        MarkdownResult.CommandBindings.Add(new CommandBinding(ApplicationCommands.Copy,
            (_, e) => { CopyText(MarkdownResult.Selection.IsEmpty ? ResultText.Text : MarkdownResult.Selection.Text); e.Handled = true; },
            (_, e) => { e.CanExecute = _result != null; e.Handled = true; }));
        SourceLanguageCombo.DropDownOpened += LanguageMenuMotion;
        SourceLanguageCombo.DropDownClosed += LanguageMenuMotion;
        TargetLanguageCombo.DropDownOpened += LanguageMenuMotion;
        TargetLanguageCombo.DropDownClosed += LanguageMenuMotion;
        Closed += (_, _) =>
        {
            SetContentMorphing(false);
            ++_presentationVersion; ++_motionVersion;
            _presentationOperation?.Abort();
            _entranceCompletion?.TrySetCanceled();
            _entranceCompletion = null;
            ClearDeferredPresentation();
            EndPopupDrag();
            CancelPopupPlacement();
            DetachHitTestHook();
            ResetPopupExpansion();
            StopResultReveal();
            SetLoading(false);
        };
        SizeChanged += (_, _) => { if (IsVisible && !_dismissing && !ContentIsMorphing) SchedulePresentation(); };
        foreach (FrameworkElement child in TranslationPanel.Children)
            if (Grid.GetRow(child) is not (3 or 4))
                child.SizeChanged += (_, _) => { if (IsVisible && !_dismissing) SchedulePresentation(); };
        IsVisibleChanged += (_, _) =>
        {
            RefreshLoadingMotion();
            if (!IsVisible) { StopResultReveal(); SetContentMorphing(false); }
        };
        MarkdownResult.PreviewMouseDown += (_, _) => StopResultReveal();
        MarkdownResult.SizeChanged += (_, _) => ResultRevealLayoutChanged();
        ResultText.PreviewMouseDown += (_, _) => StopResultReveal();
        ResultText.SizeChanged += (_, _) => ResultRevealLayoutChanged();
        ResultScroll.ScrollChanged += (_, e) =>
        {
            // ScrollToTop and viewport sizing happen before a queued reveal starts.
            if (_resultRevealCharacters != null && (e.VerticalChange != 0 || e.HorizontalChange != 0)) StopResultReveal();
            UpdateResultScrollFades();
        };
        ResultScroll.SizeChanged += (_, _) => UpdateResultScrollFades();
        AnimationConfig.ReduceMotionChanged += ResultScrollMotionChanged;
        Closed += (_, _) => AnimationConfig.ReduceMotionChanged -= ResultScrollMotionChanged;
        AnimationConfig.ReduceMotionChanged += ResultRevealMotionChanged;
        Closed += (_, _) => AnimationConfig.ReduceMotionChanged -= ResultRevealMotionChanged;
        AnimationConfig.ReduceMotionChanged += RefreshLoadingMotion;
        Closed += (_, _) => AnimationConfig.ReduceMotionChanged -= RefreshLoadingMotion;
        AnimationConfig.ReduceMotionChanged += PopupMotionPreferenceChanged;
        Closed += (_, _) => AnimationConfig.ReduceMotionChanged -= PopupMotionPreferenceChanged;
        ConfigureLanguages(source, target);
        RefreshLocalization();
        ResultText.CommandBindings.Add(new CommandBinding(ApplicationCommands.Copy,
            (_, e) => { string selectedOrFull = ResultText.SelectedText.Length > 0 ? ResultText.SelectedText : ResultText.Text; CopyText(_result?.Currency != null ? OutputText : selectedOrFull); e.Handled = true; },
            (_, e) => { e.CanExecute = _result != null; e.Handled = true; }));
    }

    internal void ConfigureLanguages(string source, string target)
    {
        _loading = true;
        SourceLanguageCombo.ItemsSource = new[] { new TranslationLanguages.Language("auto", Loc.Get("translation.autoDetect")) }.Concat(TranslationLanguages.All);
        TargetLanguageCombo.ItemsSource = TranslationLanguages.All;
        SourceLanguageCombo.SelectedValue = TranslationLanguages.Normalize(source, true);
        TargetLanguageCombo.SelectedValue = TranslationLanguages.Normalize(target);
        _loading = false;
        UpdateLanguageSummary();
    }

    internal void RefreshLocalization()
    {
        LocalizeSelectionUx();
        Title = Loc.Get("translation.title");
        OpenButton.Content = Loc.Get("translation.translate");
        ReplaceLabel.Text = Loc.Get("translation.replace");
        CopyLabel.Text = Loc.Get("translation.copy");
        CancelLabel.Text = Loc.Get("translation.cancel");
        OriginalExpander.Header = Loc.Get("translation.original");
        System.Windows.Automation.AutomationProperties.SetName(SelectionChipCloseButton, Loc.Get("common.close"));
        System.Windows.Automation.AutomationProperties.SetName(CloseButton, Loc.Get("translation.close"));
        System.Windows.Automation.AutomationProperties.SetName(SourceLanguageCombo, Loc.Get("translation.source"));
        System.Windows.Automation.AutomationProperties.SetName(TargetLanguageCombo, Loc.Get("translation.target"));
        UpdateLanguageSummary();
        LocalizeSummaryAction();
    }

    internal void ShowSelection(TranslationSelection selection, bool auto)
    {
        ClearDeferredPresentation();
        StopResultReveal();
        _selection = selection;
        _result = null;
        ResetSelectionUx();
        _summarySelectionTruncated = selection.InputTruncated || selection.Text.Length > TranslationInput.MaxCharacters;
        SetInputTruncated(selection.InputTruncated || selection.Text.Length > TranslationInput.MaxCharacters);
        UpdateLanguageSummary();
        OriginalText.Text = selection.Text;
        ResultText.Clear();
        CopyButton.IsEnabled = ReplaceButton.IsEnabled = false;
        _expanded = auto;
        ApplyStatus(auto ? "translation.working" : "translation.summaryPrompt");
        UpdatePresentation(selection.Bounds, newPresentation: true);
    }

    internal void ShowClipboard(string text, bool truncated = false)
    {
        ClearDeferredPresentation();
        StopResultReveal();
        _selection = null; _result = null;
        ResetSelectionUx();
        _summarySelectionTruncated = truncated || text.Length > TranslationInput.MaxCharacters;
        SetInputTruncated(truncated || text.Length > TranslationInput.MaxCharacters);
        UpdateLanguageSummary();
        OriginalText.Text = text; ResultText.Clear();
        CopyButton.IsEnabled = ReplaceButton.IsEnabled = false;
        Expand();
    }

    private void UpdatePresentation(Rect bounds, bool newPresentation = false)
    {
        bool wasVisible = IsVisible;
        bool changingMode = wasVisible && (TranslationPanel.Visibility == Visibility.Visible) != _expanded;
        bool expandInPlace = changingMode && _expanded && !_dismissing;
        bool reveal = newPresentation || !wasVisible || _dismissing || changingMode;
        bool retarget = wasVisible && (_dismissing || _popupAnimating) && !changingMode && bounds == _presentationBounds;
        if (reveal)
        {
            SetContentMorphing(false);
            _entranceCompletion?.TrySetCanceled();
            _entranceCompletion = new(TaskCreationOptions.RunContinuationsAsynchronously);
            ++_motionVersion;
            if (expandInPlace) PreparePopupExpansion();
            else PreparePopupEntrance(retarget);
            _entrancePending = true;
            _popupAnimating = true;
        }
        bool reposition = !wasVisible || _dismissing || (!changingMode && newPresentation) || bounds != _presentationBounds;
        if (reposition) { EndPopupDrag(); CancelPopupPlacement(); _anchorPlacementPending = true; }
        ++_presentationVersion;
        _dismissing = false;
        if (newPresentation) ResetOutsideDismissal();
        _presentationBounds = bounds;
        PopupSurface.IsHitTestVisible = true;
        TranslationPanel.Visibility = _expanded ? Visibility.Visible : Visibility.Collapsed;
        SelectionChip.Visibility = _expanded ? Visibility.Collapsed : Visibility.Visible;
        var point = new System.Drawing.Point((int)Math.Max(bounds.Left, bounds.Right - 1), (int)Math.Max(bounds.Top, bounds.Bottom - 1));
        var screen = reposition ? System.Windows.Forms.Screen.FromPoint(point) : System.Windows.Forms.Screen.FromHandle(new WindowInteropHelper(this).Handle);
        double scale = MonitorSelection.GetScale(screen);
        var work = screen.WorkingArea;
        _workArea = new Rect(work.X, work.Y, work.Width, work.Height);
        Width = Math.Min(_expanded ? 536 : 182, Math.Max(100, work.Width / scale - 16));
        MaxHeight = Math.Max(60, work.Height / scale - 16);
        TranslationPanel.MaxHeight = Math.Max(40, MaxHeight - 90);
        double estimateHeight = _expanded ? 440 : 70;
        var placement = ClampPlacement(bounds, _workArea, Width * scale, estimateHeight * scale);
        if (reposition)
        {
            // Use physical coordinates even before Show; monitor origins do not share a DPI scale.
            new WindowInteropHelper(this).EnsureHandle();
            SetPopupPosition(placement);
        }
        else UpdatePopupLimits();
        if (!IsVisible) Show();
        RefreshLoadingMotion();
        SchedulePresentation();
    }

    private void SchedulePresentation()
    {
        // Coalesce selection/result/SizeToContent updates. Let WPF finish its normal
        // layout pass before starting the clock, rather than spending entrance frames
        // in synchronous UpdateLayout and native window resizes.
        _presentationOperation?.Abort();
        if (_popupAnimating && !_entrancePending)
        {
            _placementDirty = true;
            return;
        }
        int version = _presentationVersion;
        _presentationOperation = Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
        {
            _presentationOperation = null;
            if (version != _presentationVersion || !IsVisible || _dismissing) return;
            _placementDirty = false;
            if (_expanded && UpdateResultViewportHeight()) { SchedulePresentation(); return; }
            PlaceMeasuredPopup();
            if (!_entrancePending) return;
            _entrancePending = false;
            if (_expansionPending) AnimatePopupExpansion();
            else AnimatePopupEntrance();
        }));
    }

    private void PlaceMeasuredPopup()
    {
        var hwnd = new WindowInteropHelper(this).Handle;
        if (hwnd == IntPtr.Zero || !Win32Interop.GetWindowRect(hwnd, out var rect)) return;
        if (_draggingPopup) return;
        bool initialPlacement = _anchorPlacementPending;
        double finalHeight = (ActualHeight + ResultHeightHost.TargetHeight - ResultHeightHost.ActualHeight +
            StatusHeightHost.TargetHeight - StatusHeightHost.ActualHeight) * VisualTreeHelper.GetDpi(this).DpiScaleY;
        double placementHeight = ContentIsMorphing ? Math.Round(finalHeight) : rect.Bottom - rect.Top;
        var placement = initialPlacement
            ? ClampPlacement(_presentationBounds, _workArea, rect.Right - rect.Left, rect.Bottom - rect.Top)
            : new Point(Math.Clamp(rect.Left, _workArea.Left, Math.Max(_workArea.Left, _workArea.Right - (rect.Right - rect.Left))),
                Math.Clamp(rect.Top, _workArea.Top, Math.Max(_workArea.Top, _workArea.Bottom - placementHeight)));
        _anchorPlacementPending = false;
        MovePopupTo(placement, animate: !initialPlacement);
    }

    private static DoubleAnimation Motion(double from, double to, int milliseconds, IEasingFunction? easing = null) =>
        AnimationPrimitives.MakeAnim(from, to, new Duration(TimeSpan.FromMilliseconds(milliseconds)),
            easing ?? AnimationPrimitives._easeUiOut, AnimationConfig.TargetFps);

    private static void Reveal(FrameworkElement element, TranslateTransform offset, double distance, bool retarget = false)
    {
        double opacity = retarget ? element.Opacity : 0;
        double y = retarget ? offset.Y : distance;
        element.BeginAnimation(OpacityProperty, null);
        offset.BeginAnimation(TranslateTransform.YProperty, null);
        element.Opacity = 1;
        offset.Y = 0;
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation) return;
        var fade = Motion(opacity, 1, 260);
        var slide = Motion(y, 0, 260);
        fade.FillBehavior = slide.FillBehavior = FillBehavior.Stop;
        element.BeginAnimation(OpacityProperty, fade);
        offset.BeginAnimation(TranslateTransform.YProperty, slide);
    }

    private void PreparePopupEntrance(bool retarget)
    {
        ResetPopupExpansion();
        double opacity = retarget ? PopupSurface.Opacity : 0;
        double x = retarget ? PopupOffset.X : -24;
        PopupSurface.BeginAnimation(OpacityProperty, null);
        PopupOffset.BeginAnimation(TranslateTransform.XProperty, null);
        PopupOffset.BeginAnimation(TranslateTransform.YProperty, null);
        // Prepare before Show(): the first frame must not flash at the final position.
        bool reduced = AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation;
        PopupSurface.Opacity = reduced ? 1 : opacity;
        PopupOffset.X = reduced ? 0 : x;
        PopupOffset.Y = 0;
    }

    private void AnimatePopupEntrance()
    {
        double opacity = PopupSurface.Opacity, x = PopupOffset.X;
        PopupSurface.Opacity = 1;
        PopupOffset.X = 0;
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            CompletePopupMotion(_motionVersion);
            return;
        }
        int version = _motionVersion;
        // Follow the notch's expansion curve: accelerate into the motion, then settle gently.
        var slide = Motion(x, 0, EntranceMilliseconds, AnimationPrimitives._easeAppleOut);
        var fade = Motion(opacity, 1, EntranceMilliseconds, AnimationPrimitives._easeAppleOut);
        slide.FillBehavior = fade.FillBehavior = FillBehavior.Stop;
        slide.Completed += (_, _) => CompletePopupMotion(version);
        PopupOffset.BeginAnimation(TranslateTransform.XProperty, slide);
        PopupSurface.BeginAnimation(OpacityProperty, fade);
    }

    private void CompletePopupMotion(int version)
    {
        if (version != _motionVersion) return;
        _popupAnimating = false;
        SetContentMorphing(true);
        // Results and status changes can resize the HWND. Apply them after the
        // entrance has settled so its native position stays fixed while sliding.
        var result = _deferredResult;
        var status = _deferredStatus;
        var activity = _deferredActivity;
        ClearDeferredPresentation();
        if (result != null) ShowResult(result);
        else
        {
            if (status != null) ApplyStatus(status);
            if (activity != null) StatusText.Text = activity;
        }
        if (_placementDirty && IsVisible && !_dismissing) SchedulePresentation();
        RefreshLoadingMotion();
        UpdateResultScrollFades();
        _entranceCompletion?.TrySetResult();
        _entranceCompletion = null;
    }

    internal async Task WaitForEntranceAsync(CancellationToken ct)
    {
        Dispatcher.VerifyAccess();
        do
        {
            ct.ThrowIfCancellationRequested();
            if (!IsVisible || _dismissing) throw new OperationCanceledException(ct);
            if (_entranceCompletion != null) await _entranceCompletion.Task.WaitAsync(ct);
            // Give WPF's layout and render queue the final frame before starting model work.
            await Dispatcher.InvokeAsync(() => { }, DispatcherPriority.Background, ct);
        } while (_popupAnimating || _entrancePending);
        ct.ThrowIfCancellationRequested();
        if (!IsVisible || _dismissing) throw new OperationCanceledException(ct);
    }

    private bool DeferPresentation => IsVisible && _popupAnimating && !_entrancePending && !_dismissing;

    private void ClearDeferredPresentation()
    {
        _deferredResult = null;
        _deferredStatus = _deferredActivity = null;
    }

    private void UpdatePopupShadowClip()
    {
        if (PopupShadowHost == null || PopupSurface == null) return;
        double w = PopupSurface.ActualWidth;
        double h = PopupSurface.ActualHeight;
        if (w <= 0 || h <= 0)
        {
            PopupShadowHost.Clip = null;
            return;
        }
        var margin = PopupSurface.Margin;
        var outer = new RectangleGeometry(new Rect(-64, -64, w + margin.Left + margin.Right + 128, h + margin.Top + margin.Bottom + 128));
        var inner = new RectangleGeometry(new Rect(margin.Left, margin.Top, w, h), 22, 22);
        var clip = new CombinedGeometry(GeometryCombineMode.Exclude, outer, inner);
        clip.Freeze();
        PopupShadowHost.Clip = clip;
    }

    private void ButtonMotion(object sender, MouseEventArgs e)
    {
        if (sender is not Button button || button.Template.FindName("Surface", button) is not Border surface) return;
        var hoverOverlay = button.Template.FindName("HoverOverlay", button) as Border;
        double hoverTarget = button.IsEnabled && (button.IsMouseOver || button.IsKeyboardFocused) ? 1 : 0;
        bool pressed = button.IsEnabled && e.RoutedEvent == PreviewMouseLeftButtonDownEvent;
        var scale = surface.RenderTransform as ScaleTransform ?? new ScaleTransform(1, 1);
        surface.RenderTransform = scale;
        surface.RenderTransformOrigin = new Point(0.5, 0.5);
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            if (hoverOverlay != null)
            {
                hoverOverlay.BeginAnimation(OpacityProperty, null);
                hoverOverlay.Opacity = hoverTarget;
            }
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            scale.ScaleX = scale.ScaleY = 1;
            return;
        }
        if (hoverOverlay != null)
        {
            var fade = Motion(hoverOverlay.Opacity, hoverTarget, 100);
            fade.FillBehavior = FillBehavior.HoldEnd;
            hoverOverlay.BeginAnimation(OpacityProperty, fade);
        }
        scale.BeginAnimation(ScaleTransform.ScaleXProperty, Motion(scale.ScaleX, pressed ? 0.96 : 1, 100));
        scale.BeginAnimation(ScaleTransform.ScaleYProperty, Motion(scale.ScaleY, pressed ? 0.96 : 1, 100));
    }

    private void LanguageMenuMotion(object? sender, EventArgs e)
    {
        if (sender is not ComboBox combo) return;
        static System.Windows.Shapes.Path? FindChevron(DependencyObject parent)
        {
            for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
            {
                var child = VisualTreeHelper.GetChild(parent, i);
                if (child is System.Windows.Shapes.Path path) return path;
                if (FindChevron(child) is { } found) return found;
            }
            return null;
        }
        if (FindChevron(combo) is not { } chevron) return;
        chevron.RenderTransformOrigin = new Point(0.5, 0.5);
        AnimateChevron(chevron, combo.IsDropDownOpen ? 180 : 0);
    }

    private void OriginalExpansionChanged(object sender, RoutedEventArgs e)
    {
        OriginalExpander.ApplyTemplate();
        if (OriginalExpander.Template.FindName("OriginalToggle", OriginalExpander) is not ToggleButton toggle) return;
        toggle.ApplyTemplate();
        if (toggle.Template.FindName("OriginalChevron", toggle) is System.Windows.Shapes.Path chevron)
            AnimateChevron(chevron, OriginalExpander.IsExpanded ? 0 : -90);
        if (OriginalExpander.IsExpanded && OriginalExpander.Template.FindName("OriginalContent", OriginalExpander) is FrameworkElement content)
        {
            var offset = new TranslateTransform();
            content.RenderTransform = offset;
            Reveal(content, offset, 4);
        }
    }

    private static void AnimateChevron(System.Windows.Shapes.Path chevron, double target)
    {
        var rotation = chevron.RenderTransform as RotateTransform ?? new RotateTransform();
        if (rotation.IsFrozen) rotation = rotation.Clone();
        chevron.RenderTransform = rotation;
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            rotation.BeginAnimation(RotateTransform.AngleProperty, null);
            rotation.Angle = target;
        }
        else rotation.BeginAnimation(RotateTransform.AngleProperty, Motion(rotation.Angle, target, 180));
    }

    internal static unsafe Point ClampPlacement(Rect selection, Rect work, double width, double height)
    {
        var req = new PlatformShellNative.VnTranslationClampRequest
        {
            SelLeft = selection.Left,
            SelTop = selection.Top,
            SelBottom = selection.Bottom,
            WorkLeft = work.Left,
            WorkTop = work.Top,
            WorkRight = work.Right,
            WorkBottom = work.Bottom,
            Width = width,
            Height = height
        };
        _ = PlatformShellNative.vn_shell_translation_clamp_placement_v2(&req, out double x, out double y);
        return new(x, y);
    }

    internal void Expand()
    {
        if (_expanded && IsVisible && !_dismissing)
        {
            ClearDeferredPresentation();
            ApplyStatus("translation.summaryPrompt");
            UpdatePresentation(_presentationBounds);
            Activate();
            SummarizeButton.Focus();
            return;
        }
        _expanded = true;
        var cursor = System.Windows.Forms.Cursor.Position;
        var bounds = IsVisible && !_dismissing ? _presentationBounds : _selection?.Bounds ?? new Rect(cursor.X, cursor.Y, 1, 1);
        ClearDeferredPresentation();
        ApplyStatus("translation.summaryPrompt");
        UpdatePresentation(bounds, newPresentation: true);
        Activate();
        SummarizeButton.Focus();
    }

    internal void SetStatus(string key)
    {
        ClearDeferredPresentation();
        if (_dismissing) return;
        if (DeferPresentation)
        {
            _deferredStatus = key;
            return;
        }
        ApplyStatus(key);
    }

    private void ApplyStatus(string key)
    {
        if (_hasPreview)
        {
            StopResultReveal();
            _hasPreview = false;
            ResultText.Clear();
            MarkdownResult.Document.Blocks.Clear();
        }
        ManageModelButton.Visibility = key is "translation.modelMissing" or "translation.modelInvalid" or "translation.summaryModelRequired" ? Visibility.Visible : Visibility.Collapsed;
        bool working = key is "translation.working" or "translation.summaryWorking";
        _summaryWorking = key == "translation.summaryWorking";
        SetLoading(working);
        if (working) System.Windows.Automation.AutomationProperties.SetName(LoadingIndicator, Loc.Get(key));
        StatusText.Text = Loc.Get(key);
        SummarizeButton.IsEnabled = !working && _result?.Currency == null;
        CancelButton.Visibility = working ? Visibility.Visible : Visibility.Collapsed;
        if (working) { StopResultReveal(); _result = null; CopyButton.IsEnabled = ReplaceButton.IsEnabled = false; }
        if (key is "translation.literalsChanged" or "translation.currencyAmbiguous" or "translation.meaningChanged")
        {
            StopResultReveal(); _result = null; ResultText.Clear();
            CopyButton.IsEnabled = ReplaceButton.IsEnabled = false;
        }
        UpdateReplacementHint();
        if (IsVisible) SchedulePresentation();
    }

    private void SetLoading(bool loading)
    {
        LoadingIndicator.Visibility = loading ? Visibility.Visible : Visibility.Collapsed;
        System.Windows.Automation.AutomationProperties.SetName(LoadingIndicator, Loc.Get("translation.working"));
        RefreshLoadingMotion();
    }

    private void RefreshLoadingMotion()
    {
        bool animate = LoadingIndicator.Visibility == Visibility.Visible && IsVisible &&
            !_dismissing && !_popupAnimating && !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation;
        LoadingIndicator.IsActive = animate;
    }

    internal void ShowActivity(TranslationStage stage, int seconds, bool cpuFallback = false)
    {
        string key = stage switch
        {
            TranslationStage.Waiting => "translation.waitingElapsed",
            TranslationStage.CheckingModel => "translation.checkingElapsed",
            TranslationStage.LoadingModel => "translation.loadingElapsed",
            TranslationStage.FetchingRates => "translation.currencyWorking",
            _ => "translation.workingElapsed"
        };
        if (_dismissing || _deferredResult != null) return;
        string text = Loc.Get(key, seconds);
        if (cpuFallback) text += " · " + Loc.Get("translation.cpuFallback");
        if (DeferPresentation) _deferredActivity = text;
        else StatusText.Text = text;
    }

    private static string LanguageName(string code) => code == "auto" ? Loc.Get("translation.autoDetect") :
        TranslationLanguages.All.FirstOrDefault(x => x.Code == code)?.Name ?? code;

    private void UpdateLanguageSummary() => LanguageSummary.Text = $"{LanguageName(SourceLanguage)} → {LanguageName(TargetLanguage)}";

    private bool _formatText = true;

    internal void ConfigureFormatting(bool enabled)
    {
        _formatText = enabled;
        if (_result != null) PresentResultText();
    }

    private void PresentResultText(bool preserveReveal = false, double? streamingFontSize = null)
    {
        if (!preserveReveal) StopResultReveal();
        if (_result == null) return;
        string text = _result.Text;
        bool longText = text.Length >= 400 || HasAtLeastNewlines(text, 5);
        ResultText.FontSize = streamingFontSize ?? (longText ? 15 : 19);
        ResultText.FontWeight = FontWeights.Bold;
        bool markdown = _formatText && _result.Currency == null && TranslationStructuredText.HasMarkdown(text);
        ResultText.Text = _formatText && _result.Currency == null && !markdown ? TranslationTextFormatting.Format(text) : text;
        MarkdownResult.Visibility = markdown ? Visibility.Visible : Visibility.Collapsed;
        ResultText.Visibility = markdown ? Visibility.Collapsed : Visibility.Visible;
        if (markdown)
        {
            MarkdownResult.Document = VNotch.Controls.AiMarkdown.Render(text, ResultText.FontFamily, uniformBold: true);
            MarkdownResult.Document.FontSize = ResultText.FontSize;
        }
        else MarkdownResult.Document.Blocks.Clear();
        if (IsVisible) SchedulePresentation();
    }

    private static bool HasAtLeastNewlines(ReadOnlySpan<char> text, int minimum)
    {
        int found = 0;
        while (!text.IsEmpty)
        {
            int idx = text.IndexOf('\n');
            if (idx < 0) break;
            if (++found >= minimum) return true;
            text = text[(idx + 1)..];
        }
        return false;
    }

    internal void ShowPreview(string text)
    {
        if (_dismissing || DeferPresentation || _result != null) return;
        int visiblePrefix = _hasPreview && text.StartsWith(ResultText.Text, StringComparison.Ordinal) ? ResultText.Text.Length : 0;
        if (_hasPreview && text == ResultText.Text) return;
        if (!_hasPreview)
        {
            bool longInputOrSummary = _summaryWorking
                || text.Length >= 400
                || HasAtLeastNewlines(text, 5)
                || OriginalText.Text.Length >= 320
                || HasAtLeastNewlines(OriginalText.Text, 4);
            ResultText.FontSize = longInputOrSummary ? 15 : 19;
        }
        _hasPreview = true;
        bool markdown = _formatText && TranslationStructuredText.HasMarkdown(text);
        ResultText.FontWeight = FontWeights.Bold;
        ResultText.Text = text;
        if (markdown)
        {
            MarkdownResult.Document = VNotch.Controls.AiMarkdown.Render(
                VNotch.Controls.AiMarkdown.CloseSpans(text), ResultText.FontFamily, uniformBold: true);
            MarkdownResult.Document.FontSize = ResultText.FontSize;
            MarkdownResult.Visibility = Visibility.Visible;
            ResultText.Visibility = Visibility.Collapsed;
        }
        else
        {
            MarkdownResult.Visibility = Visibility.Collapsed;
            MarkdownResult.Document.Blocks.Clear();
            ResultText.Visibility = Visibility.Visible;
        }
        CopyButton.IsEnabled = ReplaceButton.IsEnabled = false;
        if (IsVisible) SchedulePresentation();
        QueueResultReveal(visiblePrefix);
    }

    internal void ShowResult(TranslationResult result)
    {
        if (_dismissing) return;
        ClearDeferredPresentation();
        if (DeferPresentation)
        {
            _deferredResult = result;
            return;
        }
        SetLoading(false);
        ManageModelButton.Visibility = Visibility.Collapsed;
        string preview = _hasPreview ? ResultText.Text : "";
        _hasPreview = false;
        _result = result;
        if (!result.IsSummary) _summarySource = result.Currency == null ? result : null;
        SetInputTruncated(result.InputTruncated || (!result.IsSummary && _inputTruncated));
        PresentResultText(preview.Length > 0 && result.Text.StartsWith(preview, StringComparison.Ordinal),
            preview.Length > 0 ? ResultText.FontSize : null);
        ResultScroll.ScrollToTop();
        CopyButton.IsEnabled = true;
        ReplaceButton.IsEnabled = CanReplaceResult;
        UpdateReplacementHint();
        SummarizeButton.IsEnabled = result.Currency == null;
        CancelButton.Visibility = Visibility.Collapsed;
        LanguageSummary.Text = $"{LanguageName(result.SourceLanguage)} → {LanguageName(result.TargetLanguage)}";
        string literalStatus = result.LiteralsPreserved ? "" : Loc.Get("translation.checkFacts");
        StatusText.Text = !result.WeekdaysPreserved ? Loc.Get("translation.checkDates") : literalStatus;
        if (result.UsedCpuFallback && !result.IsCached)
        {
            string cpuNote = Loc.Get("translation.cpuFallback");
            StatusText.Text = StatusText.Text.Length > 0 ? StatusText.Text + " · " + cpuNote : cpuNote;
        }
        if (result.Currency is { } conversion)
        {
            ConfigureCurrencies(true, conversion.Price.Currency, conversion.Target);
            LanguageSummary.Text = conversion.Price.Currency + " → " + conversion.Target;
            StatusText.Text = conversion.Rate is { } rate
                ? Loc.Get("translation.currencyRate", rate.Date.ToString("yyyy-MM-dd"), rate.Base, rate.Rate.ToString("G", Loc.GetCulture()), rate.Quote)
                : Loc.Get("translation.currencySame");
            if (conversion.Cached) StatusText.Text += " " + Loc.Get("translation.currencyCached");
            if (conversion.Price.AssumedCurrency) StatusText.Text += " " + Loc.Get("translation.currencyAssumed", conversion.Price.Currency);
        }
        if (result.IsSummary) ShowSummaryStatus(result);
        if (_selection != null) UpdatePresentation(_selection.Bounds);
        // Cache hits and fast engines still deserve the same visual handoff. Preserve
        // a streaming prefix instead of hiding words the user has already read.
        int visiblePrefix = preview.Length > 0 && ResultText.Text.StartsWith(preview, StringComparison.Ordinal) ? preview.Length : 0;
        // Final formatting may rewrite the preview (for example, Markdown). It is
        // already readable, so do not hide and replay the whole answer at handoff.
        if (preview.Length == 0 || (visiblePrefix > 0 && MarkdownResult.Visibility != Visibility.Visible)) QueueResultReveal(visiblePrefix);
        else StopResultReveal();
    }

    internal void RefreshSelection(TranslationSelection selection)
    {
        _selection = selection;
        ReplaceButton.IsEnabled = CanReplaceResult;
        UpdateReplacementHint();
    }

    internal void DisableReplacement() => ReplaceButton.IsEnabled = false;
    internal void Dismiss()
    {
        if (_dismissing) return;
        // Freeze the current morph throughout the exit; settle only after hiding.
        ResultHeightHost.MotionEnabled = StatusHeightHost.MotionEnabled = false;
        ResultHeightHost.Freeze();
        StatusHeightHost.Freeze();
        StopResultReveal(revealImmediately: false);
        _entranceCompletion?.TrySetCanceled();
        _entranceCompletion = null;
        ClearDeferredPresentation();
        _placementDirty = false;
        _presentationOperation?.Abort();
        _entrancePending = false;
        _expansionPending = false;
        EndPopupDrag();
        CancelPopupPlacement();
        int version = ++_presentationVersion;
        ++_motionVersion;
        _dismissing = true;
        _popupAnimating = true;
        // Stop the spinner but preserve the visible layout until the exit settles.
        RefreshLoadingMotion();
        PopupSurface.IsHitTestVisible = false;
        SourceLanguageCombo.IsDropDownOpen = TargetLanguageCombo.IsDropDownOpen = false;
        SourceCurrencyCombo.IsDropDownOpen = TargetCurrencyCombo.IsDropDownOpen = false;
        _selection = null; _result = _summarySource = null; _expanded = false;
        Dismissed?.Invoke();
        void Finish()
        {
            if (version != _presentationVersion) return;
            PopupOffset.BeginAnimation(TranslateTransform.XProperty, null);
            PopupOffset.X = 0;
            Hide();
            SetLoading(false);
            OriginalText.Text = ""; ResultText.Clear();
            _dismissing = false;
            CompletePopupMotion(_motionVersion);
        }
        if (!IsVisible || AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation) { Finish(); return; }
        // Glide subtly horizontally alongside the opacity fade while preserving Y = 0.
        double x = PopupOffset.X;
        PopupOffset.BeginAnimation(TranslateTransform.XProperty, null);
        var glide = Motion(x, x - 10, ExitMilliseconds, AnimationPrimitives._easeQuadOut);
        glide.FillBehavior = FillBehavior.HoldEnd;
        PopupOffset.X = x;
        PopupOffset.BeginAnimation(TranslateTransform.XProperty, glide);
        var fade = Motion(PopupSurface.Opacity, 0, ExitMilliseconds, AnimationPrimitives._easeQuadOut);
        fade.Completed += (_, _) => Finish();
        PopupSurface.BeginAnimation(OpacityProperty, fade);
    }

    private void Open_Click(object sender, RoutedEventArgs e) { Expand(); TranslateRequested?.Invoke(); }
    private void Close_Click(object sender, RoutedEventArgs e) => Dismiss();
    private void Cancel_Click(object sender, RoutedEventArgs e) => CancelRequested?.Invoke();
    private void Replace_Click(object sender, RoutedEventArgs e) => ReplaceRequested?.Invoke();
    private void Copy_Click(object sender, RoutedEventArgs e)
    {
        if (_result == null) return;
        CopyText(OutputText);
    }
    private void CopyText(string text)
    {
        if (_result == null) return;
        try
        {
            var data = new DataObject();
            data.SetData(DataFormats.UnicodeText, text);
            data.SetData("ExcludeClipboardContentFromMonitorProcessing", new System.IO.MemoryStream(new byte[4]));
            data.SetData("CanIncludeInClipboardHistory", new System.IO.MemoryStream(new byte[4]));
            data.SetData("CanUploadToCloudClipboard", new System.IO.MemoryStream(new byte[4]));
            Clipboard.SetDataObject(data, true);
            StatusText.Text = Loc.Get(_result.IsSummary ? "translation.summaryCopied" : "translation.copied");
        }
        catch (System.Runtime.InteropServices.COMException) { SetStatus("translation.clipboardBusy"); }
    }
    private void Language_Changed(object sender, SelectionChangedEventArgs e)
    {
        if (_loading || SourceLanguageCombo.SelectedValue == null || TargetLanguageCombo.SelectedValue == null) return;
        StopResultReveal();
        _summarySource = null;
        _result = null; ResultText.Clear(); CopyButton.IsEnabled = ReplaceButton.IsEnabled = false;
        UpdateLanguageSummary();
        SetStatus("translation.summaryPrompt");
        LanguagesChanged?.Invoke(SourceLanguage, TargetLanguage);
    }
    private void Window_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape)
        {
            if (SourceLanguageCombo.IsDropDownOpen || TargetLanguageCombo.IsDropDownOpen || SourceCurrencyCombo.IsDropDownOpen || TargetCurrencyCombo.IsDropDownOpen)
                SourceLanguageCombo.IsDropDownOpen = TargetLanguageCombo.IsDropDownOpen = SourceCurrencyCombo.IsDropDownOpen = TargetCurrencyCombo.IsDropDownOpen = false;
            else Dismiss();
            e.Handled = true;
        }
        else if (e.Key == Key.Enter && Keyboard.Modifiers == ModifierKeys.None && SummarizeButton.IsEnabled &&
                 e.OriginalSource is not ComboBoxItem && !SourceLanguageCombo.IsDropDownOpen && !TargetLanguageCombo.IsDropDownOpen &&
                 !SourceCurrencyCombo.IsDropDownOpen && !TargetCurrencyCombo.IsDropDownOpen)
        {
            if (GetFocusedElement(e) is ButtonBase focusedButton && !ReferenceEquals(focusedButton, SummarizeButton))
                return;
            SummarizeRequested?.Invoke();
            e.Handled = true;
        }
    }

    private IInputElement? GetFocusedElement(KeyEventArgs e)
    {
        if (Keyboard.FocusedElement is DependencyObject kb && GetWindow(kb) == this)
            return (IInputElement)kb;
        var logicalFocus = FocusManager.GetFocusedElement(this);
        if (!IsVisible && logicalFocus != null)
            FocusManager.SetFocusedElement(this, null);
        if (logicalFocus != null && !ReferenceEquals(logicalFocus, this))
            return logicalFocus;
        return Keyboard.FocusedElement ?? e.OriginalSource as IInputElement;
    }
}
