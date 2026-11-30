using VNotch.Interop;
using Xunit;

namespace VNotch.Tests;

public sealed class NativeInteractionPlaybackTests
{
    // Volume 0 scales every sample to silence, so the test exercises synthesis, gating, and WinMM without sound.
    [Theory]
    [InlineData(0)]
    [InlineData(5)]
    [InlineData(9)]
    public void SilentPlaybackSucceedsOrReportsNoDeviceWithoutCrashing(int cue)
    {
        using SfxEngineHandle engine = SfxEngineHandle.Create();
        int status = engine.PlayInteraction(cue, 0f, 1000 + cue * 500L, 1);
        Assert.True(status is (int)NativeStatus.Ok or (int)NativeStatus.Failure, $"unexpected status {status}");
        Assert.Equal((int)NativeStatus.Ok, engine.StopInteraction());
    }

    [Theory]
    [InlineData(-1)]
    [InlineData(10)]
    public void OutOfRangeCuesAreRejected(int cue)
    {
        using SfxEngineHandle engine = SfxEngineHandle.Create();
        Assert.Equal((int)NativeStatus.InvalidArgument, engine.PlayInteraction(cue, 0.5f, 1000, 0));
    }

    [Fact]
    public void NonFiniteVolumeAndInvalidHandlesAreRejected()
    {
        using SfxEngineHandle engine = SfxEngineHandle.Create();
        Assert.Equal((int)NativeStatus.InvalidArgument, engine.PlayInteraction(0, float.NaN, 1000, 0));
        Assert.Equal((int)NativeStatus.InvalidArgument, SfxEngineHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, SfxEngineHandle.DestroyRaw(-1));
    }
}
