using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch.Controls;

internal static class ButtonFeedback
{
    private static readonly DependencyProperty TransitionVersionProperty = DependencyProperty.RegisterAttached(
        "TransitionVersion", typeof(int), typeof(ButtonFeedback), new PropertyMetadata(0));

    private static int NextTransitionVersion(DependencyObject target)
    {
        int next = ((int)target.GetValue(TransitionVersionProperty)) + 1;
        target.SetValue(TransitionVersionProperty, next);
        return next;
    }

    private static bool IsTransitionVersionCurrent(DependencyObject target, int version)
        => (int)target.GetValue(TransitionVersionProperty) == version;

    internal static void AnimateIconSwitch(Canvas fromIcon, Canvas toIcon, TimeSpan duration, EasingFunctionBase easing)
    {
        int fromVersion = NextTransitionVersion(fromIcon);
        int toVersion = NextTransitionVersion(toIcon);

        var fromTransform = fromIcon.RenderTransform as ScaleTransform ?? new ScaleTransform(1, 1);
        var toTransform = toIcon.RenderTransform as ScaleTransform ?? new ScaleTransform(1, 1);

        // Read the effective values before removing clocks. A play/pause reversal
        // can arrive while both glyphs are only partly visible.
        double fromOpacity = fromIcon.Visibility == Visibility.Visible ? fromIcon.Opacity : 0;
        double toOpacity = toIcon.Visibility == Visibility.Visible ? toIcon.Opacity : 0;
        double fromX = fromTransform.ScaleX, fromY = fromTransform.ScaleY;
        double toX = toIcon.Visibility == Visibility.Visible ? toTransform.ScaleX : .3;
        double toY = toIcon.Visibility == Visibility.Visible ? toTransform.ScaleY : .3;
        fromIcon.RenderTransform = fromTransform;
        fromTransform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        fromTransform.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        fromIcon.BeginAnimation(UIElement.OpacityProperty, null);

        toIcon.RenderTransform = toTransform;
        toTransform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        toTransform.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        toIcon.BeginAnimation(UIElement.OpacityProperty, null);

        if (VNotch.Services.AnimationConfig.ReduceMotion || duration <= TimeSpan.Zero || ReferenceEquals(fromIcon, toIcon))
        {
            fromIcon.Visibility = Visibility.Collapsed;
            fromTransform.ScaleX = fromTransform.ScaleY = 1;
            fromIcon.Opacity = 1;
            toIcon.Visibility = Visibility.Visible;
            toTransform.ScaleX = toTransform.ScaleY = 1;
            toIcon.Opacity = 1;
            return;
        }

        fromIcon.Visibility = toIcon.Visibility = Visibility.Visible;
        fromTransform.ScaleX = fromX;
        fromTransform.ScaleY = fromY;
        fromIcon.Opacity = fromOpacity;
        toTransform.ScaleX = toX;
        toTransform.ScaleY = toY;
        toIcon.Opacity = toOpacity;

        var dur = new Duration(duration);
        var scaleDownX = MakeAnim(fromX, .3, dur, easing);
        var scaleDownY = MakeAnim(fromY, .3, dur, easing);
        var fadeOut = MakeAnim(fromOpacity, 0, dur, easing);
        var scaleUpX = MakeAnim(toX, 1, dur, easing);
        var scaleUpY = MakeAnim(toY, 1, dur, easing);
        var fadeIn = MakeAnim(toOpacity, 1, dur, easing);

        var capturedFromIcon = fromIcon;
        var capturedFromTransform = fromTransform;

        fadeOut.Completed += (s, e) =>
        {
            if (!IsTransitionVersionCurrent(capturedFromIcon, fromVersion)) return;

            capturedFromTransform.ScaleX = 1;
            capturedFromTransform.ScaleY = 1;
            capturedFromIcon.Opacity = 1;

            capturedFromIcon.Visibility = Visibility.Collapsed;
            capturedFromTransform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            capturedFromTransform.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            capturedFromIcon.BeginAnimation(UIElement.OpacityProperty, null);
        };

        fadeIn.Completed += (_, _) =>
        {
            if (!IsTransitionVersionCurrent(toIcon, toVersion)) return;
            toTransform.ScaleX = toTransform.ScaleY = 1;
            toIcon.Opacity = 1;
            toTransform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            toTransform.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            toIcon.BeginAnimation(UIElement.OpacityProperty, null);
        };

        fromTransform.BeginAnimation(ScaleTransform.ScaleXProperty, scaleDownX);
        fromTransform.BeginAnimation(ScaleTransform.ScaleYProperty, scaleDownY);
        fromIcon.BeginAnimation(UIElement.OpacityProperty, fadeOut);

        toTransform.BeginAnimation(ScaleTransform.ScaleXProperty, scaleUpX);
        toTransform.BeginAnimation(ScaleTransform.ScaleYProperty, scaleUpY);
        toIcon.BeginAnimation(UIElement.OpacityProperty, fadeIn);
    }

