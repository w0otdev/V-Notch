using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 naturally aligned POD structs, UTF-8 marshalling helpers, and M11 P/Invoke declarations backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M11Native
{
    internal const int WakeMessage = 0x8101;
    internal const uint SelectionFlagAutomaticWatching = 1u << 0;
    internal const uint SelectionFlagEnableShiftHook = 1u << 1;

    private const int Utf8StackThreshold = 512;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTranslationSubmitResult
    {
        internal ulong JobId;
        internal VnOwnedBytes CachedJson;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCustomModelImportRequest
    {
        internal nint PathUtf8;
        internal uint PathLen;
        internal uint PromptKind;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSelectionReaderConfigPod
    {
        internal nint PolicyJsonUtf8;
        internal uint PolicyLen;
        internal uint Flags;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSelectionReplaceRequest
    {
        internal ulong SelectionId;
        internal nint ReplacementUtf8;
        internal uint ReplacementLen;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTranslationOptionsV2
    {
        internal int ModelIdleMinutes;
        internal int CacheMinutes;
        internal int CacheEntries;
        internal int GpuLayers;
        internal int Threads;
        internal int BatchThreads;
        internal int ContextSize;
        internal int BatchSize;
        internal int OutputTokens;
        internal int TemperaturePercent;
        internal int TopPPercent;
        internal int TopK;
        internal int TimeoutSeconds;
        internal byte EnableHumanizer;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnUtf8PairReq
    {
        internal nint FirstUtf8;
        internal nint SecondUtf8;
        internal uint FirstLen;
        internal uint SecondLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnUtf8QuadReq
    {
        internal nint S0Utf8;
        internal nint S1Utf8;
        internal nint S2Utf8;
        internal nint S3Utf8;
        internal uint S0Len;
        internal uint S1Len;
        internal uint S2Len;
        internal uint S3Len;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSelectedPriceParseOut
    {
        internal VnOwnedBytes AmountUtf8;
        internal VnOwnedBytes CurrencyUtf8;
        internal byte AssumedCurrency;
        internal byte Ok;
        internal fixed byte Reserved[6];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCurrencyRateValidateReq
    {
        internal nint BaseUtf8;
        internal nint QuoteUtf8;
        internal nint SourceUtf8;
        internal nint TargetUtf8;
        internal uint BaseLen;
        internal uint QuoteLen;
        internal uint SourceLen;
        internal uint TargetLen;
        internal int RateDateDayNumber;
        internal int RateCheckedDayNumber;
        internal int TodayDayNumber;
        internal byte RateInBounds;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTranslationUriCheckReq
    {
        internal nint SchemeUtf8;
        internal nint HostUtf8;
        internal uint SchemeLen;
        internal uint HostLen;
        internal int UserInfoLen;
        internal byte IsDefaultPort;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnHardwareRecommendReq
    {
        internal double RamGiB;
        internal double VramGiB;
        internal int LogicalProcessors;
        internal int Reserved;
    }

    internal readonly record struct Utf8Quad(
        string? S0,
        string? S1 = null,
        string? S2 = null,
        string? S3 = null);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_engine_create(
        long session,
        byte* cfgJsonUtf8,
        uint cfgLen,
        long* outEngine);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_engine_destroy(long engine);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_configure(
        long engine,
        byte* optionsJsonUtf8,
        uint optionsLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_prepare(
        long engine,
        byte* modelIdUtf8,
        uint modelIdLen,
        ulong* outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_cache_lookup(
        long engine,
        byte* reqJsonUtf8,
        uint reqLen,
        VnOwnedBytes* outCachedJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_ensure_vulkan_runtime_v2(
        long engine,
        ulong* outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_translate(
        long engine,
        byte* reqJsonUtf8,
        uint reqLen,
        VnTranslationSubmitResult* outResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_summarize(
        long engine,
        byte* reqJsonUtf8,
        uint reqLen,
        ulong* outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_cancel(long engine, ulong jobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_release_idle(long engine, byte* outReleased);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_convert_currency(
        long engine,
        byte* reqJsonUtf8,
        uint reqLen,
        ulong* outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_model_download(
        long engine,
        byte* modelIdUtf8,
        uint modelIdLen,
        ulong* outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_model_import_custom(
        long engine,
        VnCustomModelImportRequest* req,
        VnOwnedBytes* outProfileJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_events_drain(
        long engine,
        uint maxEvents,
        VnOwnedBytes* outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selection_reader_create(
        long session,
        VnSelectionReaderConfigPod* cfg,
        long* outReader);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selection_reader_destroy(long reader);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selection_reader_set_options(
        long reader,
        VnSelectionReaderConfigPod* cfg);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selection_reader_request_manual(
        long reader,
        ulong* outVersion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selection_reader_replace(
        long reader,
        VnSelectionReplaceRequest* req,
        byte* outReplaced);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selection_reader_events_drain(
        long reader,
        uint maxEvents,
        VnOwnedBytes* outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_currency_supported_v2(byte* codeUtf8, uint codeLen, byte* outSupported);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_currency_decimal_places_v2(byte* curUtf8, uint curLen, int* outPlaces);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_currency_for_language_v2(byte* langUtf8, uint langLen, VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selected_price_has_conflicting_currency_v2(
        VnUtf8QuadReq* req,
        byte* outConflicting);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_selected_price_try_parse_v2(
        VnUtf8QuadReq* req,
        VnSelectedPriceParseOut* outParsed);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_currency_rate_validate_v2(
        VnCurrencyRateValidateReq* req,
        byte* outValid);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_transhardware_detect_ram_gib_v2(double* outRamGib);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_transhardware_fits_v2(double ramGib, int minRamGib, byte* outFits);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_transhardware_recommended_id_v2(
        VnHardwareRecommendReq* req,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_custom_translation_models_is_valid_id_v2(
        byte* idUtf8,
        uint idLen,
        byte* outValid);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_custom_translation_models_is_valid_sha256_hex_v2(
        byte* hashUtf8,
        uint hashLen,
        byte* outValid);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_model_store_is_allowed_uri_v2(
        VnTranslationUriCheckReq* req,
        byte* outAllowed);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_app_normalize_name_v2(
        byte* nameUtf8,
        uint nameLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_app_parse_joined_v2(
        byte* appsUtf8,
        uint appsLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_input_sanitize_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_input_is_keyboard_mash_v2(
        byte* textUtf8,
        uint textLen,
        byte* outResult);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_format_text_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_structured_contains_emoji_v2(
        byte* elemUtf8,
        uint elemLen,
        byte* outContains);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_structured_find_shortcodes_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_structured_has_letter_outside_shortcodes_v2(
        byte* textUtf8,
        uint textLen,
        byte* outHasLetter);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_structured_normalize_social_icons_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_structured_classify_v2(
        byte* textUtf8,
        uint textLen,
        uint mode,
        byte* outFlag);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_structured_eval_pair_v2(
        VnUtf8PairReq* req,
        uint mode,
        byte* outFlag);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_lang_detect_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_lang_detect_for_passthrough_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_lang_analyze_v2(
        byte* textUtf8,
        uint textLen,
        VnOwnedBytes* outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_translation_model_store_fs_op_v2(
        uint op,
        byte* reqJsonUtf8,
        uint reqLen,
        byte* outFlag);

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal delegate T Utf8PairFunc<out T>(ReadOnlySpan<byte> firstUtf8, ReadOnlySpan<byte> secondUtf8);

    internal delegate T Utf8QuadFunc<out T>(
        ReadOnlySpan<byte> s0Utf8,
        ReadOnlySpan<byte> s1Utf8,
        ReadOnlySpan<byte> s2Utf8,
        ReadOnlySpan<byte> s3Utf8);

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        byte[]? rented = null;
        try
        {
            Span<byte> buf = EncodeUtf8(text, ref rented, stackalloc byte[Utf8StackThreshold]);
            return callback(buf);
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal static T WithUtf8Pair<T>(string? first, string? second, Utf8PairFunc<T> callback)
    {
        byte[]? r0 = null;
        byte[]? r1 = null;
        try
        {
            Span<byte> b0 = EncodeUtf8(first, ref r0, stackalloc byte[Utf8StackThreshold]);
            Span<byte> b1 = EncodeUtf8(second, ref r1, stackalloc byte[Utf8StackThreshold]);
            return callback(b0, b1);
        }
        finally
        {
            ReturnRented(r0);
            ReturnRented(r1);
        }
    }

    internal static T WithUtf8Quad<T>(in Utf8Quad inputs, Utf8QuadFunc<T> callback)
    {
        byte[]? r0 = null;
        byte[]? r1 = null;
        byte[]? r2 = null;
        byte[]? r3 = null;
        try
        {
            Span<byte> b0 = EncodeUtf8(inputs.S0, ref r0, stackalloc byte[Utf8StackThreshold]);
            Span<byte> b1 = EncodeUtf8(inputs.S1, ref r1, stackalloc byte[Utf8StackThreshold]);
            Span<byte> b2 = EncodeUtf8(inputs.S2, ref r2, stackalloc byte[Utf8StackThreshold]);
            Span<byte> b3 = EncodeUtf8(inputs.S3, ref r3, stackalloc byte[Utf8StackThreshold]);
            return callback(b0, b1, b2, b3);
        }
        finally
        {
            ReturnRented(r0);
            ReturnRented(r1);
            ReturnRented(r2);
            ReturnRented(r3);
        }
    }

    internal static string CopyOwnedUtf8AndFree(ref VnOwnedBytes owned)
    {
        try
        {
            ReadOnlySpan<byte> span = owned.AsSpan();
            return span.IsEmpty ? string.Empty : Encoding.UTF8.GetString(span);
        }
        finally
        {
            owned.Free();
        }
    }

    private static Span<byte> EncodeUtf8(string? text, ref byte[]? rented, Span<byte> stackBuf)
    {
        if (string.IsNullOrEmpty(text))
        {
            return Span<byte>.Empty;
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        Span<byte> buf = maxBytes > stackBuf.Length
            ? (rented = ArrayPool<byte>.Shared.Rent(maxBytes))
            : stackBuf;
        int written = Encoding.UTF8.GetBytes(text, buf);
        return buf[..written];
    }

    private static void ReturnRented(byte[]? rented)
    {
        if (rented is not null)
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static (int Status, bool Flag) RunModelStoreFsOp(uint op, string requestJson) =>
        WithUtf8(requestJson, utf8 =>
        {
            byte flag = 0;
            int rc;
            fixed (byte* p = utf8)
            {
                rc = vn_translation_model_store_fs_op_v2(op, p, (uint)utf8.Length, &flag);
            }

            return (rc, flag != 0);
        });
}
