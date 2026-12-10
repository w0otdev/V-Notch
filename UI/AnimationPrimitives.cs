using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace VNotch.Services;

internal static class AnimationPrimitives
{
    #region Cached Easing Functions (Frozen - Thread Safe)

    public static readonly ExponentialEase _easeExpOut7 = Freeze(new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 7 });
    public static readonly ExponentialEase _easeExpOut6 = Freeze(new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 6 });
    public static readonly ExponentialEase _easeExpOut5 = Freeze(new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 5 });
    public static readonly CubicEase _easeCubicIn = Freeze(new CubicEase { EasingMode = EasingMode.EaseIn });
    public static readonly BackEase _easeBackOut018 = Freeze(new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.18 });
    public static readonly BackEase _easeBackOut022 = Freeze(new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.22 });
    public static readonly BackEase _easeBackOut032 = Freeze(new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.32 });
    public static readonly BackEase _easeBackOut040 = Freeze(new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.4 });
    public static readonly QuadraticEase _easeQuadOut = Freeze(new QuadraticEase { EasingMode = EasingMode.EaseOut });
    public static readonly QuadraticEase _easeQuadIn = Freeze(new QuadraticEase { EasingMode = EasingMode.EaseIn });
    public static readonly QuadraticEase _easeQuadInOut = Freeze(new QuadraticEase { EasingMode = EasingMode.EaseInOut });
    public static readonly PowerEase _easePowerIn2 = Freeze(new PowerEase { EasingMode = EasingMode.EaseIn, Power = 2 });
    public static readonly PowerEase _easePowerOut3 = Freeze(new PowerEase { EasingMode = EasingMode.EaseOut, Power = 3 });
    public static readonly DampedSpringEase _easeSpring = Freeze(new DampedSpringEase());
    public static readonly DampedSpringEase _easeMoveSpring = Freeze(new DampedSpringEase(1));
    public static readonly DampedSpringEase _easeSoftSpring = Freeze(new DampedSpringEase());
    public static readonly DampedSpringEase _easeMenuSpring = Freeze(new DampedSpringEase());
    public static readonly DampedSpringEase _easeThumbSpring = Freeze(new DampedSpringEase());
    public static readonly SineEase _easeSineInOut = Freeze(new SineEase { EasingMode = EasingMode.EaseInOut });
    public static readonly DampedSpringEase _easeHapticBounce = Freeze(new DampedSpringEase());
    public static readonly CubicBezierEase _easeAppleOut =
        Freeze(CubicBezierEase.FromEaseOutCurve(0.32, 0.72, 0.0, 1.0));
    public static readonly CubicBezierEase _easeUiOut =
        Freeze(CubicBezierEase.FromEaseOutCurve(0.23, 1.0, 0.32, 1.0));

    public static readonly CubicBezierEase _easeAppleInOut =
        Freeze(CubicBezierEase.FromEaseOutCurve(0.4, 0.0, 0.2, 1.0));

    public static readonly CubicBezierEase _easeAppleIn =
        Freeze(new CubicBezierEase(0.4, 0.0, 1.0, 1.0) { EasingMode = EasingMode.EaseIn });

    private static T Freeze<T>(T easing) where T : Freezable
    {
        easing.Freeze();
        return easing;
    }

    #endregion

    #region Cached Durations

    public static readonly Duration _dur600 = new(TimeSpan.FromMilliseconds(600));
    public static readonly Duration _dur500 = new(TimeSpan.FromMilliseconds(500));
    public static readonly Duration _dur450 = new(TimeSpan.FromMilliseconds(450));
    public static readonly Duration _dur400 = new(TimeSpan.FromMilliseconds(400));
    public static readonly Duration _dur350 = new(TimeSpan.FromMilliseconds(350));
    public static readonly Duration _dur250 = new(TimeSpan.FromMilliseconds(250));
    public static readonly Duration _dur200 = new(TimeSpan.FromMilliseconds(200));
    public static readonly Duration _dur150 = new(TimeSpan.FromMilliseconds(150));
    public static readonly Duration _dur100 = new(TimeSpan.FromMilliseconds(100));
    public static readonly Duration _dur80 = new(TimeSpan.FromMilliseconds(80));

    #endregion

    #region Animation Factories

    public static DoubleAnimation MakeCompactNotificationEntrance(double from, double to) =>
        MakeAnim(from, to, _dur350, _easeExpOut7, TimeSpan.FromMilliseconds(100));

    public static DoubleAnimation MakeCompactNotificationExit(double from, double to) =>
        MakeAnim(from, to, _dur250, _easePowerIn2, null);

    public static DoubleAnimation MakeCompactContentRestore() =>
        MakeAnim(0d, 1d, _dur250, _easePowerOut3, null);

    public static T WithFps<T>(T timeline) where T : Timeline
    {
        try
        {
            Timeline.SetDesiredFrameRate(timeline, AnimationConfig.TargetFps);
        }
        catch
        {
            return timeline;
        }

        if (timeline is TimelineGroup group)
        {
            foreach (var child in group.Children)
                WithFps(child);
        }

        return timeline;
    }

    private static int _lastAppliedAppResourcesFps = -1;

    public static void ApplyFpsToTree(DependencyObject root)
    {
        var styles = new HashSet<Style>();
        var templates = new HashSet<FrameworkTemplate>();
        var resources = new HashSet<ResourceDictionary>();

        void Visit(DependencyObject node)
        {
            if (node is FrameworkElement fe)
            {
                ApplyFpsToResources(fe.Resources, styles, templates, resources);
                ApplyFpsToStyle(fe.Style, styles, templates, resources);
                if (fe is Control control)
                    ApplyFpsToTemplate(control.Template, styles, templates, resources);
            }
            else if (node is FrameworkContentElement fce)
            {
                ApplyFpsToResources(fce.Resources, styles, templates, resources);
                ApplyFpsToStyle(fce.Style, styles, templates, resources);
            }

            int count;
            try { count = VisualTreeHelper.GetChildrenCount(node); }
            catch { return; }

            for (int i = 0; i < count; i++)
                Visit(VisualTreeHelper.GetChild(node, i));
        }

        int targetFps = AnimationConfig.TargetFps;
        if (_lastAppliedAppResourcesFps != targetFps)
        {
            ApplyFpsToResources(Application.Current?.Resources, styles, templates, resources);
            _lastAppliedAppResourcesFps = targetFps;
        }
        Visit(root);
    }

    private static void ApplyFpsToResources(ResourceDictionary? dictionary, HashSet<Style> styles,
        HashSet<FrameworkTemplate> templates, HashSet<ResourceDictionary> resources)
    {
        if (dictionary == null || !resources.Add(dictionary)) return;

        foreach (var merged in dictionary.MergedDictionaries)
            ApplyFpsToResources(merged, styles, templates, resources);

        foreach (var value in dictionary.Values)
        {
            switch (value)
            {
                case Timeline timeline:
                    WithFps(timeline);
                    break;
                case Style style:
                    ApplyFpsToStyle(style, styles, templates, resources);
                    break;
                case FrameworkTemplate template:
                    ApplyFpsToTemplate(template, styles, templates, resources);
                    break;
                case ResourceDictionary nested:
                    ApplyFpsToResources(nested, styles, templates, resources);
                    break;
            }
        }
    }

    private static void ApplyFpsToStyle(Style? style, HashSet<Style> styles,
        HashSet<FrameworkTemplate> templates, HashSet<ResourceDictionary> resources)
    {
        if (style == null || !styles.Add(style)) return;

        ApplyFpsToStyle(style.BasedOn, styles, templates, resources);
        ApplyFpsToTriggers(style.Triggers);

        foreach (SetterBase setterBase in style.Setters)
        {
            if (setterBase is Setter { Value: Style setterStyle })
                ApplyFpsToStyle(setterStyle, styles, templates, resources);
            else if (setterBase is Setter { Value: FrameworkTemplate setterTemplate })
                ApplyFpsToTemplate(setterTemplate, styles, templates, resources);
        }
    }

    private static void ApplyFpsToTemplate(FrameworkTemplate? template, HashSet<Style> styles,
        HashSet<FrameworkTemplate> templates, HashSet<ResourceDictionary> resources)
    {
        if (template == null || !templates.Add(template)) return;

        ApplyFpsToResources(template.Resources, styles, templates, resources);
        if (template is ControlTemplate controlTemplate)
            ApplyFpsToTriggers(controlTemplate.Triggers);
        else if (template is DataTemplate dataTemplate)
            ApplyFpsToTriggers(dataTemplate.Triggers);
    }

    private static void ApplyFpsToTriggers(TriggerCollection triggers)
    {
        foreach (TriggerBase trigger in triggers)
        {
#pragma warning disable S1871 // Trigger types share identical EnterActions/ExitActions patterns without a common WPF interface
            switch (trigger)
            {
                case EventTrigger t:
                    ApplyFpsToActions(t.Actions);
                    break;
                case TriggerBase t:
                    ApplyFpsToActions(t.EnterActions);
                    ApplyFpsToActions(t.ExitActions);
                    break;
            }
#pragma warning restore S1871
        }
    }

    private static void ApplyFpsToActions(System.Collections.IEnumerable actions)
    {
        foreach (var action in actions)
        {
            if (action is BeginStoryboard { Storyboard: { } storyboard })
                WithFps(storyboard);
        }
    }

    public static DoubleAnimation MakeAnim(double? from, double to, Duration duration, IEasingFunction? easing = null, int? fps = null)
    {
        var anim = new DoubleAnimation
        {
            From = from,
            To = to,
            Duration = duration,
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(anim, fps ?? AnimationConfig.TargetFps);
        return anim;
    }

    public static DoubleAnimation MakeAnim(double to, Duration duration, IEasingFunction? easing = null, int? fps = null)
    {
        var anim = new DoubleAnimation
        {
            To = to,
            Duration = duration,
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(anim, fps ?? AnimationConfig.TargetFps);
        return anim;
    }

    public static DoubleAnimation MakeAnim(double from, double to, Duration duration, IEasingFunction? easing, TimeSpan? beginTime)
    {
        var anim = new DoubleAnimation
        {
            From = from,
            To = to,
            Duration = duration,
            EasingFunction = easing
        };

        if (beginTime.HasValue)
            anim.BeginTime = beginTime.Value;
        Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
        return anim;
    }

    #endregion
}

internal sealed partial class CubicBezierEase : EasingFunctionBase
{
    public double X1 { get; set; }
    public double Y1 { get; set; }
    public double X2 { get; set; }
    public double Y2 { get; set; }

    public CubicBezierEase() { /* Required by WPF Freezable/XAML construction. */ }

    public CubicBezierEase(double x1, double y1, double x2, double y2)
    {
        X1 = x1; Y1 = y1; X2 = x2; Y2 = y2;
    }

    // EaseInCore evaluates raw CSS control points. WPF mirrors that core for
    // EaseOut, so mirror the supplied curve first to retain its actual timing.
    public static CubicBezierEase FromEaseOutCurve(double x1, double y1, double x2, double y2) =>
        new(1 - x2, 1 - y2, 1 - x1, 1 - y1) { EasingMode = EasingMode.EaseOut };

    private const int Intervals = 2048;
    private const int MaxCachedCurves = 64;
    private static readonly System.Collections.Concurrent.ConcurrentDictionary<(double, double), double[]> Samples = new();
    private sealed record Curve((double, double, double, double) Points, double[] X, double[] Y);
    private volatile Curve? _curve;

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
    private struct VnBezierSamplesRequest
    {
        public double P1;
        public double P2;
        public int Intervals;
        public int Cap;
    }

    [System.Runtime.InteropServices.LibraryImport(VNotch.Interop.NativeAbi.RustLibraryName)]
    private static partial int vn_foundation_bezier_samples(in VnBezierSamplesRequest req, Span<double> values);

    private static double[] SamplesFor(double p1, double p2)
    {
        var key = (Math.Round(p1, 4), Math.Round(p2, 4));
        // shortcut: full-clear eviction at 64 curves, upgrade to bounded LRU if >64 distinct curves are active concurrently
        if (Samples.Count >= MaxCachedCurves && !Samples.ContainsKey(key))
            Samples.Clear();
        return Samples.GetOrAdd(key, static pair =>
        {
            var samples = new double[Intervals + 1];
            var req = new VnBezierSamplesRequest
            {
                P1 = pair.Item1,
                P2 = pair.Item2,
                Intervals = Intervals,
                Cap = samples.Length
            };
            vn_foundation_bezier_samples(in req, samples);
            return samples;
        });
    }

    protected override double EaseInCore(double normalizedTime)
    {
        if (normalizedTime <= 0 || normalizedTime >= 1) return Math.Clamp(normalizedTime, 0, 1);
        if (double.IsNaN(normalizedTime)) return double.NaN;
        var points = (X1, Y1, X2, Y2);
        var curve = _curve;
        if (curve == null || curve.Points != points)
        {
            // Frozen easing functions can be evaluated from more than one dispatcher.
            curve = new Curve(points, SamplesFor(X1, X2), SamplesFor(Y1, Y2));
            _curve = curve;
        }

        int index = Array.BinarySearch(curve.X, normalizedTime);
        if (index >= 0) return curve.Y[index];
        int hi = ~index, lo = hi - 1;
        double mix = (normalizedTime - curve.X[lo]) / (curve.X[hi] - curve.X[lo]);
        return curve.Y[lo] + mix * (curve.Y[hi] - curve.Y[lo]);
    }

    protected override Freezable CreateInstanceCore() => new CubicBezierEase(X1, Y1, X2, Y2);
}
