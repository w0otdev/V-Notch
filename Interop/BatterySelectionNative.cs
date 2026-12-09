using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Models;
namespace VNotch.Interop;
internal static unsafe partial class BatterySelectionNative
{
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_power_select_source(byte* json, uint len, out VnOwnedBytes result);
    internal static BatteryInfo Select(BatteryInfo system, string deviceId, IReadOnlyList<BatteryDevice> devices)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(new { system, deviceId, devices }, Options);
        VnOwnedBytes result = default;
        try
        {
            fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_power_select_source(ptr, (uint)bytes.Length, out result), nameof(vn_power_select_source));
            return JsonSerializer.Deserialize<BatteryInfo>(result.AsSpan(), Options) ?? system;
        }
        finally { result.Free(); }
    }
}
