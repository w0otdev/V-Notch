using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Services.Translation;
namespace VNotch.Interop;
internal static unsafe partial class TranslationErrorNative
{
    private sealed record Failure(string Kind, string? Key, int? HttpStatus);
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_translation_describe_error(byte* json, uint len, out VnOwnedBytes result);
    internal static Exception Create(int? status, string? code, string? detail)
    {
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(new { status, code, detail });
        VnOwnedBytes result = default;
        try
        {
            fixed (byte* ptr = bytes) NativeResult.RequireSuccess(vn_translation_describe_error(ptr, (uint)bytes.Length, out result), nameof(vn_translation_describe_error));
            var failure = JsonSerializer.Deserialize<Failure>(result.AsSpan(), Options)!;
            return failure.Kind switch
            {
                "http" => new HttpRequestException(detail, null, failure.HttpStatus is int value ? (HttpStatusCode)value : null),
                "cancelled" => new OperationCanceledException(),
                _ => new TranslationException(failure.Key ?? "translation.failed")
            };
        }
        finally { result.Free(); }
    }
}
