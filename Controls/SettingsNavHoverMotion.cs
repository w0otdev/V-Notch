using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

internal sealed partial class SettingsNavHoverMotion(TranslateTransform position, UIElement indicator,
    UIElement selectedOverlay, Func<bool> canAnimate)
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct NavHoverSpringState
    {
        public double Y, YVelocity, Opacity, OpacityVelocity, SelectedOpacity, SelectedVelocity;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NavHoverStepRequest
    {
        public double TargetY, ElapsedSeconds;
        public byte Visible, Selected, ReducedMotion, Pad0, Pad1, Pad2, Pad3, Pad4;
    }

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_animation_step_nav_hover_v2")]
    private static partial int NativeStepNavHover(
        ref NavHoverSpringState state,
        in NavHoverStepRequest req,
        out byte settled);

    internal NavHoverSpringState State => _navHoverState;
    internal double TargetY => _navHoverTargetY;
    internal bool IsAnimating => _navHoverAnimating;
    private NavHoverSpringState _navHoverState;
    private double _navHoverTargetY;
    private bool _navHoverVisible, _navHoverSelected, _navHoverAnimating, _navHoverInitialized;
    private AnimationFrameClock _navHoverFrameClock;
    private TimeSpan _navHoverRenderingTime = TimeSpan.MinValue;

    internal void MoveTo(double targetY, bool visible, bool selected, bool animate)
    {
        // Only place a completely hidden, resting surface directly at a new row.
        // Every in-flight retarget keeps its position, opacity and velocity.
        if (!_navHoverInitialized || (!_navHoverAnimating && _navHoverState.Opacity == 0 && visible))
        {
            _navHoverState.Y = targetY;
            _navHoverState.YVelocity = 0;
            _navHoverInitialized = true;
        }
        _navHoverTargetY = targetY;
        _navHoverVisible = visible;
        _navHoverSelected = selected;
        if (!animate)
        {
            Settle();
            return;
        }
        if (_navHoverAnimating) return;
        _navHoverAnimating = true;
        _navHoverFrameClock.Reset(Stopwatch.GetTimestamp());
        _navHoverRenderingTime = TimeSpan.MinValue;
        CompositionTarget.Rendering += RenderNavHoverMotion;
    }

    private void RenderNavHoverMotion(object? sender, EventArgs e)
    {
        if (e is RenderingEventArgs frame)
        {
            if (frame.RenderingTime == _navHoverRenderingTime) return;
            _navHoverRenderingTime = frame.RenderingTime;
        }
        if (!canAnimate() || AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            Settle();
            return;
        }
        if (!_navHoverFrameClock.TryAdvance(Stopwatch.GetTimestamp(), AnimationConfig.TargetFps, out double seconds)) return;
        Advance(seconds);
    }

    internal void Advance(double seconds)
    {
        if (!_navHoverAnimating) return;
        try
        {
            var req = new NavHoverStepRequest
            {
                TargetY = _navHoverTargetY,
                ElapsedSeconds = seconds,
                Visible = _navHoverVisible ? (byte)1 : (byte)0,
                Selected = _navHoverSelected ? (byte)1 : (byte)0
            };
            if (NativeStepNavHover(ref _navHoverState, in req, out byte settled) != 0 || settled != 0)
            {
                Settle();
                return;
            }
            ApplyNavHoverVisual();
        }
        catch (DllNotFoundException) { Settle(); }
        catch (EntryPointNotFoundException) { Settle(); }
    }

    private void ApplyNavHoverVisual()
    {
        position.Y = _navHoverState.Y;
        indicator.Opacity = Math.Clamp(_navHoverState.Opacity, 0, 1);
        selectedOverlay.Opacity = .12 * Math.Clamp(_navHoverState.SelectedOpacity, 0, 1);
    }

    internal void Settle()
    {
        CompositionTarget.Rendering -= RenderNavHoverMotion;
        _navHoverAnimating = false;
        _navHoverState = new NavHoverSpringState
        {
            Y = _navHoverTargetY,
            Opacity = _navHoverVisible ? 1 : 0,
            SelectedOpacity = _navHoverSelected ? 1 : 0
        };
        ApplyNavHoverVisual();
    }
}
