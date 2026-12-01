using VNotch.Interop;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

public sealed class NativeLoopbackCaptureTests(ITestOutputHelper output)
{
    [Fact]
    public async Task DefaultEndpointStartsReportsItsFormatAndStopsCleanly()
    {
        using ShellEventsSafeHandle events = ShellEventsSafeHandle.Create(0);
        if (!LoopbackHandle.TryCreate(
            (long)events.DangerousGetHandle(),
            string.Empty,
            out LoopbackHandle? capture,
            out M07Native.VnLoopbackFormatPod format,
            out int hresult) || capture is null)
        {
            output.WriteLine($"no endpoint (0x{hresult:X8})");
            return; // No render endpoint, for example a headless CI agent.
        }

        using (capture)
        {
            output.WriteLine($"{format.SampleRate} Hz, {format.Channels} ch, {format.BitsPerSample} bit, float={format.IsFloat}");
            Assert.InRange(format.SampleRate, 8000, 384000);
            Assert.InRange(format.Channels, 1, 16);
            Assert.True(format.BitsPerSample is 8 or 16 or 24 or 32 or 64);

            await Task.Delay(150);
            var levels = new float[5];
            Assert.True(capture.TryPollLevels(levels, 800, out _, out double beat, out bool isActive));
            Assert.True(isActive);
            Assert.InRange(beat, 0.0, 1.0);
            Assert.All(levels, v => Assert.InRange(v, 0f, 1f));
        }

        Assert.False(capture.TryPollSpectrum(out _));
    }

    [Fact]
    public void RepeatedCreateAndDisposeCyclesReleaseCleanly()
    {
        for (int i = 0; i < 10; i++)
        {
            if (!LoopbackHandle.TryCreate(0, string.Empty, out LoopbackHandle? capture, out _, out int hresult) || capture is null)
            {
                output.WriteLine($"no endpoint on cycle {i} (0x{hresult:X8})");
                return;
            }

            capture.Dispose();
            capture.Dispose(); // Idempotent double-dispose.
        }
    }

    [Fact]
    public void BoundaryRejectsInvalidHandlesAndOversizedDeviceIds()
    {
        Assert.Equal((int)NativeStatus.InvalidArgument, LoopbackHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, LoopbackHandle.DestroyRaw(-1));

        string oversized = new('a', 1025);
        Assert.False(LoopbackHandle.TryCreate(0, oversized, out LoopbackHandle? capture, out _, out _));
        Assert.Null(capture);
    }
}
