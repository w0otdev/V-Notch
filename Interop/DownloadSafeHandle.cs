using System.Runtime.InteropServices;
using System.Text.Json;

namespace VNotch.Interop;

internal sealed partial class DownloadSafeHandle : VNotchSafeHandle
{
    private DownloadSafeHandle(long value) : base(checked((nint)value)) { }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_download_create(byte* json, uint length, out long handle);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_download_send(DownloadSafeHandle handle, out VnOwnedBytes bytes);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_download_cancel(DownloadSafeHandle handle);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_download_destroy(long handle);

    private static unsafe DownloadSafeHandle Create(string url, int timeoutMs, int maxBytes)
    {
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(new { url, timeoutMs, maxBytes });
        fixed (byte* p = json)
        {
            NativeResult.RequireSuccess(vn_download_create(p, (uint)json.Length, out long handle), nameof(vn_download_create));
            return new DownloadSafeHandle(handle);
        }
    }

    internal static async Task<byte[]> DownloadAsync(string url, int timeoutMs, int maxBytes, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        using var request = Create(url, timeoutMs, maxBytes);
        using var registration = ct.Register(static state => _ = vn_download_cancel((DownloadSafeHandle)state!), request);
        return await Task.Run(() =>
        {
            VnOwnedBytes bytes = default;
            try
            {
                int status = vn_download_send(request, out bytes);
                ct.ThrowIfCancellationRequested();
                NativeResult.RequireSuccess(status, nameof(vn_download_send));
                return bytes.AsSpan().ToArray();
            }
            finally { bytes.Free(); }
        }, ct).ConfigureAwait(false);
    }

    protected override bool ReleaseHandle() => vn_download_destroy((long)handle) == 0;
}
