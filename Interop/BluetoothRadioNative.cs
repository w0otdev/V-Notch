using System.Runtime.InteropServices;
using System.Text.Json;
namespace VNotch.Interop;
internal static unsafe partial class BluetoothRadioNative
{
    internal sealed record Snapshot(bool Supported, bool Enabled, bool CanChange);
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_bluetooth_radio(uint operation, out VnOwnedBytes json);
    internal static Snapshot Read(uint operation = 0)
    {
        VnOwnedBytes json = default;
        try
        {
            NativeResult.RequireSuccess(vn_bluetooth_radio(operation, out json), nameof(vn_bluetooth_radio));
            return JsonSerializer.Deserialize<Snapshot>(json.AsSpan(), Options)!;
        }
        finally { json.Free(); }
    }
}
