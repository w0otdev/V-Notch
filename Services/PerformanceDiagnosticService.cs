using System.Diagnostics;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public sealed class PerformanceDiagnosticService : IDisposable
{
    private static readonly Lazy<PerformanceDiagnosticService> SharedInstance =
        new(() => new PerformanceDiagnosticService());

    private readonly PerfMonitorSafeHandle _perfMonitor;
    private readonly Lock _diagLock = new();
    private readonly Lock _lifecycleGate = new();
    private double _lastDispatcherLatencyMs;
    private long _lastDispatcherPingTicks;
    private int _dispatcherPingPending;
    private PerformanceHealthLevel _currentHealthLevel = PerformanceHealthLevel.Nominal;
    private string _currentHealthSummary = "Performance Nominal";
    private string _currentHealthSummaryKey = "debug.performanceNominal";
    private object[] _currentHealthSummaryArguments = [];
    private volatile bool _disposed;

    private PerformanceDiagnosticService()
        : this(subscribeToRuntimeLog: true)
    {
    }

    internal PerformanceDiagnosticService(bool subscribeToRuntimeLog)
    {
        _perfMonitor = PerfMonitorSafeHandle.Create();
        _perfMonitor.SetGpuSampling(false);
        if (subscribeToRuntimeLog)
        {
            RuntimeLog.EntryWritten += CaptureRuntimeLogEntry;
        }
    }

    public static PerformanceDiagnosticService Instance => SharedInstance.Value;

    public string CurrentHealthSummary
    {
        get
        {
            lock (_diagLock)
            {
                return _currentHealthSummary;
            }
        }
    }

    public IDisposable BeginVerboseServiceLogCapture()
    {
        lock (_lifecycleGate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _perfMonitor.SetVerboseCapture(true);
            return new VerboseServiceLogCapture(this);
        }
    }

    public void PingDispatcher(Dispatcher dispatcher)
    {
        if (dispatcher == null || Interlocked.CompareExchange(ref _dispatcherPingPending, 1, 0) != 0)
        {
            return;
        }

        Interlocked.Exchange(ref _lastDispatcherPingTicks, Stopwatch.GetTimestamp());
        try
        {
            dispatcher.BeginInvoke(DispatcherPriority.Normal, new Action(() =>
            {
                try
                {
                    long now = Stopwatch.GetTimestamp();
                    long startTicks = Interlocked.Read(ref _lastDispatcherPingTicks);
                    double latencyMs = Math.Max(0.0, (double)(now - startTicks) / Stopwatch.Frequency * 1000.0);
                    Volatile.Write(ref _lastDispatcherLatencyMs, latencyMs);
                }
                finally
                {
                    Interlocked.Exchange(ref _dispatcherPingPending, 0);
                }
            }));
        }
        catch (Exception)
        {
            Interlocked.Exchange(ref _dispatcherPingPending, 0);
        }
    }

    public PerformanceDebugSnapshot SampleSnapshot(
        double fps = 0,
        int hz = 0,
        double frameTimeMs = 0,
        double netDown = 0,
        double netUp = 0)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        var (gpuName, vram) = GpuMonitorService.Instance.GetGpuInfo();
        var (procGpu, globalGpu) = GpuMonitorService.Instance.GetGpuUsage();
        double dispatcherLatencyMs = Volatile.Read(ref _lastDispatcherLatencyMs);

        var input = new PerfMonitorSafeHandle.VnPerfSampleInputPod
        {
            Fps = fps,
            FrameTimeMs = frameTimeMs,
            DispatcherLatencyMs = dispatcherLatencyMs,
            NetDownBytesPerSec = netDown,
            NetUpBytesPerSec = netUp,
            ManagedHeapBytes = GC.GetTotalMemory(false),
            TotalAllocatedBytes = GC.GetTotalAllocatedBytes(),
            Hz = hz,
            GcGen0 = GC.CollectionCount(0),
            GcGen1 = GC.CollectionCount(1),
            GcGen2 = GC.CollectionCount(2)
        };

        PerfMonitorSafeHandle.VnPerfSnapshotPod nativeSnap = _perfMonitor.SampleSnapshot(input);
        lock (_diagLock)
        {
            UpdateHealthSummary(nativeSnap);
            return BuildSnapshot(nativeSnap, gpuName, vram, procGpu, globalGpu);
        }
    }

    internal PerformanceDebugSnapshot SampleSnapshotWithInputs(in PerfMonitorSafeHandle.VnPerfSampleInputsPod inputs)
    {
        PerfMonitorSafeHandle.VnPerfSnapshotPod nativeSnap = _perfMonitor.SampleSnapshotWithInputs(inputs);
        lock (_diagLock)
        {
            UpdateHealthSummary(nativeSnap);
            return BuildSnapshot(nativeSnap, "Test GPU", 0, 0, 0);
        }
    }

    private PerformanceDebugSnapshot BuildSnapshot(
        in PerfMonitorSafeHandle.VnPerfSnapshotPod nativeSnap,
        string gpuName,
        ulong vram,
        double procGpu,
        double globalGpu)
    {
        return new PerformanceDebugSnapshot
        {
            Fps = nativeSnap.Fps,
            RefreshRateHz = nativeSnap.RefreshRateHz,
            FrameTimeMs = nativeSnap.FrameTimeMs,
            DispatcherLatencyMs = nativeSnap.DispatcherLatencyMs,
            GpuName = gpuName,
            DedicatedVramBytes = vram,
            ProcessCpuPercent = nativeSnap.ProcessCpuPercent,
            ProcessThreadCount = nativeSnap.ProcessThreadCount,
            ProcessHandleCount = nativeSnap.ProcessHandleCount,
            ProcessWorkingSetBytes = nativeSnap.ProcessWorkingSetBytes,
            ProcessPrivateBytes = nativeSnap.ProcessPrivateBytes,
            ManagedHeapBytes = nativeSnap.ManagedHeapBytes,
            AllocBytesPerSec = nativeSnap.AllocBytesPerSec,
            GcGen0Count = nativeSnap.GcGen0Count,
            GcGen1Count = nativeSnap.GcGen1Count,
            GcGen2Count = nativeSnap.GcGen2Count,
            ProcessGpuPercent = procGpu,
            GlobalCpuPercent = nativeSnap.GlobalCpuPercent,
            GlobalRamUsedBytes = nativeSnap.GlobalRamUsedBytes,
            GlobalRamTotalBytes = nativeSnap.GlobalRamTotalBytes,
            GlobalRamAvailBytes = nativeSnap.GlobalRamAvailBytes,
            GlobalRamPercent = nativeSnap.GlobalRamPercent,
            GlobalGpuPercent = globalGpu,
            NetDownBytesPerSec = nativeSnap.NetDownBytesPerSec,
            NetUpBytesPerSec = nativeSnap.NetUpBytesPerSec,
            HealthLevel = _currentHealthLevel,
            HealthStatusSummary = _currentHealthSummary,
            HealthStatusKey = _currentHealthSummaryKey,
            HealthStatusArguments = _currentHealthSummaryArguments
        };
    }

    public void AddLog(PerformanceHealthLevel severity, string category, string message)
    {
        lock (_lifecycleGate)
        {
            if (_disposed)
            {
                return;
            }

            _perfMonitor.PushDirectLog(PerfMonitorSafeHandle.LogKindDiagnostic, severity, category, message);
        }
    }

    public void AddServiceLog(PerformanceHealthLevel severity, string category, string message)
    {
        lock (_lifecycleGate)
        {
            if (_disposed)
            {
                return;
            }

            _perfMonitor.PushDirectLog(PerfMonitorSafeHandle.LogKindService, severity, category, message);
        }
    }

    public IReadOnlyList<DiagnosticLogEntry> GetRecentLogs() =>
        _perfMonitor.GetLogs(PerfMonitorSafeHandle.LogKindDiagnostic);

    public IReadOnlyList<DiagnosticLogEntry> GetRecentServiceLogs() =>
        _perfMonitor.GetLogs(PerfMonitorSafeHandle.LogKindService);

    public void ClearLogs() =>
        _perfMonitor.ClearLogs(PerfMonitorSafeHandle.LogKindDiagnostic);

    public void ClearServiceLogs() =>
        _perfMonitor.ClearLogs(PerfMonitorSafeHandle.LogKindService);

    public void Dispose()
    {
        lock (_lifecycleGate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            RuntimeLog.EntryWritten -= CaptureRuntimeLogEntry;
            _perfMonitor.Dispose();
        }
    }

    internal void CaptureRuntimeLogEntry(LogLevel level, string category, string message)
    {
        lock (_lifecycleGate)
        {
            if (_disposed)
            {
                return;
            }

            PerformanceHealthLevel severity = level switch
            {
                LogLevel.Error => PerformanceHealthLevel.Critical,
                LogLevel.Warn => PerformanceHealthLevel.Warning,
                _ => PerformanceHealthLevel.Nominal
            };
            _perfMonitor.PushRuntimeLog(severity, category, message);
        }
    }

    private void UpdateHealthSummary(in PerfMonitorSafeHandle.VnPerfSnapshotPod snap)
    {
        var level = snap.HealthLevel is >= 0 and <= 2
            ? (PerformanceHealthLevel)snap.HealthLevel
            : PerformanceHealthLevel.Nominal;
        _currentHealthLevel = level;
        if (level == PerformanceHealthLevel.Nominal)
        {
            SetHealthSummary("debug.performanceNominal");
            return;
        }

        IReadOnlyList<DiagnosticLogEntry> logs = _perfMonitor.GetLogs(PerfMonitorSafeHandle.LogKindDiagnostic);
        for (int i = logs.Count - 1; i >= 0; i--)
        {
            if (TryResolveAlertSummary(logs[i].Category, snap, out string key, out object[] args))
            {
                SetHealthSummary(key, args);
                return;
            }
        }

        SetHealthSummary("debug.health.fps", snap.Fps, snap.FrameTimeMs);
    }

    private static bool TryResolveAlertSummary(
        string category,
        in PerfMonitorSafeHandle.VnPerfSnapshotPod snap,
        out string key,
        out object[] args)
    {
        switch (category)
        {
            case "BOTTLENECK-FPS":
                key = "debug.health.fps";
                args = [snap.Fps, snap.FrameTimeMs];
                return true;
            case "BOTTLENECK-UI":
                key = "debug.health.ui";
                args = [snap.DispatcherLatencyMs];
                return true;
            case "BOTTLENECK-GC":
                key = "debug.health.gc";
                args = [snap.ManagedHeapBytes / 1024.0 / 1024.0];
                return true;
            case "BOTTLENECK-RAM":
                key = "debug.health.memory";
                args = [snap.MemorySurgeMbPerSec, snap.ProcessPrivateBytes / 1024.0 / 1024.0, snap.ProcessWorkingSetBytes / 1024.0 / 1024.0];
                return true;
            case "BOTTLENECK-CPU":
                key = "debug.health.cpu";
                args = [snap.ProcessCpuPercent];
                return true;
            case "BOTTLENECK-SYS":
                bool lowRam = snap.GlobalRamPercent > 94.0;
                key = lowRam ? "debug.health.lowRam" : "debug.health.systemCpu";
                args = lowRam
                    ? [snap.GlobalRamAvailBytes / 1024.0 / 1024.0 / 1024.0, snap.GlobalRamPercent]
                    : [snap.GlobalCpuPercent];
                return true;
            default:
                key = string.Empty;
                args = [];
                return false;
        }
    }

    private void SetHealthSummary(string key, params object[] arguments)
    {
        _currentHealthSummaryKey = key;
        _currentHealthSummaryArguments = arguments;
        _currentHealthSummary = Loc.Get(key, arguments);
    }

    private sealed class VerboseServiceLogCapture(PerformanceDiagnosticService owner) : IDisposable
    {
        private PerformanceDiagnosticService? _owner = owner;

        public void Dispose()
        {
            PerformanceDiagnosticService? service = Interlocked.Exchange(ref _owner, null);
            if (service == null)
            {
                return;
            }

            lock (service._lifecycleGate)
            {
                if (!service._disposed)
                {
                    service._perfMonitor.SetVerboseCapture(false);
                }
            }
        }
    }
}
