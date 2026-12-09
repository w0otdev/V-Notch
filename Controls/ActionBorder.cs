using System.Windows;
using System.Windows.Automation;
using System.Windows.Automation.Peers;
using System.Windows.Automation.Provider;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;

namespace VNotch.Controls;

// Preserve the existing border visuals while exposing button semantics to UIA.
public class ActionBorder : Border
{
    private bool _isPressed;

    public static readonly DependencyProperty HitTestPaddingProperty = DependencyProperty.Register(
        nameof(HitTestPadding), typeof(Thickness), typeof(ActionBorder),
        new FrameworkPropertyMetadata(new Thickness(), FrameworkPropertyMetadataOptions.AffectsRender));

    public Thickness HitTestPadding
    {
        get => (Thickness)GetValue(HitTestPaddingProperty);
        set => SetValue(HitTestPaddingProperty, value);
    }

    private Rect InteractionBounds => new(-HitTestPadding.Left, -HitTestPadding.Top,
        ActualWidth + HitTestPadding.Left + HitTestPadding.Right,
        ActualHeight + HitTestPadding.Top + HitTestPadding.Bottom);

    public event MouseButtonEventHandler? Click;

    /// <summary>
    /// Opt-in for press-and-hold controls (e.g. countdown step repeat buttons) that must activate on press-down.
    /// </summary>
    public bool FireClickOnPress { get; set; }

    public ActionBorder() => Focusable = true;

    protected override void OnRender(DrawingContext dc)
    {
        base.OnRender(dc);
        // Extend WPF's visual hit-test bounds without affecting layout or the visible border.
        if (HitTestPadding != new Thickness())
            dc.DrawRectangle(Brushes.Transparent, null, InteractionBounds);
    }

    protected override HitTestResult? HitTestCore(PointHitTestParameters hitTestParameters) =>
        HitTestPadding != new Thickness() && InteractionBounds.Contains(hitTestParameters.HitPoint)
            ? new PointHitTestResult(this, hitTestParameters.HitPoint)
            : base.HitTestCore(hitTestParameters);

    protected override void OnMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonDown(e);
        if (e.Handled || !IsEnabled) return;
        Focus();
        if (FireClickOnPress)
        {
            Click?.Invoke(this, e);
            e.Handled = true;
            return;
        }

        _isPressed = true;
        CaptureMouse();
        e.Handled = true;
    }

    protected override void OnMouseLeftButtonUp(MouseButtonEventArgs e)
    {
        base.OnMouseLeftButtonUp(e);
        if (!_isPressed) return;
        _isPressed = false;
        if (IsMouseCaptured) ReleaseMouseCapture();

        Point p = e.GetPosition(this);
        bool inside = (ActualWidth <= 0 && ActualHeight <= 0)
            ? IsMouseOver
            : InteractionBounds.Contains(p);
        if (inside && IsEnabled)
        {
            Click?.Invoke(this, e);
        }
        e.Handled = true;
    }

    protected override void OnLostMouseCapture(MouseEventArgs e)
    {
        base.OnLostMouseCapture(e);
        _isPressed = false;
    }

    internal void InvokeAction()
    {
        if (!IsEnabled) throw new ElementNotEnabledException();
        Click?.Invoke(this, new MouseButtonEventArgs(Mouse.PrimaryDevice, Environment.TickCount, MouseButton.Left)
        {
            RoutedEvent = MouseLeftButtonDownEvent,
            Source = this
        });
    }

    protected override void OnKeyDown(KeyEventArgs e)
    {
        if (e.Key is Key.Enter or Key.Space)
        {
            if (!e.IsRepeat) InvokeAction();
            e.Handled = true;
            return;
        }
        base.OnKeyDown(e);
    }

    protected override AutomationPeer OnCreateAutomationPeer() => new ActionBorderPeer(this);

    private sealed class ActionBorderPeer(ActionBorder owner) : FrameworkElementAutomationPeer(owner), IInvokeProvider
    {
        protected override string GetClassNameCore() => nameof(ActionBorder);
        protected override AutomationControlType GetAutomationControlTypeCore() => AutomationControlType.Button;
        protected override string GetNameCore() => string.IsNullOrWhiteSpace(base.GetNameCore())
            ? owner.ToolTip as string ?? string.Empty : base.GetNameCore();
        public override object? GetPattern(PatternInterface patternInterface) => patternInterface == PatternInterface.Invoke
            ? this : base.GetPattern(patternInterface);
        public void Invoke()
        {
            if (!owner.IsEnabled) throw new ElementNotEnabledException();
            owner.Dispatcher.BeginInvoke(new Action(owner.InvokeAction));
        }
    }
}
