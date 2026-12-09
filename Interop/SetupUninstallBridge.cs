using System.Runtime.InteropServices;
using System.Text;
using VNotch.Services;
namespace VNotch.Interop;
internal static unsafe partial class SetupUninstallBridge
{
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int Step(uint operation);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_setup_uninstall_with_callbacks(byte* directory, uint length, nint callback, out byte succeeded);
    internal static bool Execute(string directory, Action?[] actions)
    {
        Step callback = operation =>
        {
            try { actions[checked((int)operation)]?.Invoke(); return 0; }
            catch (Exception ex) { RuntimeLog.Warn("SETUP", $"Uninstall step failed: {ex.Message}"); return -1; }
        };
        byte[] bytes = Encoding.UTF8.GetBytes(directory);
        try
        {
            fixed (byte* ptr = bytes)
            {
                NativeResult.RequireSuccess(vn_setup_uninstall_with_callbacks(ptr, (uint)bytes.Length,
                    Marshal.GetFunctionPointerForDelegate(callback), out byte succeeded), nameof(vn_setup_uninstall_with_callbacks));
                return succeeded != 0;
            }
        }
        finally { GC.KeepAlive(callback); }
    }
}
