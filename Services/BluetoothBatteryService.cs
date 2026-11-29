using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

/// <summary>Thin facade over Rust <c>PowerBtMonitorHandle</c> for Bluetooth battery enumeration.</summary>
internal sealed class BluetoothBatteryService : IDisposable
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true,
    };

    private readonly PowerBtMonitorHandle _handle = PowerBtMonitorHandle.Create();

    internal static BluetoothBatteryService Instance { get; } = new();

    internal Task<IReadOnlyList<BatteryDevice>> GetDevicesAsync(bool forceRefresh = false) =>
        Task.Run(() => Refresh(forceRefresh));

    public void Dispose() => _handle.Dispose();

    private IReadOnlyList<BatteryDevice> Refresh(bool forceRefresh)
    {
        try
        {
            if (!_handle.TryRefreshDevices(forceRefresh, out int status))
            {
                RuntimeLog.Warn("BLUETOOTH-BATTERY", $"Bluetooth battery refresh returned status {status}");
            }

            string json = _handle.SnapshotDevicesJson();
            if (string.IsNullOrEmpty(json) || json == "[]")
            {
                return Array.Empty<BatteryDevice>();
            }

            return JsonSerializer.Deserialize<BatteryDevice[]>(json, JsonOptions)
                ?? Array.Empty<BatteryDevice>();
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("BLUETOOTH-BATTERY", $"Could not enumerate battery sources: {ex.Message}");
            return Array.Empty<BatteryDevice>();
        }
    }
}
