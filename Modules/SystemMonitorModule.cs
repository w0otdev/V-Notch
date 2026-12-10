using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch.Modules;

/// <summary>
/// Tick scheduler for the system monitor. CPU, RAM and network sampling (including the smoothing
/// and delta state) run in vnotch_rust; this class only forwards the sampled numbers.
/// </summary>
public sealed partial class SystemMonitorModule : NotchModuleBase
{
    [StructLayout(LayoutKind.Sequential)]
    private struct VnSystemMonitorStateV2
    {
        public ulong LastIdle;
        public ulong LastKernel;
        public ulong LastUser;
        public long LastCpuQpc;
        public double SmoothedCpu;
        public ulong LastRecvBytes;
        public ulong LastSentBytes;
        public long LastNetQpc;
        public double DownBytesPerSec;
        public double UpBytesPerSec;
        public byte HasCpuMeasurement;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSystemMemoryV2
    {
        public ulong TotalPhysical;
        public ulong AvailablePhysical;
        public ulong InstalledPhysical;
        public uint MemoryLoadPercent;
        private uint _pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_sysmon_reset_v2")]
    private static partial int NativeReset(ref VnSystemMonitorStateV2 state);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_sysmon_sample_cpu_v2")]
    private static partial int NativeSampleCpu(ref VnSystemMonitorStateV2 state, out double cpuPercent);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_sysmon_sample_network_v2")]
    private static partial int NativeSampleNetwork(
        ref VnSystemMonitorStateV2 state,
        out double downBytesPerSec,
        out double upBytesPerSec);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_sysmon_read_memory_v2")]
    private static partial int NativeReadMemory(byte includeInstalled, out VnSystemMemoryV2 memory);

    public override string ModuleName => "SystemMonitor";

    public override TimeSpan? TickInterval => TimeSpan.FromSeconds(1);

    private VnSystemMonitorStateV2 _cpuState;
    private VnSystemMonitorStateV2 _netState;

    private const int WarmupTickDelayMs = 250;

    private int _isNetworkSampling = 0;
    private double _latestDownBytesPerSec = 0;
    private double _latestUpBytesPerSec = 0;
    private readonly object _netStatsLock = new();
    private int _networkGeneration;
    private int _sampledNetworkGeneration = -1;
    private int _samplesInNetworkGeneration;
    private bool _publishedFirstNetworkDelta;
    private double _lastCpuPercent;
    private ulong _lastRamUsedBytes;
    private double _lastRamPercent;

    private Dispatcher? _dispatcher;
    private UiScheduledTimer? _warmupTimer;

    private ulong _usablePhysicalBytes;
    private ulong _installedPhysicalBytes;

    public event EventHandler<SystemMonitorInfo>? StatsUpdated;

    protected override void OnInitialize()
    {
        _dispatcher = Dispatcher.CurrentDispatcher;
        _warmupTimer = new UiScheduledTimer(DispatcherPriority.Normal, _dispatcher)
        {
            Interval = TimeSpan.FromMilliseconds(WarmupTickDelayMs)
        };
        _warmupTimer.Tick += OnWarmupTick;

        if (NativeReadMemory(1, out var memory) == 0)
        {
            _usablePhysicalBytes = memory.TotalPhysical;
            _installedPhysicalBytes = memory.InstalledPhysical;
        }
        if (_installedPhysicalBytes == 0) _installedPhysicalBytes = _usablePhysicalBytes;
    }

    protected override void OnStart()
    {
        // A hidden widget has no useful sampling interval. Start fresh instead
        // of reporting CPU/network averages over the time it was closed.
        NativeReset(ref _cpuState);
        SampleCpuUsage();
        lock (_netStatsLock)
        {
            _networkGeneration++;
            _latestDownBytesPerSec = 0;
            _latestUpBytesPerSec = 0;
            _publishedFirstNetworkDelta = false;
        }

        if (_warmupTimer != null)
        {
            _warmupTimer.Stop();
            _warmupTimer.Start();
        }
    }

    protected override void OnStop()
    {
        _warmupTimer?.Stop();
        lock (_netStatsLock)
        {
            _networkGeneration++;
        }
        base.OnStop();
    }

    protected override void OnDispose()
    {
        if (_warmupTimer != null)
        {
            _warmupTimer.Tick -= OnWarmupTick;
            _warmupTimer.Dispose();
            _warmupTimer = null;
        }
        base.OnDispose();
    }

    private void OnWarmupTick(object? sender, EventArgs e)
    {
        _warmupTimer?.Stop();
        if (IsRunning) Tick();
    }

    protected override void OnTick()
    {
        double cpu = SampleCpuUsage();

        ulong used = 0;
        double ramPercent = 0;
        if (NativeReadMemory(0, out var memory) == 0)
        {
            ulong usable = memory.TotalPhysical > 0 ? memory.TotalPhysical : _usablePhysicalBytes;
            ulong available = memory.AvailablePhysical;
            used = available >= usable ? usable : usable - available;
            ramPercent = memory.MemoryLoadPercent;
        }

        if (Interlocked.CompareExchange(ref _isNetworkSampling, 1, 0) == 0)
        {
            Task.Run(SampleNetworkUsageBackground);
        }

        double netDown, netUp;
        lock (_netStatsLock)
        {
            _lastCpuPercent = cpu;
            _lastRamUsedBytes = used;
            _lastRamPercent = ramPercent;
            netDown = _latestDownBytesPerSec;
            netUp = _latestUpBytesPerSec;
        }

        StatsUpdated?.Invoke(this, new SystemMonitorInfo
        {
            CpuPercent = cpu,
            RamUsedBytes = used,
            RamTotalBytes = _installedPhysicalBytes > 0 ? _installedPhysicalBytes : _usablePhysicalBytes,
            RamPercent = ramPercent,
            NetDownBytesPerSec = netDown,
            NetUpBytesPerSec = netUp
        });
    }

    private double SampleCpuUsage() =>
        NativeSampleCpu(ref _cpuState, out double cpu) == 0 ? cpu : 0;

    private void SampleNetworkUsageBackground()
    {
        int generation;
        lock (_netStatsLock) generation = _networkGeneration;
        SystemMonitorInfo? firstDeltaSnapshot = null;
        try
        {
            // Only this serialized worker accesses _netState. A restart can
            // invalidate a sample in flight without waiting on native I/O in WPF.
            if (_sampledNetworkGeneration != generation)
            {
                NativeReset(ref _netState);
                _sampledNetworkGeneration = generation;
                _samplesInNetworkGeneration = 0;
            }
            int status = NativeSampleNetwork(ref _netState, out double down, out double up);
            if (status == 0) _samplesInNetworkGeneration++;
            lock (_netStatsLock)
            {
                if (generation == _networkGeneration)
                {
                    _latestDownBytesPerSec = down;
                    _latestUpBytesPerSec = up;
                    if (status == 0 && _samplesInNetworkGeneration == 2 && !_publishedFirstNetworkDelta && IsRunning)
                    {
                        _publishedFirstNetworkDelta = true;
                        firstDeltaSnapshot = new SystemMonitorInfo
                        {
                            CpuPercent = _lastCpuPercent,
                            RamUsedBytes = _lastRamUsedBytes,
                            RamTotalBytes = _installedPhysicalBytes > 0 ? _installedPhysicalBytes : _usablePhysicalBytes,
                            RamPercent = _lastRamPercent,
                            NetDownBytesPerSec = down,
                            NetUpBytesPerSec = up
                        };
                    }
                }
            }
            if (status != 0) RuntimeLog.Log("SYSTEM-MONITOR-NET", $"native network sampling failed ({status})");
        }
        catch (Exception ex)
        {
            lock (_netStatsLock)
            {
                if (generation == _networkGeneration)
                {
                    _latestDownBytesPerSec = 0;
                    _latestUpBytesPerSec = 0;
                }
            }
            RuntimeLog.Log("SYSTEM-MONITOR-NET", ex.Message);
        }
        finally
        {
            Interlocked.Exchange(ref _isNetworkSampling, 0);
        }

        if (firstDeltaSnapshot != null)
        {
            var dispatcher = _dispatcher;
            if (dispatcher != null && !dispatcher.HasShutdownStarted)
            {
                dispatcher.BeginInvoke(() =>
                {
                    if (!IsRunning) return;
                    lock (_netStatsLock)
                    {
                        if (generation != _networkGeneration) return;
                    }
                    StatsUpdated?.Invoke(this, firstDeltaSnapshot);
                });
            }
        }
    }
}
