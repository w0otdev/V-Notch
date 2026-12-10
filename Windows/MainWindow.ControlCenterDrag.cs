using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow
{
    private sealed record ControlCenterDragSlot(string Key, FrameworkElement Control, TranslateTransform Offset, Rect Bounds);
    private FrameworkElement? _controlCenterDragItem;
    private Point _controlCenterDragStart;
    private ControlCenterDragSlot[] _controlCenterDragSlots = [];
    private readonly Dictionary<FrameworkElement, double> _controlCenterNeighborOffsets = new();
    private bool _isControlCenterDragging;
    private int _controlCenterDragFrom;
    private int _controlCenterDragTo;
    private int _controlCenterDragZIndex;
    private double _controlCenterDragOriginX;

    private void ControlCenter_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (!_isExpanded || _isAnimating || _isMusicExpanded || _isNavDragging || _cleanedUp) return;
        var source = e.OriginalSource as DependencyObject;
        foreach (var cell in GetControlCenterCells())
        {
            if (!cell.Control.IsVisible || !ReferenceEquals(cell.Control.Parent, StatusBar)) continue;
            for (var node = source; node != null && !ReferenceEquals(node, StatusBar);
                node = node is FrameworkContentElement content ? content.Parent : VisualTreeHelper.GetParent(node))
            {
                if (!ReferenceEquals(node, cell.Control)) continue;
                _controlCenterDragItem = cell.Control;
                _controlCenterDragStart = e.GetPosition(StatusBar);
                return; // Let ActionBorder retain its normal click until a drag starts.
            }
        }
    }

    private void ControlCenter_PreviewMouseMove(object sender, MouseEventArgs e)
    {
        if (_controlCenterDragItem == null) return;
        if (e.LeftButton != MouseButtonState.Pressed)
        {
            EndControlCenterDrag(commit: false);
            return;
        }
        double delta = e.GetPosition(StatusBar).X - _controlCenterDragStart.X;
        if (!_isControlCenterDragging)
        {
            if (Math.Abs(delta) < SystemParameters.MinimumHorizontalDragDistance) return;
            if (!BeginControlCenterDrag(_controlCenterDragItem)) return;
            // Taking capture from the button cancels its pressed state and prevents a menu click on drop.
            if (!StatusBar.CaptureMouse())
            {
                EndControlCenterDrag(commit: false);
                return;
            }
        }
        UpdateControlCenterDrag(delta);
        e.Handled = true;
    }

    private bool BeginControlCenterDrag(FrameworkElement control)
    {
        _controlCenterDragSlots = GetControlCenterCells()
            .Where(cell => cell.Control.IsVisible && ReferenceEquals(cell.Control.Parent, StatusBar))
            .OrderBy(cell => Grid.GetColumn(cell.Control))
            .Select(cell => new ControlCenterDragSlot(cell.Key, cell.Control, cell.Offset, LayoutInformation.GetLayoutSlot(cell.Control)))
            .ToArray();
        int from = Array.FindIndex(_controlCenterDragSlots, slot => ReferenceEquals(slot.Control, control));
        if (from < 0 || _controlCenterDragSlots.Length < 2)
        {
            _controlCenterDragItem = null;
            _controlCenterDragSlots = [];
            return false;
        }
        _controlCenterDragItem = control;
        _controlCenterDragFrom = _controlCenterDragTo = from;
        _controlCenterDragOriginX = _controlCenterDragSlots[from].Offset.X;
        _controlCenterDragZIndex = Panel.GetZIndex(control);
        _isControlCenterDragging = true;
        _controlCenterNeighborOffsets.Clear();
        _hoverCollapseTimer.Stop();
        CloseBatteryMenu();
        CloseNetworkConfigMenu();
        CloseDisplayConfigMenu();
        CloseBluetoothMenu();
        foreach (var slot in _controlCenterDragSlots)
            RetargetChromeValue(slot.Offset, TranslateTransform.XProperty, slot.Offset.X, AnimationPrimitives._dur350, animate: false);
        Panel.SetZIndex(control, 1000);
        StatusBar.Cursor = Cursors.SizeWE;
        return true;
    }

    private void UpdateControlCenterDrag(double deltaX)
    {
        if (!_isControlCenterDragging || _controlCenterDragItem == null) return;
        var dragged = _controlCenterDragSlots[_controlCenterDragFrom];
        double left = _controlCenterDragSlots.Min(slot => slot.Bounds.Left);
        double right = _controlCenterDragSlots.Max(slot => slot.Bounds.Right);
        double offset = Math.Clamp(_controlCenterDragOriginX + deltaX, left - dragged.Bounds.Left, right - dragged.Bounds.Right);
        dragged.Offset.X = offset;
        // WPF already mirrors input and layout in StatusBar-local coordinates for RTL.
        double center = dragged.Bounds.Left + dragged.Bounds.Width / 2 + _controlCenterDragOriginX + deltaX;
        _controlCenterDragTo = _controlCenterDragSlots.Count(slot => !ReferenceEquals(slot.Control, dragged.Control)
            && center > slot.Bounds.Left + slot.Bounds.Width / 2);
        for (int index = 0; index < _controlCenterDragSlots.Length; index++)
        {
            if (index == _controlCenterDragFrom) continue;
            double shift = index > _controlCenterDragFrom && index <= _controlCenterDragTo ? -dragged.Bounds.Width
                : index < _controlCenterDragFrom && index >= _controlCenterDragTo ? dragged.Bounds.Width : 0;
            var slot = _controlCenterDragSlots[index];
            double target = shift;
            if (_controlCenterNeighborOffsets.TryGetValue(slot.Control, out double previous) && Math.Abs(previous - target) < 0.01) continue;
            _controlCenterNeighborOffsets[slot.Control] = target;
            RetargetChromeValue(slot.Offset, TranslateTransform.XProperty, target, AnimationPrimitives._dur350,
                animate: !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation,
                easing: AnimationPrimitives._easeMoveSpring);
        }
    }

    private void ControlCenter_PreviewMouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (!_isControlCenterDragging)
        {
            _controlCenterDragItem = null;
            return;
        }
        e.Handled = true;
        EndControlCenterDrag(commit: true);
    }

    private void ControlCenter_LostMouseCapture(object sender, MouseEventArgs e)
    {
        if (ReferenceEquals(e.OriginalSource, StatusBar)) EndControlCenterDrag(commit: false);
    }

    private void ControlCenter_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.NewValue is false) EndControlCenterDrag(commit: false);
    }

    private bool CancelControlCenterDrag()
    {
        if (_controlCenterDragItem == null) return false;
        EndControlCenterDrag(commit: false);
        if (Mouse.Captured is Visual captured && captured.IsDescendantOf(StatusBar)) Mouse.Capture(null);
        return true;
    }

    private void EndControlCenterDrag(bool commit)
    {
        var item = _controlCenterDragItem;
        bool dragging = _isControlCenterDragging;
        _controlCenterDragItem = null;
        _isControlCenterDragging = false;
        if (!dragging) return;
        if (StatusBar.IsMouseCaptured) StatusBar.ReleaseMouseCapture();
        StatusBar.ClearValue(CursorProperty);
        if (item != null) Panel.SetZIndex(item, _controlCenterDragZIndex);
        bool changed = commit && !_cleanedUp && _controlCenterDragFrom != _controlCenterDragTo;
        if (changed)
        {
            var visible = _controlCenterDragSlots.Select(slot => slot.Key).ToList();
            string key = visible[_controlCenterDragFrom];
            visible.RemoveAt(_controlCenterDragFrom);
            visible.Insert(_controlCenterDragTo, key);
            var order = NotchSettings.NormalizeControlCenterOrder(_settings.ControlCenterOrder);
            var visibleKeys = visible.ToHashSet(StringComparer.Ordinal);
            int next = 0;
            for (int index = 0; index < order.Length; index++)
                if (visibleKeys.Contains(order[index])) order[index] = visible[next++];
            _settings.ControlCenterOrder = string.Join(',', order);
            ApplyControlCenterLayout(animate: true);
            var persisted = SettingsPreparation.Active?.CommitControlCenterOrder(_settings.ControlCenterOrder) ?? _settings;
            _settingsService.SaveAsync(persisted).SafeFireAndForget("CONTROL-CENTER-ORDER");
        }
        else
        {
            foreach (var slot in _controlCenterDragSlots)
                RetargetChromeValue(slot.Offset, TranslateTransform.XProperty, 0, AnimationPrimitives._dur350,
                    animate: !_cleanedUp && slot.Control.IsVisible && !AnimationConfig.ReduceMotion && AnimationConfig.ClientAreaAnimation,
                    easing: AnimationPrimitives._easeMoveSpring);
        }
        _controlCenterDragSlots = [];
        _controlCenterNeighborOffsets.Clear();
        if (!_cleanedUp && _isExpanded && !_isSecondaryView && !NotchWrapper.IsMouseOver && !_settings.DisableMouseLeaveAutoClose)
            _hoverCollapseTimer.Start();
    }
}
