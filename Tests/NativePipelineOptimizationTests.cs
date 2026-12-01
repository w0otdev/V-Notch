using System.Diagnostics;
using System.IO;
using Microsoft.Win32;
using VNotch.Interop;
using VNotch.Services;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class NativePipelineOptimizationTests(ITestOutputHelper output)
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void NativeYoloxRunsWithCpuOrPreferredDirectMlWithoutManagedTensorAllocations(bool preferDml)
    {
        string directory = AppContext.BaseDirectory, model = Path.Combine(directory, "Models", "yolox_nano.onnx");
        TraceYolox(preferDml, $"create started; runtime={Environment.Version}; os={Environment.OSVersion}; cores={Environment.ProcessorCount}; modelExists={File.Exists(model)}");
        (SmartCropSessionSafeHandle session, bool backend) = SmartCropSessionSafeHandle.Create(model, directory, preferDml);
        TraceYolox(preferDml, $"create completed; backend={backend}");
        using (session)
        {
            if (!preferDml) Assert.False(backend);
            byte[] pixels = new byte[64 * 64 * 4];
            var detections = new ImagingNative.VnCoreDetection[SmartCropSessionSafeHandle.MinDetectionCapacity];
            TraceYolox(preferDml, "warmup started");
            _ = session.Infer(pixels, 64, 64, 256, detections, out _);
            TraceYolox(preferDml, "measured inference started");
            var stopwatch = Stopwatch.StartNew();
            long allocated = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 5; ++i)
                _ = session.Infer(pixels, 64, 64, 256, detections, out backend);
            long delta = GC.GetAllocatedBytesForCurrentThread() - allocated;
            stopwatch.Stop();
            TraceYolox(preferDml, $"measured inference completed; backend={backend}; allocated={delta}");
            Assert.Equal(0, delta);
            output.WriteLine($"YOLOX backend={(backend ? "DirectML" : "CPU")}, mean={stopwatch.Elapsed.TotalMilliseconds / 5:F2} ms, managed tensor allocations={delta} bytes");
        }
    }

    private void TraceYolox(bool preferDml, string stage)
    {
        string message = $"{DateTime.UtcNow:O} preferDml={preferDml}: {stage}";
        output.WriteLine(message);
        // xUnit's buffered output can disappear with testhost. Flush each native
        // phase to a separate artifact, outside the allocation measurement.
        string? directory = Environment.GetEnvironmentVariable("VNOTCH_TEST_DIAGNOSTICS_DIRECTORY");
        if (string.IsNullOrWhiteSpace(directory)) return;
        try
        {
            Directory.CreateDirectory(directory);
            File.AppendAllText(Path.Combine(directory, $"native-yolox-{Environment.ProcessId}-{preferDml}.log"), message + Environment.NewLine);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            output.WriteLine($"Could not persist YOLOX diagnostic: {ex.Message}");
        }
    }

    [Theory]
    [InlineData(140, 140, 20)]
    [InlineData(220, 30, 80)]
    [InlineData(20, 20, 250)]
    [InlineData(20, 200, 80)]
    public void PaletteSelectsReadableTextOnTheChosenBackground(byte red, byte green, byte blue)
    {
        byte[] pixels = new byte[16 * 16 * 4];
        for (int i = 0; i < pixels.Length; i += 4)
        { pixels[i] = blue; pixels[i + 1] = green; pixels[i + 2] = red; pixels[i + 3] = 255; }
        ImagingNative.VnPaletteResult palette = ImagingNative.ExtractPalette(pixels, 16, 16, 64);
        static double Linear(byte channel)
        { double v = channel / 255d; return v <= .04045 ? v / 12.92 : Math.Pow((v + .055) / 1.055, 2.4); }
        double background = .2126 * Linear(palette.PrimaryR) + .7152 * Linear(palette.PrimaryG) + .0722 * Linear(palette.PrimaryB);
        double text = .2126 * Linear(palette.TextR) + .7152 * Linear(palette.TextG) + .0722 * Linear(palette.TextB);
        Assert.True((Math.Max(text, background) + .05) / (Math.Min(text, background) + .05) >= 4.5);
    }

    [Theory]
    [InlineData(5)]
    [InlineData(7)]
    [InlineData(13)]
    [InlineData(36)]
    public void PaletteTailsIgnoreRowPaddingAndLowAlphaColors(int width)
    {
        const int height = 11;
        int stride = width * 4 + 12;
        byte[] pixels = new byte[(height - 1) * stride + width * 4];
        new Random(42).NextBytes(pixels);
        byte[] referencePixels = new byte[8 * 8 * 4];
        for (int i = 0; i < referencePixels.Length; i += 4)
        { referencePixels[i] = 20; referencePixels[i + 1] = 80; referencePixels[i + 2] = 220; referencePixels[i + 3] = 255; }
        for (int y = 0; y < height; ++y)
            for (int x = 0; x < width; ++x)
            {
                int i = y * stride + x * 4;
                if (x % 3 == 0) { pixels[i] = 255; pixels[i + 1] = 0; pixels[i + 2] = 0; pixels[i + 3] = 79; }
                else { pixels[i] = 20; pixels[i + 1] = 80; pixels[i + 2] = 220; pixels[i + 3] = 255; }
            }
        ImagingNative.VnPaletteResult expected = ImagingNative.ExtractPalette(referencePixels, 8, 8, 32);
        ImagingNative.VnPaletteResult actual = ImagingNative.ExtractPalette(pixels, width, height, stride);
        Assert.Equal(expected, actual);
    }

    [Fact]
    public async Task RegistryWriteWakesTheWorkerAndTheNotificationRearms()
    {
        string path = @"Software\VNotch.Tests\NativeWatch-" + Guid.NewGuid().ToString("N");
        using var key = Registry.CurrentUser.CreateSubKey(path);
        try
        {
            using var signal = new SemaphoreSlim(0);
            using var monitor = new RegistryChangeMonitor(Registry.CurrentUser, path, onChanged: () => signal.Release());
            Assert.True(monitor.ConsumeChange());
            for (int i = 1; i <= 2; ++i)
            {
                using var child = key.CreateSubKey("microphone");
                child.SetValue("LastUsedTimeStop", i);
                using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(5));
                // Kernel and managed waits may coalesce or deliver an already-consumed signal.
                do { await signal.WaitAsync(deadline.Token); } while (!monitor.ConsumeChange());
            }
        }
        finally { Registry.CurrentUser.DeleteSubKeyTree(path, throwOnMissingSubKey: false); }
    }
}
