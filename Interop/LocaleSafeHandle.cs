using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native <c>LocaleService</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class LocaleSafeHandle : VNotchSafeHandle
{
    private const int LookupStackBufferBytes = 512;

    private sealed record LocaleConfigDto(
        [property: JsonPropertyName("externalDirs")] IReadOnlyList<string> ExternalDirs);

    private sealed record LanguageEntryDto(
        [property: JsonPropertyName("code")] string Code,
        [property: JsonPropertyName("name")] string Name);

    private LocaleSafeHandle()
    {
    }

    internal LocaleSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_create(
        byte* configJson,
        uint jsonLen,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_locale_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_set_language(
        long handle,
        byte* langUtf8,
        uint langLen,
        out VnOwnedBytes outCultureUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_get(
        long handle,
        SecurityNative.VnBufferTransformRequest* req,
        out uint outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_locale_available_languages(
        long handle,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_find_translations(
        long handle,
        byte* textUtf8,
        uint textLen,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_locale_release_translation_index(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_discover_dir_utf8(
        long handle,
        byte* dirUtf8,
        uint dirLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_keys_utf8(
        long handle,
        byte* langUtf8,
        uint langLen,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_canonical_language_utf8(
        long handle,
        byte* langUtf8,
        uint langLen,
        out VnOwnedBytes outUtf8);

    internal static int DestroyRaw(long handle) => vn_locale_destroy(handle);

    internal static unsafe LocaleSafeHandle Create(IReadOnlyList<string>? externalDirs = null)
    {
        byte[] configBytes = externalDirs is { Count: > 0 }
            ? JsonSerializer.SerializeToUtf8Bytes(new LocaleConfigDto(externalDirs))
            : [];
        fixed (byte* pConfig = configBytes)
        {
            NativeResult.RequireSuccess(
                vn_locale_create(configBytes.Length == 0 ? null : pConfig, (uint)configBytes.Length, out long rawHandle),
                nameof(vn_locale_create));
            return new LocaleSafeHandle(checked((nint)rawHandle));
        }
    }

    internal unsafe string SetLanguage(string language)
    {
        ArgumentNullException.ThrowIfNull(language);
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            byte[] langBytes = Encoding.UTF8.GetBytes(language);
            fixed (byte* pLang = langBytes)
            {
                byte dummy = 0;
                int rc = vn_locale_set_language(
                    (long)DangerousGetHandle(),
                    langBytes.Length == 0 ? &dummy : pLang,
                    (uint)langBytes.Length,
                    out owned);
                NativeResult.RequireSuccess(rc, nameof(vn_locale_set_language));
                return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : "en-US";
            }
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe string Get(string key)
    {
        ArgumentNullException.ThrowIfNull(key);
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        byte[]? rentedKey = null;
        try
        {
            DangerousAddRef(ref addedRef);
            int maxKeyBytes = Encoding.UTF8.GetMaxByteCount(key.Length);
            Span<byte> keyBuf = maxKeyBytes <= 256
                ? stackalloc byte[256]
                : (rentedKey = ArrayPool<byte>.Shared.Rent(maxKeyBytes));
            int keyWritten = Encoding.UTF8.GetBytes(key, keyBuf);
            return GetWithKeyBytes((long)DangerousGetHandle(), keyBuf[..keyWritten], key);
        }
        finally
        {
            if (rentedKey is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedKey);
            }

            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    private static unsafe string GetWithKeyBytes(long rawHandle, ReadOnlySpan<byte> keyBytes, string fallbackKey)
    {
        Span<byte> stackBuf = stackalloc byte[LookupStackBufferBytes];
        fixed (byte* pKey = keyBytes)
        fixed (byte* pOut = stackBuf)
        {
            byte dummy = 0;
            var req = new SecurityNative.VnBufferTransformRequest
            {
                InPtr = keyBytes.Length == 0 ? (nint)(&dummy) : (nint)pKey,
                OutBuf = (nint)pOut,
                InLen = (uint)keyBytes.Length,
                OutCap = (uint)stackBuf.Length
            };
            int rc = vn_locale_get(rawHandle, &req, out uint outLen);
            if (rc == (int)NativeStatus.BufferTooSmall && outLen > (uint)stackBuf.Length)
            {
                byte[] rented = ArrayPool<byte>.Shared.Rent(checked((int)outLen));
                try
                {
                    fixed (byte* pRented = rented)
                    {
                        req.OutBuf = (nint)pRented;
                        req.OutCap = (uint)rented.Length;
                        rc = vn_locale_get(rawHandle, &req, out outLen);
                        NativeResult.RequireSuccess(rc, nameof(vn_locale_get));
                        return outLen > 0 ? Encoding.UTF8.GetString(rented.AsSpan(0, (int)outLen)) : string.Empty;
                    }
                }
                finally
                {
                    ArrayPool<byte>.Shared.Return(rented);
                }
            }

            if (rc != (int)NativeStatus.Ok)
            {
                return fallbackKey;
            }

            return outLen > 0 ? Encoding.UTF8.GetString(stackBuf[..(int)outLen]) : string.Empty;
        }
    }

    internal List<(string Code, string Name)> GetAvailableLanguages()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_locale_available_languages((long)DangerousGetHandle(), out owned);
            NativeResult.RequireSuccess(rc, nameof(vn_locale_available_languages));
            if (owned.Len == 0)
            {
                return [];
            }

            List<LanguageEntryDto>? dtos = JsonSerializer.Deserialize<List<LanguageEntryDto>>(owned.AsSpan());
            if (dtos is null)
            {
                return [];
            }

            var result = new List<(string Code, string Name)>(dtos.Count);
            foreach (LanguageEntryDto dto in dtos)
            {
                result.Add((dto.Code, dto.Name));
            }

            return result;
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void ReleaseTranslationIndex()
    {
        if (IsClosed || IsInvalid) return;
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_locale_release_translation_index((long)DangerousGetHandle()),
                nameof(vn_locale_release_translation_index));
        }
        finally
        {
            if (addedRef) DangerousRelease();
        }
    }

    internal unsafe List<string> FindTranslations(string text)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        if (string.IsNullOrWhiteSpace(text))
        {
            return [];
        }

        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            byte[] textBytes = Encoding.UTF8.GetBytes(text);
            fixed (byte* pText = textBytes)
            {
                int rc = vn_locale_find_translations(
                    (long)DangerousGetHandle(),
                    pText,
                    (uint)textBytes.Length,
                    out owned);
                NativeResult.RequireSuccess(rc, nameof(vn_locale_find_translations));
                if (owned.Len == 0)
                {
                    return [];
                }

                return JsonSerializer.Deserialize<List<string>>(owned.AsSpan()) ?? [];
            }
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe void DiscoverDirectory(string dir)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(dir);
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            byte[] dirBytes = Encoding.UTF8.GetBytes(dir);
            fixed (byte* pDir = dirBytes)
            {
                int rc = vn_locale_discover_dir_utf8((long)DangerousGetHandle(), pDir, (uint)dirBytes.Length);
                NativeResult.RequireSuccess(rc, nameof(vn_locale_discover_dir_utf8));
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe IReadOnlyCollection<string> GetKeys(string language)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        if (string.IsNullOrWhiteSpace(language))
        {
            return Array.Empty<string>();
        }

        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            byte[] langBytes = Encoding.UTF8.GetBytes(language);
            fixed (byte* pLang = langBytes)
            {
                int rc = vn_locale_keys_utf8((long)DangerousGetHandle(), pLang, (uint)langBytes.Length, out owned);
                NativeResult.RequireSuccess(rc, nameof(vn_locale_keys_utf8));
                if (owned.Len == 0)
                {
                    return Array.Empty<string>();
                }

                return JsonSerializer.Deserialize<string[]>(owned.AsSpan()) ?? Array.Empty<string>();
            }
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe string ResolveCanonicalLanguage(string language)
    {
        ArgumentNullException.ThrowIfNull(language);
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            byte[] langBytes = Encoding.UTF8.GetBytes(language);
            fixed (byte* pLang = langBytes)
            {
                byte dummy = 0;
                int rc = vn_locale_canonical_language_utf8(
                    (long)DangerousGetHandle(),
                    langBytes.Length == 0 ? &dummy : pLang,
                    (uint)langBytes.Length,
                    out owned);
                NativeResult.RequireSuccess(rc, nameof(vn_locale_canonical_language_utf8));
                return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : "en";
            }
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() =>
        vn_locale_destroy((long)handle) == (int)NativeStatus.Ok;
}
