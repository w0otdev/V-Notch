using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private string _controlCenterOrder = NotchSettings.DefaultControlCenterOrder;
    private readonly Dictionary<Border, TranslateTransform> _controlCenterOffsets = new();
    private Border? _controlCenterDragRow;
    private Thumb? _controlCenterDragThumb;
    private int _controlCenterStartIndex;
    private int _controlCenterDropIndex;
    private double _controlCenterPointerStartY;
    private double _controlCenterDragOriginY;

    private void ControlCenterSetting_Changed(object sender, RoutedEventArgs e)
    {
        if (_isLoadingSettings) return;
        UpdateControlCenterOptions();
        PushLivePreview();
    }

    private void UpdateControlCenterOptions()
    {
        bool enabled = ShowBatteryCheck.IsChecked == true;
        BatterySourceRow.IsEnabled = enabled;
        TrayMotion.SetOpacity(BatterySourceRow, enabled ? 1 : .45);
        BatteryPercentageRow.IsEnabled = enabled;
        TrayMotion.SetOpacity(BatteryPercentageRow, enabled ? 1 : .45);
    }

    private void LoadControlCenterOrder()
    {
        if (_isSearchMode) ExitSearchMode();
        ResetControlCenterDrag();
        var rows = ControlCenterItems.Children.OfType<Border>().ToDictionary(row => (string)row.Tag);
        var order = NotchSettings.NormalizeControlCenterOrder(_settings.ControlCenterOrder);
        ControlCenterItems.Children.Clear();
        foreach (string key in order) ControlCenterItems.Children.Add(rows[key]);
        _controlCenterOrder = string.Join(",", order);
        RefreshSearchRowOrder(ControlCenterItems);
    }

    private void ControlCenterItems_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.NewValue is false) ResetControlCenterDrag();
    }

    private void ResetControlCenterDrag()
    {
        _controlCenterDragThumb?.CancelDrag();
        foreach (Border row in ControlCenterItems.Children)
        {
            var offset = ControlCenterOffset(row);
            offset.BeginAnimation(TranslateTransform.YProperty, null);
            offset.Y = 0;
        }
    }

    private Border? ControlCenterRow(DependencyObject? element)
    {
        while (element != null)
        {
            if (element is Border row && ReferenceEquals(row.Parent, ControlCenterItems)) return row;
            element = VisualTreeHelper.GetParent(element);
        }
        return null;
    }

    private TranslateTransform ControlCenterOffset(Border row)
    {
        if (_controlCenterOffsets.TryGetValue(row, out var offset)
            && row.RenderTransform is TransformGroup existing && existing.Children.Contains(offset)) return offset;
        offset = new TranslateTransform();
        var group = new TransformGroup();
        if (row.RenderTransform != Transform.Identity) group.Children.Add(row.RenderTransform);
        group.Children.Add(offset);
        row.RenderTransform = group;
        row.RenderTransformOrigin = new Point(.5, .5);
        _controlCenterOffsets[row] = offset;
        return offset;
    }

    private void ControlCenterDrag_Started(object sender, DragStartedEventArgs e)
    {
        if (sender is not Thumb thumb) return;
        var row = ControlCenterRow(thumb);
        if (row == null || _isSearchMode || _isLoadingSettings) { thumb.CancelDrag(); return; }
        _controlCenterDragRow = row;
        _controlCenterDragThumb = thumb;
        _controlCenterStartIndex = _controlCenterDropIndex = ControlCenterItems.Children.IndexOf(row);
        _controlCenterPointerStartY = Mouse.GetPosition(ControlCenterItems).Y;
        foreach (Border item in ControlCenterItems.Children)
        {
            var offset = ControlCenterOffset(item);
            double current = offset.Y;
            offset.BeginAnimation(TranslateTransform.YProperty, null);
            offset.Y = current;
        }
        _controlCenterDragOriginY = ControlCenterOffset(row).Y;
        Panel.SetZIndex(row, 10);
        row.SetResourceReference(Border.BackgroundProperty, "SurfaceBrush");
        TrayMotion.SetScale(row, 1.015);
        thumb.Focus();
        e.Handled = true;
    }

    private void ControlCenterDrag_Delta(object sender, DragDeltaEventArgs e)
    {
        if (_controlCenterDragRow is not { } row) return;
        var slot = LayoutInformation.GetLayoutSlot(row);
        double delta = _controlCenterDragOriginY + Mouse.GetPosition(ControlCenterItems).Y - _controlCenterPointerStartY;
        delta = Math.Clamp(delta, -slot.Y, Math.Max(-slot.Y, ControlCenterItems.ActualHeight - slot.Bottom));
        ControlCenterOffset(row).Y = delta;
        double center = slot.Y + slot.Height / 2 + delta;
        var rows = ControlCenterItems.Children.OfType<Border>().ToArray();
        int target = rows.Count(item => !ReferenceEquals(item, row)
            && center > LayoutInformation.GetLayoutSlot(item).Y + LayoutInformation.GetLayoutSlot(item).Height / 2);
        if (target != _controlCenterDropIndex)
        {
            _controlCenterDropIndex = target;
            for (int index = 0; index < rows.Length; index++)
            {
                if (index == _controlCenterStartIndex) continue;
                double shift = index > _controlCenterStartIndex && index <= target ? -slot.Height
                    : index < _controlCenterStartIndex && index >= target ? slot.Height : 0;
                SetControlCenterOffset(rows[index], shift);
            }
        }
        e.Handled = true;
    }

    private void ControlCenterDrag_Completed(object sender, DragCompletedEventArgs e)
    {
        if (_controlCenterDragRow is not { } row) return;
        _controlCenterDragRow = null;
        _controlCenterDragThumb = null;
        Panel.SetZIndex(row, 0);
        row.ClearValue(Border.BackgroundProperty);
        TrayMotion.SetScale(row, 1);
        if (!e.Canceled && _controlCenterDropIndex != _controlCenterStartIndex)
            MoveControlCenterIcon((string)row.Tag, _controlCenterDropIndex);
        else
            foreach (Border item in ControlCenterItems.Children) SetControlCenterOffset(item, 0);
        e.Handled = true;
    }

    private void ControlCenterDrag_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape && _controlCenterDragThumb != null)
        {
            _controlCenterDragThumb.CancelDrag();
            e.Handled = true;
        }
        else if ((e.Key is Key.Up or Key.Down) && _controlCenterDragRow == null && !_isSearchMode
            && sender is Thumb thumb && ControlCenterRow(thumb) is { } row)
        {
            MoveControlCenterIcon((string)row.Tag, ControlCenterItems.Children.IndexOf(row) + (e.Key == Key.Up ? -1 : 1));
            thumb.Focus();
            e.Handled = true;
        }
    }

    internal void MoveControlCenterIcon(string key, int target)
    {
        if (_isSearchMode || _isLoadingSettings || _isClosing) return;
        var rows = ControlCenterItems.Children.OfType<Border>().ToArray();
        var row = rows.FirstOrDefault(item => Equals(item.Tag, key));
        if (row == null) return;
        int index = ControlCenterItems.Children.IndexOf(row);
        target = Math.Clamp(target, 0, rows.Length - 1);
        if (index == target) return;
        ControlCenterItems.UpdateLayout();
        var previous = rows.ToDictionary(item => item,
            item => item.TranslatePoint(new Point(), ControlCenterItems).Y);
        // Remove the old displacement before arranging the new slots.
        foreach (var item in rows)
        {
            var offset = ControlCenterOffset(item);
            offset.BeginAnimation(TranslateTransform.YProperty, null);
            offset.Y = 0;
        }
        ControlCenterItems.Children.Remove(row);
        ControlCenterItems.Children.Insert(target, row);
        ControlCenterItems.UpdateLayout();
        foreach (var item in rows)
            SetControlCenterOffset(item, 0, previous[item] - item.TranslatePoint(new Point(), ControlCenterItems).Y);
        _controlCenterOrder = string.Join(",", ControlCenterItems.Children.OfType<Border>().Select(item => (string)item.Tag));
        RefreshSearchRowOrder(ControlCenterItems);
        PushLivePreview();
    }

    private void SetControlCenterOffset(Border row, double target, double? from = null)
    {
        var offset = ControlCenterOffset(row);
        double start = from ?? offset.Y;
        offset.BeginAnimation(TranslateTransform.YProperty, null);
        offset.Y = target;
        if (!row.IsLoaded || !row.IsVisible || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation) return;
        var motion = new DoubleAnimation(start, target, TimeSpan.FromMilliseconds(220))
        {
            EasingFunction = AnimationPrimitives._easeThumbSpring,
            FillBehavior = FillBehavior.Stop
        };
        Timeline.SetDesiredFrameRate(motion, AnimationConfig.TargetFps);
        offset.BeginAnimation(TranslateTransform.YProperty, motion);
    }
}
