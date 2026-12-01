using System.IO;
using VNotch.Interop;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SmartCropRuntimeLifetimeTests
{
    [Fact]
    public void RuntimeSurvivesAnotherSessionsDisposalAndCanReloadAfterTheLastSession()
    {
        const int width = 160, height = 96, stride = width * 4;
        var pixels = new byte[height * stride];
        new Random(42).NextBytes(pixels);
        var detections = new ImagingNative.VnCoreDetection[SmartCropSessionSafeHandle.MinDetectionCapacity];
        int? previousCount = null;
        for (int cycle = 0; cycle < 3; cycle++)
        {
            SmartCropSessionSafeHandle? first = null;
            SmartCropSessionSafeHandle? second = null;
            try
            {
                first = CreateSession();
                second = CreateSession();
                first.Dispose();
                first = null;
                int count = second.Infer(pixels, width, height, stride, detections, out bool usedDml);
                Assert.False(usedDml);
                if (previousCount.HasValue) Assert.Equal(previousCount.Value, count);
                previousCount = count;
            }
            finally
            {
                first?.Dispose();
                second?.Dispose();
            }
        }
    }

    [Fact]
    public void FailedSessionConstructionDoesNotPoisonTheNextRuntimeLoad()
    {
        string directory = AppContext.BaseDirectory;
        string missingModel = Path.Combine(directory, "Models", "missing-memory-test.onnx");
        Assert.ThrowsAny<Exception>(() => SmartCropSessionSafeHandle.Create(missingModel, directory, preferDml: false));
        using var valid = CreateSession();
        Assert.False(valid.IsInvalid);
    }

    private static SmartCropSessionSafeHandle CreateSession()
    {
        string directory = AppContext.BaseDirectory;
        string model = Path.Combine(directory, "Models", "yolox_nano.onnx");
        Assert.True(File.Exists(model));
        (SmartCropSessionSafeHandle handle, bool usedDml) = SmartCropSessionSafeHandle.Create(model, directory, preferDml: false);
        Assert.False(handle.IsInvalid);
        Assert.False(usedDml);
        return handle;
    }
}
