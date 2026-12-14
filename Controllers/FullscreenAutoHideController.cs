using System.Windows.Threading;
using Microsoft.Win32;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.Win32Interop;

namespace VNotch.Controllers;

public sealed class FullscreenAutoHideController : IDisposable
{
    private const int PollIntervalMs = 300;
    private const uint FlagHideExclusive = 1u;
    private const uint FlagHideWindowed = 2u;
    private const uint FlagSuppressed = 4u;
    private const uint FlagForce = 8u;
    private const uint FlagFrozen = 16u;
    private const uint FlagCurrentHidden = 32u;
    private const uint FlagSyncHidden = 64u;

    private readonly Func<IntPtr> _getNotchHwnd;
    private readonly Func<bool>? _isAutoHideSuppressed;
    private readonly Func<bool>? _isVisibilityFrozen;
    private readonly ShellCoordinatorSafeHandle _coordinator = ShellCoordinatorSafeHandle.Create();
    private NotchSettings _settings;
    private readonly Timer _pollTimer;
    private readonly Dispatcher _dispatcher;
    private readonly Action _applyPolledState;
    private readonly object _timerSync = new();
    private int _pollRunning;
    private int _wakePending;
    private bool _pollActive;
    private volatile bool _isSessionLocked;
    private bool _isHiddenByFullscreen;
    private volatile bool _disposed;

    public bool IsHiddenByFullscreen => _isHiddenByFullscreen;

    public event Action<bool>? HideStateChanged;

    public event Action? RecheckNeeded;

    public FullscreenAutoHideController(
        Func<IntPtr> getNotchHwnd,
        NotchSettings settings,
        Func<bool>? isAutoHideSuppressed = null,
        Func<bool>? isVisibilityFrozen = null)
    {
        _getNotchHwnd = getNotchHwnd ?? throw new ArgumentNullException(nameof(getNotchHwnd));
        _isAutoHideSuppressed = isAutoHideSuppressed;
        _isVisibilityFrozen = isVisibilityFrozen;
        _settings = settings ?? throw new ArgumentNullException(nameof(settings));

        _dispatcher = Dispatcher.CurrentDispatcher;
        _applyPolledState = ApplyPolledState;
        _pollTimer = new Timer(PollTimer_Tick, null, Timeout.Infinite, Timeout.Infinite);
        SystemEvents.SessionSwitch += OnSessionSwitch;
        SyncTimerState();
    }

    public void UpdateSettings(NotchSettings settings)
    {
        Volatile.Write(ref _settings, settings ?? throw new ArgumentNullException(nameof(settings)));
        SyncTimerState();
        Evaluate(default, force: true);
    }

    public bool Evaluate(IntPtr foregroundHwnd = default, bool force = false)
    {
        if (_disposed)
        {
            return false;
        }

        IntPtr notchHwnd = _getNotchHwnd();
        if (notchHwnd == IntPtr.Zero)
        {
            return false;
        }

        bool frozen = _isVisibilityFrozen?.Invoke() == true;
        bool suppressed = _isAutoHideSuppressed?.Invoke() == true;
        IntPtr targetHwnd = !frozen && foregroundHwnd == IntPtr.Zero && !suppressed
            && (_settings.HideOnExclusiveFullscreen || _settings.HideOnWindowedFullscreen)
            ? GetForegroundWindow()
            : foregroundHwnd;

        bool currentHidden = Volatile.Read(ref _isHiddenByFullscreen);
        uint flags = (_settings.HideOnExclusiveFullscreen ? FlagHideExclusive : 0u)
            | (_settings.HideOnWindowedFullscreen ? FlagHideWindowed : 0u)
            | (suppressed ? FlagSuppressed : 0u)
            | (force ? FlagForce : 0u)
            | (frozen ? FlagFrozen : 0u)
            | (currentHidden ? FlagCurrentHidden : 0u)
            | FlagSyncHidden;

        var eval = _coordinator.EvaluateFullscreen(new PlatformShellNative.VnFullscreenEvalRequest
        {
            FgHwnd = targetHwnd,
            NotchHwnd = notchHwnd,
            NowMs = Environment.TickCount64,
            Flags = flags
        });

        if (eval.RecheckNeeded != 0)
        {
            RecheckNeeded?.Invoke();
        }

        if (eval.Changed == 0)
        {
            return false;
        }

        Volatile.Write(ref _isHiddenByFullscreen, eval.Hidden != 0);
        HideStateChanged?.Invoke(eval.Hidden != 0);
        return true;
    }

