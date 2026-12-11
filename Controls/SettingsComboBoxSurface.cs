using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Services;

namespace VNotch.Controls;

// Reuse the Settings tab spring while the popup frame and row hit targets stay still.
public sealed class SettingsComboBoxSurface : Grid
{
    public static readonly DependencyProperty IsRowActiveProperty = DependencyProperty.RegisterAttached(
        "IsRowActive", typeof(bool), typeof(SettingsComboBoxSurface), new PropertyMetadata(false, RowStateChanged));

    public static bool GetIsRowActive(DependencyObject row) => (bool)row.GetValue(IsRowActiveProperty);
    public static void SetIsRowActive(DependencyObject row, bool value) => row.SetValue(IsRowActiveProperty, value);

    internal Border Highlight { get; }
    internal Border? ActiveRow { get; private set; }
    internal SettingsSelectionMotion SelectionMotion { get; }
    private int _request;
    private bool _opened;
    private Popup? _popup;
    private FrameworkElement? _entrance;
    private DispatcherOperation? _initialScroll;

    public SettingsComboBoxSurface()
    {
        var scale = new ScaleTransform(1, 1);
        var offset = new TranslateTransform();
        Highlight = new Border
        {
            HorizontalAlignment = HorizontalAlignment.Left,
            VerticalAlignment = VerticalAlignment.Top,
            IsHitTestVisible = false,
            Opacity = 0,
            RenderTransformOrigin = new Point(.5, 0),
            RenderTransform = new TransformGroup { Children = { scale, offset } }
        };
        Highlight.SetResourceReference(Border.BackgroundProperty, "AccentSubtleBrush");
        Highlight.SetResourceReference(Border.CornerRadiusProperty, "SettingsInputCornerRadius");
        Children.Add(Highlight);
        SelectionMotion = new SettingsSelectionMotion(Highlight, this, scale, offset) { StretchAmount = .04 };
        RequestBringIntoView += RowRequestBringIntoView;
        Loaded += (_, _) => Open();
        Unloaded += (_, _) => Reset();
        IsVisibleChanged += (_, _) =>
        {
            if (!IsVisible) Reset();
            else if (IsLoaded) Open();
        };
    }

    private void Open()
    {
        if (_opened || !IsVisible) return;
        _opened = true;
        if (TemplatedParent is ComboBox combo)
        {
            combo.SelectionChanged += SelectionChanged;
            combo.DropDownOpened += DropDownOpened;
            _entrance = combo.Template.FindName("DropdownScrollViewer", combo) as FrameworkElement;
            if (_popup == null && combo.Template.FindName("PART_Popup", combo) is Popup popup)
            {
                _popup = popup;
                popup.Closed += PopupClosed;
            }
            // Enable native dismissal after entry; it releases capture immediately.
            if (_popup != null)
                _popup.PopupAnimation = AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation
                    ? PopupAnimation.None : PopupAnimation.Fade;
        }
        if (_entrance is ScrollViewer scroll)
        {
            scroll.Opacity = 0;
            // WPF brings the selection into view during opening. Normalize after that
            // request so a retained partial offset cannot crop the first option.
            _initialScroll = Dispatcher.BeginInvoke(DispatcherPriority.ContextIdle, () =>
            {
                _initialScroll = null;
                if (!_opened || !IsVisible) return;
                scroll.UpdateLayout();
                double target = 0;
                if (TemplatedParent is ComboBox owner && owner.SelectedIndex >= 0 &&
                    owner.ItemContainerGenerator.ContainerFromIndex(owner.SelectedIndex) is FrameworkElement item)
                {
                    double top = item.TranslatePoint(new Point(), this).Y;
                    if (top + item.ActualHeight > scroll.ViewportHeight) target = top;
                }
                scroll.ScrollToVerticalOffset(target);
                scroll.UpdateLayout();
                SelectCurrentItem(animate: false);
                if (AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation ||
                    InputManager.Current.MostRecentInputDevice is KeyboardDevice)
                    MenuSurfaceSpring.Reset(scroll);
                else
                    MenuSurfaceSpring.Open(scroll, new Point(.5, 0), .99, 0, 0, fresh: true);
            });
        }
    }

