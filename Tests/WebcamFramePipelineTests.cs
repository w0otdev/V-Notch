using System.Runtime.InteropServices.WindowsRuntime;
using VNotch.Controllers;
using VNotch.Interop;
using Windows.Graphics.Imaging;
using Xunit;

namespace VNotch.Tests;

public sealed class WebcamFramePipelineTests
{
    [Fact]
    public unsafe void ValidateAndCopyPlaneConvertsIntoPitchedRowsAndPreservesPadding()
    {
        byte[] pixels = Enumerable.Range(0, 24).Select(i => (byte)i).ToArray();
        const int width = 8;
        const int height = 3;
        const int pitch = 40;
        byte[] output = Enumerable.Repeat((byte)0xCD, pitch * height).ToArray();

        fixed (byte* pSrc = pixels)
        fixed (byte* pDst = output)
        {
            var req = new M13Native.VnWebcamPlaneCopyRequest
            {
                Src = pSrc,
                Desc = new M13Native.VnWebcamPlaneDesc
                {
                    Width = width,
                    Height = height,
                    StartIndex = 0,
                    Stride = width,
                    BufferCapacity = (uint)pixels.Length,
                },
                SrcCap = (uint)pixels.Length,
                Format = M13Native.PixelFormatGray8,
                AlphaMode = 2,
                Dst = pDst,
                DstPitch = pitch,
                Reserved = 0,
            };
            Assert.Equal((int)NativeStatus.Ok, M13Native.ValidateAndCopyPlane(in req));
        }

        for (int row = 0; row < height; row++)
        {
            for (int x = 0; x < width; x++)
            {
                byte value = pixels[row * width + x];
                Assert.Equal(new byte[] { value, value, value, 255 }, output.AsSpan(row * pitch + x * 4, 4).ToArray());
            }

            Assert.All(output.Skip(row * pitch + 32).Take(8), b => Assert.Equal(0xCD, b));
        }
    }

    [Fact]
    public unsafe void ValidateAndCopyPlaneSupportsNegativeBottomUpStride()
    {
        byte[] src = { 10, 20, 30, 40 };
        byte[] dst = Enumerable.Repeat((byte)0xA5, 24).ToArray();
        fixed (byte* pSrc = src)
        fixed (byte* pDst = dst)
        {
            var req = new M13Native.VnWebcamPlaneCopyRequest
            {
                Src = pSrc,
                Desc = new M13Native.VnWebcamPlaneDesc
                {
                    Width = 2,
                    Height = 2,
                    StartIndex = 2,
                    Stride = -2,
                    BufferCapacity = (uint)src.Length,
                },
                SrcCap = (uint)src.Length,
                Format = M13Native.PixelFormatGray8,
                AlphaMode = 2,
                Dst = pDst,
                DstPitch = 12,
                Reserved = 0,
            };
            Assert.Equal((int)NativeStatus.Ok, M13Native.ValidateAndCopyPlane(in req));
        }

        Assert.Equal(new byte[] { 30, 30, 30, 255, 40, 40, 40, 255 }, dst.AsSpan(0, 8).ToArray());
        Assert.All(dst.AsSpan(8, 4).ToArray(), b => Assert.Equal(0xA5, b));
        Assert.Equal(new byte[] { 10, 10, 10, 255, 20, 20, 20, 255 }, dst.AsSpan(12, 8).ToArray());
    }

    [Theory]
    [InlineData(BitmapPixelFormat.Nv12, 8, 4, M13Native.PixelFormatNv12)]
    [InlineData(BitmapPixelFormat.Nv12, 10, 6, M13Native.PixelFormatNv12)]
    [InlineData(BitmapPixelFormat.Yuy2, 8, 4, M13Native.PixelFormatYuy2)]
    [InlineData(BitmapPixelFormat.Yuy2, 10, 6, M13Native.PixelFormatYuy2)]
    [InlineData(BitmapPixelFormat.Gray8, 8, 4, M13Native.PixelFormatGray8)]
    [InlineData(BitmapPixelFormat.Bgra8, 8, 4, M13Native.PixelFormatBgra8)]
    [InlineData(BitmapPixelFormat.Rgba8, 8, 4, M13Native.PixelFormatRgba8)]
    public unsafe void PlaneCopyMatchesPlatformConversionAndLeavesHeadroomUntouched(
        BitmapPixelFormat format,
        int width,
        int height,
        uint nativeFormat)
    {
        int size = width * height * 4;
        byte[] input = format switch
        {
            BitmapPixelFormat.Nv12 => Enumerable.Range(0, width * height).Select(i => (byte)(16 + i * 7))
                .Concat(Enumerable.Range(0, width * height / 4).SelectMany(_ => new byte[] { 90, 240 })).ToArray(),
            BitmapPixelFormat.Yuy2 => Enumerable.Range(0, width * height / 2)
                .SelectMany(i => new byte[] { (byte)(16 + i * 14), 90, (byte)(23 + i * 14), 240 }).ToArray(),
            BitmapPixelFormat.Gray8 => Enumerable.Range(0, width * height).Select(i => (byte)(i * 8)).ToArray(),
            _ => Enumerable.Range(0, width * height).SelectMany(_ => new byte[] { 50, 100, 200, 128 }).ToArray(),
        };
        BitmapAlphaMode alpha = format is BitmapPixelFormat.Bgra8 or BitmapPixelFormat.Rgba8
            ? BitmapAlphaMode.Straight
            : BitmapAlphaMode.Ignore;
        using var bitmap = SoftwareBitmap.CreateCopyFromBuffer(input.AsBuffer(), format, width, height, alpha);
        using var converted = SoftwareBitmap.Convert(bitmap, BitmapPixelFormat.Bgra8, BitmapAlphaMode.Premultiplied);
        byte[] expected = new byte[size];
        converted.CopyToBuffer(expected.AsBuffer());

        int srcStride = format switch
        {
            BitmapPixelFormat.Nv12 => width,
            BitmapPixelFormat.Gray8 => width,
            BitmapPixelFormat.Yuy2 => width * 2,
            _ => width * 4,
        };
        byte[] output = Enumerable.Repeat((byte)0xCD, size + 64).ToArray();
        fixed (byte* pSrc = input)
        fixed (byte* pDst = output)
        {
            var req = new M13Native.VnWebcamPlaneCopyRequest
            {
                Src = pSrc,
                Desc = new M13Native.VnWebcamPlaneDesc
                {
                    Width = width,
                    Height = height,
                    StartIndex = 0,
                    Stride = srcStride,
                    BufferCapacity = (uint)input.Length,
                },
                SrcCap = (uint)input.Length,
                Format = nativeFormat,
                AlphaMode = (int)alpha,
                Dst = pDst,
                DstPitch = width * 4,
                Reserved = 0,
            };
            Assert.Equal((int)NativeStatus.Ok, M13Native.ValidateAndCopyPlane(in req));
        }

        for (int i = 0; i < size; i++)
        {
            Assert.InRange(Math.Abs(output[i] - expected[i]), 0, 2);
        }

        Assert.All(output.Skip(size), value => Assert.Equal(0xCD, value));
    }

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
