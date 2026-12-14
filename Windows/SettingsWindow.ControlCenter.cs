using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Automation;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private static readonly Geometry ControlCenterMoveUpGeometry = CreateFrozenGeometry("M8 2.5L2.5 8h3.75v5.5h3.5V8H13.5L8 2.5z");
    private static readonly Geometry ControlCenterMoveDownGeometry = CreateFrozenGeometry("M8 13.5L13.5 8H9.75V2.5h-3.5V8H2.5L8 13.5z");
    private string _controlCenterOrder = NotchSettings.DefaultControlCenterOrder;
    private readonly Dictionary<Border, TranslateTransform> _controlCenterOffsets = new();
    private readonly Dictionary<Border, DoubleAnimation> _controlCenterMotions = new();
    private readonly Dictionary<Border, (Button Up, Button Down)> _controlCenterMoveButtons = new();
    private Border? _controlCenterDragRow;
    private Thumb? _controlCenterDragThumb;
    private int _controlCenterStartIndex;
    private int _controlCenterDropIndex;
    private double _controlCenterDragDeltaY;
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
        foreach (Border row in ControlCenterItems.Children) ConfigureControlCenterReorderRow(row);
        _controlCenterOrder = string.Join(",", order);
        RefreshControlCenterReorderControls();
        RefreshSearchRowOrder(ControlCenterItems);
    }

    internal NotchSettings CommitControlCenterOrder(string order)
    {
        if (_isClosing) return _settings.Clone();
        string normalized = string.Join(',', NotchSettings.NormalizeControlCenterOrder(order));
        var baseline = _editSession.Baseline;
        var applied = _editSession.Applied;
        baseline.ControlCenterOrder = applied.ControlCenterOrder = normalized;
        _editSession.Reset(baseline);
        _editSession.Preview(applied);
        _settings.ControlCenterOrder = normalized;
        LoadControlCenterOrder();
        return baseline;
    }

    private void ConfigureControlCenterReorderRow(Border row)
    {
        if (_controlCenterMoveButtons.ContainsKey(row) || row.Child is not Grid grid) return;
        // Reserve the drag outline so picking up a row does not change its layout.
        row.BorderThickness = ControlCenterDropMarker.BorderThickness;
        row.CornerRadius = ControlCenterDropMarker.CornerRadius;
        grid.ColumnDefinitions[0].Width = new GridLength(40);
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(12, 0, 0, 0) };
        buttons.SetBinding(VisibilityProperty, new Binding(nameof(Visibility)) { Source = PanelControlCenter });
        var up = CreateControlCenterMoveButton(row, -1);
        var down = CreateControlCenterMoveButton(row, 1);
        down.Margin = new Thickness(6, 0, 0, 0);
        buttons.Children.Add(up);
        buttons.Children.Add(down);
        Grid.SetColumn(buttons, 2);
        grid.Children.Add(buttons);
        _controlCenterMoveButtons[row] = (up, down);
    }

    private Button CreateControlCenterMoveButton(Border row, int direction)
    {
        var button = new Button { Style = (Style)FindResource("CompactIconButton"), Tag = direction };
        var glyph = new System.Windows.Shapes.Path
        {
            Width = 11,
            Height = 11,
            Stretch = Stretch.Uniform,
            Data = direction < 0 ? ControlCenterMoveUpGeometry : ControlCenterMoveDownGeometry
        };
        glyph.SetBinding(System.Windows.Shapes.Shape.FillProperty, new Binding(nameof(Button.Foreground)) { Source = button });
        button.Content = glyph;
        button.Click += (_, _) => MoveControlCenterIcon((string)row.Tag, ControlCenterItems.Children.IndexOf(row) + direction);
        return button;
    }

    private void RefreshControlCenterReorderControls()
    {
        foreach (var (row, buttons) in _controlCenterMoveButtons)
        {
            int index = ControlCenterItems.Children.IndexOf(row);
            buttons.Up.IsEnabled = index > 0 && _controlCenterDragRow == null && !_isSearchMode;
            buttons.Down.IsEnabled = index >= 0 && index < ControlCenterItems.Children.Count - 1 && _controlCenterDragRow == null && !_isSearchMode;
            string title = (string)row.Tag == "bluetooth" ? Loc.Get("spotlight.system.bluetooth")
                : row.Child is Grid grid && grid.Children.OfType<CheckBox>().FirstOrDefault()?.Content is { } content
                ? content.ToString() ?? "" : (string)row.Tag;
            foreach (var (button, key) in new[] { (buttons.Up, "settings.tab.moveUp"), (buttons.Down, "settings.tab.moveDown") })
            {
                string label = $"{Loc.Get(key)} · {title}";
                AutomationProperties.SetName(button, label);
            }
        }
    }

    private void ControlCenterItems_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.NewValue is false) ResetControlCenterDrag();
    }

    private void ResetControlCenterDrag()
    {
        _controlCenterDragThumb?.CancelDrag();
        _controlCenterDragThumb = null;
        _controlCenterDragRow = null;
        _controlCenterMotions.Clear();
        ControlCenterDropMarker.Visibility = Visibility.Collapsed;
        foreach (Border row in ControlCenterItems.Children)
        {
            var offset = ControlCenterOffset(row);
            offset.BeginAnimation(TranslateTransform.YProperty, null);
            offset.Y = 0;
            Panel.SetZIndex(row, 0);
            row.ClearValue(Border.BackgroundProperty);
            row.ClearValue(Border.BorderBrushProperty);
            TrayMotion.SetScale(row, 1);
        }
        RefreshControlCenterReorderControls();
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
        _controlCenterDragDeltaY = 0;
        _controlCenterMotions.Clear();
        foreach (Border item in ControlCenterItems.Children)
        {
            var offset = ControlCenterOffset(item);
            double current = offset.Y;
            offset.BeginAnimation(TranslateTransform.YProperty, null);
            offset.Y = current;
        }
        _controlCenterDragOriginY = ControlCenterOffset(row).Y;
        Panel.SetZIndex(row, 10);
        row.SetResourceReference(Border.BackgroundProperty, "SettingsInputBackground");
        row.SetResourceReference(Border.BorderBrushProperty, "SettingsInputBorder");
        TrayMotion.SetScale(row, 1.015);
        RefreshControlCenterReorderControls();
        UpdateControlCenterDropMarker();
        thumb.Focus();
        e.Handled = true;
    }

    private void ControlCenterDrag_Delta(object sender, DragDeltaEventArgs e)
    {
        if (_controlCenterDragRow is not { } row) return;
        var slot = LayoutInformation.GetLayoutSlot(row);
        _controlCenterDragDeltaY += e.VerticalChange;
        double delta = _controlCenterDragOriginY + _controlCenterDragDeltaY;
        delta = Math.Clamp(delta, -slot.Y, Math.Max(-slot.Y, ControlCenterItems.ActualHeight - slot.Bottom));
        ControlCenterOffset(row).Y = delta;
        double center = slot.Y + slot.Height / 2 + _controlCenterDragOriginY + _controlCenterDragDeltaY;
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
            UpdateControlCenterDropMarker();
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
        row.ClearValue(Border.BorderBrushProperty);
        ControlCenterDropMarker.Visibility = Visibility.Collapsed;
        TrayMotion.SetScale(row, 1);
        if (!e.Canceled && _controlCenterDropIndex != _controlCenterStartIndex)
            MoveControlCenterIcon((string)row.Tag, _controlCenterDropIndex);
        else
            foreach (Border item in ControlCenterItems.Children) SetControlCenterOffset(item, 0);
        RefreshControlCenterReorderControls();
        e.Handled = true;
    }

    private void UpdateControlCenterDropMarker()
    {
        if (_controlCenterDragRow == null) return;
        var source = LayoutInformation.GetLayoutSlot(_controlCenterDragRow);
        var target = LayoutInformation.GetLayoutSlot((FrameworkElement)ControlCenterItems.Children[_controlCenterDropIndex]);
        ControlCenterDropMarker.Height = Math.Max(0, source.Height - _controlCenterDragRow.Margin.Bottom);
        ControlCenterDropMarkerTranslate.Y = _controlCenterDropIndex > _controlCenterStartIndex ? target.Bottom - source.Height : target.Y;
        ControlCenterDropMarker.Visibility = Visibility.Visible;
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
        RefreshControlCenterReorderControls();
        PushLivePreview();
    }

    private void SetControlCenterOffset(Border row, double target, double? from = null)
    {
        var offset = ControlCenterOffset(row);
        double start = from ?? offset.Y;
        _controlCenterMotions.Remove(row);
        offset.BeginAnimation(TranslateTransform.YProperty, null);
        if (!ControlCenterItems.IsVisible || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation)
        {
            offset.Y = target;
            return;
        }
        // Keep the rendered frame until WPF starts the replacement clock.
        offset.Y = start;
        var motion = new DoubleAnimation(start, target, TimeSpan.FromMilliseconds(220))
        {
            EasingFunction = AnimationPrimitives._easeThumbSpring,
            FillBehavior = FillBehavior.Stop
        };
        _controlCenterMotions[row] = motion;
        motion.Completed += (_, _) =>
        {
            if (!_controlCenterMotions.TryGetValue(row, out var current) || !ReferenceEquals(current, motion)) return;
            _controlCenterMotions.Remove(row);
            offset.BeginAnimation(TranslateTransform.YProperty, null);
            offset.Y = target;
        };
        Timeline.SetDesiredFrameRate(motion, AnimationConfig.TargetFps);
        offset.BeginAnimation(TranslateTransform.YProperty, motion);
    }
}
