using System.Windows.Interop;
using System.Runtime.InteropServices;
using System.Windows.Threading;
using VNotch.Interop;
using static VNotch.Services.Win32Interop;

namespace VNotch.Services;

public sealed partial class ZOrderManager : IDisposable
{
    private const long TopmostThrottleMs = 80;
    private const uint HidePolicyNone = 0u;
    private static readonly string[] ShellBarClasses = ["MyFinderApp", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

    private readonly Func<IntPtr> _getHwnd;
    private readonly Func<bool> _isEffectivelyVisible;
    private readonly Func<bool> _isSuspended;
    private readonly Func<bool> _stayBehindWindows;
    private readonly Action<IntPtr> _onForegroundChanged;
    private readonly Dispatcher _dispatcher;
    private readonly DispatcherTimer _shellLayerTimer;

    [LibraryImport("user32.dll", EntryPoint = "FindWindowExW", StringMarshalling = StringMarshalling.Utf16)]
    private static partial IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string? title);

    private ShellEventsSafeHandle? _shellEvents;
    private InputHookSafeHandle? _foregroundHook;
    private HwndSource? _hookSource;
    private IntPtr _pendingForegroundWindow;
    private int _foregroundDispatchQueued;
    private long _lastTopmostAssertTick = long.MinValue;
    private CancellationTokenSource? _burstCancellation;
    private volatile bool _disposed;

    public ZOrderManager(
        Func<IntPtr> getHwnd,
        Func<bool> isEffectivelyVisible,
        Func<bool> isSuspended,
        Func<bool> stayBehindWindows,
        Action<IntPtr> onForegroundChanged)
    {
        _getHwnd = getHwnd;
        _isEffectivelyVisible = isEffectivelyVisible;
        _isSuspended = isSuspended;
        _stayBehindWindows = stayBehindWindows;
        _onForegroundChanged = onForegroundChanged;
        _dispatcher = Dispatcher.CurrentDispatcher;
        _shellLayerTimer = new DispatcherTimer(DispatcherPriority.Background, _dispatcher)
        {
            Interval = TimeSpan.FromMilliseconds(500)
        };
        _shellLayerTimer.Tick += CheckShellLayer;
    }

    // Finder and top-docked taskbars can raise their bars without changing the
    // foreground window, including while a desktop-mode notch is promoted for use.
    private void CheckShellLayer(object? sender, EventArgs e)
    {
        if (_disposed || !_isEffectivelyVisible() || _isSuspended()) return;
        IntPtr hwnd = _getHwnd();
        if (hwnd == IntPtr.Zero || !GetWindowRect(hwnd, out var notch)) return;
        if (_stayBehindWindows())
        {
            // Taskbars are desktop surfaces too. Recheck even without foreground
            // changes so moving/auto-hiding bars and overlapping apps update placement.
            EnsureDesktopLayer(hwnd, force: false);
            return;
        }
        foreach (string className in ShellBarClasses)
        {
            for (IntPtr shellBar = FindWindowEx(IntPtr.Zero, IntPtr.Zero, className, null);
                 shellBar != IntPtr.Zero;
                 shellBar = FindWindowEx(IntPtr.Zero, shellBar, className, null))
            {
                const int wsVisible = 0x10000000;
                if ((GetWindowLong(shellBar, GWL_STYLE) & wsVisible) == 0 ||
                    !GetWindowRect(shellBar, out var bar) || bar.Bottom <= notch.Top || bar.Top >= notch.Bottom ||
                    bar.Right <= notch.Left || bar.Left >= notch.Right) continue;

                bool shellBarAbove = false;
                EnumWindows((window, _) =>
                {
                    shellBarAbove = window == shellBar;
                    return !shellBarAbove && window != hwnd;
                }, IntPtr.Zero);
                if (shellBarAbove)
                {
                    EnsureTopmost(force: true);
                    return;
                }
            }
        }
    }

    public void TriggerBurst(TimeSpan duration, bool aggressive = false)
    {
        if (_disposed || duration <= TimeSpan.Zero)
        {
            return;
        }

        EnsureTopmost(force: true);
        var cancellation = new CancellationTokenSource();
        var previous = Interlocked.Exchange(ref _burstCancellation, cancellation);
        previous?.Cancel();
        previous?.Dispose();
        ReassertAfterForegroundTransitionAsync(duration, aggressive, cancellation.Token)
            .SafeFireAndForget("ZORDER-BURST");
    }

