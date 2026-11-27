namespace VNotch.Controls;

internal static class AgentOrbGeometry
{
    internal const int Capacity = 160;

    internal static int WriteFrame(ThinkingOrbGeometry.Dot[] dots, ThinkingOrbState state, double size, double seconds)
    {
        uint kind = state switch
        {
            ThinkingOrbState.Listening => 5,
            ThinkingOrbState.Solving => 6,
            ThinkingOrbState.Shaping => 4,
            _ => 3
        };
        return ThinkingOrbGeometry.WriteNativeFrame(dots, kind, size, seconds);
    }
}
