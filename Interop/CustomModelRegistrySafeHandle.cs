using System.Runtime.InteropServices;
using System.Text.Json;
namespace VNotch.Interop;
internal sealed unsafe partial class CustomModelRegistrySafeHandle : VNotchSafeHandle
{
    private static readonly JsonSerializerOptions Options = new() { PropertyNameCaseInsensitive = true };
    [LibraryImport(NativeAbi.RustLibraryName)] private static partial int vn_custom_registry_create(byte* path, uint len, out long handle);
    [LibraryImport(NativeAbi.RustLibraryName)] private static partial int vn_custom_registry_command(long handle, byte* json, uint len, out VnOwnedBytes result);
    [LibraryImport(NativeAbi.RustLibraryName)] private static partial int vn_custom_registry_destroy(long handle);
    private CustomModelRegistrySafeHandle(long handle) : base((nint)handle) { }
    internal static CustomModelRegistrySafeHandle Create(string path)
    {
        byte[] bytes = System.Text.Encoding.UTF8.GetBytes(path);
        fixed (byte* ptr = bytes)
        {
            NativeResult.RequireSuccess(vn_custom_registry_create(ptr, (uint)bytes.Length, out long handle), nameof(vn_custom_registry_create));
            return new(handle);
        }
    }
    internal T Command<T>(object request) => WithHandle(handle =>
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(request);
        VnOwnedBytes result = default;
        try
        {
            fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_custom_registry_command(handle, ptr, (uint)bytes.Length, out result), nameof(vn_custom_registry_command));
            return JsonSerializer.Deserialize<T>(result.AsSpan(), Options)!;
        }
        finally { result.Free(); }
    });
    protected override bool ReleaseHandle() => vn_custom_registry_destroy((long)handle) == 0;
}
