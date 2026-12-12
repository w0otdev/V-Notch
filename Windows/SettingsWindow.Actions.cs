using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Presenters;
using VNotch.Services;
using VNotch.Services.AiUsage;

namespace VNotch;

public partial class SettingsWindow
{
    #region Button Handlers

    internal void Reset_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            bool confirmed = VNotch.Windows.ConfirmationDialog.Show(
                this,
                Loc.Get("settings.reset.confirm"),
                Loc.Get("settings.reset.title"),
                Loc.Get("dialog.confirm"),
                Loc.Get("dialog.cancel"),
                VNotch.Windows.ConfirmationDialog.DialogIcon.Warning,
                VNotch.Windows.ConfirmationDialog.DialogStyle.Danger);

            if (!confirmed) return;

            _livePreviewDebounce?.Stop();
            _hasRevertedLivePreview = false;

            _settings = new NotchSettings();
            SpotifyCanvasConsent.Revoke(_settings);
            Loc.SetLanguage(_settings.Language);

            LoadSettings();

            _isLoadingSettings = true;
            try
            {
                AutoStartCheck.IsChecked = _settings.AutoStart;
            }
            finally
            {
                _isLoadingSettings = false;
            }

            UpdateSliderValues();
            UpdateSectionHeader();
            RefreshSearchRows();
            ApplyEffectiveGpuPreference();
            ProcessPriorityPolicy.Apply(_settings.ProcessPriority);
            (Application.Current?.MainWindow as MainWindow)?.ToggleDebugMode(_settings.EnableDebugMode);