    private static readonly DependencyProperty HoverScaleProperty = DependencyProperty.RegisterAttached(
        "HoverScale", typeof(double), typeof(ButtonFeedback), new PropertyMetadata(1.0));

    internal static void SetHoverScale(DependencyObject target, double scale) =>
        target.SetValue(HoverScaleProperty, scale);

    internal static void InvalidatePressVersion(DependencyObject target) =>
        NextTransitionVersion(target);

    internal static void PlayButtonPressAnimation(Border button)
    {
        if (VNotch.Services.AnimationConfig.ReduceMotion) return;

        int version = NextTransitionVersion(button);
        var transform = button.RenderTransform as ScaleTransform ?? new ScaleTransform(1, 1);
        button.RenderTransform = transform;
        button.RenderTransformOrigin = new Point(0.5, 0.5);

        double startX = double.IsFinite(transform.ScaleX) && transform.ScaleX > 0 ? transform.ScaleX : 1.0;
        double startY = double.IsFinite(transform.ScaleY) && transform.ScaleY > 0 ? transform.ScaleY : 1.0;
        if (button.IsMouseOver && startX > 1.005)
            button.SetValue(HoverScaleProperty, startX);

        transform.ScaleX = startX;
        transform.ScaleY = startY;
        transform.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        transform.BeginAnimation(ScaleTransform.ScaleYProperty, null);

        var squishX = MakeAnim(startX, 0.82d, _dur80, _easeQuadIn, null);
        var squishY = MakeAnim(startY, 0.82d, _dur80, _easeQuadIn, null);

        squishX.Completed += (_, _) =>
        {
            if (!IsTransitionVersionCurrent(button, version)) return;

            double settleScale = button.IsMouseOver
                ? Math.Max(1.0, (double)button.GetValue(HoverScaleProperty))
                : 1.0;
            var bounce = new DoubleAnimation(0.82, settleScale, _dur250)
            {
                EasingFunction = _easeHapticBounce,
                BeginTime = TimeSpan.Zero
            };
            Timeline.SetDesiredFrameRate(bounce, VNotch.Services.AnimationConfig.TargetFps);
            transform.BeginAnimation(ScaleTransform.ScaleXProperty, bounce);
            transform.BeginAnimation(ScaleTransform.ScaleYProperty, bounce);
        };

        transform.BeginAnimation(ScaleTransform.ScaleXProperty, squishX);
        transform.BeginAnimation(ScaleTransform.ScaleYProperty, squishY);
    }

