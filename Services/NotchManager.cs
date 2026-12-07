using System.Windows;
using System.Windows.Forms;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public sealed unsafe class NotchManager : IDisposable
{
    private const double SafeAreaMarginDip = 4.0;
    private const double DynamicIslandTopMarginDip = 8.0;

    private NotchSettings _settings;
    private readonly HoverDetectionService? _hoverService;

    private Screen? _currentScreen;
    private PlatformShellNative.VnNotchGeometryV2 _geometry;
    internal Func<System.Drawing.Point?>? GetAnchor { get; set; }
    private Rect _safeArea;
    private bool _disposed;

    internal int GeometryComputeCount { get; private set; }

    public HoverDetectionService HoverService => _hoverService!;

    public Rect SafeArea => _safeArea;

    public NotchManager(Window window, NotchSettings settings)
    {
        _settings = settings;
        if (window != null)
        {
            _hoverService = new HoverDetectionService(settings.HoverZoneMargin, window);
            _hoverService.Start();
        }
    }

    internal NotchManager(NotchSettings settings) => _settings = settings;

    public void UpdateSettings(NotchSettings settings)
    {
        AnimationConfig.Configure(settings.AnimationFps, settings.AutoAnimationFps);
        UpdatePosition(settings);
    }

    internal void UpdatePosition(NotchSettings settings)
    {
        _settings = settings;
        UpdatePosition();
    }

    public void UpdatePosition()
    {
        _currentScreen = GetTargetScreen();
        AnimationConfig.Refresh(_currentScreen.DeviceName);
        ComputeGeometry(_currentScreen, out _geometry);
        RefreshAnchor();
    }

    internal void RefreshAnchor()
    {
        var geom = _geometry;
        if (GetAnchor?.Invoke() is { } anchor)
        {
            double dx = anchor.X - geom.NotchWidth / 2 - geom.NotchLeft;
            double dy = anchor.Y - geom.NotchTop;
            geom.NotchLeft += dx;
            geom.SafeLeft += dx;
            geom.NotchTop += dy;
            geom.SafeTop += dy;
        }

        _hoverService?.UpdateNotchBounds(geom.NotchLeft, geom.NotchTop, geom.NotchWidth, geom.NotchHeight);
        ApplySafeArea(in geom);
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _hoverService?.Dispose();
        _disposed = true;
    }

    private void ComputeGeometry(Screen screen, out PlatformShellNative.VnNotchGeometryV2 geom)
    {
        GeometryComputeCount++;
        var bounds = screen.Bounds;
        bool islandMode = _settings.EnableDynamicIslandMode;
        double settingsWidth = islandMode ? _settings.DynamicIslandWidth : _settings.Width;
        // Include the 8-DIP Dynamic Island top gap in height while keeping NotchTop at
        // screen.Bounds.Top so the 3px screen top-edge reveal strip stays anchored at the top edge.
        double settingsHeight = islandMode
            ? _settings.DynamicIslandHeight + DynamicIslandTopMarginDip
            : _settings.Height;
        var req = new PlatformShellNative.VnNotchGeometryRequest
        {
            SettingsWidth = settingsWidth,
            SettingsHeight = settingsHeight,
            Scale = MonitorSelection.GetScale(screen),
            Margin = SafeAreaMarginDip,
            ScreenLeft = bounds.Left,
            ScreenTop = bounds.Top,
            ScreenWidth = bounds.Width
        };
        PlatformShellNative.VnNotchGeometryV2 outGeom = default;
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_shell_notch_compute_geometry_v2(&req, &outGeom),
            nameof(PlatformShellNative.vn_shell_notch_compute_geometry_v2));
        geom = outGeom;
    }

    private void ApplySafeArea(in PlatformShellNative.VnNotchGeometryV2 geom)
    {
        _safeArea = new Rect(geom.SafeLeft, geom.SafeTop, geom.SafeWidth, geom.SafeHeight);
    }

    private Screen GetTargetScreen() => MonitorSelection.Resolve(_settings);
}
