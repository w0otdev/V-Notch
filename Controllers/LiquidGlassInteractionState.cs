using System;
using VNotch.Interop;

namespace VNotch.Controllers;

internal readonly record struct GlassInteractionFrame(
    double PointerX, double PointerY, double Active, double Press, double LightX, double LightY);

internal sealed class LiquidGlassInteractionState
{
    private const double RestLightX = 0.5;
    private const double RestLightY = -0.08;

    private M12Native.VnGlassInteractionStateV2 _state = new()
    {
        TargetX = 0.5,
        TargetY = 0.5,
        X = 0.5,
        Y = 0.5,
        LightX = RestLightX,
        LightY = RestLightY
    };

    public GlassInteractionFrame Frame => new(_state.X, _state.Y, _state.Active, _state.Press, _state.LightX, _state.LightY);
    public bool IsSettled => M12Native.AdvanceInteraction(ref _state, 0.0);

    public void MovePointer(double x, double y)
    {
        _state.TargetX = Math.Clamp(x, 0, 1);
        _state.TargetY = Math.Clamp(y, 0, 1);
        _state.ActiveTarget = 1;
    }

    public void SetActive(bool active) => _state.ActiveTarget = active ? 1 : 0;

    public void SetPressed(bool pressed)
    {
        _state.PressTarget = pressed ? 1 : 0;
        if (pressed) _state.Press = 0.7;
    }

    public void Advance(double deltaTime) => _ = M12Native.AdvanceInteraction(ref _state, deltaTime);

    public void SnapToTargets()
    {
        _state.X = _state.TargetX;
        _state.Y = _state.TargetY;
        _state.Active = _state.ActiveTarget;
        _state.Press = _state.PressTarget;
        _state.LightX = RestLightX + (_state.X - RestLightX) * _state.Press;
        _state.LightY = RestLightY + (_state.Y - RestLightY) * _state.Press;
        _state.VelocityX = _state.VelocityY = _state.ActiveVelocity = _state.PressVelocity = _state.LightVelocityX = _state.LightVelocityY = 0;
    }
}
