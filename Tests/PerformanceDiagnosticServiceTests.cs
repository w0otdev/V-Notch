using System;
using System.Globalization;
using System.Linq;
using System.Runtime.InteropServices;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public class PerformanceDiagnosticServiceTests
{
    [Fact]
    public void MemoryAlertsKeepDecimalMeasurementsAndDoNotInventACause()
    {
        Assert.Equal(168, Marshal.SizeOf<PerfMonitorSafeHandle.VnPerfSampleInputsPod>());
        var culture = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
            using var service = new PerformanceDiagnosticService(subscribeToRuntimeLog: false);

            var baseline = new PerfMonitorSafeHandle.VnPerfSampleInputsPod
            {
                Fps = 60.0,
                Hz = 60,
                FrameTimeMs = 16.6,
                ProcessPrivateBytes = 140_000_000,
                ProcessWorkingSetBytes = 180_000_000,
                ManagedHeapBytes = (long)(63.4 * 1048576),
                GcGen2 = int.MaxValue,
                MonoMs = 10_000
            };
            service.SampleSnapshotWithInputs(in baseline);

            var gc = service.GetRecentLogs()
                .Single(x => x.Category == "BOTTLENECK-GC");
            Assert.Contains("63.4 MB", gc.Message);
            Assert.DoesNotContain("Cause:", gc.Message);

            var surge = new PerfMonitorSafeHandle.VnPerfSampleInputsPod
            {
                Fps = 60.0,
                Hz = 60,
                FrameTimeMs = 16.6,
                ProcessPrivateBytes = 250_000_000,
                ProcessWorkingSetBytes = 300_000_000,
                ManagedHeapBytes = (long)(63.4 * 1048576),
                GcGen2 = 0,
                MonoMs = 12_000
            };
            PerformanceDebugSnapshot surgeSnap = service.SampleSnapshotWithInputs(in surge);

            var ramLog = service.GetRecentLogs().Single(x => x.Category == "BOTTLENECK-RAM");
            Assert.Equal(PerformanceHealthLevel.Warning, surgeSnap.HealthLevel);
            Assert.Contains("within 2.0s", ramLog.Message);
            Assert.Contains("MB/s", ramLog.Message);
            Assert.DoesNotContain("Cause:", ramLog.Message);
            Assert.Contains("52.5", surgeSnap.HealthStatusSummary);
            Assert.DoesNotContain("Cause:", surgeSnap.HealthStatusSummary);
        }
        finally { CultureInfo.CurrentCulture = culture; }
    }

    [Fact]
    public void SampleSnapshot_ReturnsValidProcessAndGlobalMetrics()
    {
        var service = PerformanceDiagnosticService.Instance;
        var snapshot = service.SampleSnapshot(
            fps: 60.0,
            hz: 60,
            frameTimeMs: 16.6,
            netDown: 1024,
            netUp: 512);

        Assert.NotNull(snapshot);
        Assert.Equal(60.0, snapshot.Fps);
        Assert.Equal(60, snapshot.RefreshRateHz);
        Assert.Equal(16.6, snapshot.FrameTimeMs);
        Assert.True(snapshot.ProcessWorkingSetBytes > 0, "Process Working Set should be > 0");
        Assert.True(snapshot.ProcessPrivateBytes > 0, "Process Private Bytes should be > 0");
        Assert.True(snapshot.ManagedHeapBytes > 0, "Managed Heap should be > 0");
        Assert.True(snapshot.GlobalRamTotalBytes > 0, "Global RAM Total should be > 0");
    }

    [Fact]
    public void AddLog_MaintainsRingBufferAndRetrieval()
    {
        var service = PerformanceDiagnosticService.Instance;
        service.ClearLogs();

        service.AddLog(PerformanceHealthLevel.Warning, "TEST", "Testing custom diagnostic warning message");
        var logs = service.GetRecentLogs();

        Assert.NotEmpty(logs);
        var last = logs[^1];
        Assert.Equal("TEST", last.Category);
        Assert.Equal("Testing custom diagnostic warning message", last.Message);
        Assert.Equal(PerformanceHealthLevel.Warning, last.Severity);
    }

    [Fact]
    public void AnomalyDetection_FlagsHeavyFpsDrop()
    {
        var service = PerformanceDiagnosticService.Instance;
        var snapshot = service.SampleSnapshot(
            fps: 15.0,
            hz: 144,
            frameTimeMs: 66.6,
            netDown: 0,
            netUp: 0);

        Assert.NotNull(snapshot);
        Assert.True(snapshot.HealthLevel == PerformanceHealthLevel.Warning || snapshot.HealthLevel == PerformanceHealthLevel.Critical);
        Assert.Contains("FPS", snapshot.HealthStatusSummary);
    }
}
