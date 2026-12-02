using System.Runtime.InteropServices.WindowsRuntime;
using VNotch.Controllers;
using VNotch.Interop;
using Windows.Graphics.Imaging;
using Xunit;

namespace VNotch.Tests;

public sealed class WebcamFramePipelineTests
{
    [Fact]
    public async Task RepeatedStopAndRestartCyclesKeepSingleGenerationAndCompleteCleanly()
    {
        using var controller = new WebcamCaptureController();
        Assert.False(controller.IsLifecycleActive);
        int expectedGeneration = 0;

        for (int cycle = 0; cycle < 4; cycle++)
        {
            int nextTok = controller.NextFadeToken();
            Assert.Equal(++expectedGeneration, nextTok);

            string? startResult = await controller.StartAsync(null, () => false);
            Assert.Null(startResult);
            Assert.False(controller.IsStarting);

            if (cycle % 2 == 0)
            {
                Assert.True(controller.TryBeginGracefulStop(out int stopToken));
                Assert.Equal(++expectedGeneration, stopToken);
                await controller.WaitGracefulStopAsync(stopToken);
            }
            else
            {
                controller.DetachForSafeStop();
                expectedGeneration++;
            }

            Assert.False(controller.IsStopping);
            Assert.False(controller.IsActive);
            Assert.Equal(expectedGeneration, controller.FadeToken);
        }

        byte[] cpuBuf = Array.Empty<byte>();
        Assert.False(controller.TryAcquireCpuFrame(ref cpuBuf, out var idleFrame));
        Assert.Equal(M13Native.FrameKindNone, idleFrame.Kind);
    }

    [Fact]
    public void EnumerateColorDevicesReturnsValidList()
    {
        var devices = M13Native.EnumerateColorDevices();
        Assert.NotNull(devices);
        foreach (var device in devices)
        {
            Assert.False(string.IsNullOrEmpty(device.Id));
        }
    }

    [Fact]
    public async Task ConcurrentStatePollingStopAndDisposeNeverThrowsObjectDisposedException()
    {
        for (int iteration = 0; iteration < 25; iteration++)
        {
            var controller = new WebcamCaptureController();
            using var gate = new ManualResetEventSlim(false);
            var errors = new System.Collections.Concurrent.ConcurrentBag<Exception>();

            Task[] workers = Enumerable.Range(0, 4).Select(workerIndex => Task.Run(async () =>
            {
                gate.Wait();
                try
                {
                    for (int step = 0; step < 30; step++)
                    {
                        _ = controller.IsActive;
                        _ = controller.IsStarting;
                        _ = controller.IsStopping;
                        _ = controller.HasReader;
                        _ = controller.FadeToken;
                        _ = controller.IsLifecycleActive;
                        controller.PollEventsForLocalSession();
                        byte[] cpuBuf = Array.Empty<byte>();
                        _ = controller.TryAcquireCpuFrame(ref cpuBuf, out _);
                        _ = controller.TryBeginGracefulStop(out _);
                        controller.DetachForSafeStop();
                    }

                    await Task.Yield();
                }
                catch (Exception ex)
                {
                    errors.Add(ex);
                }
            })).ToArray();

            Task closer = Task.Run(() =>
            {
                gate.Wait();
                Thread.SpinWait(50);
                controller.Dispose();
            });

            Task<string?> opener = Task.Run(async () =>
            {
                gate.Wait();
                try
                {
                    return await controller.StartAsync("__nonexistent_webcam_stress_id__", () => true);
                }
                catch (ObjectDisposedException)
                {
                    return null;
                }
            });

            gate.Set();
            await Task.WhenAll(workers.Append(closer).Append(opener));
            Assert.Empty(errors);
        }
    }
}
