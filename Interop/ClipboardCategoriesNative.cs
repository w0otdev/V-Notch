using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Services.Clipboard;
namespace VNotch.Interop;
internal static unsafe partial class ClipboardCategoriesNative
{
    internal sealed record Metadata(ClipboardLabel[] Labels, string[] Order);
    private static readonly JsonSerializerOptions Options = new() { PropertyNameCaseInsensitive = true };
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_clipboard_categories(byte* json, uint len, out VnOwnedBytes result);
    internal static Metadata Normalize(ClipboardLabel[] labels, string[] order) => Invoke<Metadata>(new { labels, order });
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_clipboard_label_kind(byte* id, uint len, out byte kind);
    internal static bool IsLabel(string? category, bool custom = false) => M05Native.WithUtf8(category, bytes =>
    {
        fixed (byte* ptr = bytes)
        {
            NativeResult.RequireSuccess(vn_clipboard_label_kind(ptr, (uint)bytes.Length, out byte kind), nameof(vn_clipboard_label_kind));
            return (kind & (custom ? 2 : 1)) != 0;
        }
    });
    private static T Invoke<T>(object request)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(request);
        VnOwnedBytes result = default;
        try
        {
            fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_clipboard_categories(ptr, (uint)bytes.Length, out result), nameof(vn_clipboard_categories));
            return JsonSerializer.Deserialize<T>(result.AsSpan(), Options)!;
        }
        finally { result.Free(); }
    }
}
