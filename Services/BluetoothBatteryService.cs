using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

internal sealed record WirelessBatteryReading(
    string Name,
    [property: JsonConverter(typeof(JsonStringEnumConverter<BluetoothDeviceType>))] BluetoothDeviceType Kind,
    int? Percentage,
    string? Level,
    bool Charging,
    bool Asleep,
    int? ControllerNumber);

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

    internal Task<WirelessBatteryReading[]> GetWirelessReadingsAsync() => Task.Run(() =>
        JsonSerializer.Deserialize<WirelessBatteryReading[]>(
            _handle.SnapshotDevicesJson(includeWirelessReceivers: true), JsonOptions)
        ?? Array.Empty<WirelessBatteryReading>());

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
