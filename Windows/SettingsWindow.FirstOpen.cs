using System.Collections.Generic;
using System.Windows;
using System.Windows.Automation.Peers;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private enum FirstShowState
    {
        ReadyForRealShow,
        StandbyPrewarm,
        AwaitingFrame,
        Shown
    }

    internal bool HasCompletedFirstShow => _firstShowState == FirstShowState.Shown;
    private FirstShowState _firstShowState;
    private bool _deviceDiscoveryStarted;
    private bool _postEntranceWorkScheduled;
    private bool _monitorChoicesRefreshDeferred;

    private bool IsDeferringBackgroundInitialization => _firstShowState == FirstShowState.StandbyPrewarm;

    protected override AutomationPeer OnCreateAutomationPeer() =>
        new SettingsWindowAutomationPeer(this);

    private sealed class SettingsWindowAutomationPeer(SettingsWindow owner) : WindowAutomationPeer(owner)
    {
        protected override List<AutomationPeer>? GetChildrenCore() => null;
    }

    private bool _preparingForFirstShow;
    private double _prewarmOpacity;
    private bool _prewarmShowActivated;

    internal async Task PrepareForFirstShowAsync()
    {
        Dispatcher.VerifyAccess();
        if (_monitorChoicesClosed || _firstShowState != FirstShowState.StandbyPrewarm) return;
        _preparingForFirstShow = true;
        _prewarmOpacity = Opacity;
        _prewarmShowActivated = ShowActivated;
        _firstShowState = FirstShowState.StandbyPrewarm;
        try
        {
            // A hidden Measure does not realize all WPF templates. Attach the
            // content to its native surface once without exposing or activating it.
            ShowActivated = false;
            Opacity = 0;
            MainShell.Opacity = 1;
            SettingsHeader.Opacity = 1;
            NavPanel.Opacity = 1;
            Show();
            UpdateLayout();
            await Dispatcher.InvokeAsync(static () => { }, DispatcherPriority.Render);
        }
        finally
        {
            if (_firstShowState == FirstShowState.StandbyPrewarm && !_monitorChoicesClosed)
            {
                if (IsVisible) Hide();
                RestorePrewarmPresentation();
            }
            _preparingForFirstShow = false;
        }
    }

    private void RestorePrewarmPresentation()
    {
        MainShell.Opacity = 0;
        SettingsHeader.Opacity = 0;
        NavPanel.Opacity = 0;
        Opacity = _prewarmOpacity;
        ShowActivated = _prewarmShowActivated;
    }

    internal void ActivatePreparedWindow(NotchSettings settings, bool snapshotMatches, bool isHotkeyRegistered)
    {
        Dispatcher.VerifyAccess();
        if (_preparingForFirstShow) RestorePrewarmPresentation();
        if (!snapshotMatches)
        {
            RefreshPreparedSettings(settings, isHotkeyRegistered);
        }
        else
        {
            SetSpotlightHotkeyStatus(isHotkeyRegistered);
            _monitorChoicesRefreshDeferred = true;
        }

        _firstShowState = FirstShowState.ReadyForRealShow;
        CenterOnOwnerMonitorWorkArea();
        if (IsVisible) CompleteFirstRealShow();
    }

    private void CenterOnOwnerMonitorWorkArea()
    {
        if (Owner is not MainWindow mainWindow) return;
        IntPtr ownerHwnd = new System.Windows.Interop.WindowInteropHelper(mainWindow).Handle;
        if (ownerHwnd == IntPtr.Zero || !Win32Interop.GetWindowRect(ownerHwnd, out var ownerRect)) return;

        var centerPt = new Win32Interop.POINT
        {
            X = (ownerRect.Left + ownerRect.Right) / 2,
            Y = (ownerRect.Top + ownerRect.Bottom) / 2
        };
        IntPtr monitor = Win32Interop.MonitorFromPoint(centerPt, 2); // MONITOR_DEFAULTTONEAREST
        if (monitor == IntPtr.Zero) return;

        var info = new Win32Interop.MONITORINFO();
        if (!Win32Interop.GetMonitorInfo(monitor, ref info)) return;

        double scaleX = 1.0, scaleY = 1.0;
        if (Win32Interop.GetDpiForMonitor(monitor, 0, out uint dpiX, out uint dpiY) == 0 && dpiX > 0 && dpiY > 0)
        {
            scaleX = dpiX / 96.0;
            scaleY = dpiY / 96.0;
        }
        else if (PresentationSource.FromVisual(this)?.CompositionTarget is { } target)
        {
            scaleX = target.TransformToDevice.M11;
            scaleY = target.TransformToDevice.M22;
        }

        double workLeft = info.rcWork.Left / scaleX;
        double workTop = info.rcWork.Top / scaleY;
        double workWidth = (info.rcWork.Right - info.rcWork.Left) / scaleX;
        double workHeight = (info.rcWork.Bottom - info.rcWork.Top) / scaleY;

        double w = ActualWidth > 0 ? ActualWidth : Width;
        double h = ActualHeight > 0 ? ActualHeight : Height;
        if (!double.IsFinite(w) || w <= 0 || !double.IsFinite(h) || h <= 0) return;

        Left = workLeft + Math.Max(0, (workWidth - w) / 2.0);
        Top = workTop + Math.Max(0, (workHeight - h) / 2.0);
    }

    internal void RefreshPreparedSettings(NotchSettings settings, bool isHotkeyRegistered)
    {
        Dispatcher.VerifyAccess();
        _settings = settings.Clone();
        _editSession.Reset(settings);
        _isSpotlightHotkeyRegistered = isHotkeyRegistered;
        LoadSettings();
        _editSession.Preview(ReadSettingsFromUi());
        _settings = _editSession.Applied;
    }

    private void OnFirstShowVisibilityChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (!IsVisible && _firstShowState == FirstShowState.AwaitingFrame)
        {
            CompositionTarget.Rendering -= StartEntranceOnFrame;
            _firstShowState = FirstShowState.ReadyForRealShow;
        }
        if (!IsVisible || _firstShowState != FirstShowState.ReadyForRealShow) return;
        if (IsLoaded)
        {
            CompleteFirstRealShow();
        }
        else
        {
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, CompleteFirstRealShow);
        }
    }

    private void CompleteFirstRealShow()
    {
        if (!IsVisible || _firstShowState != FirstShowState.ReadyForRealShow) return;
        // Do not spend the entrance duration realizing templates or showing the HWND.
        _firstShowState = FirstShowState.AwaitingFrame;
        CompositionTarget.Rendering += StartEntranceOnFrame;
    }

    private void StartEntranceOnFrame(object? sender, EventArgs e)
    {
        CompositionTarget.Rendering -= StartEntranceOnFrame;
        if (!IsVisible || _isClosing || _firstShowState != FirstShowState.AwaitingFrame) return;
        _firstShowState = FirstShowState.Shown;
        PlayEntranceAnimation();
    }

    private void SchedulePostEntranceWork()
    {
        if (_postEntranceWorkScheduled || _isClosing || Dispatcher.HasShutdownStarted) return;
        _postEntranceWorkScheduled = true;
        Dispatcher.BeginInvoke(DispatcherPriority.ApplicationIdle, () =>
        {
            if (_isClosing || Dispatcher.HasShutdownStarted) return;
            SubscribeDisplaySettingsChanged();
            ShowDiscordInviteBannerIfNeeded();
            ShowCpp26BannerIfNeeded();
            if (_monitorChoicesRefreshDeferred)
            {
                _monitorChoicesRefreshDeferred = false;
                RefreshMonitorChoices(preserveSelection: true);
            }
            EnsureSectionData(_activeNav);
            if (_settings.AutoCheckUpdates)
            {
                _updatePresenter.CheckForUpdatesAsync().SafeFireAndForget("SETTINGS-UPDATE-CHECK");
            }
            LoadRepoAnnouncementsAsync().SafeFireAndForget("SETTINGS-ANNOUNCEMENTS");
            // Search rows are indexed on first search focus/entry, not on open: indexing walks all
            // panels and builds the all-locale reverse translation index.
        });
    }

    private void EnsureSectionData(string section)
    {
        if (_isClosing || IsDeferringBackgroundInitialization) return;

        // Search can display live rows from any of these sections.
        if (!_deviceDiscoveryStarted && section is NavSectionDevices or NavSectionSearching)
        {
            _deviceDiscoveryStarted = true;
            LoadCameraDevices().SafeFireAndForget("SETTINGS-CAMERA-DEVICES");
            LoadVisualizerAudioDevices().SafeFireAndForget("SETTINGS-AUDIO-DEVICES");
        }
        if (!_translationHardwareStarted && section is "Translation" or NavSectionSearching)
        {
            _translationHardwareStarted = true;
            DetectTranslationHardwareAsync().SafeFireAndForget("SETTINGS-TRANSLATION-HW");
        }
        if (!_recommendedPerfPresetStarted && section is NavSectionPerformance or NavSectionSearching)
            LoadPerformancePresetsUi();
    }
}
