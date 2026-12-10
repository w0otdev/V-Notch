using System.Runtime.InteropServices;
using System.Text.Json;
namespace VNotch.Interop;
internal static unsafe partial class SetupUtilitiesNative
{
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_setup_utility(byte* json, uint len, out VnOwnedBytes value);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int CopyDelay(uint milliseconds);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_setup_copy_retry(byte* json, uint len, nint callback, out uint error);
    internal static void Copy(string source, string destination, int retries, Action<int>? delay)
    {
        System.Runtime.ExceptionServices.ExceptionDispatchInfo? failure = null;
        CopyDelay callback = ms =>
        {
            try { delay?.Invoke((int)ms); return 0; }
            catch (Exception ex) { failure = System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(ex); return -1; }
        };
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(new { source, destination, retries });
        uint error;
        fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_setup_copy_retry(ptr, (uint)bytes.Length, delay is null ? 0 : Marshal.GetFunctionPointerForDelegate(callback), out error), nameof(vn_setup_copy_retry));
        GC.KeepAlive(callback);
        failure?.Throw();
        if (error == 0) return;
        string message = new System.ComponentModel.Win32Exception((int)error).Message;
        throw error switch {
            2 => new System.IO.FileNotFoundException(message, source),
            3 => new System.IO.DirectoryNotFoundException(message),
            5 => new UnauthorizedAccessException(message),
            _ => new System.IO.IOException(message)
        };
    }
    internal static T Execute<T>(object request)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(request);
        VnOwnedBytes value = default;
        try
        {
            fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_setup_utility(ptr, (uint)bytes.Length, out value), nameof(vn_setup_utility));
            return JsonSerializer.Deserialize<T>(value.AsSpan(), Options)!;
        }
        finally { value.Free(); }
    }
}
