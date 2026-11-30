using System.Windows.Interop;
using System.Windows.Threading;

namespace VNotch.Interop;

/// <summary>
/// Message-only Win32 <see cref="HwndSource"/> listener for coalesced Rust <c>WM_VNOTCH_WAKE</c> notifications.
/// </summary>
internal sealed class M11WakeListener : IDisposable
{
    private const nint HwndMessageParent = -3;

    private readonly Dispatcher _dispatcher;
    private readonly HwndSource _source;
    private readonly Action _onWake;
    private int _disposed;

    private M11WakeListener(Dispatcher dispatcher, HwndSource source, Action onWake)
    {
        _dispatcher = dispatcher;
        _source = source;
        _onWake = onWake;
        _source.AddHook(OnMessage);
        Hwnd = source.Handle;
    }

    internal nint Hwnd { get; }

    internal static M11WakeListener? TryCreate(Action onWake)
    {
        ArgumentNullException.ThrowIfNull(onWake);
        if (Thread.CurrentThread.GetApartmentState() != ApartmentState.STA)
        {
            return null;
        }

        Dispatcher? dispatcher = Dispatcher.FromThread(Thread.CurrentThread);
        if (dispatcher is null || dispatcher.HasShutdownStarted || dispatcher.HasShutdownFinished)
        {
            return null;
        }

        var parameters = new HwndSourceParameters("VNotchM11Wake")
        {
            Width = 0,
            Height = 0,
            ParentWindow = HwndMessageParent,
        };
        var source = new HwndSource(parameters);
        return new M11WakeListener(dispatcher, source, onWake);
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        if (_dispatcher.CheckAccess())
        {
            DisposeSource();
            return;
        }

        if (!_dispatcher.HasShutdownStarted && !_dispatcher.HasShutdownFinished)
        {
            _dispatcher.BeginInvoke(DisposeSource);
        }
    }

    private IntPtr OnMessage(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (message != M11Native.WakeMessage || Volatile.Read(ref _disposed) != 0)
        {
            return IntPtr.Zero;
        }

        handled = true;
        _onWake();
        return new IntPtr(1);
    }

    private void DisposeSource()
    {
        _source.RemoveHook(OnMessage);
        _source.Dispose();
    }
}
