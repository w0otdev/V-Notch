using VNotch.Interop;

namespace VNotch.Controls;

internal readonly record struct AgentOrbTransition(ThinkingOrbState State, ThinkingOrbState? Previous, double Progress);

/// <summary>Thin shell wrapper around the native shuffled-bag orb state sequence.</summary>
internal sealed class AgentOrbSequence : IDisposable
{
    internal const double HoldSeconds = 4;
    internal const double TransitionSeconds = .48;

    private readonly VnOrbSequenceSafeHandle _handle;

    internal AgentOrbSequence(int? seed = null) =>
        _handle = VnOrbSequenceSafeHandle.Create(seed);

    private AgentOrbSequence(VnOrbSequenceSafeHandle handle) =>
        _handle = handle;

    internal AgentOrbSequence Clone() => new(_handle.Clone());

    internal ThinkingOrbState Next() => _handle.Next() switch
    {
        3 => ThinkingOrbState.Searching,
        4 => ThinkingOrbState.Shaping,
        5 => ThinkingOrbState.Listening,
        6 => ThinkingOrbState.Solving,
        uint state => throw new InvalidOperationException($"Unexpected native orb sequence state: {state}.")
    };

    public void Dispose() => _handle.Dispose();
}
