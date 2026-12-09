using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

string library = Path.GetFullPath(args.ElementAtOrDefault(0) ?? "rust/target/release/vnotch_rust.dll");
int rounds = int.TryParse(args.ElementAtOrDefault(1), out int requested) ? Math.Clamp(requested, 2, 200) : 12;
nint native = NativeLibrary.Load(library);
NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, (name, _, _) => name == "vnotch_rust" ? native : 0);
using var process = Process.GetCurrentProcess();
using var sampler = new MemorySampler(process.Handle);
using (JsonDocument.Parse("[]")) { }
_ = Marshal.PtrToStringUTF8(0);
GC.Collect();
GC.WaitForPendingFinalizers();
GC.Collect();
var baseline = sampler.Begin();
long handle = 0;
var elapsed = Stopwatch.StartNew();
double slowest = 0;
string devices = "[]";
try
{
    Check(Native.vn_power_bt_create(0, out handle));
    for (int round = 0; round < rounds; round++)
    {
        var call = Stopwatch.StartNew();
        Native.Bytes value = default;
        try
        {
            Check(Native.vn_power_wireless_snapshot_devices(handle, out value));
            devices = Marshal.PtrToStringUTF8(value.Ptr, checked((int)value.Len)) ?? "[]";
            _ = JsonSerializer.Deserialize<WirelessBatteryReading[]>(devices, Native.JsonOptions)
                ?? throw new InvalidDataException("Expected device array.");
        }
        finally { if (value.Ptr != 0) Check(Native.vn_free_bytes(value.Ptr, value.Len)); }
        slowest = Math.Max(slowest, call.Elapsed.TotalMilliseconds);
        if (round + 1 < rounds) Thread.Sleep(2100); // Exceed the native cache TTL to exercise real enumeration.
    }
}
finally { if (handle != 0) Check(Native.vn_power_bt_destroy(handle)); }
sampler.Stop();
const long limit = 5_000_000; // Decimal MB, stricter than 5 MiB.
long privateRam = Math.Max(0, sampler.PeakPrivateWorkingSet - checked((long)baseline.PrivateWorkingSet));
long privateCommit = Math.Max(0, sampler.PeakPrivateCommit - checked((long)baseline.PrivateUsage));
Console.WriteLine(JsonSerializer.Serialize(new
{
    library, rounds, elapsedSeconds = elapsed.Elapsed.TotalSeconds,
    peakAdditionalPrivateRamBytes = privateRam,
    peakAdditionalPrivateCommitBytes = privateCommit,
    limitBytes = limit, passed = privateRam <= limit && privateCommit <= limit,
    slowestSnapshotMs = slowest, devices = JsonSerializer.Deserialize<JsonElement>(devices)
}, new JsonSerializerOptions { WriteIndented = true }));
return privateRam <= limit && privateCommit <= limit ? 0 : 1;

static void Check(int status) { if (status != 0) throw new InvalidOperationException($"Native status: {status}"); }

internal static class Native
{
    internal static readonly JsonSerializerOptions JsonOptions = new() { PropertyNameCaseInsensitive = true };
    [StructLayout(LayoutKind.Sequential)]
    internal struct Bytes { public nint Ptr; public uint Len; public uint Reserved; }
    [DllImport("vnotch_rust")] internal static extern int vn_power_bt_create(long session, out long handle);
    [DllImport("vnotch_rust")] internal static extern int vn_power_wireless_snapshot_devices(long handle, out Bytes bytes);
    [DllImport("vnotch_rust")] internal static extern int vn_power_bt_destroy(long handle);
    [DllImport("vnotch_rust")] internal static extern int vn_free_bytes(nint ptr, uint len);
}

internal enum BluetoothDeviceType { Unknown, Phone, Headphones, Keyboard, Mouse, GameController, Speaker }
internal sealed record WirelessBatteryReading(
    string Name,
    [property: JsonConverter(typeof(JsonStringEnumConverter<BluetoothDeviceType>))] BluetoothDeviceType Kind,
    int? Percentage, string? Level, bool Charging, bool Asleep, int? ControllerNumber);

internal sealed class MemorySampler : IDisposable
{
    private readonly nint _process;
    private readonly Thread _thread;
    private volatile bool _running = true;
    private volatile bool _measuring;
    internal long PeakPrivateWorkingSet { get; private set; }
    internal long PeakPrivateCommit { get; private set; }

    internal MemorySampler(nint process)
    {
        _process = process;
        _thread = new Thread(Sample, 256 * 1024) { IsBackground = true };
        _thread.Start();
        Thread.Sleep(100); // Warm the measuring thread before the baseline.
    }

    internal Counters Begin()
    {
        var baseline = Read();
        if (baseline.PrivateWorkingSet == 0) throw new InvalidOperationException("Private RAM counter unavailable.");
        _measuring = true;
        return baseline;
    }

    private void Sample()
    {
        while (_running)
        {
            var counters = Read();
            if (_measuring)
            {
                PeakPrivateWorkingSet = Math.Max(PeakPrivateWorkingSet, checked((long)counters.PrivateWorkingSet));
                PeakPrivateCommit = Math.Max(PeakPrivateCommit, checked((long)counters.PrivateUsage));
            }
            Thread.Sleep(2);
        }
    }

    private Counters Read()
    {
        var value = new Counters { Size = (uint)Marshal.SizeOf<Counters>() };
        if (!GetProcessMemoryInfo(_process, ref value, value.Size))
            throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        return value;
    }

    internal void Stop() { _running = false; _thread.Join(); }
    public void Dispose() { if (_running) Stop(); }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Counters
    {
        public uint Size, PageFaults;
        public nuint PeakWorkingSet, WorkingSet, PeakPagedPool, PagedPool, PeakNonPagedPool, NonPagedPool;
        public nuint PagefileUsage, PeakPagefileUsage, PrivateUsage, PrivateWorkingSet, SharedCommit;
    }
    [DllImport("psapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetProcessMemoryInfo(nint process, ref Counters counters, uint size);
}
