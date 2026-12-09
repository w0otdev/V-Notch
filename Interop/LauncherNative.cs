using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

internal static unsafe partial class LauncherNative
{
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_launcher_capabilities(byte* target, uint len, int kind, out uint flags);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_launcher_elevate(byte* target, uint len, int kind, out byte cancelled);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_launcher_open_url(byte* target, uint len, byte allowExternal);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_launcher_catalog(out VnOwnedBytes result);
    internal static T ReadCatalog<T>()
    {
        VnOwnedBytes result = default;
        try
        {
            NativeResult.RequireSuccess(vn_launcher_catalog(out result), nameof(vn_launcher_catalog));
            return System.Text.Json.JsonSerializer.Deserialize<T>(result.AsSpan(), new System.Text.Json.JsonSerializerOptions(System.Text.Json.JsonSerializerDefaults.Web))!;
        }
        finally { result.Free(); }
    }

    internal static uint Capabilities(string? target, int kind)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(target ?? "");
        fixed (byte* p = bytes)
            return vn_launcher_capabilities(p, (uint)bytes.Length, kind, out uint flags) == 0 ? flags : 0;
    }

    internal static bool TryElevate(string target, int kind, out bool cancelled)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(target);
        fixed (byte* p = bytes)
        {
            int status = vn_launcher_elevate(p, (uint)bytes.Length, kind, out byte nativeCancelled);
            cancelled = nativeCancelled != 0;
            return status == 0 && !cancelled;
        }
    }

    internal static bool TryOpenUrl(string target, bool allowExternal)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(target);
        fixed (byte* p = bytes)
            return vn_launcher_open_url(p, (uint)bytes.Length, allowExternal ? (byte)1 : (byte)0) == 0;
    }
}
