using System;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private const string LocKeyUpdateReady = "update.readyToUpdate";
    private const string LocKeyUpdateVersion = "update.version";
    private const string LocKeyUpdateClickToInstall = "update.clickToInstall";
    private UiScheduledTimer? _updatePulseTimer;
    private DateTime _updatePulseStartedAtUtc;

    [System.Runtime.InteropServices.LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_animation_compute_update_pulse_rgb(double elapsedMs, out byte outR, out byte outG, out byte outB);

    private void UpdateCheckTimer_Tick(object? sender, EventArgs e)
    {
        if (_updateService == null) return;
        CheckForUpdatesAsync().SafeFireAndForget("UPDATER");
    }

    private void OnUpdateCheckCompleted(object? sender, UpdateInfo? updateInfo)
    {
        Dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() =>
        {
            SetAvailableUpdate(updateInfo);
        }));
    }

    internal void SetAvailableUpdate(UpdateInfo? updateInfo)
    {
        if (_isUpdateInstalling) return;

        if (updateInfo?.IsPrerelease == true && !_settings.IncludePrereleaseUpdates)
        {
            if (_availableUpdate?.IsPrerelease == true)
            {
                _isUpdateAvailable = false;
                _availableUpdate = null;
                HideUpdateNotification();
            }
            return;
        }

        if (updateInfo != null)
        {
            if (updateInfo.IsNewerVersion)
            {
                if (_availableUpdate != null &&
                    UpdateService.CompareVersions(updateInfo.Version, _availableUpdate.Version) < 0)
                {
                    return;
                }

                _isUpdateAvailable = true;
                _availableUpdate = updateInfo;
                ShowUpdateNotification();
            }
            else
            {
                _isUpdateAvailable = false;
                _availableUpdate = null;
                HideUpdateNotification();
            }
        }
    }

    private async Task CheckForUpdatesAsync()
    {
        int generation = System.Threading.Interlocked.Increment(ref _updateCheckGeneration);

        if (_updateService == null || _isUpdateInstalling || !_settings.AutoCheckUpdates || _settings.EnableLocalOnlyMode)
            return;

        try
        {
            bool includePrereleases = _settings.IncludePrereleaseUpdates;
            var updateInfo = await _updateService.CheckForUpdatesAsync(includePrereleases);

            // A later manual/timer check owns the UI state. Never let an older
            // response overwrite it, or alter the notification during install.
            if (generation != System.Threading.Volatile.Read(ref _updateCheckGeneration) ||
                _isUpdateInstalling || includePrereleases != _settings.IncludePrereleaseUpdates)
            {
                return;
            }

            SetAvailableUpdate(updateInfo);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("UPDATE", $"Background update check failed: {ex.Message}");
        }
    }

    private void ShowUpdateNotification()
    {
        if (_availableUpdate == null || !_availableUpdate.IsNewerVersion)
        {
            _isUpdateAvailable = false;
            HideUpdateNotification();
            return;
        }

        int visibilityGeneration = ++_updateVisibilityGeneration;
        bool wasVisible = UpdateNotificationButton.Visibility == Visibility.Visible;
        double iconRestY = _settings.EnableDynamicIslandMode ? 5 : 0;

        UpdateNotificationButton.Tag = Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version?.ToString() ?? "-");
        SetUpdateInlineTooltipContent(
            Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version?.ToString() ?? "-"),
            Loc.Get(LocKeyUpdateClickToInstall));

        // Do not reveal the status-bar update badge onto the collapsed pill or clipboard toolbar;
        // AnimateStatusBarReveal(true) will present it cleanly when an eligible expanded view opens.
        if (!_isExpanded || _isSecondaryView)
        {
            StopUpdatePulseAnimation();
            return;
        }

        if (ExpandedStatusBarHost != null)
        {
            ExpandedStatusBarHost.Visibility = Visibility.Visible;
            ExpandedStatusBarHost.IsHitTestVisible = true;
        }

        // A visible button may actually be halfway through a stale fade-out.
        // Remove that clock before restoring its visible base state.
        UpdateNotificationButton.BeginAnimation(OpacityProperty, null);
        UpdateNotificationTranslate.BeginAnimation(TranslateTransform.YProperty, null);
        UpdateNotificationButton.Visibility = Visibility.Visible;
        UpdateNotificationButton.IsHitTestVisible = true;
        UpdateNotificationButton.Cursor = Cursors.Hand;
        UpdateNotificationButton.Opacity = 1.0;
        UpdateNotificationTranslate.Y = iconRestY;

        if (wasVisible)
        {
            if (!_isUpdateInstalling)
            {
                if (UpdateNotificationButton.IsVisible)
                {
                    StartUpdatePulseAnimation();
                }
                else
                {
                    Dispatcher.BeginInvoke(new Action(() =>
                    {
                        if (visibilityGeneration == _updateVisibilityGeneration)
                            StartUpdatePulseAnimation();
                    }), DispatcherPriority.Loaded);
                }
            }
            return;
        }

        UpdateIconBrush.BeginAnimation(SolidColorBrush.ColorProperty, null);
        UpdateIconBrush.Color = Color.FromRgb(48, 209, 88);

        var fadeIn = new DoubleAnimation
        {
            From = 0,
            To = 1.0,
            Duration = TimeSpan.FromMilliseconds(400),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        var slideIn = new DoubleAnimation
        {
            From = iconRestY - 4,
            To = iconRestY,
            Duration = TimeSpan.FromMilliseconds(400),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        fadeIn.Completed += (s, e) =>
        {
            Dispatcher.BeginInvoke(new Action(() =>
            {
                if (visibilityGeneration != _updateVisibilityGeneration ||
                    !_isUpdateAvailable ||
                    _isUpdateInstalling ||
                    UpdateNotificationButton.Visibility != Visibility.Visible)
                {
                    return;
                }

                StartUpdatePulseAnimation();
            }), DispatcherPriority.Render);
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeIn, VNotch.Services.AnimationConfig.TargetFps);
        UpdateNotificationButton.BeginAnimation(OpacityProperty, fadeIn);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideIn, VNotch.Services.AnimationConfig.TargetFps);
        UpdateNotificationTranslate.BeginAnimation(TranslateTransform.YProperty, slideIn);
    }

    private void HideUpdateNotification()
    {
        int visibilityGeneration = ++_updateVisibilityGeneration;
        HideUpdateInlineTooltip();
        StopUpdatePulseAnimation();

        if (UpdateNotificationButton.Visibility == Visibility.Collapsed)
        {
            UpdateNotificationButton.BeginAnimation(OpacityProperty, null);
            UpdateNotificationButton.Opacity = 0;
            return;
        }

        UpdateNotificationButton.IsHitTestVisible = false;
        UpdateNotificationButton.Cursor = Cursors.Hand;

        var fadeOut = new DoubleAnimation
        {
            To = 0,
            Duration = TimeSpan.FromMilliseconds(300),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };

        fadeOut.Completed += (s, e) =>
        {
            if (visibilityGeneration != _updateVisibilityGeneration || _isUpdateAvailable)
                return;

            UpdateNotificationButton.Visibility = Visibility.Collapsed;
            UpdateNotificationButton.BeginAnimation(OpacityProperty, null);
            UpdateNotificationButton.Opacity = 0;
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOut, VNotch.Services.AnimationConfig.TargetFps);
        UpdateNotificationButton.BeginAnimation(OpacityProperty, fadeOut);
    }

    private void StartUpdatePulseAnimation()
    {
        if (_cleanedUp || UpdateIconBrush == null ||
            !_isUpdateAvailable ||
            _isUpdateInstalling ||
            !_isExpanded ||
            AnimationConfig.ReduceMotion ||
            UpdateNotificationButton.Visibility != Visibility.Visible ||
            !UpdateNotificationButton.IsVisible)
        {
            return;
        }

        UpdateIconBrush.BeginAnimation(SolidColorBrush.ColorProperty, null);
        UpdateIconBrush.Color = Color.FromRgb(48, 209, 88);

        if (_updatePulseTimer == null)
        {
            _updatePulseTimer = new UiScheduledTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(33) };
            _updatePulseTimer.Tick += UpdatePulseTimer_Tick;
        }
        _updatePulseStartedAtUtc = DateTime.UtcNow;
        _updatePulseTimer.Start();
    }

    private void UpdatePulseTimer_Tick(object? sender, EventArgs e)
    {
        if (_cleanedUp || UpdateIconBrush == null) { StopUpdatePulseAnimationCore(); return; }
        if (!_isUpdateAvailable || !_isExpanded || AnimationConfig.ReduceMotion ||
            UpdateNotificationButton.Visibility != Visibility.Visible || !UpdateNotificationButton.IsVisible)
        {
            StopUpdatePulseAnimation();
            return;
        }
        double elapsedMs = (DateTime.UtcNow - _updatePulseStartedAtUtc).TotalMilliseconds;
        if (vn_animation_compute_update_pulse_rgb(elapsedMs, out byte r, out byte g, out byte b) == 0)
        {
            UpdateIconBrush.Color = Color.FromRgb(r, g, b);
        }
    }

    private void StopUpdatePulseAnimation() => StopUpdatePulseAnimationCore();
    private void StopUpdatePulseAnimationCore()
    {
        _updatePulseTimer?.Stop();
        if (_cleanedUp && _updatePulseTimer != null)
        {
            _updatePulseTimer.Tick -= UpdatePulseTimer_Tick;
            _updatePulseTimer.Dispose();
            _updatePulseTimer = null;
        }
        if (UpdateIconBrush != null) { UpdateIconBrush.BeginAnimation(SolidColorBrush.ColorProperty, null); UpdateIconBrush.Color = Color.FromRgb(48, 209, 88); }
    }

    private void UpdateNotification_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;

        if (_updateService == null || _availableUpdate == null || _isUpdateInstalling) return;
        InstallAvailableUpdateAsync().SafeFireAndForget("UPDATER");
    }

    private async Task InstallAvailableUpdateAsync()
    {
        if (_updateService == null || _availableUpdate == null || _isUpdateInstalling) return;

        _isUpdateInstalling = true;
        UpdateNotificationButton.Tag = Loc.Get("update.preparing");
        UpdateNotificationButton.Cursor = Cursors.Wait;
        UpdateNotificationButton.Opacity = 0.95;
        StopUpdatePulseAnimation();
        SetUpdateInlineTooltipContent(Loc.Get("update.preparing"), Loc.Get("update.openingUpdater"));
        ShowUpdateInlineTooltip();

        var updateProgressWindow = new UpdateDownloadWindow();
        updateProgressWindow.SetIndeterminate(Loc.Get("update.preparing"));
        updateProgressWindow.Show();

        var downloadProgress = new Progress<double>(p =>
        {
            if (p < 0)
            {
                updateProgressWindow.SetIndeterminate(Loc.Get("update.downloading"));
                UpdateNotificationButton.Tag = Loc.Get("update.downloading");
                SetUpdateInlineTooltipContent(Loc.Get("update.downloading"), Loc.Get("update.pleaseWait"));
                return;
            }

            updateProgressWindow.SetStatus(Loc.Get("update.downloadingPercent", (int)p));
            updateProgressWindow.SetProgress(p);
            UpdateNotificationButton.Tag = Loc.Get("update.downloadingPercent", (int)p);
            SetUpdateInlineTooltipContent(Loc.Get("update.downloadingPercent", (int)p), Loc.Get("update.pleaseWait"));
        });

        try
        {
            var installed = await _updateService.DownloadAndInstallUpdateAsync(_availableUpdate, downloadProgress, CancellationToken.None);

            if (!installed)
            {
                updateProgressWindow.Close();
                _isUpdateInstalling = false;
                UpdateNotificationButton.Tag = Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version);
                UpdateNotificationButton.Cursor = Cursors.Hand;
                UpdateNotificationButton.Opacity = 1.0;
                SetUpdateInlineTooltipContent(
                    Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version),
                    Loc.Get(LocKeyUpdateClickToInstall));
                StartUpdatePulseAnimation();
                MessageBox.Show(
                    Loc.Get("error.updateFailed"),
                    Loc.Get("error.updateFailedTitle"),
                    MessageBoxButton.OK,
                    MessageBoxImage.Warning);
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("UPDATER", ex, "Update installation failed");
            updateProgressWindow.Close();
            _isUpdateInstalling = false;
            UpdateNotificationButton.Tag = Loc.Get(LocKeyUpdateVersion, _availableUpdate?.Version?.ToString() ?? "-");
            UpdateNotificationButton.Cursor = Cursors.Hand;
            UpdateNotificationButton.Opacity = 1.0;
            SetUpdateInlineTooltipContent(
                Loc.Get(LocKeyUpdateVersion, _availableUpdate?.Version?.ToString() ?? "-"),
                Loc.Get(LocKeyUpdateClickToInstall));
            StartUpdatePulseAnimation();
            MessageBox.Show(
                Loc.Get("error.updateError"),
                Loc.Get("error.updateErrorTitle"),
                MessageBoxButton.OK,
                MessageBoxImage.Error);
        }
    }

    private void UpdateNotification_MouseEnter(object sender, MouseEventArgs e)
    {
        _suspendTopmostUntilUtc = DateTime.UtcNow.AddMilliseconds(1200);
        AnimateUpdateNotificationHover(true);
        ShowUpdateInlineTooltip();

        if (_availableUpdate != null && !_isUpdateInstalling)
        {
            UpdateNotificationButton.Tag = Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version);
            SetUpdateInlineTooltipContent(
                Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version),
                Loc.Get(LocKeyUpdateClickToInstall));
        }
    }

    private void UpdateNotification_MouseLeave(object sender, MouseEventArgs e)
    {
        HideUpdateInlineTooltip();
        AnimateUpdateNotificationHover(false);
    }

    private void AnimateUpdateNotificationHover(bool isEnter)
    {
        if (UpdateNotificationButton.CacheMode != null)
            UpdateNotificationButton.CacheMode = null;

        int fps = VNotch.Services.AnimationConfig.TargetFps;
        var scaleAnim = new DoubleAnimation
        {
            To = isEnter ? 1.10 : 1.0,
            Duration = TimeSpan.FromMilliseconds(isEnter ? 180 : 220),
            EasingFunction = isEnter
                ? new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.20 }
                : _easeQuadOut
        };

        if (!isEnter)
        {
            scaleAnim.Completed += (_, _) =>
            {
                if (!UpdateNotificationButton.IsMouseOver)
                    UpdateNotificationButton.CacheMode = null;
            };
        }

        Timeline.SetDesiredFrameRate(scaleAnim, fps);
        UpdateNotificationScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim, HandoffBehavior.SnapshotAndReplace);
        UpdateNotificationScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim, HandoffBehavior.SnapshotAndReplace);
    }

    private void SetUpdateInlineTooltipContent(string status, string hint)
    {
        if (UpdateInlineTitleText != null) UpdateInlineTitleText.Text = Loc.Get(LocKeyUpdateReady);
        UpdateInlineStatusText.Text = status;
        UpdateInlineHintText.Text = hint;
    }

    private void ShowUpdateInlineTooltip()
    {
        if (!_isUpdateAvailable || UpdateNotificationButton.Visibility != Visibility.Visible)
            return;

        _isUpdateTooltipOpen = true;
        _suspendTopmostUntilUtc = DateTime.UtcNow.AddMilliseconds(1200);
        UpdateInlineTooltip.BeginAnimation(OpacityProperty, null);
        UpdateInlineTooltip.Visibility = Visibility.Visible;

        var fadeIn = new DoubleAnimation
        {
            To = 1.0,
            Duration = TimeSpan.FromMilliseconds(140),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeIn, VNotch.Services.AnimationConfig.TargetFps);
        UpdateInlineTooltip.BeginAnimation(OpacityProperty, fadeIn, HandoffBehavior.SnapshotAndReplace);
    }

    private void HideUpdateInlineTooltip()
    {
        _isUpdateTooltipOpen = false;
        _suspendTopmostUntilUtc = DateTime.UtcNow.AddMilliseconds(220);

        if (UpdateInlineTooltip.Visibility != Visibility.Visible) return;

        UpdateInlineTooltip.BeginAnimation(OpacityProperty, null);
        var fadeOut = new DoubleAnimation
        {
            To = 0.0,
            Duration = TimeSpan.FromMilliseconds(120),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };

        fadeOut.Completed += (_, _) =>
        {
            UpdateInlineTooltip.Visibility = Visibility.Collapsed;
            UpdateInlineTooltip.Opacity = 0;
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOut, VNotch.Services.AnimationConfig.TargetFps);
        UpdateInlineTooltip.BeginAnimation(OpacityProperty, fadeOut, HandoffBehavior.SnapshotAndReplace);
    }
}
