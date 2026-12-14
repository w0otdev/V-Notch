using System.Runtime.InteropServices;
using System.Windows.Interop;
using System.Windows.Threading;
using VNotch.Interop;

namespace VNotch.Services;

public static class InputMonitorService
{
    private static readonly List<Subscription> Subscriptions = [];
    private static Subscription[] _subscriptionSnapshot = [];

    private static HwndSource? _source;
    private static HwndSource? _primarySource;
    private static HwndSourceHook? _wakeHook;
    private static ShellEventsSafeHandle? _shellEvents;
    private static InputHookSafeHandle? _rawMouseHook;
    private static int _generation;

#pragma warning disable S101 // Win32 POINT struct name
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT
#pragma warning restore S101
    {
        public int x;
        public int y;
    }

    internal static bool IsStarted => _source != null;

    public static event EventHandler<POINT>? MouseActionTriggered;

    public static void Start(IntPtr windowHandle)
    {
        if (windowHandle == IntPtr.Zero)
        {
            return;
        }

        var source = HwndSource.FromHwnd(windowHandle);
        if (source == null || source.IsDisposed)
        {
            return;
        }

        source.Dispatcher.VerifyAccess();
        if (_primarySource != null)
        {
            _primarySource.Disposed -= PrimarySource_Disposed;
        }

        _primarySource = source;
        _primarySource.Disposed += PrimarySource_Disposed;
        UpdateSource();
    }

    public static void Stop()
    {
        _primarySource?.Dispatcher.VerifyAccess();
        if (_primarySource != null)
        {
            _primarySource.Disposed -= PrimarySource_Disposed;
            _primarySource = null;
        }

        UpdateSource();
    }

    private static void PrimarySource_Disposed(object? sender, EventArgs e)
    {
        if (sender is HwndSource disposedSource)
        {
            disposedSource.Disposed -= PrimarySource_Disposed;
            if (ReferenceEquals(_primarySource, disposedSource))
            {
                _primarySource = null;
                UpdateSource();
            }
        }
    }

    internal static bool SetExcludedWindow(IntPtr excludedHwnd)
    {
        if (_rawMouseHook is null or { IsInvalid: true } or { IsClosed: true })
        {
            return false;
        }

        _rawMouseHook.SetRawMouseExcludedHwnd(excludedHwnd);
        return true;
    }

    internal static IDisposable Subscribe(IntPtr windowHandle, Action<POINT, uint> onPress)
    {
        var source = HwndSource.FromHwnd(windowHandle);
        if (source == null || source.IsDisposed)
        {
            throw new InvalidOperationException("A live window is required.");
        }

        source.Dispatcher.VerifyAccess();
        var subscription = new Subscription(source, onPress);
        Subscriptions.Add(subscription);
        _subscriptionSnapshot = [.. Subscriptions];
        UpdateSource();
        return subscription;
    }

    internal static void DispatchClick(POINT point, uint timestamp)
    {
        var listeners = _subscriptionSnapshot;
        MouseActionTriggered?.Invoke(null, point);
        foreach (var listener in listeners)
        {
            if (!listener.IsDisposed && unchecked((int)(timestamp - listener.StartedAt)) > 0)
            {
                listener.OnPress(point, timestamp);
            }
        }
    }

    private static void UpdateSource()
    {
        var source = _primarySource is { IsDisposed: false }
            ? _primarySource
            : Subscriptions.Select(s => s.Source).FirstOrDefault(candidate => !candidate.IsDisposed);
        if (ReferenceEquals(source, _source))
        {
            return;
        }

        StopCore();
        if (source != null)
        {
            StartCore(source);
        }
    }

    private static void StartCore(HwndSource source)
    {
        source.Dispatcher.VerifyAccess();
        int generation = ++_generation;
        var events = ShellEventsSafeHandle.Create(source.Handle);
        if (!InputHookSafeHandle.TryCreateRawMouse(
                (long)events.DangerousGetHandle(),
                out var rawMouseHook,
                out int error) || rawMouseHook == null)
        {
            events.Dispose();
            RuntimeLog.Warn("INPUT", $"Raw mouse registration failed: {error}");
            return;
        }

        HwndSourceHook hook = (IntPtr _, int message, IntPtr _, IntPtr _, ref bool _) =>
        {
            if (message == ShellEventsSafeHandle.WakeMessage)
            {
                DrainRawClicks(events, source, generation);
            }

            return IntPtr.Zero;
        };

        source.AddHook(hook);
        _source = source;
        _wakeHook = hook;
        _shellEvents = events;
        _rawMouseHook = rawMouseHook;
    }

    private static void DrainRawClicks(ShellEventsSafeHandle events, HwndSource source, int generation)
    {
        if (events.IsInvalid || events.IsClosed || source.Dispatcher.HasShutdownStarted)
        {
            return;
        }

        var items = events.PollEvents();
        for (int i = 0; i < items.Count; i++)
        {
            var evt = items[i];
            if (!string.Equals(evt.Kind, "rawLeftClick", StringComparison.Ordinal)
                || evt.X is null
                || evt.Y is null
                || evt.MsgTime is null)
            {
                continue;
            }

            if (generation == _generation && ReferenceEquals(_source, source))
            {
                DispatchClick(new POINT { x = evt.X.Value, y = evt.Y.Value }, evt.MsgTime.Value);
            }
        }
    }

    private static void StopCore()
    {
        var source = _source;
        if (source == null)
        {
            return;
        }

        source.Dispatcher.VerifyAccess();
        ++_generation;
        _source = null;

        var wakeHook = _wakeHook;
        _wakeHook = null;
        if (wakeHook != null && !source.IsDisposed)
        {
            source.RemoveHook(wakeHook);
        }

        _rawMouseHook?.Dispose();
        _rawMouseHook = null;
        _shellEvents?.Dispose();
        _shellEvents = null;
    }

    private sealed class Subscription : IDisposable
    {
        internal HwndSource Source { get; }
        internal Action<POINT, uint> OnPress { get; }
        internal uint StartedAt { get; } = unchecked((uint)Environment.TickCount);
        internal bool IsDisposed { get; private set; }

        internal Subscription(HwndSource source, Action<POINT, uint> onPress)
        {
            Source = source;
            OnPress = onPress;
            source.Disposed += SourceDisposed;
        }

        public void Dispose()
        {
            Source.Dispatcher.VerifyAccess();
            if (IsDisposed)
            {
                return;
            }

            IsDisposed = true;
            Source.Disposed -= SourceDisposed;
            Subscriptions.Remove(this);
            _subscriptionSnapshot = Subscriptions.Count == 0 ? [] : [.. Subscriptions];
            UpdateSource();
        }

        private void SourceDisposed(object? sender, EventArgs e) => Dispose();
    }
}
