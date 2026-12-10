using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using VNotch.Services.Translation;

namespace VNotch.Interop;

internal sealed partial class CurrencyStoreSafeHandle : VNotchSafeHandle
{
    internal sealed record Request(string Amount, string Source, string Target, string Today, long Now,
        bool Allowed, bool Completed = false, string? Body = null);
    internal sealed record Reply(string? Url, string? Amount, CurrencyRate? Rate, bool Cached, string? Error);
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
    private CurrencyStoreSafeHandle(long value) : base(checked((nint)value)) { }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_currency_store_create(byte* path, uint len, out long handle);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_currency_store_resolve(CurrencyStoreSafeHandle handle, byte* json, uint len, out VnOwnedBytes reply);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_currency_store_destroy(long handle);

    internal static unsafe CurrencyStoreSafeHandle Create(string path)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(path);
        fixed (byte* p = bytes)
        {
            NativeResult.RequireSuccess(vn_currency_store_create(p, (uint)bytes.Length, out long handle), nameof(vn_currency_store_create));
            return new CurrencyStoreSafeHandle(handle);
        }
    }

    internal unsafe Reply Resolve(Request request)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(request, Options);
        VnOwnedBytes reply = default;
        try
        {
            fixed (byte* p = bytes)
                NativeResult.RequireSuccess(vn_currency_store_resolve(this, p, (uint)bytes.Length, out reply), nameof(vn_currency_store_resolve));
            return JsonSerializer.Deserialize<Reply>(reply.AsSpan(), Options)
                ?? throw new InvalidOperationException("Empty currency reply.");
        }
        finally { reply.Free(); }
    }

    protected override bool ReleaseHandle() => vn_currency_store_destroy((long)handle) == 0;
}