    public unsafe void EnsureTopmost(bool force = false)
    {
        if (_disposed)
        {
            return;
        }

        IntPtr hwnd = _getHwnd();
        if (hwnd == IntPtr.Zero || !_isEffectivelyVisible())
        {
            return;
        }

        if (_stayBehindWindows())
        {
            EnsureDesktopLayer(hwnd, force);
            return;
        }

        if (_isSuspended())
        {
            return;
        }

        long nowTick = Environment.TickCount64;
        var req = new PlatformShellNative.VnZOrderThrottleRequest
        {
            NowTick = nowTick,
            LastTick = Interlocked.Read(ref _lastTopmostAssertTick),
            ThrottleMs = TopmostThrottleMs,
            Force = (byte)(force ? 1 : 0)
        };
        if (PlatformShellNative.vn_shell_zorder_should_throttle_topmost_v2(&req, out byte throttle) == (int)NativeStatus.Ok
            && throttle != 0)
        {
            return;
        }

        if (force || Win32Interop.GetWindow(hwnd, GW_HWNDPREV) != IntPtr.Zero)
        {
            Interlocked.Exchange(ref _lastTopmostAssertTick, nowTick);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    public void AssertNow() => EnsureTopmost(force: true);

    public void Start()
    {
        if (!_dispatcher.CheckAccess())
        {
            _dispatcher.Invoke(Start);
            return;
        }

        if (_disposed)
        {
            return;
        }

        if (_foregroundHook == null)
        {
            AttachForegroundHook();
        }

        _shellLayerTimer.Start();
        AssertNow();
    }

    public void Stop()
    {
        if (!_dispatcher.CheckAccess())
        {
            _dispatcher.Invoke(Stop);
            return;
        }

        var cancellation = Interlocked.Exchange(ref _burstCancellation, null);
        cancellation?.Cancel();
        cancellation?.Dispose();

        _shellLayerTimer.Stop();
        DetachForegroundHook();
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        Stop();
    }

    private static void EnsureDesktopLayer(IntPtr hwnd, bool force)
    {
        if (!force
            && PlatformShellNative.vn_win32_is_window_directly_above_desktop_v2(hwnd, out byte isAbove, out _) == (int)NativeStatus.Ok
            && isAbove != 0)
        {
            return;
        }

        IntPtr insertAfter = PlatformShellNative.vn_win32_get_desktop_layer_insert_after(hwnd, out long anchor) == (int)NativeStatus.Ok
            ? (IntPtr)anchor
            : HWND_NOTOPMOST;
        SetWindowPos(
            hwnd,
            insertAfter,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }

    private void AttachForegroundHook()
    {
        IntPtr hwnd = _getHwnd();
        var source = hwnd != IntPtr.Zero ? HwndSource.FromHwnd(hwnd) : null;
        if (source is { IsDisposed: true })
        {
            source = null;
        }

        var events = ShellEventsSafeHandle.Create(source?.Handle ?? IntPtr.Zero);
        if (!InputHookSafeHandle.TryCreateForeground(
            (long)events.DangerousGetHandle(),
            hwnd,
            HidePolicyNone,
            out var hook) || hook == null)
        {
            events.Dispose();
            return;
        }

        _shellEvents = events;
        _foregroundHook = hook;
        if (source != null)
        {
            source.AddHook(WndProc);
            _hookSource = source;
        }
    }

    private void DetachForegroundHook()
    {
        if (_hookSource is { IsDisposed: false } source)
        {
            source.RemoveHook(WndProc);
        }

        _hookSource = null;
        _foregroundHook?.Dispose();
        _foregroundHook = null;
        _shellEvents?.Dispose();
        _shellEvents = null;
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg != ShellEventsSafeHandle.WakeMessage || _disposed)
        {
            return IntPtr.Zero;
        }

        var events = _shellEvents;
        if (events is null or { IsInvalid: true } or { IsClosed: true })
        {
            return IntPtr.Zero;
        }

        var items = events.PollEvents();
        for (int i = 0; i < items.Count; i++)
        {
            var evt = items[i];
            if (string.Equals(evt.Kind, "foregroundChanged", StringComparison.Ordinal) && evt.Hwnd.HasValue)
            {
                OnForegroundWindowChanged((IntPtr)evt.Hwnd.Value);
            }
        }

        return IntPtr.Zero;
    }

    private void OnForegroundWindowChanged(IntPtr hwnd)
    {
        if (PlatformShellNative.vn_shell_zorder_should_process_foreground_v2(
                EVENT_SYSTEM_FOREGROUND,
                hwnd,
                _getHwnd(),
                out byte shouldProcess) != (int)NativeStatus.Ok
            || shouldProcess == 0)
        {
            return;
        }

        if (_disposed || _dispatcher.HasShutdownStarted)
        {
            return;
        }

        Interlocked.Exchange(ref _pendingForegroundWindow, hwnd);
        if (Interlocked.Exchange(ref _foregroundDispatchQueued, 1) != 0)
        {
            return;
        }

        _dispatcher.BeginInvoke(new Action(() =>
        {
            Interlocked.Exchange(ref _foregroundDispatchQueued, 0);
            IntPtr pending = Interlocked.Exchange(ref _pendingForegroundWindow, IntPtr.Zero);
            if (!_disposed && pending != IntPtr.Zero)
            {
                _onForegroundChanged(pending);
            }
        }), DispatcherPriority.Background);
    }

    private async Task ReassertAfterForegroundTransitionAsync(
        TimeSpan duration,
        bool aggressive,
        CancellationToken cancellationToken)
    {
        try
        {
            long durationMs = (long)duration.TotalMilliseconds;
            if (PlatformShellNative.vn_shell_zorder_compute_burst_delays_v2(
                    durationMs,
                    (byte)(aggressive ? 1 : 0),
                    out long firstMs,
                    out long remainingMs) != (int)NativeStatus.Ok)
            {
                return;
            }

            await Task.Delay(TimeSpan.FromMilliseconds(firstMs), cancellationToken).ConfigureAwait(false);
            await ReassertOnDispatcherAsync(cancellationToken).ConfigureAwait(false);

            if (remainingMs > 0)
            {
                await Task.Delay(TimeSpan.FromMilliseconds(remainingMs), cancellationToken).ConfigureAwait(false);
                await ReassertOnDispatcherAsync(cancellationToken).ConfigureAwait(false);
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
            // Expected when superseded or stopped.
        }
    }

    private Task ReassertOnDispatcherAsync(CancellationToken cancellationToken)
    {
        if (_disposed || _dispatcher.HasShutdownStarted || cancellationToken.IsCancellationRequested)
        {
            return Task.CompletedTask;
        }

        return _dispatcher.InvokeAsync(
            () => EnsureTopmost(force: true),
            DispatcherPriority.Background,
            cancellationToken).Task;
    }
}