    private void Reset()
    {
        ++_request;
        _opened = false;
        _initialScroll?.Abort();
        _initialScroll = null;
        if (TemplatedParent is ComboBox combo)
        {
            combo.SelectionChanged -= SelectionChanged;
            combo.DropDownOpened -= DropDownOpened;
        }
        SelectionMotion.Settle();
        if (_entrance != null) MenuSurfaceSpring.Reset(_entrance);
        _entrance = null;
        ActiveRow = null;
        Highlight.Opacity = 0;
    }

    private void RowRequestBringIntoView(object sender, RequestBringIntoViewEventArgs args)
    {
        // Hover focuses edge rows in WPF; keep that focus from scrolling the list.
        if (_opened && args.TargetObject is ComboBoxItem &&
            InputManager.Current.MostRecentInputDevice is MouseDevice)
            args.Handled = true;
    }

    private void SelectionChanged(object sender, SelectionChangedEventArgs args) => SelectCurrentItem(animate: true);

    private void DropDownOpened(object? sender, EventArgs args)
    {
        // Reopening during the native fade keeps IsVisible true, so visibility events cannot reset the scroll.
        Reset();
        Open();
    }

    private void PopupClosed(object? sender, EventArgs args)
    {
        if (_popup != null)
        {
            _popup.PopupAnimation = PopupAnimation.None;
            _popup.Closed -= PopupClosed;
            _popup = null;
        }
        Reset();
    }

    private static void RowStateChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not Border row) return;
        if (!row.IsLoaded)
        {
            row.Loaded -= RowLoaded;
            row.Loaded += RowLoaded;
            return;
        }
        UpdateRow(row);
    }

    private static void RowLoaded(object sender, RoutedEventArgs args)
    {
        var row = (Border)sender;
        row.Loaded -= RowLoaded;
        UpdateRow(row);
    }

    private static void UpdateRow(Border row)
    {
        for (DependencyObject? parent = VisualTreeHelper.GetParent(row); parent != null; parent = VisualTreeHelper.GetParent(parent))
        {
            if (parent is not SettingsComboBoxSurface surface) continue;
            if (GetIsRowActive(row)) surface.SelectRow(row, animate: true);
            else if (ReferenceEquals(surface.ActiveRow, row)) surface.QueueCurrentItem();
            break;
        }
    }

    private void QueueCurrentItem()
    {
        int request = ++_request;
        // WPF clears the old highlighted row before it highlights the next one.
        Dispatcher.BeginInvoke(DispatcherPriority.Input, () =>
        {
            if (request == _request && IsVisible) SelectCurrentItem(animate: true);
        });
    }

    private void SelectCurrentItem(bool animate)
    {
        if (TemplatedParent is not ComboBox combo) return;
        if (combo.SelectedIndex >= 0 && combo.ItemContainerGenerator.ContainerFromIndex(combo.SelectedIndex) is ComboBoxItem item &&
            item.Template?.FindName("ItemBorder", item) is Border row)
            SelectRow(row, animate);
        else
        {
            ++_request;
            SelectionMotion.Settle();
            Highlight.Opacity = 0;
            ActiveRow = null;
        }
    }

    internal void SelectRow(Border row, bool animate)
    {
        if (!IsVisible || !row.IsEnabled || row.ActualHeight <= 0 || !row.IsDescendantOf(this)) return;
        ++_request;
        Point position = row.TranslatePoint(new Point(), this);
        Highlight.Width = row.ActualWidth;
        Highlight.Margin = new Thickness(position.X, 0, 0, 0);
        bool wasVisible = Highlight.Opacity > 0;
        Highlight.Opacity = 1;
        ActiveRow = row;
        SelectionMotion.MoveTo(position.Y, row.ActualHeight, animate && wasVisible);
    }

    protected override void OnRenderSizeChanged(SizeChangedInfo sizeInfo)
    {
        base.OnRenderSizeChanged(sizeInfo);
        if (ActiveRow is { } row) SelectRow(row, SelectionMotion.IsMoving);
    }
}
