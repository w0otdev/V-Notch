using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch.Controllers;

public sealed class IdleAutoHideController : IDisposable
{
    private const int IdleHidePollIntervalMs = 100;
    private const uint FlagEnabled = 1u;
    private const uint FlagFrozen = 2u;
    private const uint FlagEmptyAndIdle = 4u;
    private const uint FlagCurrentHidden = 8u;
    private const uint FlagSyncHidden = 16u;

    private readonly NotchShellState _shellState;
    private readonly Func<NotchSettings> _getSettings;
    private readonly Func<bool> _isNotchEmptyAndIdle;
    private readonly Action _applyVisibilityState;
    private readonly Action _stopHoverTimers;
    private readonly Action _onRevealed;
    private readonly Func<bool>? _isVisibilityFrozen;

    private readonly UiScheduledTimer _timer;
    private readonly ShellCoordinatorSafeHandle _coordinator = ShellCoordinatorSafeHandle.Create();
    private bool _disposed;

    public IdleAutoHideController(
        NotchShellState shellState,
        Func<NotchSettings> getSettings,
        Func<bool> isNotchEmptyAndIdle,
        Action applyVisibilityState,
        Action stopHoverTimers,
        Action onRevealed,
        Func<bool>? isVisibilityFrozen = null)
    {
        _shellState = shellState ?? throw new ArgumentNullException(nameof(shellState));
        _getSettings = getSettings ?? throw new ArgumentNullException(nameof(getSettings));
        _isNotchEmptyAndIdle = isNotchEmptyAndIdle ?? throw new ArgumentNullException(nameof(isNotchEmptyAndIdle));
        _applyVisibilityState = applyVisibilityState ?? throw new ArgumentNullException(nameof(applyVisibilityState));
        _stopHoverTimers = stopHoverTimers ?? throw new ArgumentNullException(nameof(stopHoverTimers));
        _onRevealed = onRevealed ?? throw new ArgumentNullException(nameof(onRevealed));
        _isVisibilityFrozen = isVisibilityFrozen;

        _timer = new UiScheduledTimer(DispatcherPriority.Input)
        {
            Interval = TimeSpan.FromMilliseconds(IdleHidePollIntervalMs)
        };
        _timer.Tick += IdleHideTimer_Tick;
    }

    public UiScheduledTimer Timer => _timer;

    private bool IsHiddenByIdle
    {
        get => _shellState.IsHiddenByIdle;
        set => _shellState.IsHiddenByIdle = value;
    }

    public void ApplySettings()
    {
        if (_disposed)
        {
            return;
        }

        var settings = _getSettings();
        if (settings.EnableIdleAutoHide)
        {
            _coordinator.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest
            {
                DelayMs = settings.IdleAutoHideDelay,
                NowMs = Environment.TickCount64,
                Flags = BuildSyncFlags(0u)
            });
            if (!_timer.IsEnabled)
            {
                _timer.Start();
            }

            Recheck();
            return;
        }

        _timer.Stop();
        _coordinator.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest
        {
            DelayMs = settings.IdleAutoHideDelay,
            NowMs = Environment.TickCount64,
            Flags = BuildSyncFlags(0u)
        });
        if (!IsHiddenByIdle)
        {
            return;
        }

        IsHiddenByIdle = false;
        _applyVisibilityState();
        if (_shellState.IsEffectivelyNotchVisible)
        {
            _onRevealed();
        }
    }

    private void IdleHideTimer_Tick(object? sender, EventArgs e) => Recheck();

    public void Recheck() => EvaluateIdleState(Environment.TickCount64);

    internal void EvaluateIdleState(long nowTick)
    {
        if (_disposed)
        {
            return;
        }

        var settings = _getSettings();
        if (!settings.EnableIdleAutoHide)
        {
            _timer.Stop();
            _coordinator.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest
            {
                DelayMs = settings.IdleAutoHideDelay,
                NowMs = nowTick,
                Flags = BuildSyncFlags(0u)
            });
            return;
        }

        bool frozen = _isVisibilityFrozen?.Invoke() == true;
        bool idle = !frozen && _isNotchEmptyAndIdle();
        uint flags = BuildSyncFlags(FlagEnabled | (frozen ? FlagFrozen : 0u) | (idle ? FlagEmptyAndIdle : 0u));
        var step = _coordinator.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest
        {
            DelayMs = settings.IdleAutoHideDelay,
            NowMs = nowTick,
            Flags = flags
        });

        if (frozen)
        {
            return;
        }

        SetNextCheck(step.NextPollMs > 0 ? step.NextPollMs : IdleHidePollIntervalMs);
        bool shouldHide = step.Hidden != 0;
        if (step.Changed == 0 && shouldHide == IsHiddenByIdle)
        {
            return;
        }

        if (shouldHide)
        {
            HideForIdle(settings.IdleAutoHideDelay);
            return;
        }

        RevealFromIdle("Notch revealed from idle (not idle)");
    }

    public void Wake()
    {
        if (_disposed || !_getSettings().EnableIdleAutoHide)
        {
            return;
        }

        if (_isVisibilityFrozen?.Invoke() == true)
        {
            return;
        }

        bool wasHidden = IsHiddenByIdle;
        var step = _coordinator.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest
        {
            DelayMs = _getSettings().IdleAutoHideDelay,
            NowMs = Environment.TickCount64,
            Flags = BuildSyncFlags(FlagEnabled)
        });

        SetNextCheck(step.NextPollMs > 0 ? step.NextPollMs : IdleHidePollIntervalMs);
        if (!wasHidden && step.Changed == 0)
        {
            return;
        }

        RevealFromIdle("Notch revealed from idle (activity detected)");
    }

    private uint BuildSyncFlags(uint baseFlags) =>
        baseFlags | (IsHiddenByIdle ? FlagCurrentHidden : 0u) | FlagSyncHidden;

    private void SetNextCheck(int milliseconds)
    {
        var interval = TimeSpan.FromMilliseconds(milliseconds);
        if (_timer.Interval != interval)
        {
            _timer.Interval = interval;
        }
    }

    private void HideForIdle(int delayMs)
    {
        IsHiddenByIdle = true;
        RuntimeLog.Log("IDLE-HIDE", $"Notch hidden after {delayMs}ms idle");
        _stopHoverTimers();
        _applyVisibilityState();
    }

    private void RevealFromIdle(string message)
    {
        IsHiddenByIdle = false;
        RuntimeLog.Log("IDLE-HIDE", message);
        _applyVisibilityState();
        if (_shellState.IsEffectivelyNotchVisible)
        {
            _onRevealed();
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _timer.Tick -= IdleHideTimer_Tick;
        _timer.Dispose();
        _coordinator.Dispose();
    }
}
