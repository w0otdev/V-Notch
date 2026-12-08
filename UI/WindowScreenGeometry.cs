using System.Windows;
using System.Windows.Media;
using VNotch.Interop;

namespace VNotch.Services;

// Only the HWND origin and DPI are cached. TransformToAncestor still observes
// animated translations, scales, margins and layout rounding on every frame.
internal sealed unsafe class WindowScreenGeometry : IDisposable
{
    private readonly Window _window;
    private bool _valid;
    private bool _disposed;
    private Point _origin;
    private DpiScale _dpi = new(1, 1);

    internal WindowScreenGeometry(Window window)
    {
        _window = window;
        _window.LocationChanged += OnWindowEvent;
        _window.SizeChanged += OnWindowEvent;
        _window.DpiChanged += OnWindowDpiChanged;
        _window.SourceInitialized += OnWindowEvent;
        _window.IsVisibleChanged += OnWindowIsVisibleChanged;
        _window.Closed += OnWindowClosed;
    }

    internal double DpiScaleX
    {
        get
        {
            Refresh();
            return _dpi.DpiScaleX;
        }
    }

    internal void Invalidate() => _valid = false;

    internal bool TryGetPosition(Visual visual, out Point position)
    {
        position = default;
        if (!Refresh())
        {
            return false;
        }

        if (_window.FlowDirection == FlowDirection.RightToLeft || !_window.RenderTransform.Value.IsIdentity)
        {
            position = visual.PointToScreen(new Point());
            return double.IsFinite(position.X) && double.IsFinite(position.Y);
        }

        var local = visual.TransformToAncestor(_window).Transform(new Point());
        var req = new PlatformShellNative.VnScreenPosRequest
        {
            OriginX = _origin.X,
            OriginY = _origin.Y,
            LocalX = local.X,
            LocalY = local.Y,
            DpiScaleX = _dpi.DpiScaleX,
            DpiScaleY = _dpi.DpiScaleY
        };
        PlatformShellNative.VnScreenPosOut outPos = default;
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_calc_screen_geometry_v2(&req, &outPos),
            nameof(PlatformShellNative.vn_shell_calc_screen_geometry_v2));
        position = new Point(outPos.X, outPos.Y);
        return outPos.Finite != 0;
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _window.LocationChanged -= OnWindowEvent;
        _window.SizeChanged -= OnWindowEvent;
        _window.DpiChanged -= OnWindowDpiChanged;
        _window.SourceInitialized -= OnWindowEvent;
        _window.IsVisibleChanged -= OnWindowIsVisibleChanged;
        _window.Closed -= OnWindowClosed;
    }

    private bool Refresh()
    {
        if (_valid)
        {
            return true;
        }

        _dpi = VisualTreeHelper.GetDpi(_window);
        if (PresentationSource.FromVisual(_window) == null)
        {
            return false;
        }

        _origin = _window.PointToScreen(new Point());
        _valid = true;
        return true;
    }

    private void OnWindowEvent(object? sender, EventArgs e) => _valid = false;

    private void OnWindowDpiChanged(object sender, DpiChangedEventArgs e) => _valid = false;

    private void OnWindowIsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e) => _valid = false;

    private void OnWindowClosed(object? sender, EventArgs e) => Dispose();
}
