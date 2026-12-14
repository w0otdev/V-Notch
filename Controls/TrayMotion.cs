using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Threading;
using VNotch.Services;

namespace VNotch.Controls;

// Animate presentation brushes without replacing the bindings that own state.
public static class TrayMotion
{
    internal static EasingFunctionBase EaseOut { get; } = CreateEaseOut();

    private static EasingFunctionBase CreateEaseOut()
    {
        // The spline already describes ease-out; use its progress directly.
        var curve = new EaseOutCurve { EasingMode = EasingMode.EaseIn };
        curve.Freeze();
        return curve;
    }

    private sealed class EaseOutCurve : EasingFunctionBase
    {
        private static readonly KeySpline Curve = CreateCurve();
        private static KeySpline CreateCurve()
        {
            var curve = new KeySpline(0.23, 1, 0.32, 1);
            curve.Freeze();
            return curve;
        }
        protected override double EaseInCore(double normalizedTime) => Curve.GetSplineProgress(normalizedTime);
        protected override Freezable CreateInstanceCore() => new EaseOutCurve();
    }

    public static readonly DependencyProperty BackgroundProperty = DependencyProperty.RegisterAttached(
        "Background", typeof(Brush), typeof(TrayMotion), new PropertyMetadata(null, BrushChanged));
    public static readonly DependencyProperty BorderBrushProperty = DependencyProperty.RegisterAttached(
        "BorderBrush", typeof(Brush), typeof(TrayMotion), new PropertyMetadata(null, BrushChanged));
    public static readonly DependencyProperty OpacityProperty = DependencyProperty.RegisterAttached(
        "Opacity", typeof(double), typeof(TrayMotion), new PropertyMetadata(1d, OpacityChanged));
    public static readonly DependencyProperty BlurRadiusProperty = DependencyProperty.RegisterAttached(
        "BlurRadius", typeof(double), typeof(TrayMotion), new PropertyMetadata(0d, BlurRadiusChanged));
    public static readonly DependencyProperty AngleProperty = DependencyProperty.RegisterAttached(
        "Angle", typeof(double), typeof(TrayMotion), new PropertyMetadata(0d, AngleChanged));
    public static readonly DependencyProperty ScaleProperty = DependencyProperty.RegisterAttached(
        "Scale", typeof(double), typeof(TrayMotion), new PropertyMetadata(1d, ScaleChanged));
    public static readonly DependencyProperty PopupOpenProperty = DependencyProperty.RegisterAttached(
        "PopupOpen", typeof(bool), typeof(TrayMotion), new PropertyMetadata(false, PopupOpenChanged));
    private static readonly DependencyProperty OpacityPendingProperty = DependencyProperty.RegisterAttached(
        "OpacityPending", typeof(bool), typeof(TrayMotion), new PropertyMetadata(false));
    private static readonly DependencyProperty ScalePendingProperty = DependencyProperty.RegisterAttached(
        "ScalePending", typeof(bool), typeof(TrayMotion), new PropertyMetadata(false));

    public static Brush GetBackground(DependencyObject element) => (Brush)element.GetValue(BackgroundProperty);
    public static void SetBackground(DependencyObject element, Brush value) => element.SetValue(BackgroundProperty, value);
    public static Brush GetBorderBrush(DependencyObject element) => (Brush)element.GetValue(BorderBrushProperty);
    public static void SetBorderBrush(DependencyObject element, Brush value) => element.SetValue(BorderBrushProperty, value);
    public static double GetOpacity(DependencyObject element) => (double)element.GetValue(OpacityProperty);
    public static void SetOpacity(DependencyObject element, double value) => element.SetValue(OpacityProperty, value);
    public static double GetBlurRadius(DependencyObject element) => (double)element.GetValue(BlurRadiusProperty);
    public static void SetBlurRadius(DependencyObject element, double value) => element.SetValue(BlurRadiusProperty, value);
    public static double GetAngle(DependencyObject element) => (double)element.GetValue(AngleProperty);
    public static void SetAngle(DependencyObject element, double value) => element.SetValue(AngleProperty, value);
    public static double GetScale(DependencyObject element) => (double)element.GetValue(ScaleProperty);
    public static void SetScale(DependencyObject element, double value) => element.SetValue(ScaleProperty, value);
    public static bool GetPopupOpen(DependencyObject element) => (bool)element.GetValue(PopupOpenProperty);
    public static void SetPopupOpen(DependencyObject element, bool value) => element.SetValue(PopupOpenProperty, value);

