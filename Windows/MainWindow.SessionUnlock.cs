using System.Windows;
using System.Windows.Threading;
using Microsoft.Win32;

namespace VNotch;

public partial class MainWindow
{
    private bool _sessionFeedbackSubscribed;
    private long _lastUnlockFeedbackTick;

    private void InitializeSessionUnlockFeedback()
    {
        if (_sessionFeedbackSubscribed) return;
        SystemEvents.SessionSwitch += OnWindowsSessionSwitch;
        _sessionFeedbackSubscribed = true;
    }

    private void OnWindowsSessionSwitch(object sender, SessionSwitchEventArgs e)
    {
        if (e.Reason is not (SessionSwitchReason.SessionUnlock or SessionSwitchReason.SessionLock)) return;
        if (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished) return;
        Dispatcher.BeginInvoke(DispatcherPriority.Background, (Action)(() =>
        {
            if (_cleanedUp) return;
            if (e.Reason == SessionSwitchReason.SessionLock)
            {
                HandleSessionLock();
                return;
            }
            long now = Environment.TickCount64;
            if (_lastUnlockFeedbackTick != 0 && now - _lastUnlockFeedbackTick < 2000) return;
            _lastUnlockFeedbackTick = now;
            WakeFromIdle();
            CompactUnlockFeedback.Play();
            ExpandedUnlockFeedback.Play();
        }));
    }

    private void HandleSessionLock()
    {
        _lastUnlockFeedbackTick = 0;
        CompactUnlockFeedback.Stop();
        ExpandedUnlockFeedback.Stop();
        CancelAppNotificationBannerImmediate();
        if (IsCameraPreviewLifecycleActive)
        {
            StopCameraPreviewForViewExit();
        }
        _hoverCollapseTimer.Stop();
        _hoverThumbnailDelayTimer.Stop();
        CollapseAll();
        if (!_isDebugViewLocked && _transitionCoordinator.Snapshot.TargetView != VNotch.Models.NotchView.Compact)
        {
            _transitionCoordinator.RequestCollapse("SessionLock");
        }
        DismissOpenTranslationWindows();
    }

    private static void DismissOpenTranslationWindows()
    {
        if (Application.Current?.Windows is not { } windows)
        {
            return;
        }

        foreach (TranslationWindow translationWindow in windows.OfType<TranslationWindow>().ToArray())
        {
            if (translationWindow.IsVisible)
            {
                translationWindow.Dismiss();
            }
        }
    }

    private void DisposeSessionUnlockFeedback()
    {
        if (_sessionFeedbackSubscribed)
        {
            SystemEvents.SessionSwitch -= OnWindowsSessionSwitch;
            _sessionFeedbackSubscribed = false;
        }
        CompactUnlockFeedback.Stop();
        ExpandedUnlockFeedback.Stop();
    }
}
