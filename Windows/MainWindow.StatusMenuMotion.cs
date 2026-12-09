using System.Diagnostics;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow
{
    private Popup? _statusMenuPopup;
    private ItemsControl? _statusMenuContent;
    private Canvas? _statusMenuCanvas;
    private Border? _statusMenuShell;
    private Canvas? _statusMenuRows;
    private readonly ChangelogBlurWave _statusMenuWave = new()
    {
        HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top
    };
    private readonly TranslateTransform _statusMenuPosition = new();
    private readonly ScaleTransform _statusMenuScale = new(1, 1);
    private readonly RectangleGeometry _statusMenuClip = new();
    private MenuSurfaceSpring.State _statusMenuPositionState;
    private MenuSurfaceSpring.State _statusMenuSizeState;
    private Rect _statusMenuTarget;
    private Point _statusMenuOrigin;
    private FrameworkElement? _statusMenuAnchor;
    private double _statusMenuHorizontalOffset;
    private double _statusMenuVerticalOffset;
    private Thickness _statusMenuMargin;
    private bool _statusMenuFocus;
    private bool _statusMenuSwitching;
    private bool _statusMenuMoving;
    private AnimationFrameClock _statusMenuClock;

    private bool IsStatusMenuTriggerUnderMouse() =>
        NetworkStatusButton.IsMouseOver || DisplayStatusButton.IsMouseOver ||
        BatterySection.IsMouseOver || _wirelessDevicesButton?.IsMouseOver == true;

    private void BeginStatusMenuSwitch()
    {
        _statusMenuSwitching = _statusMenuPopup is { IsOpen: true };
        if (!_statusMenuSwitching) return;
        // Recover if the requested menu fails to open after dismissing its predecessor.
        Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle, new Action(() =>
        {
            if (!_statusMenuSwitching) return;
            _statusMenuSwitching = false;
            StopStatusMenuMotion();
            if (_statusMenuPopup != null) _statusMenuPopup.IsOpen = false;
        }));
    }

    private Popup PrepareStatusMenuMotion(Popup request, ItemsControl menu, FrameworkElement anchor, bool focusMenu)
    {
        _statusMenuAnchor = anchor;
        _statusMenuHorizontalOffset = request.HorizontalOffset;
        _statusMenuVerticalOffset = request.VerticalOffset;
        _statusMenuFocus = focusMenu;
        request.Child = null;
        if (_statusMenuPopup != null) return _statusMenuPopup;

        _statusMenuRows = new Canvas();
        var content = new Grid { Clip = _statusMenuClip };
        // A Canvas keeps the snapshot's extent independent of the resizing shell.
        var waveLayer = new Canvas { IsHitTestVisible = false };
        waveLayer.Children.Add(_statusMenuWave);
        content.Children.Add(_statusMenuRows);
        content.Children.Add(waveLayer);
        _statusMenuShell = new Border
        {
            Style = (Style)FindResource("StatusBarMenuSurface"),
            Padding = new Thickness(0),
            Child = content,
            RenderTransform = new TransformGroup { Children = { _statusMenuScale, _statusMenuPosition } }
        };
        _statusMenuCanvas = new Canvas();
        _statusMenuCanvas.Children.Add(_statusMenuShell);
        _statusMenuPopup = new Popup
        {
            AllowsTransparency = true, StaysOpen = true, PopupAnimation = PopupAnimation.None,
            Placement = PlacementMode.AbsolutePoint, Child = _statusMenuCanvas
        };
        _statusMenuPopup.Closed += (_, _) =>
        {
            StopStatusMenuMotion();
            _statusMenuWave.Stop();
            NetworkConfigPopup_Closed(_statusMenuPopup, EventArgs.Empty);
            _statusMenuContent = null;
            _statusMenuRows.Children.Clear();
        };
        return _statusMenuPopup;
    }

    private void ShowStatusMenu(ItemsControl menu)
    {
        if (_statusMenuPopup == null || _statusMenuShell == null || _statusMenuRows == null ||
            _statusMenuCanvas == null || _statusMenuAnchor == null) return;
        bool switching = _statusMenuPopup.IsOpen;
        _statusMenuSwitching = false;
        var previous = _statusMenuContent;
        menu.ApplyTemplate();
        menu.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        menu.Arrange(new Rect(menu.DesiredSize));
        if (menu.Template.FindName("MenuSurface", menu) is not Border inner) return;

        // The existing template supplies content padding. Its material is owned
        // by the one persistent shell instead of by each incoming menu.
        menu.Width = inner.ActualWidth;
        if (inner.Parent is FrameworkElement templateRoot)
        {
            _statusMenuMargin = templateRoot.Margin;
            templateRoot.Margin = new Thickness(0);
        }
        inner.Background = Brushes.Transparent;
        inner.BorderBrush = Brushes.Transparent;
        inner.Effect = null;
        inner.Opacity = 1;
        MenuSurfaceSpring.Reset(inner);
        menu.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        menu.Arrange(new Rect(menu.DesiredSize));
        bool forward = _statusMenuPopup.PlacementTarget is not FrameworkElement oldAnchor ||
            _statusMenuAnchor.TranslatePoint(new Point(), this).X >= oldAnchor.TranslatePoint(new Point(), this).X;
        if (switching)
        {
            // Cover both pages while the persistent shell moves to its next anchor.
            var snapshotSize = new Size(Math.Max(_statusMenuRows.ActualWidth, menu.DesiredSize.Width),
                Math.Max(_statusMenuRows.ActualHeight, menu.DesiredSize.Height));
            _statusMenuWave.IsEnabled = _settings.EnableBlurEffects;
            _statusMenuCanvas.UpdateLayout();
            _statusMenuWave.Capture((FrameworkElement)_statusMenuRows.Parent, Orientation.Vertical, forward,
                skipRapidRequests: false, snapshotSize: snapshotSize, backdrop: _statusMenuShell.Background);
        }
        else
        {
            // A fresh menu reveals its material and live rows together, without a second wipe.
            _statusMenuWave.Stop();
            _statusMenuPopup.PopupAnimation = PopupAnimation.None;
        }
        _statusMenuContent = menu;
        if (previous != null) _statusMenuRows.Children.Remove(previous);
        _statusMenuRows.Children.Add(menu);
        Canvas.SetLeft(menu, -_statusMenuShell.BorderThickness.Left);
        Canvas.SetTop(menu, -_statusMenuShell.BorderThickness.Top);
        _statusMenuPopup.PlacementTarget = _statusMenuAnchor;
        menu.SizeChanged += (_, _) =>
        {
            if (!_cleanedUp && _statusMenuPopup.IsOpen && ReferenceEquals(_statusMenuContent, menu))
                MoveStatusMenu(snap: false);
        };
        MoveStatusMenu(snap: !switching);
        if (!switching) BeginStatusMenuEntrance();
        _statusMenuPopup.IsOpen = true;
        EnsureFloatingMenuTopmost(menu);
        if (_statusMenuFocus)
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
            {
                if (ReferenceEquals(_statusMenuContent, menu) && _statusMenuPopup.IsOpen) menu.Focus();
            }));
    }

    private void BeginStatusMenuEntrance()
    {
        if (_cleanedUp || _statusMenuAnchor == null || PresentationSource.FromVisual(_statusMenuAnchor) == null ||
            AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation) return;
        var dpi = VisualTreeHelper.GetDpi(_statusMenuAnchor);
        var trigger = _statusMenuAnchor.PointToScreen(new Point(_statusMenuAnchor.ActualWidth / 2,
            _statusMenuAnchor.ActualHeight / 2));
        _statusMenuScale.CenterX = Math.Clamp(trigger.X / dpi.DpiScaleX - _statusMenuOrigin.X - _statusMenuTarget.X,
            0, _statusMenuTarget.Width);
        _statusMenuScale.CenterY = Math.Clamp(trigger.Y / dpi.DpiScaleY - _statusMenuOrigin.Y - _statusMenuTarget.Y,
            0, _statusMenuTarget.Height);
        // Keep layout at its final size; the spring carries scale, translation and opacity together.
        _statusMenuPositionState = new MenuSurfaceSpring.State
        {
            ScaleX = .92, ScaleY = 1 - (1 - .92) * .65,
            Y = (_statusMenuScale.CenterY / Math.Max(1, _statusMenuTarget.Height) - .5) * 8,
            Opacity = 0
        };
        ApplyStatusMenuFrame();
        StartStatusMenuMotion();
    }

    private void MoveStatusMenu(bool snap)
    {
        if (_statusMenuContent == null || _statusMenuAnchor == null || _statusMenuPopup == null ||
            _statusMenuCanvas == null) return;
        if (_cleanedUp || PresentationSource.FromVisual(_statusMenuAnchor) == null)
        {
            StopStatusMenuMotion();
            return;
        }
        var dpi = VisualTreeHelper.GetDpi(_statusMenuAnchor);
        var screen = System.Windows.Forms.Screen.FromHandle(_hwnd).Bounds;
        if (!_statusMenuPopup.IsOpen)
        {
            _statusMenuOrigin = new Point(screen.Left / dpi.DpiScaleX, screen.Top / dpi.DpiScaleY);
            _statusMenuCanvas.Width = screen.Width / dpi.DpiScaleX;
            _statusMenuCanvas.Height = screen.Height / dpi.DpiScaleY * .75;
            _statusMenuPopup.HorizontalOffset = _statusMenuOrigin.X;
            _statusMenuPopup.VerticalOffset = _statusMenuOrigin.Y;
        }
        _statusMenuContent.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
        var size = _statusMenuContent.DesiredSize;
        var point = _statusMenuAnchor.PointToScreen(new Point(0, _statusMenuAnchor.ActualHeight));
        var target = new Rect(
            Math.Clamp(point.X / dpi.DpiScaleX - _statusMenuOrigin.X + _statusMenuHorizontalOffset + _statusMenuMargin.Left,
                _statusMenuMargin.Left, Math.Max(_statusMenuMargin.Left, _statusMenuCanvas.Width - size.Width - _statusMenuMargin.Right)),
            Math.Clamp(point.Y / dpi.DpiScaleY - _statusMenuOrigin.Y + _statusMenuVerticalOffset + _statusMenuMargin.Top,
                _statusMenuMargin.Top, Math.Max(_statusMenuMargin.Top, _statusMenuCanvas.Height - size.Height - _statusMenuMargin.Bottom)),
            size.Width, size.Height);
        bool animate = !snap && _statusMenuPopup.IsOpen && !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation;
        if (animate)
        {
            // Re-express the current displacement around the new destination.
            // Both velocity vectors survive retargeting, including rapid clicks.
            _statusMenuPositionState.X += _statusMenuTarget.X - target.X;
            _statusMenuPositionState.Y += _statusMenuTarget.Y - target.Y;
            _statusMenuSizeState.X += _statusMenuTarget.Width - target.Width;
            _statusMenuSizeState.Y += _statusMenuTarget.Height - target.Height;
        }
        else
        {
            _statusMenuPositionState = RestingStatusMenuState();
            _statusMenuSizeState = RestingStatusMenuState();
        }
        _statusMenuTarget = target;
        ApplyStatusMenuFrame();
        if (animate) StartStatusMenuMotion();
        else StopStatusMenuMotion();
    }

    private void StartStatusMenuMotion()
    {
        if (_statusMenuMoving) return;
        _statusMenuMoving = true;
        _statusMenuClock.Reset(Stopwatch.GetTimestamp());
        CompositionTarget.Rendering += RenderStatusMenu;
    }

    private static MenuSurfaceSpring.State RestingStatusMenuState() => new() { ScaleX = 1, ScaleY = 1, Opacity = 1 };

    private void RenderStatusMenu(object? sender, EventArgs e)
    {
        if (e is not RenderingEventArgs frame ||
            !_statusMenuClock.TryAdvance(frame.RenderingTime, AnimationConfig.TargetFps, out double seconds)) return;
        if (AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation)
        {
            StopStatusMenuMotion();
            _statusMenuPositionState = RestingStatusMenuState();
            _statusMenuSizeState = RestingStatusMenuState();
            ApplyStatusMenuFrame();
            return;
        }
        // Retain the shell pacing alongside the Settings-style wave.
        double morphSeconds = seconds * AnimationPrimitives._dur200.TimeSpan.TotalSeconds
            / AnimationPrimitives._dur350.TimeSpan.TotalSeconds;
        int positionStatus = MenuSurfaceSpring.Step(ref _statusMenuPositionState, morphSeconds, 0, out byte positionSettled);
        int sizeStatus = MenuSurfaceSpring.Step(ref _statusMenuSizeState, morphSeconds, 0, out byte sizeSettled);
        if (positionStatus != 0 || sizeStatus != 0)
        {
            RuntimeLog.Warn("STATUS-MENU-MORPH", $"Spring step failed ({positionStatus}, {sizeStatus}).");
            _statusMenuPositionState = RestingStatusMenuState();
            _statusMenuSizeState = RestingStatusMenuState();
            StopStatusMenuMotion();
        }
        ApplyStatusMenuFrame();
        if (positionSettled != 0 && sizeSettled != 0) StopStatusMenuMotion();
    }

    private void ApplyStatusMenuFrame()
    {
        if (_statusMenuShell == null) return;
        _statusMenuScale.ScaleX = _statusMenuPositionState.ScaleX;
        _statusMenuScale.ScaleY = _statusMenuPositionState.ScaleY;
        _statusMenuShell.Opacity = Math.Clamp(_statusMenuPositionState.Opacity, 0, 1);
        _statusMenuPosition.X = _statusMenuTarget.X + _statusMenuPositionState.X;
        _statusMenuPosition.Y = _statusMenuTarget.Y + _statusMenuPositionState.Y;
        _statusMenuShell.Width = Math.Max(1, _statusMenuTarget.Width + _statusMenuSizeState.X);
        _statusMenuShell.Height = Math.Max(1, _statusMenuTarget.Height + _statusMenuSizeState.Y);
        var rim = _statusMenuShell.BorderThickness;
        _statusMenuClip.Rect = new Rect(0, 0, Math.Max(0, _statusMenuShell.Width - rim.Left - rim.Right),
            Math.Max(0, _statusMenuShell.Height - rim.Top - rim.Bottom));
        _statusMenuClip.RadiusX = _statusMenuClip.RadiusY = _statusMenuShell.CornerRadius.TopLeft;
    }

    private void StopStatusMenuMotion()
    {
        CompositionTarget.Rendering -= RenderStatusMenu;
        _statusMenuMoving = false;
    }

    private bool ContainsStatusMenuPoint(Point point) =>
        _statusMenuPopup is { IsOpen: true } && _statusMenuShell != null && ContainsMenuVisualPoint(_statusMenuShell, point);
}
