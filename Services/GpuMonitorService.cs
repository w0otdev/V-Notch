using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public sealed class GpuMonitorService : IDisposable, IAsyncDisposable
{
    private static readonly Lazy<GpuMonitorService> SharedInstance = new(() => new GpuMonitorService());

    private readonly PerfMonitorSafeHandle _perfMonitor;
    private readonly object _gpuInfoLock = new();
    private readonly object _samplerLock = new();
    private string? _gpuName;
    private ulong _dedicatedVramBytes;
    private bool _gpuInfoInitialized;
    private int _consumerCount;
    private volatile bool _isRunning;
    private volatile bool _disposed;

    public GpuMonitorService()
    {
        _perfMonitor = PerfMonitorSafeHandle.Create();
        _perfMonitor.SetGpuSampling(false);
    }

    public static GpuMonitorService Instance => SharedInstance.Value;

    public bool IsRunning => _isRunning;

    public int ConsumerCount
    {
        get
        {
            lock (_samplerLock)
            {
                return _consumerCount;
            }
        }
    }

    internal static ValueTask DisposeSharedAsync() =>
        SharedInstance.IsValueCreated ? SharedInstance.Value.DisposeAsync() : ValueTask.CompletedTask;

    public void Start()
    {
        lock (_samplerLock)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _consumerCount++;
            if (_consumerCount == 1 && !_isRunning)
            {
                _isRunning = true;
                _perfMonitor.SetGpuSampling(true);
            }
        }
    }

    public void Stop()
    {
        lock (_samplerLock)
        {
            if (_disposed)
            {
                return;
            }

            if (_consumerCount > 0)
            {
                _consumerCount--;
            }

            if (_consumerCount == 0 && _isRunning)
            {
                _isRunning = false;
                _perfMonitor.SetGpuSampling(false);
            }
        }
    }

    public void EnsureSamplerRunning()
    {
        lock (_samplerLock)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_consumerCount == 0)
            {
                _consumerCount = 1;
            }

            if (!_isRunning)
            {
                _isRunning = true;
                _perfMonitor.SetGpuSampling(true);
            }
        }
    }

    public (float ProcessGpuPercent, float GlobalGpuPercent) GetGpuUsage()
    {
        if (!_isRunning || _disposed)
        {
            return (0f, 0f);
        }

        (double proc, double glob) = _perfMonitor.GetGpuUsage();
        return ((float)proc, (float)glob);
    }

    public (string GpuName, ulong DedicatedVramBytes) GetGpuInfo()
    {
        if (_gpuInfoInitialized && _gpuName != null)
        {
            return (_gpuName, _dedicatedVramBytes);
        }

        lock (_gpuInfoLock)
        {
            if (_gpuInfoInitialized && _gpuName != null)
            {
                return (_gpuName, _dedicatedVramBytes);
            }

            (string name, ulong vram) = PerfMonitorSafeHandle.FindBestGpuAdapter();
            if (!string.IsNullOrEmpty(name))
            {
                _gpuName = name;
                _dedicatedVramBytes = vram;
            }
            else
            {
                _gpuName = "DirectX Display Adapter";
            }

            _gpuInfoInitialized = true;
            return (_gpuName ?? "GPU", _dedicatedVramBytes);
        }
    }

    public Task<PerformanceDebugSnapshot> GetMetricsAsync(
        double fps = 0,
        int hz = 0,
        double netDown = 0,
        double netUp = 0) =>
        Task.FromResult(SampleFastMetrics(fps, hz, netDown, netUp));

    public PerformanceDebugSnapshot SampleFastMetrics(
        double fps = 0,
        int hz = 0,
        double netDown = 0,
        double netUp = 0)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        var input = new PerfMonitorSafeHandle.VnPerfSampleInputPod
        {
            Fps = fps,
            Hz = hz,
            NetDownBytesPerSec = netDown,
            NetUpBytesPerSec = netUp
        };
        PerfMonitorSafeHandle.VnPerfSnapshotPod metrics = _perfMonitor.SampleSnapshot(input);
        var (gpuName, vram) = GetGpuInfo();
        return new PerformanceDebugSnapshot
        {
            Fps = fps,
            RefreshRateHz = hz,
            GpuName = gpuName,
            DedicatedVramBytes = vram,
            ProcessCpuPercent = metrics.ProcessCpuPercent,
            GlobalCpuPercent = metrics.GlobalCpuPercent,
            ProcessWorkingSetBytes = metrics.ProcessWorkingSetBytes,
            GlobalRamUsedBytes = metrics.GlobalRamUsedBytes,
            GlobalRamTotalBytes = metrics.GlobalRamTotalBytes,
            GlobalRamPercent = metrics.GlobalRamPercent,
            ProcessGpuPercent = _isRunning ? metrics.ProcessGpuPercent : 0.0,
            GlobalGpuPercent = _isRunning ? metrics.GlobalGpuPercent : 0.0,
            NetDownBytesPerSec = netDown,
            NetUpBytesPerSec = netUp
        };
    }

    public void Dispose()
    {
        lock (_samplerLock)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _isRunning = false;
            _consumerCount = 0;
            _perfMonitor.Dispose();
        }
    }

    public ValueTask DisposeAsync()
    {
        Dispose();
        return ValueTask.CompletedTask;
    }
}