    private static void PopupOpenChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not Popup popup) return;
        var surface = popup.TemplatedParent is Control owner
            ? owner.Template?.FindName("SubmenuSurface", owner) as FrameworkElement : null;
        if ((bool)args.NewValue)
        {
            bool alreadyOpen = popup.IsOpen;
            if (popup.Child is FrameworkElement child)
            {
                child.IsHitTestVisible = true;
            }
            popup.IsOpen = true;
            if (alreadyOpen && surface != null)
                ClipboardTray.AnimateMenuSurface(surface, popup.PlacementTarget as FrameworkElement, fresh: false, submenu: true);
        }
        else if (popup.IsOpen)
        {
            if (popup.Child is FrameworkElement child)
            {
                child.IsHitTestVisible = false;
                if (child.IsKeyboardFocusWithin) Keyboard.ClearFocus();
            }
            if (surface == null) { popup.IsOpen = false; return; }
            MenuSurfaceSpring.Close(surface, () =>
            {
                if (!GetPopupOpen(popup)) popup.IsOpen = false;
            });
        }
    }

    private static void ScaleChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not FrameworkElement element) return;
        QueuePresentationChange(element, ScalePendingProperty, () =>
        {
            if (element.RenderTransform is not TransformGroup transforms || transforms.IsFrozen)
            {
                transforms = element.RenderTransform is TransformGroup frozenGroup
                    ? frozenGroup.Clone()
                    : new TransformGroup { Children = { new ScaleTransform(1, 1) } };
                element.RenderTransform = transforms;
            }
            if (FindTransform<ScaleTransform>(transforms.Children) is not { } scale)
            {
                scale = new ScaleTransform(1, 1);
                transforms.Children.Insert(0, scale);
            }
            double target = AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation ? 1 : GetScale(element);
            double x = scale.ScaleX, y = scale.ScaleY;
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            scale.ScaleX = scale.ScaleY = target;
            if (!element.IsLoaded || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation) return;
            int duration = target < 1 ? 80 : 180;
            AnimateScale(ScaleTransform.ScaleXProperty, x);
            AnimateScale(ScaleTransform.ScaleYProperty, y);

            void AnimateScale(DependencyProperty property, double current)
            {
                if (Math.Abs(current - target) < 0.001) return;
                var animation = new DoubleAnimation(current, target, TimeSpan.FromMilliseconds(duration))
                { EasingFunction = EaseOut, FillBehavior = FillBehavior.Stop };
                Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
                scale.BeginAnimation(property, animation);
            }
        });
    }

    private static T? FindTransform<T>(TransformCollection children) where T : Transform
    {
        for (int i = 0; i < children.Count; i++)
        {
            if (children[i] is T match) return match;
        }
        return null;
    }

    private static readonly CubicEase BlurCubicOutEase = CreateFrozenBlurCubicOut();

    private static CubicEase CreateFrozenBlurCubicOut()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        ease.Freeze();
        return ease;
    }

    private static void AngleChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not FrameworkElement { RenderTransform: TransformGroup transforms } ||
            FindTransform<RotateTransform>(transforms.Children) is not { } rotation) return;
        double current = rotation.Angle;
        rotation.BeginAnimation(RotateTransform.AngleProperty, null);
        rotation.Angle = (double)args.NewValue;
        if (AnimationConfig.ReduceMotion) return;
        var animation = new DoubleAnimation(current, rotation.Angle, TimeSpan.FromMilliseconds(180))
        { EasingFunction = EaseOut, FillBehavior = FillBehavior.Stop };
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        rotation.BeginAnimation(RotateTransform.AngleProperty, animation);
    }

    private static void BrushChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not Border border) return;
        var property = args.Property == BackgroundProperty ? Border.BackgroundProperty : Border.BorderBrushProperty;
        var previous = border.GetValue(property) as SolidColorBrush;
        if (args.NewValue is not SolidColorBrush target || previous == null || !border.IsLoaded || previous.Color == target.Color)
        { border.SetValue(property, args.NewValue); return; }
        var brush = new SolidColorBrush(target.Color);
        border.SetValue(property, brush);
        var animation = new ColorAnimation(previous.Color, target.Color, TimeSpan.FromMilliseconds(AnimationConfig.ReduceMotion ? 80 : 180))
        { EasingFunction = EaseOut, FillBehavior = FillBehavior.Stop };
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        brush.BeginAnimation(SolidColorBrush.ColorProperty, animation);
    }

    private static void OpacityChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not FrameworkElement element) return;
        QueuePresentationChange(element, OpacityPendingProperty, () =>
        {
            double current = element.Opacity;
            double target = GetOpacity(element);
            element.BeginAnimation(UIElement.OpacityProperty, null);
            element.Opacity = target;
            if (!element.IsLoaded || Math.Abs(current - target) < 0.001) return;
            var animation = new DoubleAnimation(current, target, TimeSpan.FromMilliseconds(AnimationConfig.ReduceMotion ? 80 : 140))
            { FillBehavior = FillBehavior.Stop, EasingFunction = EaseOut };
            Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
            element.BeginAnimation(UIElement.OpacityProperty, animation);
        });
    }

    private static void QueuePresentationChange(FrameworkElement element, DependencyProperty pendingProperty, Action apply)
    {
        if (!element.IsLoaded) { apply(); return; }
        if ((bool)element.GetValue(pendingProperty)) return;
        element.SetValue(pendingProperty, true);
        // Hover, focus, pin and popup triggers can hand off in one input turn.
        // Animate the final state once; intermediate clocks have not ticked yet
        // and would expose their base opacity/scale as a visible flash.
        element.Dispatcher.BeginInvoke(DispatcherPriority.Render, (Action)(() =>
        {
            element.SetValue(pendingProperty, false);
            apply();
        }));
    }

    private static void BlurRadiusChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        if (sender is not FrameworkElement element) return;
        double target = (double)args.NewValue;

        if (target <= 0.001)
        {
            if (element.Effect is BlurEffect existing)
            {
                double current = existing.Radius;
                existing.BeginAnimation(BlurEffect.RadiusProperty, null);
                existing.Radius = 0d;

                if (!element.IsLoaded || AnimationConfig.ReduceMotion)
                {
                    element.ClearValue(UIElement.EffectProperty);
                    return;
                }

                var animation = new DoubleAnimation(current, 0d, TimeSpan.FromMilliseconds(AnimationConfig.ReduceMotion ? 80 : 160))
                { FillBehavior = FillBehavior.Stop, EasingFunction = BlurCubicOutEase };
                Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
                animation.Completed += (s, e) =>
                {
                    if (GetBlurRadius(element) <= 0.001)
                    {
                        if (element.Effect is BlurEffect be) be.BeginAnimation(BlurEffect.RadiusProperty, null);
                        element.ClearValue(UIElement.EffectProperty);
                    }
                };
                existing.BeginAnimation(BlurEffect.RadiusProperty, animation);
            }
            else
            {
                element.ClearValue(UIElement.EffectProperty);
            }
            return;
        }

        BlurEffect blur;
        if (element.Effect is BlurEffect currentBlur)
        {
            blur = currentBlur;
        }
        else
        {
            blur = new BlurEffect { Radius = 0d, RenderingBias = RenderingBias.Performance };
            element.Effect = blur;
        }

        double currentRadius = blur.Radius;
        blur.BeginAnimation(BlurEffect.RadiusProperty, null);
        blur.Radius = target;

        if (!element.IsLoaded || AnimationConfig.ReduceMotion) return;

        var anim = new DoubleAnimation(currentRadius, target, TimeSpan.FromMilliseconds(AnimationConfig.ReduceMotion ? 80 : 180))
        { FillBehavior = FillBehavior.Stop, EasingFunction = BlurCubicOutEase };
        Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
        blur.BeginAnimation(BlurEffect.RadiusProperty, anim);
    }
}
