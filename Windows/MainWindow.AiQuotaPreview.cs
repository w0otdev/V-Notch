using System.Windows.Interop;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.AiUsage;

namespace VNotch;

public partial class MainWindow
{
    private HwndSource? _aiQuotaPreviewSource;
    private uint _aiQuotaPreviewMessage;
    private bool _m05WakeAttached;
    private bool _sessionDrainQueued;

    private void InitializeAiQuotaPreview()
    {
        if (_aiQuotaPreviewSource != null) return;
        var source = HwndSource.FromHwnd(new WindowInteropHelper(this).Handle);
        if (source == null) return;
        _aiQuotaPreviewSource = source;
        source.AddHook(OnAiQuotaPreviewMessage);
        M05SessionChannel.Shared.AttachWakeHwnd(source.Handle);
        M10SessionChannel.Shared.AttachWakeHwnd(source.Handle);
        _m05WakeAttached = true;
        try
        {
            if (AiQuotaPreview.Register(source.Handle, out _aiQuotaPreviewMessage) != 0)
            {
                _aiQuotaPreviewMessage = 0;
            }
        }
        catch (EntryPointNotFoundException)
        {
            RuntimeLog.Warn("AI-QUOTA", "Quota preview requires the updated native library.");
        }
    }

    private IntPtr OnAiQuotaPreviewMessage(IntPtr window, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (_cleanedUp) return IntPtr.Zero;
        if (message == M05SessionChannel.WakeMessage)
        {
            handled = true;
            if (!_sessionDrainQueued)
            {
                _sessionDrainQueued = true;
                Dispatcher.BeginInvoke(DrainSessionEvents);
            }
            return new IntPtr(1);
        }

        if (_aiQuotaPreviewMessage == 0 || (uint)message != _aiQuotaPreviewMessage) return IntPtr.Zero;
        handled = true;
        long threshold = wParam.ToInt64();
        long provider = lParam.ToInt64();
        if (threshold is not (50 or 20) || provider is not (0 or 1)) return IntPtr.Zero;
        Dispatcher.BeginInvoke(() => PreviewAiQuotaNotification((int)threshold, provider == 1 ? "Claude" : "Codex"));
        return new IntPtr(1);
    }

    private void DrainSessionEvents()
    {
        // Partial drains and concurrent producers can post another wake.
        _sessionDrainQueued = false;
        if (_cleanedUp) return;
        try
        {
            M05SessionChannel.Shared.DrainEvents();
        }
        finally
        {
            M10SessionChannel.Shared.DrainEvents();
        }
    }

    private void DisposeAiQuotaPreview()
    {
        if (_m05WakeAttached)
        {
            M05SessionChannel.Shared.AttachWakeHwnd(0);
            M10SessionChannel.Shared.AttachWakeHwnd(0);
            _m05WakeAttached = false;
        }

        if (_aiQuotaPreviewSource == null) return;
        _aiQuotaPreviewSource.RemoveHook(OnAiQuotaPreviewMessage);
        if (_aiQuotaPreviewMessage != 0)
        {
            _ = AiQuotaPreview.Unregister(_aiQuotaPreviewSource.Handle);
        }

        _aiQuotaPreviewSource = null;
        _aiQuotaPreviewMessage = 0;
    }
}
