using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Services;

namespace VNotch;

public partial class SpotlightWindow
{
    private bool _aiTopEdgeVisible;
    private bool _aiBottomEdgeVisible;
    private (bool Top, bool Bottom, int HeightBucket) _aiMaskState;

    private void AiTranscript_ScrollChanged(object sender, ScrollChangedEventArgs e)
    {
        UpdateAiScrollEdges();
    }

    private void UpdateAiTranscriptGlassMask(bool fadeTop, bool fadeBottom)
    {
        if (AiTranscriptScroll == null) return;
        if (!fadeTop && !fadeBottom)
        {
            if (AiTranscriptScroll.OpacityMask != null) AiTranscriptScroll.OpacityMask = null;
            _aiMaskState = default;
            return;
        }

        double viewportHeight = AiTranscriptScroll.ActualHeight;
        if (viewportHeight <= 4) viewportHeight = 310;
        int heightBucket = (int)Math.Round(viewportHeight / 8.0);
        var state = (fadeTop, fadeBottom, heightBucket);
        if (state == _aiMaskState && AiTranscriptScroll.OpacityMask != null) return;
        _aiMaskState = state;

        double fadeFraction = Math.Clamp(22.0 / viewportHeight, 0.02, 0.25);
        var mask = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(0, 1) };
        mask.GradientStops.Add(new GradientStop(fadeTop ? Colors.Transparent : Colors.Black, 0));
        if (fadeTop) mask.GradientStops.Add(new GradientStop(Colors.Black, fadeFraction));
        if (fadeBottom) mask.GradientStops.Add(new GradientStop(Colors.Black, 1 - fadeFraction));
        mask.GradientStops.Add(new GradientStop(fadeBottom ? Colors.Transparent : Colors.Black, 1));
        mask.Freeze();
        AiTranscriptScroll.OpacityMask = mask;
    }

    private static void SetAiEdge(Border edge, bool visible, ref bool previous)
    {
        if (visible == previous) return;
        previous = visible;
        double from = edge.Opacity;
        edge.BeginAnimation(OpacityProperty, null);
        edge.Opacity = visible ? 1 : 0;
        if (!AnimationConfig.ReduceMotion)
        {
            var anim = new DoubleAnimation(from, edge.Opacity, TimeSpan.FromMilliseconds(200))
            { FillBehavior = FillBehavior.Stop };
            Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
            edge.BeginAnimation(OpacityProperty, anim);
        }
    }
}