    internal static void PlayNextSkipAnimation(System.Windows.Shapes.Path arrow0, System.Windows.Shapes.Path arrow1)
    {
        const double slideDistance = 220;
        int version = NextTransitionVersion(arrow1);

        var arrow1Transform = arrow1.RenderTransform as TranslateTransform ?? new TranslateTransform();
        arrow1.RenderTransform = arrow1Transform;

        var slideOut1 = new DoubleAnimation(0, slideDistance, _dur250) { EasingFunction = _easeQuadOut };
        var fadeOut1 = new DoubleAnimation(1, 0, _dur250) { EasingFunction = _easeQuadOut };

        var arrow0Transform = arrow0.RenderTransform as TranslateTransform ?? new TranslateTransform();
        arrow0.RenderTransform = arrow0Transform;

        var slideIn0 = new DoubleAnimation(-slideDistance, 0, _dur250) { EasingFunction = _easeQuadOut };
        var fadeIn0 = new DoubleAnimation(0, 1, _dur250) { EasingFunction = _easeQuadOut };

        fadeOut1.Completed += (s, e) =>
        {
            if (!IsTransitionVersionCurrent(arrow1, version)) return;

            arrow1Transform.X = 0;
            arrow1.Opacity = 1;
            arrow0Transform.X = 0;
            arrow0.Opacity = 0;

            arrow1Transform.BeginAnimation(TranslateTransform.XProperty, null);
            arrow1.BeginAnimation(UIElement.OpacityProperty, null);
            arrow0Transform.BeginAnimation(TranslateTransform.XProperty, null);
            arrow0.BeginAnimation(UIElement.OpacityProperty, null);
        };

        Timeline.SetDesiredFrameRate(slideOut1, VNotch.Services.AnimationConfig.TargetFps);
        arrow1Transform.BeginAnimation(TranslateTransform.XProperty, slideOut1);
        Timeline.SetDesiredFrameRate(fadeOut1, VNotch.Services.AnimationConfig.TargetFps);
        arrow1.BeginAnimation(UIElement.OpacityProperty, fadeOut1);
        Timeline.SetDesiredFrameRate(slideIn0, VNotch.Services.AnimationConfig.TargetFps);
        arrow0Transform.BeginAnimation(TranslateTransform.XProperty, slideIn0);
        Timeline.SetDesiredFrameRate(fadeIn0, VNotch.Services.AnimationConfig.TargetFps);
        arrow0.BeginAnimation(UIElement.OpacityProperty, fadeIn0);
    }

    internal static void PlayPrevSkipAnimation(System.Windows.Shapes.Path arrow0, System.Windows.Shapes.Path arrow2)
    {
        const double slideDistance = 220;
        int version = NextTransitionVersion(arrow2);

        var arrow2Transform = arrow2.RenderTransform as TranslateTransform ?? new TranslateTransform();
        arrow2.RenderTransform = arrow2Transform;

        var slideOut2 = new DoubleAnimation(0, -slideDistance, _dur250) { EasingFunction = _easeQuadOut };
        var fadeOut2 = new DoubleAnimation(1, 0, _dur250) { EasingFunction = _easeQuadOut };

        var arrow0Transform = arrow0.RenderTransform as TranslateTransform ?? new TranslateTransform();
        arrow0.RenderTransform = arrow0Transform;

        var slideIn0 = new DoubleAnimation(slideDistance, 0, _dur250) { EasingFunction = _easeQuadOut };
        var fadeIn0 = new DoubleAnimation(0, 1, _dur250) { EasingFunction = _easeQuadOut };

        fadeOut2.Completed += (s, e) =>
        {
            if (!IsTransitionVersionCurrent(arrow2, version)) return;

            arrow2Transform.X = 0;
            arrow2.Opacity = 1;
            arrow0Transform.X = 0;
            arrow0.Opacity = 0;

            arrow2Transform.BeginAnimation(TranslateTransform.XProperty, null);
            arrow2.BeginAnimation(UIElement.OpacityProperty, null);
            arrow0Transform.BeginAnimation(TranslateTransform.XProperty, null);
            arrow0.BeginAnimation(UIElement.OpacityProperty, null);
        };

        Timeline.SetDesiredFrameRate(slideOut2, VNotch.Services.AnimationConfig.TargetFps);
        arrow2Transform.BeginAnimation(TranslateTransform.XProperty, slideOut2);
        Timeline.SetDesiredFrameRate(fadeOut2, VNotch.Services.AnimationConfig.TargetFps);
        arrow2.BeginAnimation(UIElement.OpacityProperty, fadeOut2);
        Timeline.SetDesiredFrameRate(slideIn0, VNotch.Services.AnimationConfig.TargetFps);
        arrow0Transform.BeginAnimation(TranslateTransform.XProperty, slideIn0);
        Timeline.SetDesiredFrameRate(fadeIn0, VNotch.Services.AnimationConfig.TargetFps);
        arrow0.BeginAnimation(UIElement.OpacityProperty, fadeIn0);
    }
}