    public void Reset()
    {
        if (_disposed)
        {
            return;
        }

        bool wasHidden = Volatile.Read(ref _isHiddenByFullscreen);
        var eval = _coordinator.EvaluateFullscreen(new PlatformShellNative.VnFullscreenEvalRequest
        {
            FgHwnd = IntPtr.Zero,
            NotchHwnd = IntPtr.Zero,
            NowMs = Environment.TickCount64,
            Flags = FlagSuppressed | FlagForce | (wasHidden ? FlagCurrentHidden : 0u) | FlagSyncHidden
        });

        Volatile.Write(ref _isHiddenByFullscreen, false);
        if (wasHidden || eval.Changed != 0)
        {
            HideStateChanged?.Invoke(false);
        }
    }

    private void SyncTimerState()
    {
        lock (_timerSync)
        {
            if (_disposed)
            {
                return;
            }

            var settings = Volatile.Read(ref _settings);
            bool enabled = !_isSessionLocked && (settings.HideOnExclusiveFullscreen || settings.HideOnWindowedFullscreen);
            if (enabled == _pollActive)
            {
                return;
            }

            _pollActive = enabled;
            _pollTimer.Change(enabled ? PollIntervalMs : Timeout.Infinite, enabled ? PollIntervalMs : Timeout.Infinite);
        }
    }

    private void OnSessionSwitch(object? sender, SessionSwitchEventArgs e)
    {
        if (_disposed)
        {
            return;
        }

        if (e.Reason == SessionSwitchReason.SessionLock)
        {
            _isSessionLocked = true;
            SyncTimerState();
        }
        else if (e.Reason == SessionSwitchReason.SessionUnlock)
        {
            _isSessionLocked = false;
            SyncTimerState();
            if (!_dispatcher.HasShutdownStarted && !_dispatcher.HasShutdownFinished)
            {
                _dispatcher.BeginInvoke(DispatcherPriority.Background, _applyPolledState);
            }
        }
    }

    private void PollTimer_Tick(object? state)
    {
        if (_disposed || Interlocked.Exchange(ref _pollRunning, 1) != 0)
        {
            return;
        }

        try
        {
            var settings = Volatile.Read(ref _settings);
            IntPtr notchHwnd = _getNotchHwnd();
            if (notchHwnd == IntPtr.Zero || _isVisibilityFrozen?.Invoke() == true)
            {
                return;
            }

            bool hidden = Volatile.Read(ref _isHiddenByFullscreen);
            bool wake = hidden && _isAutoHideSuppressed != null;
            if (!wake)
            {
                IntPtr foreground = GetForegroundWindow();
                wake = FullscreenDetector.ShouldHideForFullscreen(
                    foreground,
                    notchHwnd,
                    settings.HideOnExclusiveFullscreen,
                    settings.HideOnWindowedFullscreen) != hidden;
            }

            if (!wake || _dispatcher.HasShutdownStarted || Interlocked.Exchange(ref _wakePending, 1) != 0)
            {
                return;
            }

            _dispatcher.BeginInvoke(DispatcherPriority.Background, _applyPolledState);
        }
        catch (Exception)
        {
            // Sampling is best effort; the next tick retries.
        }
        finally
        {
            Volatile.Write(ref _pollRunning, 0);
        }
    }

    private void ApplyPolledState()
    {
        Volatile.Write(ref _wakePending, 0);
        if (!_disposed)
        {
            Evaluate(default, force: false);
        }
    }

    public void Dispose()
    {
        lock (_timerSync)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _pollActive = false;
            _pollTimer.Dispose();
        }

        SystemEvents.SessionSwitch -= OnSessionSwitch;
        _coordinator.Dispose();
    }
}
