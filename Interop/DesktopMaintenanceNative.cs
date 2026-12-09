using System.Runtime.InteropServices;
using System.Text.Json;
namespace VNotch.Interop;

internal static unsafe partial class DesktopMaintenanceNative
{
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_desktop_maintenance(byte* json, uint len, out VnOwnedBytes result);

    internal static T Execute<T>(object request)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(request);
        VnOwnedBytes result = default;
        try
        {
            fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_desktop_maintenance(ptr, (uint)bytes.Length, out result), nameof(vn_desktop_maintenance));
            return JsonSerializer.Deserialize<T>(result.AsSpan())!;
        }
        finally { result.Free(); }
    }
    internal static bool FileExists(string path) => Execute<bool>(new { operation = "fileExists", path });
    internal static bool DirectoryExists(string path) => Execute<bool>(new { operation = "directoryExists", path });
    internal static void EnsureDirectory(string path) => Execute<bool>(new { operation = "ensureDirectory", path });
    internal static void DeleteFile(string path) => Execute<bool>(new { operation = "deleteFile", path });
}

internal sealed unsafe partial class SettingNoticesSafeHandle : VNotchSafeHandle
{
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_setting_notices_create(byte* path, uint len, out long handle);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_setting_notices_action(long handle, byte* json, uint len, out byte result);

    private SettingNoticesSafeHandle(long handle) : base((nint)handle) { }
    internal static SettingNoticesSafeHandle Create(string path)
    {
        byte[] bytes = System.Text.Encoding.UTF8.GetBytes(path);
        fixed (byte* ptr = bytes)
        {
            NativeResult.RequireSuccess(vn_setting_notices_create(ptr, (uint)bytes.Length, out long handle), nameof(vn_setting_notices_create));
            return new(handle);
        }
    }
    internal bool Contains(string key) => WithHandle(handle => Invoke(handle, 0, key));
    internal bool Add(string key) => WithHandle(handle => Invoke(handle, 1, key));
    private static bool Invoke(long handle, uint op, string key)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(new { op, key });
        fixed (byte* ptr = bytes)
        {
            NativeResult.RequireSuccess(vn_setting_notices_action(handle, ptr, (uint)bytes.Length, out byte result), nameof(vn_setting_notices_action));
            return result != 0;
        }
    }
    protected override bool ReleaseHandle()
    {
        ReadOnlySpan<byte> bytes = "{\"op\":2}"u8;
        fixed (byte* ptr = bytes) return vn_setting_notices_action((long)handle, ptr, (uint)bytes.Length, out _) == 0;
    }
}
