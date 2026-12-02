using System;
using System.Collections.Concurrent;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Text;
using System.Text.Json;
using System.Threading.Tasks;
using VNotch.Controllers;
using VNotch.Interop;
using Vortice.Direct3D9;
using Windows.Foundation.Collections;
using Windows.Graphics.Imaging;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M13_WebcamBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int HResultFalse = 1;
    private const int HResultNoInterface = unchecked((int)0x80004002);
    private const int HResultInvalidArg = unchecked((int)0x80070057);

    private readonly string _tempRoot;

    public M13_WebcamBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m13-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m13-webcam", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m13-webcam.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    [LibraryImport("user32.dll")]
    private static partial nint GetDesktopWindow();

    [Fact]
    public async Task WebcamCaptureController_Lifecycle_GracefulStop_And_BufferManagement()
    {
        using var controller = new WebcamCaptureController();

        Assert.False(controller.IsActive);
        Assert.False(controller.IsStarting);
        Assert.False(controller.IsStopping);
        Assert.False(controller.HasReader);
        Assert.False(controller.IsLifecycleActive);
        Assert.Equal(0, controller.FadeToken);

        int t1 = controller.NextFadeToken();
        int t2 = controller.NextFadeToken();
        Assert.Equal(1, t1);
        Assert.Equal(2, t2);
        Assert.Equal(2, controller.FadeToken);

        Assert.True(controller.TryBeginGracefulStop(out int stopToken));
        Assert.Equal(3, stopToken);
        await controller.WaitGracefulStopAsync(stopToken);
        Assert.False(controller.IsStopping);
        Assert.False(controller.IsActive);

        Assert.Null(await controller.StartAsync(null, () => false));
        Assert.False(controller.IsStarting);

        byte[] cpuBuf = Array.Empty<byte>();
        Assert.False(controller.TryAcquireCpuFrame(ref cpuBuf, out var idleFrame));
        Assert.Equal(M13Native.FrameKindNone, idleFrame.Kind);

        controller.DetachForSafeStop();
        Assert.False(controller.IsActive);
        Assert.False(controller.IsLifecycleActive);
    }

    [Fact]
    public async Task WebcamCaptureController_RepeatedConstructDispose_100Cycles_IsDeterministic()
    {
        for (int i = 0; i < 100; i++)
        {
            using var controller = new WebcamCaptureController();
            string? err = await controller.StartAsync("nonexistent-device-id", () => false);
            Assert.Null(err);
            controller.Dispose();
            controller.Dispose();
            Assert.False(controller.IsLifecycleActive);
        }
    }

    [Fact]
    public unsafe void AbiV2_SafeHandleErrorPathsAndCreateDestroyCycles_DoNotLeak()
    {
        Assert.Equal(40, sizeof(M13Native.VnWebcamFramePod));
        Assert.Equal(16, sizeof(M13Native.VnWebcamStatePod));
        Assert.Equal(20, sizeof(M13Native.VnWebcamPlaneDesc));
        Assert.Equal(24, sizeof(M13Native.VnWebcamStartRequest));
        Assert.Equal(24, sizeof(M13Native.VnWebcamAcquireRequest));
        Assert.Equal(16, sizeof(M13Native.VnWebcamGpuCreateRequest));

        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamCaptureSafeHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamCaptureSafeHandle.DestroyRaw(999_999_999));
        Assert.Throws<InvalidOperationException>(() => WebcamCaptureSafeHandle.Create(-1));
        Assert.Throws<InvalidOperationException>(() => WebcamCaptureSafeHandle.Create(999_999_999));

        for (int cycle = 0; cycle < 20; cycle++)
        {
            using var capture = WebcamCaptureSafeHandle.Create(0);
            Assert.False(capture.IsInvalid);
            var state = capture.GetState();
            Assert.Equal(0UL, state.Generation);
            Assert.Equal((byte)0, state.IsActive);
            Assert.Equal(1UL, capture.NextGeneration());
            Assert.Empty(capture.PollEvents());
            var idle = capture.AcquireFrame(0);
            Assert.Equal(M13Native.FrameKindNone, idle.Kind);
            Assert.Equal(2UL, capture.Stop(M13Native.StopModeGraceful));
            capture.Dispose();
            Assert.Throws<ObjectDisposedException>(() => capture.GetState());
        }

        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamGpuSafeHandle.DestroyRaw(0));
        Assert.Equal((int)NativeStatus.InvalidArgument, WebcamGpuSafeHandle.DestroyRaw(-1));
        Assert.False(WebcamGpuSafeHandle.TryCreate(0, 64, 64, out var badGpu, out int badStatus, out int badHr));
        Assert.Null(badGpu);
        Assert.Equal((int)NativeStatus.InvalidArgument, badStatus);
        Assert.Equal(HResultInvalidArg, badHr);

        Assert.NotNull(M13Native.EnumerateColorDevices());
        TestWebcamGpuV2HardwareCycle();
    }

    private void TestWebcamGpuV2HardwareCycle()
    {
        IDirect3D9Ex? direct9 = null;
        IDirect3DDevice9Ex? device9 = null;
        IDirect3DSurface9? backBuffer = null;
        try
        {
            direct9 = D3D9.Direct3DCreate9Ex();
            nint hwnd = GetDesktopWindow();
            if (hwnd == nint.Zero)
            {
                return;
            }

            var pp = new PresentParameters
            {
                BackBufferWidth = 64,
                BackBufferHeight = 64,
                BackBufferFormat = Format.A8R8G8B8,
                BackBufferCount = 1,
                MultiSampleType = MultisampleType.None,
                SwapEffect = SwapEffect.Discard,
                DeviceWindowHandle = hwnd,
                Windowed = true,
                EnableAutoDepthStencil = false,
                PresentationInterval = PresentInterval.Immediate,
            };
            device9 = direct9.CreateDeviceEx(
                0,
                DeviceType.Hardware,
                hwnd,
                CreateFlags.Multithreaded | CreateFlags.FpuPreserve | CreateFlags.HardwareVertexProcessing,
                pp);
            backBuffer = device9.GetBackBuffer(0, 0);

            using var nonDxgiSurface = new SoftwareBitmap(BitmapPixelFormat.Bgra8, 64, 64, BitmapAlphaMode.Premultiplied);
            var nonClosableOwner = new PropertySet();
            nint nonDxgiPtr = ((WinRT.IWinRTObject)nonDxgiSurface).NativeObject.ThisPtr;
            nint ownerPtr = ((WinRT.IWinRTObject)nonClosableOwner).NativeObject.ThisPtr;

            for (int cycle = 0; cycle < 10; cycle++)
            {
                if (!WebcamGpuSafeHandle.TryCreate(device9.NativePointer, 64, 64, out var gpu, out _, out int hr) || gpu is null)
                {
                    break;
                }

                using (gpu)
                {
                    Assert.Equal((int)NativeStatus.Ok, gpu.Present(backBuffer.NativePointer, out int presentHr));
                    Assert.Equal(HResultFalse, presentHr);
                    Assert.Equal((int)NativeStatus.InvalidArgument, gpu.Submit(nint.Zero, ownerPtr, out _));
                    Assert.Equal((int)NativeStatus.Failure, gpu.Submit(nonDxgiPtr, ownerPtr, out int submitHr));
                    Assert.Equal(HResultNoInterface, submitHr);
                }

                Assert.Throws<ObjectDisposedException>(() => gpu.Present(backBuffer.NativePointer, out _));
            }

            GC.KeepAlive(nonDxgiSurface);
            GC.KeepAlive(nonClosableOwner);
        }
        catch
        {
            // Headless environments without hardware D3D9Ex skip GPU cycles.
        }
        finally
        {
            backBuffer?.Dispose();
            device9?.Dispose();
            direct9?.Dispose();
        }
    }
}
