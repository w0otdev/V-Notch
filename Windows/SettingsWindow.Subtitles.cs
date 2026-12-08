using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Presenters;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    #region Subtitle Priority

    private sealed class SubtitlePriorityItem
    {
        public string Key { get; set; } = "";
        public string DisplayName { get; set; } = "";

        public override string ToString() => DisplayName;
    }

    private readonly System.Collections.ObjectModel.ObservableCollection<SubtitlePriorityItem> _subtitleItems = new();
    private FrameworkElement? _subtitleDragRow;
    private SubtitlePriorityItem? _subtitleDragItem;
    private Point _subtitleDragStart;
    private bool _subtitleIsDragging;
    private bool _subtitleCapturedMouse;

    internal void LoadSubtitlePriority()
    {
        _subtitleItems.Clear();

        var keys = (_settings.SubtitlePriority ?? "native,english,auto")
            .Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

        var allKeys = new[] { "native", "english", "auto" };
        var ordered = keys.Where(allKeys.Contains).Distinct(StringComparer.Ordinal).ToList();
        ordered.AddRange(allKeys.Where(k => !ordered.Contains(k)));

        foreach (var key in ordered)
        {
            _subtitleItems.Add(new SubtitlePriorityItem
            {
                Key = key,
                DisplayName = GetSubtitleModeName(key)
            });
        }

        SubtitlePriorityItems.ItemsSource = _subtitleItems;
    }

    private static string GetSubtitleModeName(string key) => key switch
    {
        "native" => Loc.Get("settings.subtitleMode.native"),
        "english" => Loc.Get("settings.subtitleMode.english"),
        "auto" => Loc.Get("settings.subtitleMode.auto"),
        _ => key
    };

    private void SubtitlePriorityUp_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: SubtitlePriorityItem item })
            MoveSubtitlePriorityItem(item, -1);
    }

    private void SubtitlePriorityDown_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement { Tag: SubtitlePriorityItem item })
            MoveSubtitlePriorityItem(item, 1);
    }

    private void MoveSubtitlePriorityItem(SubtitlePriorityItem item, int delta)
    {
        int oldIndex = _subtitleItems.IndexOf(item);
        int newIndex = Math.Clamp(oldIndex + delta, 0, _subtitleItems.Count - 1);
        if (oldIndex < 0 || oldIndex == newIndex) return;

        var positions = CaptureSubtitleRowPositions();
        _subtitleItems.Move(oldIndex, newIndex);
        Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Loaded, () =>
            AnimateSubtitlePriorityReorder(item, positions));
        ApplySettingsFromUi(persist: false);
    }

    private Dictionary<SubtitlePriorityItem, double> CaptureSubtitleRowPositions()
    {
        var positions = new Dictionary<SubtitlePriorityItem, double>();
        for (int i = 0; i < _subtitleItems.Count; i++)
        {
            if (SubtitlePriorityItems.ItemContainerGenerator.ContainerFromIndex(i) is FrameworkElement container)
            {
                positions[_subtitleItems[i]] = TryResolveSettingsRowSlot(container, SubtitlePriorityItems, out double slotY, out _)
                    ? slotY
                    : container.TranslatePoint(new Point(0, 0), SubtitlePriorityItems).Y;
            }
        }
        return positions;
    }

    private void SubtitlePriorityItem_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (FindVisualAncestor<ButtonBase>(e.OriginalSource as DependencyObject) != null)
            return;
        if (sender is not FrameworkElement row || row.DataContext is not SubtitlePriorityItem item)
            return;

        _subtitleDragRow = row;
        _subtitleDragItem = item;
        _subtitleDragStart = e.GetPosition(SubtitlePriorityItems);
        _subtitleIsDragging = false;
        _subtitleCapturedMouse = row.CaptureMouse();
        e.Handled = true;
    }

    private void SubtitlePriorityItem_PreviewMouseMove(object sender, MouseEventArgs e)
    {
        if (_subtitleDragRow == null || _subtitleDragItem == null) return;
        if (e.LeftButton != MouseButtonState.Pressed)
        {
            EndSubtitlePriorityDrag(commit: false);
            return;
        }

        Point pos = e.GetPosition(SubtitlePriorityItems);
        double deltaY = pos.Y - _subtitleDragStart.Y;
        if (!_subtitleIsDragging && Math.Abs(deltaY) < 4)
            return;

        _subtitleIsDragging = true;
        var translate = _subtitleDragRow.RenderTransform as TranslateTransform;
        if (translate == null)
        {
            translate = new TranslateTransform();
            _subtitleDragRow.RenderTransform = translate;
        }
        translate.BeginAnimation(TranslateTransform.YProperty, null);
        translate.Y = deltaY;
        Panel.SetZIndex(_subtitleDragRow, 50);

        int currentIndex = _subtitleItems.IndexOf(_subtitleDragItem);
        int targetIndex = GetSubtitleDropIndex(pos);
        if (currentIndex >= 0 && targetIndex >= 0 && targetIndex != currentIndex)
        {
            var positions = CaptureSubtitleRowPositions();
            _subtitleItems.Move(currentIndex, targetIndex);
            _subtitleDragStart = pos;
            translate.Y = 0;
            Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Loaded, () =>
                AnimateSubtitlePriorityReorder(_subtitleDragItem, positions));
            ApplySettingsFromUi(persist: false);
        }
    }

    private void SubtitlePriorityItem_PreviewMouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (_subtitleDragRow == null) return;
        EndSubtitlePriorityDrag(commit: true);
        e.Handled = true;
    }

    private void SubtitlePriorityItem_LostMouseCapture(object sender, MouseEventArgs e)
    {
        EndSubtitlePriorityDrag(commit: false);
    }

    private void EndSubtitlePriorityDrag(bool commit)
    {
        var row = _subtitleDragRow;
        _subtitleDragRow = null;
        _subtitleDragItem = null;
        _subtitleIsDragging = false;

        if (row != null)
        {
            if (_subtitleCapturedMouse && row.IsMouseCaptured)
                row.ReleaseMouseCapture();
            Panel.SetZIndex(row, 0);
            if (row.RenderTransform is TranslateTransform tt)
            {
                tt.BeginAnimation(TranslateTransform.YProperty, null);
                tt.Y = 0;
            }
        }
        _subtitleCapturedMouse = false;
    }

    private void AnimateSubtitlePriorityReorder(SubtitlePriorityItem draggedItem, Dictionary<SubtitlePriorityItem, double> positions)
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        for (int i = 0; i < _subtitleItems.Count; i++)
        {
            var container = SubtitlePriorityItems.ItemContainerGenerator.ContainerFromIndex(i) as FrameworkElement;
            if (container == null) continue;

            var item = _subtitleItems[i];
            double newY = TryResolveSettingsRowSlot(container, SubtitlePriorityItems, out double slotY, out _)
                ? slotY
                : container.TranslatePoint(new Point(0, 0), SubtitlePriorityItems).Y;

            if (positions.TryGetValue(item, out double oldY) && Math.Abs(oldY - newY) > 1)
            {
                var translate = container.RenderTransform as TranslateTransform;
                if (translate == null)
                {
                    translate = new TranslateTransform();
                    container.RenderTransform = translate;
                }

                translate.Y = oldY - newY;
                var anim = new DoubleAnimation(oldY - newY, 0, TimeSpan.FromMilliseconds(250))
                {
                    EasingFunction = ease
                };
                Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
                translate.BeginAnimation(TranslateTransform.YProperty, anim);
            }

            if (item == draggedItem && container.RenderTransform is TranslateTransform)
            {
                var group = new TransformGroup();
                group.Children.Add(container.RenderTransform);
                var sc = new ScaleTransform(1, 1);
                group.Children.Add(sc);
                container.RenderTransformOrigin = new Point(0.5, 0.5);
                container.RenderTransform = group;

                var scaleAnim = new DoubleAnimation(1.03, 1.0, TimeSpan.FromMilliseconds(200))
                {
                    EasingFunction = ease
                };
                Timeline.SetDesiredFrameRate(scaleAnim, AnimationConfig.TargetFps);
                sc.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
                sc.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim);
            }
        }
    }

    private int GetSubtitleDropIndex(Point dropPoint)
    {
        double y = 0;
        for (int i = 0; i < _subtitleItems.Count; i++)
        {
            var container = SubtitlePriorityItems.ItemContainerGenerator.ContainerFromIndex(i) as FrameworkElement;
            if (container == null) continue;

            double itemHeight = container.ActualHeight;
            if (dropPoint.Y < y + itemHeight / 2)
                return i;
            y += itemHeight;
        }
        return _subtitleItems.Count - 1;
    }

    internal string GetSubtitlePriorityString()
    {
        return string.Join(",", _subtitleItems.Select(i => i.Key));
    }

    #endregion
}