            ApplyPreview(ReadSettingsFromUi());
        }
        catch (Exception ex)
        {
            VNotch.Services.RuntimeLog.Error(LogCategory, ex, "Error in Reset_Click");
            MessageBox.Show(this, Loc.Get("error.unexpected", ex.Message), Title, MessageBoxButton.OK, MessageBoxImage.Error);
        }
    }

    private void UpdateSliderValues()
    {
        if (WidthValue != null) WidthValue.Text = ((int)WidthSlider.Value).ToString();
        if (DynamicIslandWidthValue != null) DynamicIslandWidthValue.Text = ((int)DynamicIslandWidthSlider.Value).ToString();
        if (DynamicIslandHeightValue != null) DynamicIslandHeightValue.Text = ((int)DynamicIslandHeightSlider.Value).ToString();
        if (HeightValue != null) HeightValue.Text = ((int)HeightSlider.Value).ToString();
        if (RadiusValue != null) RadiusValue.Text = ((int)RadiusSlider.Value).ToString();
        if (OpacityValue != null) OpacityValue.Text = ((int)OpacitySlider.Value).ToString();
        if (BlurBrightnessValue != null) BlurBrightnessValue.Text = ((int)BlurBrightnessSlider.Value).ToString();
        if (BlurDarkOverlayValue != null) BlurDarkOverlayValue.Text = ((int)BlurDarkOverlaySlider.Value).ToString();
        if (HoverDelayValue != null) HoverDelayValue.Text = ((int)HoverDelaySlider.Value).ToString();
        if (AnimationFpsValue != null) AnimationFpsValue.Text = ((int)Math.Round(AnimationFpsSlider.Value)).ToString();
    }

    internal async Task ApplyImportedSettingsAsync(NotchSettings imported, CancellationToken ct = default)
    {
        LoadImportedSettings(imported);
        _settings = ReadSettingsFromUi();
        ApplyPreview(_settings);
        await SaveAsync(_settings, ct);
    }

    private void LoadImportedSettings(NotchSettings imported)
    {
        ArgumentNullException.ThrowIfNull(imported);

        _livePreviewDebounce?.Stop();
        _hasRevertedLivePreview = false;

        _settings = imported.Clone();
        Loc.SetLanguage(_settings.Language);
        LoadSettings();
        UpdateSliderValues();
        UpdateSectionHeader();
        RefreshSearchRows();
    }

    internal NotchSettings CommitExpandedWidget(string widget)
    {
        var snapshot = CommitShellChange(settings => settings.ExpandedWidget = widget);
        RepopulateWidgetComboPreservingSelection();
        return snapshot;
    }

    internal NotchSettings CommitNavTabOrder(string order)
    {
        var snapshot = CommitShellChange(settings => settings.NavTabOrder = order);
        PopulateNavTabsSettings();
        return snapshot;
    }

    private NotchSettings CommitShellChange(Action<NotchSettings> update)
    {
        var baseline = _editSession.Baseline;
        var applied = _editSession.Applied;
        update(baseline);
        update(applied);
        update(_settings);
        _editSession.Commit(baseline);
        _editSession.Preview(applied);
        return baseline;
    }

    private bool _hasRevertedLivePreview;

    internal void Cancel_Click(object sender, RoutedEventArgs e)
    {
        if (IsSaving) return;
        RevertLivePreviewIfNeeded();
        CloseWithAnimation();
    }

    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        if (IsSaving)
        {
            base.OnClosing(e);
            e.Cancel = true;
            return;
        }
        if (!_hasRevertedLivePreview && HasUncommittedLivePreview())
        {
            RevertLivePreviewIfNeeded();
        }
        base.OnClosing(e);
    }

    internal bool HasUncommittedLivePreview()
    {
        var baseline = _editSession.Baseline;
        return (_hasAiUsageAppearancePreview && AiUsageAppearance.Current != AiUsageAppearance.From(baseline))
            || !baseline.ValueEquals(_editSession.Applied)
            || !baseline.ValueEquals(_settings)
            || !string.Equals(Loc.CurrentLanguage, baseline.Language, StringComparison.OrdinalIgnoreCase);
    }

    internal void RevertLivePreviewIfNeeded()
    {
        _livePreviewDebounce?.Stop();
        _hasRevertedLivePreview = true;
        var baseline = _editSession.Revert();
        _settings = baseline.Clone();
        AiUsageAppearance.Apply(baseline);
        _hasAiUsageAppearancePreview = false;
        AccentTheme.Apply(baseline.AccentColor, animate: IsLoaded);
        ApplyGpuPreference(GetEffectiveGpuPreference(baseline));
        InteractionSounds.Configure(baseline.EnableInteractionSounds, baseline.InteractionSoundVolume);
        ProcessPriorityPolicy.Apply(baseline.ProcessPriority);
        RuntimeLog.MinimumLevel = baseline.EnableDiagnosticLogging ? LogLevel.Debug : LogLevel.None;
        _lastAppliedFps = baseline.AnimationFps;
        AnimationConfig.Configure(baseline.AnimationFps, baseline.AutoAnimationFps);
        (Application.Current?.MainWindow as MainWindow)?.ToggleDebugMode(baseline.EnableDebugMode);
        if (Loc.CurrentLanguage != baseline.Language)
        {
            Loc.SetLanguage(baseline.Language);
        }
        SettingsChanged?.Invoke(this, baseline);
    }

    private void SocialLink_Website_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "v-notch.vercel.app/"));
    private void SocialLink_GitHub_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/V-Notch"));
    private void SocialLink_Facebook_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "www.facebook.com/rain.107/"));
    private void SocialLink_Discord_Click(object sender, RoutedEventArgs e)
    {
        HideDiscordInviteBanner(markSeen: true);
        SafeLauncher.TryOpenUrl(DiscordInviteUrl);
    }
    private void DonatePaypal_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "www.paypal.com/paypalme/PhuocLe678"));
    private void StarRepoButton_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/V-Notch"));
    private void ProjectVertex_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/Vertex"));
    private void ProjectScrollV_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/Scroll-V"));
    private void ReportBug_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/V-Notch/issues/new"));
    private void RequestFeature_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/V-Notch/issues/new?labels=enhancement&template=feature_request.md"));
    private void Discussion_Click(object sender, RoutedEventArgs e) => SafeLauncher.TryOpenUrl(string.Concat("https://", "github.com/w0otdev/V-Notch/discussions"));

    private void ClearCache_Click(object sender, RoutedEventArgs e)

    {
        try
        {
            bool confirmed = VNotch.Windows.ConfirmationDialog.Show(
                this,
                Loc.Get("settings.clearCache.confirm"),
                new VNotch.Windows.ConfirmationDialog.DialogOptions(
                    Title: Loc.Get("settings.clearCache.title"),
                    ConfirmText: Loc.Get("dialog.confirm"),
                    CancelText: Loc.Get("dialog.cancel"),
                    Icon: VNotch.Windows.ConfirmationDialog.DialogIcon.Trash,
                    Style: VNotch.Windows.ConfirmationDialog.DialogStyle.Normal,
                    DetailText: Loc.Get("settings.clearCache.detail")));

            if (!confirmed) return;

            // In-memory cache resets
            FileIconProvider.ClearCache();

            var appData = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "V-Notch");
            var baseDir = AppContext.BaseDirectory;

            int deletedCount = DeleteCacheDirectories(appData)
                             + DeleteExplicitCacheFiles(appData, baseDir);

            ClearCacheHint.Text = deletedCount > 0
                ? Loc.Get("settings.clearCache.done", deletedCount)
                : Loc.Get("settings.clearCache.clean");
        }
        catch (Exception ex)
        {
            VNotch.Services.RuntimeLog.Error(LogCategory, ex, "Error in ClearCache_Click");
            MessageBox.Show(this, Loc.Get("error.unexpected", ex.Message), Title, MessageBoxButton.OK, MessageBoxImage.Error);
        }
    }

    internal static int DeleteCacheDirectories(string appData) =>
        VNotch.Interop.DesktopMaintenanceNative.Execute<int>(new { operation = "clearCacheDirectories", path = appData });

    internal static int DeleteExplicitCacheFiles(string appData, string baseDir) =>
        VNotch.Interop.DesktopMaintenanceNative.Execute<int>(new { operation = "clearCacheFiles", path = appData, @base = baseDir });

    internal void Apply_Click(object sender, RoutedEventArgs e)
        => ApplyWithoutClosingAsync().SafeFireAndForget("SETTINGS-APPLY");

    internal bool IsSaving => _settingsSaveCount > 0;
    internal bool IsClosing => _isClosing;
    private int _settingsSaveCount;

    internal Task<bool> ApplyAndCloseAsync(Action<Exception>? showError = null) =>
        ApplySettingsAsync(closeAfterSave: true, showError);

    internal Task<bool> ApplyWithoutClosingAsync(Action<Exception>? showError = null) =>
        ApplySettingsAsync(closeAfterSave: false, showError);

    private async Task<bool> ApplySettingsAsync(bool closeAfterSave, Action<Exception>? showError)
    {
        if (_isClosing || IsSaving) return false;
        _settingsSaveCount++;
        try
        {
            var snapshot = ReadSettingsFromUi();
            ApplyPreview(snapshot);
            await SaveAsync(snapshot);
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("SETTINGS-APPLY", ex, "Settings were not fully applied.");
            if (showError != null) showError(ex);
            else MessageBox.Show(this, Loc.Get("error.settingsSave", ex.Message),
                Loc.Get("error.settingsNotSavedTitle"), MessageBoxButton.OK, MessageBoxImage.Error);
            return false;
        }
        finally { _settingsSaveCount--; }
        if (closeAfterSave) CloseWithAnimation();
        return true;
    }

    internal void Save_Click(object sender, RoutedEventArgs e)
        => ApplyAndCloseAsync().SafeFireAndForget("SETTINGS-SAVE");
    internal void CloseWithAnimation()
    {
        if (_isClosing || IsSaving) return;
        _isClosing = true;
        _navPill.Settle();

        var easeIn = new ExponentialEase { EasingMode = EasingMode.EaseIn, Exponent = 6 };
        var easeInStrong = new ExponentialEase { EasingMode = EasingMode.EaseIn, Exponent = 7 };
        int fps = VNotch.Services.AnimationConfig.TargetFps;

        var totalDur = TimeSpan.FromMilliseconds(520);

        // Window.Top/Left can still be held at the entrance animation's end value
        double currentTop = Top;
        double currentLeft = Left;
        double currentShellOpacity = Math.Clamp(MainShell.Opacity, 0.0, 1.0);
        double currentScaleX = Math.Max(0.02, ShellScale.ScaleX);
        double currentScaleY = Math.Max(0.02, ShellScale.ScaleY);
        double currentTranslateX = ShellTranslate.X;
        double currentTranslateY = ShellTranslate.Y;
        double currentRadius = Math.Max(0.0, ShellCornerRadius);
        var hwnd = new System.Windows.Interop.WindowInteropHelper(this).Handle;
        if (hwnd != IntPtr.Zero && Win32Interop.GetWindowRect(hwnd, out var winRect))
        {
            var transform = PresentationSource.FromVisual(this)?.CompositionTarget?.TransformFromDevice;
            var pos = transform?.Transform(new Point(winRect.Left, winRect.Top))
                      ?? new Point(winRect.Left, winRect.Top);
            currentLeft = pos.X;
            currentTop = pos.Y;
        }

        MainShell.BeginAnimation(OpacityProperty, null);
        ShellScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        ShellScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        ShellTranslate.BeginAnimation(TranslateTransform.XProperty, null);
        ShellTranslate.BeginAnimation(TranslateTransform.YProperty, null);
        this.BeginAnimation(TopProperty, null);
        this.BeginAnimation(LeftProperty, null);
        this.BeginAnimation(ShellCornerRadiusProperty, null);

        Top = currentTop;
        Left = currentLeft;

        // Removing a WPF animation exposes its base value. Preserve the active appearance
        MainShell.Opacity = currentShellOpacity;
        ShellScale.ScaleX = currentScaleX;
        ShellScale.ScaleY = currentScaleY;
        ShellTranslate.X = currentTranslateX;
        ShellTranslate.Y = currentTranslateY;
        ShellCornerRadius = currentRadius;
        MainShell.RenderTransformOrigin = new Point(0.5, 0.0);

        MainShell.Effect = null;
        if (MainShellShadow != null)
        {
            MainShellShadow.BeginAnimation(OpacityProperty, null);
            MainShellShadow.Effect = null;
            MainShellShadow.Visibility = Visibility.Collapsed;
        }

        MainShell.SnapsToDevicePixels = false;
        MainShell.UseLayoutRounding = false;
        this.SnapsToDevicePixels = false;
        this.UseLayoutRounding = false;
        ShellContent.SnapsToDevicePixels = false;
        ShellContent.UseLayoutRounding = false;
        RenderOptions.SetBitmapScalingMode(MainShell, BitmapScalingMode.LowQuality);

        var (activeCard, activeTranslate) = GetSectionCardParts(_activeNav);

        double notchRadius = 8;
        double notchW = 230, notchH = 32;
        double notchLeft = 0, notchTop = 0;
        if (Owner is MainWindow mainWindow)
        {
            var rect = mainWindow.GetNotchScreenRect();
            notchLeft = rect.Left;
            notchTop = rect.Top;
            notchW = rect.Width;
            notchH = rect.Height;
            notchRadius = rect.CornerRadius;
        }

        double shellWidth = ActualWidth > 0 ? ActualWidth - 36 : 824;
        double shellHeight = ActualHeight > 0 ? ActualHeight - 36 : 584;
        double targetScaleX = Math.Max(0.02, notchW / shellWidth);
        double targetScaleY = Math.Max(0.02, notchH / shellHeight);
        double targetRadius = Math.Max(notchRadius, 12);

        var squishX = new DoubleAnimation(currentScaleX, targetScaleX, totalDur)
        {
            EasingFunction = easeInStrong
        };
        Timeline.SetDesiredFrameRate(squishX, fps);

        var shrinkY = new DoubleAnimation(currentScaleY, targetScaleY, totalDur)
        {
            EasingFunction = easeInStrong
        };
        Timeline.SetDesiredFrameRate(shrinkY, fps);

        var cornerAnim = new DoubleAnimation(currentRadius, targetRadius, totalDur)
        {
            EasingFunction = easeIn
        };
        Timeline.SetDesiredFrameRate(cornerAnim, fps);

        double shellTopMargin = MainShell.Margin.Top;
        double targetLeft = notchLeft + notchW / 2.0 - ActualWidth / 2.0;
        double targetTop = notchTop - shellTopMargin;

        var flyUpWindow = new DoubleAnimation(currentTop, targetTop, totalDur)
        {
            EasingFunction = easeInStrong
        };
        Timeline.SetDesiredFrameRate(flyUpWindow, fps);

        if (Math.Abs(targetLeft - currentLeft) >= 0.5)
        {
            var flyLeftWindow = new DoubleAnimation(currentLeft, targetLeft, totalDur)
            {
                EasingFunction = easeInStrong
            };
            Timeline.SetDesiredFrameRate(flyLeftWindow, fps);
            this.BeginAnimation(LeftProperty, flyLeftWindow);
        }
        else
        {
            Left = targetLeft;
        }

        ResetExitTranslation(currentTranslateX, currentTranslateY, totalDur, easeInStrong, fps);

        squishX.Completed += (s, e) =>
        {
            StopSmoothScroll();
            // Blank and hide the layered window before destroying it
            Opacity = 0;
            Hide();
            Close();
        };

        // Fade-out order: top → bottom (Header → Card → Nav → Footer)
        AnimateExitItem(SettingsHeader, HeaderTranslate, 0);

        if (ChangelogPage is { Visibility: Visibility.Visible })
            AnimateExitOpacity(ChangelogPage, 40);
        if (activeCard != null && activeTranslate != null)
            AnimateExitItem(activeCard, activeTranslate, 60);
        if (_activeNav == NavSectionSystem && BackupCard != null && BackupCardTranslate != null)
            AnimateExitItem(BackupCard, BackupCardTranslate, 80);

        if (RepoAnnouncementBanner is { Visibility: Visibility.Visible })
            AnimateExitOpacity(RepoAnnouncementBanner, 40);
        if (DiscordInviteBanner is { Visibility: Visibility.Visible })
            AnimateExitOpacity(DiscordInviteBanner, 40);
        if (Cpp26PromptBanner is { Visibility: Visibility.Visible })
            AnimateExitOpacity(Cpp26PromptBanner, 40);
        if (RestartPromptBanner is { Visibility: Visibility.Visible })
            AnimateExitOpacity(RestartPromptBanner, 40);

        AnimateExitItem(NavPanel, NavPanelTranslate, 120);
        AnimateExitItem(FooterBar, FooterTranslate, 160);

        ShellScale.BeginAnimation(ScaleTransform.ScaleXProperty, squishX);
        ShellScale.BeginAnimation(ScaleTransform.ScaleYProperty, shrinkY);
        this.BeginAnimation(ShellCornerRadiusProperty, cornerAnim);
        this.BeginAnimation(TopProperty, flyUpWindow);

        void AnimateExitOpacity(UIElement element, int delayMs)
        {
            double startOpacity = Math.Max(0.0, Math.Min(1.0, element.Opacity));
            var fade = new DoubleAnimation(startOpacity, 0, TimeSpan.FromMilliseconds(220))
            {
                EasingFunction = easeIn,
                BeginTime = TimeSpan.FromMilliseconds(delayMs)
            };
            Timeline.SetDesiredFrameRate(fade, fps);
            element.BeginAnimation(OpacityProperty, fade);
        }

        void AnimateExitItem(UIElement element, TranslateTransform translate, int delayMs)
        {
            double startOpacity = Math.Max(0.0, Math.Min(1.0, element.Opacity));
            var fade = new DoubleAnimation(startOpacity, 0, TimeSpan.FromMilliseconds(380))
            {
                EasingFunction = easeIn,
                BeginTime = TimeSpan.FromMilliseconds(delayMs)
            };
            Timeline.SetDesiredFrameRate(fade, fps);
            element.BeginAnimation(OpacityProperty, fade);

            // Slide upward (-8px) as items disappear — the shell is collapsing up
            // toward the notch, so content should lift in the same direction.
            double startY = translate.Y;
            var slide = new DoubleAnimation(startY, startY - 8, TimeSpan.FromMilliseconds(380))
            {
                EasingFunction = easeIn,
                BeginTime = TimeSpan.FromMilliseconds(delayMs)
            };
            Timeline.SetDesiredFrameRate(slide, fps);
            translate.BeginAnimation(TranslateTransform.YProperty, slide);
        }
    }

    private bool _isClosing = false;
    public static readonly DependencyProperty ShellCornerRadiusProperty =
            DependencyProperty.Register("ShellCornerRadius", typeof(double), typeof(SettingsWindow),
                new PropertyMetadata(24.0, OnShellCornerRadiusChanged));

    public double ShellCornerRadius
    {
        get => (double)GetValue(ShellCornerRadiusProperty);
        set => SetValue(ShellCornerRadiusProperty, value);
    }

    private static void OnShellCornerRadiusChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is SettingsWindow window)
        {
            double r = (double)e.NewValue;
            if (Math.Abs(window.MainShell.CornerRadius.TopLeft - r) < 0.25 && Math.Abs(r - 24.0) > 0.01)
                return;
            window.MainShell.CornerRadius = new CornerRadius(r);
            window.FooterBar.CornerRadius = new CornerRadius(0, 0, r, r);
        }
    }

    internal NotchSettings ReadSettingsFromUi()
    {
        var snapshot = _settings.Clone();
        snapshot.AccentColor = _selectedAccent;
        snapshot.IdleWidget = IdleWidgetCombo.SelectedValue as string ?? snapshot.IdleWidget;
        snapshot.IdleShowSeconds = IdleShowSecondsCheck.IsChecked == true;
        snapshot.IdleShowDate = IdleShowDateCheck.IsChecked == true;
        snapshot.IdleHoverOnly = IdleHoverOnlyCheck.IsChecked == true;
        snapshot.IdleOpacity = IdleOpacitySlider.Value;
        snapshot.EnableNotchBorder = EnableNotchBorderCheck.IsChecked == true;
        ReadNotchColors(snapshot);

        snapshot.Width = (int)WidthSlider.Value;
        snapshot.DynamicIslandWidth = Math.Max(100, (int)DynamicIslandWidthSlider.Value);
        snapshot.DynamicIslandHeight = Math.Max(24, (int)DynamicIslandHeightSlider.Value);
        snapshot.Height = (int)HeightSlider.Value;
        snapshot.CornerRadius = (int)RadiusSlider.Value;
        snapshot.Opacity = OpacitySlider.Value / 100.0;
        snapshot.MediaBlurBrightnessBoost = BlurBrightnessSlider.Value / 100.0;
        snapshot.MediaBlurDarkOverlay = BlurDarkOverlaySlider.Value / 100.0;
        snapshot.SpotifyCanvasBrightness = SpotifyCanvasBrightnessSlider.Value / 100.0;
        snapshot.AnimationFps = (int)Math.Round(AnimationFpsSlider.Value);
        snapshot.AutoAnimationFps = AutoAnimationFpsCheck.IsChecked == true;
        snapshot.EnableInteractionSounds = InteractionSoundsCheck.IsChecked == true;
        snapshot.InteractionSoundVolume = InteractionSoundVolumeSlider.Value / 100;
        snapshot.EnableBlurEffects = EnableBlurEffectsCheck.IsChecked ?? true;
        snapshot.ShowMediaArtBackground = MediaArtBackgroundCheck.IsChecked ?? true;
        ReadLiquidGlassUi(snapshot);
        snapshot.EnableSubjectBlur = EnableSubjectBlurCheck.IsChecked ?? true;
        snapshot.EnableSmartCrop = EnableSmartCropCheck.IsChecked ?? true;
        snapshot.EnableSpotifyLyrics = EnableSpotifyLyricsCheck.IsChecked ?? true;
        snapshot.LyricsProviderPriority = string.Join(',', LyricsProviderList.Items.Cast<string>());
        snapshot.BrightenDarkLyricsBackground = BrightenDarkLyricsBackgroundCheck.IsChecked == true;
        snapshot.EnableSpotifyCanvas = EnableSpotifyCanvasCheck.IsChecked == true && SpotifyCanvasConsent.HasAccepted(snapshot);
        snapshot.EnableYouTubeSubtitles = EnableYouTubeSubtitlesCheck.IsChecked ?? true;
        snapshot.IgnoreYouTubeAutoSubtitles = IgnoreYouTubeAutoSubtitlesCheck.IsChecked ?? false;

        snapshot.SubtitlePriority = GetSubtitlePriorityString();

        snapshot.EnableDynamicIslandMode = DynamicIslandModeCheck.IsChecked ?? false;
        snapshot.EnableShadow = EnableShadowCheck.IsChecked ?? true;

        snapshot.EnableHoverExpand = HoverExpandCheck.IsChecked ?? true;
        snapshot.HoverExpandDelay = (int)HoverDelaySlider.Value;
        snapshot.DisableMouseLeaveAutoClose = DisableMouseLeaveAutoCloseCheck.IsChecked ?? false;
        snapshot.KeepMediaPinnedOnTrackChange = KeepMediaPinnedCheck.IsChecked ?? true;
        snapshot.ReopenLastViewOnExpand = ReopenLastViewCheck.IsChecked ?? false;

        if (MonitorCombo.SelectedItem is MonitorSelection.Choice monitor)
        {
            snapshot.MonitorIndex = monitor.Index;
            snapshot.MonitorDeviceId = monitor.Id;
        }
        if (CameraCombo.SelectedItem is CameraDeviceItem selectedCamera)
            snapshot.CameraDeviceId = selectedCamera.Id;
        if (VisualizerAudioCombo.SelectedItem is AudioDeviceItem selectedAudioDevice)
            snapshot.VisualizerAudioDeviceId = selectedAudioDevice.Id;
        snapshot.AutoStart = AutoStartCheck.IsChecked ?? false;
        snapshot.AllowNotchDragging = AllowNotchDraggingCheck.IsChecked == true;
        snapshot.StayBehindWindows = StayBehindWindowsCheck.IsChecked ?? false;
        snapshot.EnableHelloGreeting = HelloGreetingCheck.IsChecked ?? true;
        snapshot.EnableSpotlight = EnableSpotlightCheck.IsChecked ?? true;
        ReadSpotlightAiSettings(snapshot);
        ReadAiUsageSettings(snapshot);
        ReadTranslationSettings(snapshot);
        snapshot.EnableDebugMode = EnableDebugModeCheck.IsChecked ?? false;
        snapshot.HideOnExclusiveFullscreen = HideOnExclusiveFullscreenCheck.IsChecked ?? true;
        snapshot.HideOnWindowedFullscreen = HideOnWindowedFullscreenCheck.IsChecked ?? true;
        snapshot.EnableIdleAutoHide = IdleAutoHideCheck.IsChecked ?? false;
        snapshot.IdleAutoHideDelay = Math.Max(100, (int)Math.Round(IdleAutoHideDelaySlider.Value * 1000));
        snapshot.ShowMusicNotifications = MusicNotifyCheck.IsChecked ?? true;
        snapshot.ShowSystemNotifications = SystemNotifyCheck.IsChecked ?? true;
        snapshot.AutoDismissNotifications = AutoDismissNotifyCheck.IsChecked ?? true;
        snapshot.NotificationDuration = Math.Clamp((int)Math.Round(NotificationDurationSlider.Value * 1000), 1500, 15000);
        snapshot.ShowBatteryIndicator = ShowBatteryCheck.IsChecked ?? true;
        snapshot.ShowBatteryPercentage = ShowBatteryPercentageCheck.IsChecked ?? false;
        snapshot.ControlCenterOrder = _controlCenterOrder;
        snapshot.ShowNetworkIndicator = ShowNetworkCheck.IsChecked ?? true;
        snapshot.ShowDisplayIndicator = ShowDisplayCheck.IsChecked ?? true;
        snapshot.ShowSettingsButton = ShowSettingsButtonCheck.IsChecked ?? true;
        snapshot.BatteryDeviceId = BatteryDeviceCombo.SelectedValue as string ?? _settings.BatteryDeviceId;
        snapshot.HideCamera = HideCameraCheck.IsChecked ?? false;
        snapshot.ClipboardHotkey = ClipboardHotkeyBox.Text.Trim();
        snapshot.ClipboardAutoDeleteSensitive = TraySensitiveCheck.IsChecked == true;
        snapshot.ClipboardCaptureText = TrayTextCheck.IsChecked == true;
        snapshot.ClipboardCaptureImages = TrayImagesCheck.IsChecked == true;
        snapshot.ClipboardCaptureFiles = TrayFilesCheck.IsChecked == true;
        snapshot.ClipboardCaptureDelay = (int)TrayDelaySlider.Value;

        snapshot.EnableWeather = EnableWeatherCheck.IsChecked ?? false;
        snapshot.ManualCity = ManualCityTextBox.Text?.Trim() ?? string.Empty;

        snapshot.EnableLocalOnlyMode = LocalOnlyModeCheck.IsChecked ?? false;
        snapshot.AutoCheckUpdates = AutoCheckUpdatesCheck.IsChecked ?? true;
        snapshot.IncludePrereleaseUpdates = IncludePrereleaseUpdatesCheck.IsChecked == true;
        snapshot.EnableOnlineArtworkLookup = EnableOnlineArtworkCheck.IsChecked ?? true;
        snapshot.EnableOnlineLyrics = EnableOnlineLyricsCheck.IsChecked ?? true;
        snapshot.EnablePrivacyIndicators = EnablePrivacyIndicatorsCheck.IsChecked ?? true;
        snapshot.EnableBrowserUrlInspection = EnableBrowserUrlInspectionCheck.IsChecked ?? true;
        snapshot.EnableDiagnosticLogging = EnableDiagnosticLoggingCheck.IsChecked ?? true;
        snapshot.EnableSpotlightHistory = EnableSpotlightHistoryCheck.IsChecked ?? true;
        ReadAdditionalPrivacy(snapshot);

        snapshot.EnableYouTubeApi = YouTubeApiCheck.IsChecked ?? false;
        snapshot.YouTubeApiKey = YouTubeApiKeyPasswordBox.Password?.Trim() ?? "";

        if (LanguageCombo.SelectedItem is System.Windows.Controls.ComboBoxItem langItem && langItem.Tag is string langCode)
            snapshot.Language = langCode;

        if (WidgetCombo.SelectedItem is System.Windows.Controls.ComboBoxItem widgetItem && widgetItem.Tag is string widgetCode)
            snapshot.ExpandedWidget = widgetCode;


        if (ClockPageStyleCombo?.SelectedItem is System.Windows.Controls.ComboBoxItem clockItem && clockItem.Tag is string clockCode)
            snapshot.ClockPageStyle = clockCode;

        if (ProcessPriorityCombo?.SelectedItem is System.Windows.Controls.ComboBoxItem priorityItem && priorityItem.Tag is string priorityTag)
            snapshot.ProcessPriority = ProcessPriorityPolicy.Normalize(priorityTag);

        if (GpuPreferenceCombo?.SelectedItem is System.Windows.Controls.ComboBoxItem gpuItem && gpuItem.Tag is string gpuTag && int.TryParse(gpuTag, out int gpuPref))
            snapshot.GpuPreference = gpuPref;

        return snapshot;
    }

    internal bool ApplyPreview(NotchSettings snapshot)
    {
        AccentTheme.Apply(snapshot.AccentColor, animate: IsLoaded);
        _hasRevertedLivePreview = false;
        var appliedSettings = _editSession.Applied;
        InteractionSounds.Configure(snapshot.EnableInteractionSounds, snapshot.InteractionSoundVolume);
        RuntimeLog.MinimumLevel = snapshot.EnableDiagnosticLogging ? LogLevel.Debug : LogLevel.None;
        if (_lastAppliedFps != snapshot.AnimationFps || appliedSettings.AutoAnimationFps != snapshot.AutoAnimationFps)
        {
            _lastAppliedFps = snapshot.AnimationFps;
            VNotch.Services.AnimationConfig.Configure(snapshot.AnimationFps, snapshot.AutoAnimationFps);
            AnimationPrimitives.ApplyFpsToTree(this);
        }

        if (IsLiquidGlassConfigChanged(appliedSettings, snapshot))
        {
            ApplyLiquidGlassSkin();
        }

        bool hasChanges = _editSession.Preview(snapshot);
        _settings = snapshot.Clone();
        RefreshPerformancePresetSelectionUi(_settings);

        if (hasChanges)
        {
            SettingsChanged?.Invoke(this, _settings);
        }

        return hasChanges;
    }

    private static bool IsLiquidGlassConfigChanged(NotchSettings? oldSettings, NotchSettings? newSettings)
    {
        if (oldSettings == null || newSettings == null) return true;
        if (!string.Equals(oldSettings.NotchStyle, newSettings.NotchStyle, StringComparison.OrdinalIgnoreCase))
            return true;
        if (!string.Equals(oldSettings.LiquidGlassPreset, newSettings.LiquidGlassPreset, StringComparison.OrdinalIgnoreCase))
            return true;
        if ((oldSettings.LiquidGlass == null) != (newSettings.LiquidGlass == null))
            return true;
        if (oldSettings.LiquidGlass != null && newSettings.LiquidGlass != null && !oldSettings.LiquidGlass.ValueEquals(newSettings.LiquidGlass))
            return true;
        return false;
    }

    internal Task SaveAsync(NotchSettings snapshot, CancellationToken ct = default) =>
        PersistSettingsAsync(snapshot, () => _editSession.Commit(snapshot), ct);

    private async Task PersistSettingsAsync(NotchSettings snapshot, Action commit, CancellationToken ct)
    {
        _settingsSaveCount++;
        try
        {
            await _settingsAppService.ApplyAsync(snapshot, ct);
            commit();
        }
        finally { _settingsSaveCount--; }
    }

    private void Save(NotchSettings snapshot)
    {
        SaveAsync(snapshot, _translationDownload?.Token ?? CancellationToken.None).SafeFireAndForget("SETTINGS-APPLY");
    }

    private void ApplySettingsFromUi(bool persist = true)
    {
        var snapshot = ReadSettingsFromUi();
        ApplyPreview(snapshot);
        if (persist)
        {
            Save(snapshot);
        }
    }

    #endregion

    private void ResetExitTranslation(double currentTranslateX, double currentTranslateY, TimeSpan totalDur, IEasingFunction easeInStrong, int fps)
    {
        if (Math.Abs(currentTranslateY) >= 0.5)
        {
            var resetTranslateY = new DoubleAnimation(currentTranslateY, 0.0, totalDur)
            {
                EasingFunction = easeInStrong
            };
            Timeline.SetDesiredFrameRate(resetTranslateY, fps);
            ShellTranslate.BeginAnimation(TranslateTransform.YProperty, resetTranslateY);
        }
        else
        {
            ShellTranslate.Y = 0.0;
        }

        if (Math.Abs(currentTranslateX) >= 0.5)
        {
            var resetTranslateX = new DoubleAnimation(currentTranslateX, 0.0, totalDur)
            {
                EasingFunction = easeInStrong
            };
            Timeline.SetDesiredFrameRate(resetTranslateX, fps);
            ShellTranslate.BeginAnimation(TranslateTransform.XProperty, resetTranslateX);
        }
        else
        {
            ShellTranslate.X = 0.0;
        }
    }

}
