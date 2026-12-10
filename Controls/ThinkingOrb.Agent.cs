using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public sealed partial class ThinkingOrb
{
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_agent_transition_ease(double progress, out double outEased);

    public static readonly DependencyProperty RandomizeStatesProperty = DependencyProperty.Register(
        nameof(RandomizeStates), typeof(bool), typeof(ThinkingOrb),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender, OnRandomizeStatesChanged));

    private readonly DrawingVisual _outgoingAgent = new(), _incomingAgent = new();
    private readonly TranslateTransform _outgoingSlide = new(), _incomingSlide = new();
    private AgentOrbSequence? _agentSequence;
    private ThinkingOrbState? _previousAgentState;
    private double _agentChangedAt, _agentTimeOffset;
    private bool _continueAgent;
    internal AgentOrbTransition AgentTransition { get; private set; }
    internal event Action<AgentOrbTransition>? AgentTransitionChanged;

    public bool RandomizeStates { get => (bool)GetValue(RandomizeStatesProperty); set => SetValue(RandomizeStatesProperty, value); }
    protected override int VisualChildrenCount => 2;
    protected override Visual GetVisualChild(int index) => index switch
    {
        0 => _outgoingAgent,
        1 => _incomingAgent,
        _ => throw new ArgumentOutOfRangeException(nameof(index))
    };

    private void InitializeAgentLayers()
    {
        AddVisualChild(_outgoingAgent);
        AddVisualChild(_incomingAgent);
        _outgoingAgent.Transform = _outgoingSlide;
        _incomingAgent.Transform = _incomingSlide;
    }

    private static void OnRandomizeStatesChanged(DependencyObject sender, DependencyPropertyChangedEventArgs args)
    {
        var orb = (ThinkingOrb)sender;
        if ((bool)args.NewValue) orb.SetCurrentValue(StateProperty, ThinkingOrbState.Searching);
        else
        {
            using (orb._outgoingAgent.RenderOpen()) { }
            using (orb._incomingAgent.RenderOpen()) { }
        }
        if (orb.IsActive) orb.UpdateAgentActivity(true);
        orb.PublishAgentTransition();
    }

    private AgentOrbSequence EnsureAgentSequence() => _agentSequence ??= new AgentOrbSequence();

    private void DisposeAgentSequence()
    {
        _agentSequence?.Dispose();
        _agentSequence = null;
    }

    // Keep the same shuffled cycle and phase when the waiting row hands off
    // to the streaming footer. Both still use the control's visibility clock.
    internal void ContinueAgentFrom(ThinkingOrb source)
    {
        DisposeAgentSequence();
        _agentSequence = source.EnsureAgentSequence().Clone();
        _agentTimeOffset = source._agentTimeOffset + source._clock.Elapsed.TotalSeconds;
        _agentChangedAt = source._agentChangedAt;
        _previousAgentState = source._previousAgentState;
        SetCurrentValue(StateProperty, source.State);
        _continueAgent = true;
        PublishAgentTransition();
    }

    private void UpdateAgentActivity(bool active)
    {
        if (!RandomizeStates) return;
        if (!active)
        {
            _agentTimeOffset += _clock.Elapsed.TotalSeconds;
            _continueAgent = true;
            return;
        }
        if (!_continueAgent)
        {
            SetCurrentValue(StateProperty, EnsureAgentSequence().Next());
            _agentTimeOffset = _agentChangedAt = 0;
            _previousAgentState = null;
        }
        _continueAgent = false;
    }

    private void AdvanceAgentState(double now)
    {
        if (!RandomizeStates || now - _agentChangedAt < AgentOrbSequence.HoldSeconds) return;
        _previousAgentState = State;
        _agentChangedAt = now;
        SetCurrentValue(StateProperty, EnsureAgentSequence().Next());
    }

    private void RenderAgent(double size)
    {
        double now = _clock.Elapsed.TotalSeconds + _agentTimeOffset;
        double eased = AgentTransition.Progress;
        _incomingSlide.Y = (1 - eased) * 8;
        _outgoingSlide.Y = -eased * 8;
        DrawAgentLayer(_incomingAgent, State, size, now, eased, 1 - eased);
        if (eased < 1 && AgentTransition.Previous is { } previous)
            DrawAgentLayer(_outgoingAgent, previous, size, now, 1 - eased, eased);
        else
            using (_outgoingAgent.RenderOpen()) { }
    }

    private void PublishAgentTransition()
    {
        if (!RandomizeStates) return;
        double now = _clock.Elapsed.TotalSeconds + _agentTimeOffset;
        double progress = AnimationConfig.ReduceMotion || _previousAgentState == null ? 1 :
            Math.Clamp((now - _agentChangedAt) / AgentOrbSequence.TransitionSeconds, 0, 1);
        if (progress >= 1) _previousAgentState = null;
        var transition = new AgentOrbTransition(State, _previousAgentState,
            progress >= 1 ? 1 : AgentTransitionEase(progress));
        if (transition == AgentTransition) return;
        AgentTransition = transition;
        AgentTransitionChanged?.Invoke(transition);
    }

    private void DrawAgentLayer(DrawingVisual visual, ThinkingOrbState state,
        double size, double seconds, double opacity, double defocus)
    {
        visual.Opacity = opacity;
        int count = AgentOrbGeometry.WriteFrame(_dots, state, size, seconds);
        double x = (ActualWidth - size) / 2, y = (ActualHeight - size) / 2;
        double clampedDefocus = Math.Clamp(defocus, 0, 1);
        double coreRadiusScale = 1 + clampedDefocus * 0.65;
        double coreAlphaScale = 1 / (1 + clampedDefocus * 1.15);
        bool drawHalo = clampedDefocus > 0.05;
        double haloRadiusScale = 1 + clampedDefocus * 1.45;
        double haloAlphaScale = clampedDefocus * 0.32;
        using var dc = visual.RenderOpen();
        for (int i = 0; i < count; i++)
        {
            var dot = _dots[i];
            int gray = (int)Math.Round(Math.Clamp(1 - dot.Ink, 0, 1) * 31);
            double baseRadius = dot.Radius * DotScale;
            var center = new Point(dot.X + x, dot.Y + y);
            if (drawHalo)
            {
                int haloAlpha = (int)Math.Round(Math.Clamp(dot.Alpha * haloAlphaScale, 0, 1) * 15);
                if (haloAlpha > 0)
                {
                    double haloR = baseRadius * haloRadiusScale;
                    dc.DrawEllipse(ParticleBrushes[haloAlpha * 32 + gray], null, center, haloR, haloR);
                }
            }
            int alpha = (int)Math.Round(Math.Clamp(dot.Alpha * coreAlphaScale, 0, 1) * 15);
            double coreR = baseRadius * coreRadiusScale;
            dc.DrawEllipse(ParticleBrushes[alpha * 32 + gray], null, center, coreR, coreR);
        }
    }

    private static double AgentTransitionEase(double progress)
    {
        NativeResult.RequireSuccess(
            vn_orb_agent_transition_ease(progress, out double eased),
            nameof(vn_orb_agent_transition_ease));
        return eased;
    }
}
