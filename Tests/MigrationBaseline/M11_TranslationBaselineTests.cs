using System.Buffers.Binary;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Windows;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M11_TranslationBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnTranslationCancelled = -20;
    private const int VnTranslationLanguage = -21;
    private const int VnTranslationRuntime = -22;
    private const int VnTranslationModel = -23;
    private const int VnTranslationLength = -24;

    private readonly string _tempRoot;

    public M11_TranslationBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m11-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m11-translation", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m11-translation.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    // =========================================================================
    // Native ABI structs & P/Invoke declarations
    // =========================================================================

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnWeekdaySpan
    {
        public int Index;
        public int Length;
        public int Day;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnTextFactSpan
    {
        public int Offset;
        public int Length;
        public int TrimmedLength;
        public byte IsNumeric;
        public byte IsIdiomaticOne;
        public byte IsEntity;
        public byte Reserved;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSubTextSlice
    {
        public int Offset;
        public int Length;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnJsonBoundaryState
    {
        public byte Quoted;
        public byte Escaped;
        public byte Started;
        public int Depth;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnShiftTapState
    {
        public uint HeldKey;
        public uint DownTime;
        public uint LastTap;
        public uint LastShiftEvent;
        public uint LastOtherEvent;
        public nint Window;
        public byte HasTap;
        public byte SecondTap;
        public byte WaitingForQuiet;
        public byte HasOtherEvent;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnTranslationOptions
    {
        public int ModelIdleMinutes;
        public int CacheMinutes;
        public int CacheEntries;
        public int GpuLayers;
        public int Threads;
        public int BatchThreads;
        public int ContextSize;
        public int BatchSize;
        public int OutputTokens;
        public int TemperaturePercent;
        public int TopPPercent;
        public int TopK;
        public int TimeoutSeconds;
        public byte EnableHumanizer;
    }

    // Currency & SelectedPrice
    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_currency_supported(ReadOnlySpan<char> codePtr, int codeLen, out byte outSupported);

    [LibraryImport(NativeAbi.LibraryName, EntryPoint = "vn_currency_supported")]
    private static unsafe partial int vn_currency_supported_raw(char* codePtr, int codeLen, byte* outSupported);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_currency_decimal_places(ReadOnlySpan<char> currencyPtr, int currencyLen, out int outPlaces);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_currency_for_language(ReadOnlySpan<char> langPtr, int langLen, Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_currency_resolve_token(
        ReadOnlySpan<char> tokenPtr, int tokenLen,
        ReadOnlySpan<char> sourcePtr, int sourceLen,
        ReadOnlySpan<char> localDollarPtr, int localDollarLen,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_currency_normalize_amount(
        ReadOnlySpan<char> valuePtr, int valueLen,
        ReadOnlySpan<char> currencyPtr, int currencyLen,
        Span<char> outBuf, int outCap, out int outLen, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_selected_price_has_conflicting_currency(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> sourcePtr, int sourceLen,
        ReadOnlySpan<char> localDollarPtr, int localDollarLen,
        out byte outConflicting);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_selected_price_try_parse(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> sourcePtr, int sourceLen,
        ReadOnlySpan<char> localDollarPtr, int localDollarLen,
        ReadOnlySpan<char> overridePtr, int overrideLen,
        Span<char> outAmountBuf, int amountCap, out int outAmountLen,
        Span<char> outCurrencyBuf, int currencyCap, out int outCurrencyLen,
        out byte outAssumedCurrency, out byte outOk);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_currency_rate_validate(
        ReadOnlySpan<char> basePtr, int baseLen,
        ReadOnlySpan<char> quotePtr, int quoteLen,
        ReadOnlySpan<char> srcPtr, int srcLen,
        ReadOnlySpan<char> tgtPtr, int tgtLen,
        byte rateInBounds, int rateDateDayNumber, int rateCheckedDayNumber, int todayDayNumber,
        out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, EntryPoint = "vn_currency_rate_validate")]
    private static unsafe partial int vn_currency_rate_validate_raw(
        char* basePtr, int baseLen, char* quotePtr, int quoteLen,
        char* srcPtr, int srcLen, char* tgtPtr, int tgtLen,
        byte rateInBounds, int rateDateDayNumber, int rateCheckedDayNumber, int todayDayNumber,
        byte* outValid);

    // Date, Fact Scanner, Text Integrity, Meaning Integrity, Structured Text, Text Formatting
    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_date_preserves_weekdays(
        ReadOnlySpan<char> origPtr, int origLen,
        ReadOnlySpan<char> srcPtr, int srcLen,
        ReadOnlySpan<char> transPtr, int transLen,
        ReadOnlySpan<char> tgtPtr, int tgtLen,
        out byte outPreserved);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_date_extract_weekdays(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> langPtr, int langLen,
        byte sortByIndex,
        Span<VnWeekdaySpan> outSpans, int outCap, out int outCount);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_integrity_extract_facts(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<VnTextFactSpan> outSpans, int spanCap, out int outCount);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_integrity_inspect(
        ReadOnlySpan<char> sourcePtr, int sourceLen,
        ReadOnlySpan<char> translatedPtr, int translatedLen,
        out byte outLiteralsPreserved, out byte outProtectedPreserved);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_has_unresolved_placeholder(
        ReadOnlySpan<char> sourcePtr, int sourceLen,
        ReadOnlySpan<char> translatedPtr, int translatedLen,
        out byte outResult);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_clean_text(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_is_clear_statement(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> resolvedSourcePtr, int resolvedSourceLen,
        out byte outResult);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_preserves_statement(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> resolvedSourcePtr, int resolvedSourceLen,
        ReadOnlySpan<char> translatedPtr, int translatedLen,
        out byte outResult);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_english_statement_subject(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> resolvedSourcePtr, int resolvedSourceLen,
        ReadOnlySpan<char> targetPtr, int targetLen,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_structured_contains_emoji(
        ReadOnlySpan<char> elemPtr, int elemLen, out byte outContains);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_structured_find_shortcodes(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<VnSubTextSlice> outSlices, int sliceCap, out int outCount);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_structured_has_letter_outside_shortcodes(
        ReadOnlySpan<char> textPtr, int textLen, out byte outHasLetter);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_format_text(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<char> outBuf, int outCap, out int outLen);

    // Glossary, Prompts, Languages, Input
    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_glossary_find(
        ReadOnlySpan<char> textPtr, int textLen,
        ReadOnlySpan<char> srcPtr, int srcLen,
        Span<char> outSrcBuf, int outSrcCap, out int outSrcLen,
        Span<char> outMeaningBuf, int outMeaningCap, out int outMeaningLen,
        out byte outFound);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_transprompts_is_hunyuan_supported(
        ReadOnlySpan<char> source, int sourceLen,
        ReadOnlySpan<char> target, int targetLen,
        out byte outSupported);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_transprompts_sanitize_control_tokens(
        ReadOnlySpan<char> text, int textLen,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_lang_has_at_least_letters(
        ReadOnlySpan<char> textPtr, int textLen, int minimum, out byte outHas);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_lang_detect_unambiguous_script(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_lang_split_passthrough_sentences(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<VnSubTextSlice> outSlices, int sliceCap, out int outCount);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_input_sanitize(
        ReadOnlySpan<char> textPtr, int textLen,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_input_is_keyboard_mash(
        ReadOnlySpan<char> textPtr, int textLen, out byte outResult);

    // Qwen parser, JSON boundary, Qwen engine helpers, Lite ABI
    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_qwen_translation_try_read_output(
        ReadOnlySpan<char> jsonPtr, int jsonLen,
        Span<char> outBuf, int outCap, out int outLen, out byte outOk);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_json_boundary_append(
        ref VnJsonBoundaryState state,
        ReadOnlySpan<char> chunkPtr, int chunkLen, out byte outCompleted);

    [LibraryImport(NativeAbi.LibraryName, EntryPoint = "vn_json_boundary_append")]
    private static unsafe partial int vn_json_boundary_append_raw(
        VnJsonBoundaryState* state, char* chunkPtr, int chunkLen, byte* outCompleted);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_qwen_engine_requires_new_context(
        int beforeThreads, int afterThreads,
        int beforeBatchThreads, int afterBatchThreads,
        int beforeContextSize, int afterContextSize,
        int beforeBatchSize, int afterBatchSize,
        out byte outRequiresNew);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_qwen_engine_compute_output_budget(
        int contextSize, int usedTokens, int reserveTokens, int inputTokens, int maxOutputTokens,
        out int outBudget, out byte outOk);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_qwen_engine_compute_trim_stop_sequence_end(
        ReadOnlySpan<char> output, int outputLen, out int outEnd);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_lite_open(
        ReadOnlySpan<char> root, int length, int threads, out long handle);

    [LibraryImport(NativeAbi.LibraryName, EntryPoint = "vn_translation_lite_open")]
    private static unsafe partial int vn_translation_lite_open_raw(
        char* root, int length, int threads, long* handle);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_lite_translate(
        long handle, ReadOnlySpan<char> text, int length,
        ReadOnlySpan<char> target, int targetLength,
        nint cancel, nint state,
        Span<char> output, int capacity, out int written);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_translation_lite_close(long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_translation_lite_set_natural(long handle, byte enabled);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_translation_lite_release_idle(long handle, int idleMinutes, out byte released);

    // Hardware, Options, Local cache, Custom models, Model store, App policy, Selection, Shift shortcut
    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_transhardware_detect_ram_gib(out double outRamGib);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_transhardware_fits(double ramGib, int minRamGib, out byte outFits);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_transhardware_recommended_id(
        double ramGib, double vramGib, int logicalProcessors,
        Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_transoptions_can_reuse_cached(
        in VnTranslationOptions current, in VnTranslationOptions previous, out byte outCanReuse);

    [LibraryImport(NativeAbi.LibraryName, EntryPoint = "vn_transoptions_can_reuse_cached")]
    private static unsafe partial int vn_transoptions_can_reuse_cached_raw(
        VnTranslationOptions* current, VnTranslationOptions* previous, byte* outCanReuse);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_local_translation_should_cache_result(
        byte literalsPreserved, byte weekdaysPreserved, int cacheEntries, out byte outShouldCache);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_local_translation_is_cache_entry_expired(
        long expiresUtcTicks, long nowUtcTicks, out byte outExpired);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_custom_translation_models_is_valid_id(
        ReadOnlySpan<char> id, int idLen, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_custom_translation_models_is_valid_sha256_hex(
        ReadOnlySpan<char> hash, int hashLen, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_custom_translation_models_is_split_gguf_file_name(
        ReadOnlySpan<char> fileName, int fileNameLen, out byte outIsSplit);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_custom_translation_models_validate_gguf_header(
        ReadOnlySpan<byte> header, int headerLen, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_model_store_is_allowed_uri(
        ReadOnlySpan<char> schemePtr, int schemeLen, int userInfoLen, byte isDefaultPort,
        ReadOnlySpan<char> hostPtr, int hostLen, out byte outAllowed);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_runtime_is_allowed_uri(
        ReadOnlySpan<char> schemePtr, int schemeLen, int userInfoLen, byte isDefaultPort,
        ReadOnlySpan<char> hostPtr, int hostLen, out byte outAllowed);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_app_normalize_name(
        ReadOnlySpan<char> namePtr, int nameLen, out int outTrimmedLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_app_parse_joined(
        ReadOnlySpan<char> appsPtr, int appsLen, Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_native_selection_is_edit(ReadOnlySpan<char> name, int nameLen, out byte outRes);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_native_selection_is_scintilla(ReadOnlySpan<char> name, int nameLen, out byte outRes);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_native_selection_is_combobox(ReadOnlySpan<char> name, int nameLen, out byte outRes);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_native_selection_is_listbox(ReadOnlySpan<char> name, int nameLen, out byte outRes);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_native_selection_resolve_range(
        int rawStart, int rawEnd, long packedSelection, out int outStart, out int outEnd, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_selection_text_reader_needs_sanitization(
        ReadOnlySpan<char> part, int partLen, out byte outNeeds);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_selection_text_reader_sanitize(
        ReadOnlySpan<char> part, int partLen, Span<char> outBuf, int outCap, out int outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_selection_text_reader_valid_bounds(
        byte isEmpty, double x, double y, double width, double height, out byte outValid);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_selection_can_send_unicode_input(
        ReadOnlySpan<char> text, int textLen, out byte outCanSend);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_selection_read(
        nint hwnd, ReadOnlySpan<int> eventId, int eventIdLength, nint focusHwnd, long previousHandle,
        byte manual, byte allowSelf, int limit,
        Span<char> text, int capacity, out int length,
        Span<double> rectangle, out byte protectedInput, out byte editable, out byte truncated, out long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_selection_close(long handle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_selection_same(long first, long second, out byte equal);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_selection_prepare_replace(
        long handle, ReadOnlySpan<char> expected, int expectedLength,
        ReadOnlySpan<char> replacement, int replacementLength, nint cancellation, out int outcome);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_transshift_reset(ref VnShiftTapState state);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_transshift_process(
        ref VnShiftTapState state, uint key, byte down, uint time, nint window, byte blocked, out byte outTriggered);

    // =========================================================================
    // 1. Currency & SelectedPrice golden dataset + boundary tests
    // =========================================================================

    [Fact]
    public void CurrencyAndSelectedPrice_MatchGoldenDataset()
    {
        using var doc = LoadGoldenJson("currency-and-price-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("supportedCodes").EnumerateArray())
        {
            string code = item.GetProperty("code").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_currency_supported(code.AsSpan(), code.Length, out byte actual));
            Assert.Equal(expected, actual != 0);
            Assert.Equal(expected, TranslationCurrencies.Supported(code));
        }

        foreach (var item in root.GetProperty("decimalPlaces").EnumerateArray())
        {
            string currency = item.GetProperty("currency").GetString()!;
            int expected = item.GetProperty("expected").GetInt32();
            Assert.Equal(VnOk, vn_currency_decimal_places(currency.AsSpan(), currency.Length, out int actual));
            Assert.Equal(expected, actual);
            Assert.Equal(expected, TranslationCurrencies.DecimalPlaces(currency));
        }

        Span<char> langBuf = stackalloc char[16];
        foreach (var item in root.GetProperty("forLanguage").EnumerateArray())
        {
            string lang = item.GetProperty("language").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_currency_for_language(lang.AsSpan(), lang.Length, langBuf, langBuf.Length, out int outLen));
            Assert.Equal(expected, new string(langBuf[..outLen]));
            Assert.Equal(expected.Length == 0 ? null : expected, TranslationCurrencies.ForLanguage(lang));
        }

        Span<char> tokBuf = stackalloc char[16];
        foreach (var item in root.GetProperty("resolveToken").EnumerateArray())
        {
            string token = item.GetProperty("token").GetString()!;
            string source = item.GetProperty("source").GetString()!;
            string localDollar = item.GetProperty("localDollar").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_currency_resolve_token(
                token.AsSpan(), token.Length,
                source.AsSpan(), source.Length,
                localDollar.AsSpan(), localDollar.Length,
                tokBuf, tokBuf.Length, out int outLen));
            Assert.Equal(expected, new string(tokBuf[..outLen]));
        }

        Span<char> amtBuf = stackalloc char[140];
        foreach (var item in root.GetProperty("normalizeAmount").EnumerateArray())
        {
            string val = item.GetProperty("value").GetString()!;
            string cur = item.GetProperty("currency").GetString()!;
            bool expectedValid = item.GetProperty("valid").GetBoolean();
            string expectedNorm = item.GetProperty("normalized").GetString()!;
            Assert.Equal(VnOk, vn_currency_normalize_amount(
                val.AsSpan(), val.Length, cur.AsSpan(), cur.Length,
                amtBuf, amtBuf.Length, out int outLen, out byte valid));
            Assert.Equal(expectedValid, valid != 0);
            Assert.Equal(expectedNorm, new string(amtBuf[..outLen]));
        }

        foreach (var item in root.GetProperty("conflictingCurrency").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string source = item.GetProperty("source").GetString()!;
            string localDollar = item.GetProperty("localDollar").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_selected_price_has_conflicting_currency(
                text.AsSpan(), text.Length,
                source.AsSpan(), source.Length,
                localDollar.AsSpan(), localDollar.Length,
                out byte conflicting));
            Assert.Equal(expected, conflicting != 0);
        }

        Span<char> curBuf = stackalloc char[8];
        foreach (var item in root.GetProperty("tryParse").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string source = item.GetProperty("source").GetString()!;
            string localDollar = item.GetProperty("localDollar").GetString()!;
            string ov = item.GetProperty("override").GetString()!;
            bool expectedOk = item.GetProperty("ok").GetBoolean();
            string expectedAmt = item.GetProperty("amount").GetString()!;
            string expectedCur = item.GetProperty("currency").GetString()!;
            bool expectedAssumed = item.GetProperty("assumed").GetBoolean();

            Assert.Equal(VnOk, vn_selected_price_try_parse(
                text.AsSpan(), text.Length,
                source.AsSpan(), source.Length,
                localDollar.AsSpan(), localDollar.Length,
                ov.AsSpan(), ov.Length,
                amtBuf, amtBuf.Length, out int amtLen,
                curBuf, curBuf.Length, out int curLen,
                out byte assumed, out byte ok));

            Assert.Equal(expectedOk, ok != 0);
            Assert.Equal(expectedAmt, new string(amtBuf[..amtLen]));
            Assert.Equal(expectedCur, new string(curBuf[..curLen]));
            Assert.Equal(expectedAssumed, assumed != 0);
        }

        foreach (var item in root.GetProperty("rateWindow").EnumerateArray())
        {
            string b = item.GetProperty("base").GetString()!;
            string q = item.GetProperty("quote").GetString()!;
            string s = item.GetProperty("src").GetString()!;
            string t = item.GetProperty("tgt").GetString()!;
            byte inBounds = item.GetProperty("inBounds").GetBoolean() ? (byte)1 : (byte)0;
            int dateDay = item.GetProperty("dateDay").GetInt32();
            int checkedDay = item.GetProperty("checkedDay").GetInt32();
            int todayDay = item.GetProperty("todayDay").GetInt32();
            bool expected = item.GetProperty("valid").GetBoolean();

            Assert.Equal(VnOk, vn_currency_rate_validate(
                b.AsSpan(), b.Length, q.AsSpan(), q.Length,
                s.AsSpan(), s.Length, t.AsSpan(), t.Length,
                inBounds, dateDay, checkedDay, todayDay, out byte valid));
            Assert.Equal(expected, valid != 0);
        }
    }

    [Fact]
    public unsafe void CurrencyAndSelectedPrice_ErrorAndBoundaryPaths()
    {
        Assert.Equal(VnErrInvalidArg, vn_currency_supported_raw(null, 0, null));
        Assert.Equal(VnErrInvalidArg, vn_currency_rate_validate_raw(null, 0, null, 0, null, 0, null, 0, 1, 0, 0, 0, null));

        // Buffer too small on vn_currency_for_language & vn_currency_resolve_token
        Span<char> tiny = stackalloc char[1];
        Assert.Equal(VnErrBufferTooSmall, vn_currency_for_language("vi".AsSpan(), 2, tiny, tiny.Length, out int langNeed));
        Assert.Equal(3, langNeed);

        Assert.Equal(VnErrBufferTooSmall, vn_currency_resolve_token("€".AsSpan(), 1, "en".AsSpan(), 2, Span<char>.Empty, 0, tiny, tiny.Length, out int tokNeed));
        Assert.Equal(3, tokNeed);

        // Buffer too small on vn_selected_price_try_parse
        Span<char> smallAmt = stackalloc char[2];
        Span<char> smallCur = stackalloc char[2];
        Assert.Equal(VnErrBufferTooSmall, vn_selected_price_try_parse(
            "US$123.45".AsSpan(), 9, "auto".AsSpan(), 4, Span<char>.Empty, 0, Span<char>.Empty, 0,
            smallAmt, smallAmt.Length, out int amtNeed,
            smallCur, smallCur.Length, out int curNeed,
            out byte assumed, out byte ok));
        Assert.Equal(6, amtNeed);
        Assert.Equal(3, curNeed);
        Assert.Equal(0, assumed);
        Assert.Equal(0, ok);

        // Negative lengths -> VN_ERR_INVALID_ARG
        Assert.Equal(VnErrInvalidArg, vn_selected_price_try_parse(
            "US$10".AsSpan(), -1, "auto".AsSpan(), 4, Span<char>.Empty, 0, Span<char>.Empty, 0,
            smallAmt, smallAmt.Length, out _, smallCur, smallCur.Length, out _, out _, out _));

        Assert.Equal(VnErrInvalidArg, vn_selected_price_has_conflicting_currency(
            "US$10".AsSpan(), -1, "auto".AsSpan(), 4, Span<char>.Empty, 0, out _));

        // > 128 chars rejected cleanly without failing
        string hugePrice = "USD " + new string('1', 126);
        Assert.False(TranslationCurrencies.TryParse(hugePrice, "auto", out _));
        Assert.Equal("auto", TranslationCurrencies.Normalize("INVALID"));
        Assert.True(TranslationCurrencies.HasUnresolvedSymbol("¥100", "en"));
        Assert.False(TranslationCurrencies.HasUnresolvedSymbol("$100 CAD", "en"));
    }

    [Fact]
    public async Task CurrencyRateService_OfflineCacheAndValidationPaths()
    {
        string dir = CreateSubDir("currency-cache");
        var now = new DateTimeOffset(2026, 11, 20, 12, 0, 0, TimeSpan.Zero);
        var privacy = new NetworkPrivacy();
        privacy.Apply(new NotchSettings { EnableLocalOnlyMode = true });

        int calls = 0;
        using var client = new HttpClient(new StubHttpMessageHandler(_ =>
        {
            Interlocked.Increment(ref calls);
            return new HttpResponseMessage(HttpStatusCode.InternalServerError);
        }));

        var service = new CurrencyRateService(client, privacy, dir, () => now);

        // Same-currency fast path works offline with zero calls
        var same = await service.ConvertAsync(new SelectedPrice(12.34m, "USD"), "USD", CancellationToken.None);
        Assert.Equal(12.34m, same.Amount);
        Assert.Null(same.Rate);
        Assert.False(same.Cached);
        Assert.Equal(0, calls);

        // Invalid currency / out-of-range amount
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.ConvertAsync(new SelectedPrice(-1m, "USD"), "VND", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.ConvertAsync(new SelectedPrice(1_000_000_000_000_001m, "USD"), "VND", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.ConvertAsync(new SelectedPrice(10m, "ZZZ"), "VND", CancellationToken.None));

        // Write offline cache for today -> hit with Cached = false (Checked == today)
        var todayRate = new CurrencyRate("USD", "VND", 25000m, DateOnly.FromDateTime(now.DateTime), DateOnly.FromDateTime(now.DateTime));
        await File.WriteAllTextAsync(Path.Combine(dir, "USD-VND.json"), JsonSerializer.Serialize(todayRate));
        var freshFromDisk = await service.ConvertAsync(new SelectedPrice(2m, "USD"), "VND", CancellationToken.None);
        Assert.Equal(50000m, freshFromDisk.Amount);
        Assert.False(freshFromDisk.Cached);
        Assert.Equal(0, calls);

        // Advance 2 days in local-only mode -> stale-but-valid cache returns Cached = true
        now = now.AddDays(2);
        var offlineFallback = await new CurrencyRateService(client, privacy, dir, () => now)
            .ConvertAsync(new SelectedPrice(3m, "USD"), "VND", CancellationToken.None);
        Assert.Equal(75000m, offlineFallback.Amount);
        Assert.True(offlineFallback.Cached);
        Assert.Equal(0, calls);

        // Advance beyond 7-day window -> expired, throws translation.currencyUnavailable
        now = now.AddDays(6);
        var ex = await Assert.ThrowsAsync<TranslationException>(() =>
            new CurrencyRateService(client, privacy, dir, () => now)
                .ConvertAsync(new SelectedPrice(1m, "USD"), "VND", CancellationToken.None));
        Assert.Equal("translation.currencyUnavailable", ex.MessageKey);

        // Malformed & oversized (>16KB) cache files are ignored cleanly
        await File.WriteAllTextAsync(Path.Combine(dir, "EUR-USD.json"), "{broken json");
        await File.WriteAllTextAsync(Path.Combine(dir, "GBP-USD.json"), new string(' ', 20000));
        await Assert.ThrowsAsync<TranslationException>(() =>
            new CurrencyRateService(client, privacy, dir, () => now)
                .ConvertAsync(new SelectedPrice(1m, "EUR"), "USD", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            new CurrencyRateService(client, privacy, dir, () => now)
                .ConvertAsync(new SelectedPrice(1m, "GBP"), "USD", CancellationToken.None));
    }

    // =========================================================================
    // 2. Date Integrity, Fact Scanner, Meaning Integrity, Text Integrity,
    //    Structured Text & Text Formatting golden + boundary tests
    // =========================================================================

    [Fact]
    public void DateFactMeaningTextStructuredAndFormatting_MatchGoldenDataset()
    {
        using var doc = LoadGoldenJson("integrity-and-formatting-cases.json");
        var root = doc.RootElement;

        // Date extract
        Span<VnWeekdaySpan> spanBuf = stackalloc VnWeekdaySpan[32];
        foreach (var item in root.GetProperty("dateExtract").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string lang = item.GetProperty("lang").GetString()!;
            int[] expectedSorted = item.GetProperty("sortedDays").EnumerateArray().Select(e => e.GetInt32()).ToArray();
            int[] expectedUnsorted = item.GetProperty("unsortedDays").EnumerateArray().Select(e => e.GetInt32()).ToArray();

            Assert.Equal(VnOk, vn_translation_date_extract_weekdays(
                text.AsSpan(), text.Length, lang.AsSpan(), lang.Length, 1, spanBuf, spanBuf.Length, out int sCount));
            Assert.Equal(expectedSorted, spanBuf[..sCount].ToArray().Select(s => s.Day).ToArray());

            Assert.Equal(VnOk, vn_translation_date_extract_weekdays(
                text.AsSpan(), text.Length, lang.AsSpan(), lang.Length, 0, spanBuf, spanBuf.Length, out int uCount));
            Assert.Equal(expectedUnsorted, spanBuf[..uCount].ToArray().Select(s => s.Day).ToArray());
        }

        // Date preserves
        foreach (var item in root.GetProperty("datePreserves").EnumerateArray())
        {
            string orig = item.GetProperty("orig").GetString()!;
            string src = item.GetProperty("src").GetString()!;
            string trans = item.GetProperty("trans").GetString()!;
            string tgt = item.GetProperty("tgt").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();

            Assert.Equal(VnOk, vn_translation_date_preserves_weekdays(
                orig.AsSpan(), orig.Length, src.AsSpan(), src.Length,
                trans.AsSpan(), trans.Length, tgt.AsSpan(), tgt.Length, out byte preserved));
            Assert.Equal(expected, preserved != 0);
        }

        // Fact scanner
        Span<VnTextFactSpan> factBuf = stackalloc VnTextFactSpan[32];
        foreach (var item in root.GetProperty("factScanner").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            var expectedFacts = item.GetProperty("expectedFacts").EnumerateArray().ToArray();

            Assert.Equal(VnOk, vn_translation_integrity_extract_facts(
                text.AsSpan(), text.Length, factBuf, factBuf.Length, out int count));
            Assert.Equal(expectedFacts.Length, count);

            for (int i = 0; i < count; i++)
            {
                var f = factBuf[i];
                var e = expectedFacts[i];
                Assert.Equal(e.GetProperty("val").GetString(), text.Substring(f.Offset, f.Length));
                Assert.Equal(e.GetProperty("trimmed").GetString(), text.Substring(f.Offset, f.TrimmedLength));
                Assert.Equal(e.GetProperty("numeric").GetBoolean(), f.IsNumeric != 0);
                Assert.Equal(e.GetProperty("idiomaticOne").GetBoolean(), f.IsIdiomaticOne != 0);
                Assert.Equal(e.GetProperty("entity").GetBoolean(), f.IsEntity != 0);
            }
        }

        // Fact inspect
        foreach (var item in root.GetProperty("factInspect").EnumerateArray())
        {
            string src = item.GetProperty("src").GetString()!;
            string dst = item.GetProperty("dst").GetString()!;
            bool expLit = item.GetProperty("literalsPreserved").GetBoolean();
            bool expProt = item.GetProperty("protectedPreserved").GetBoolean();

            Assert.Equal(VnOk, vn_translation_integrity_inspect(
                src.AsSpan(), src.Length, dst.AsSpan(), dst.Length, out byte lit, out byte prot));
            Assert.Equal(expLit, lit != 0);
            Assert.Equal(expProt, prot != 0);
        }

        // Meaning integrity
        Span<char> subjBuf = stackalloc char[16];
        foreach (var item in root.GetProperty("meaningIntegrity").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string src = item.GetProperty("src").GetString()!;
            string tgt = item.GetProperty("tgt").GetString()!;
            bool isClear = item.GetProperty("isClear").GetBoolean();
            string expectedSubj = item.GetProperty("subject").GetString()!;
            string validTrans = item.GetProperty("validTrans").GetString()!;
            string invalidTrans = item.GetProperty("invalidTrans").GetString()!;

            Assert.Equal(VnOk, vn_translation_is_clear_statement(
                text.AsSpan(), text.Length, src.AsSpan(), src.Length, out byte clearActual));
            Assert.Equal(isClear, clearActual != 0);

            Assert.Equal(VnOk, vn_translation_english_statement_subject(
                text.AsSpan(), text.Length, src.AsSpan(), src.Length, tgt.AsSpan(), tgt.Length,
                subjBuf, subjBuf.Length, out int subjLen));
            Assert.Equal(expectedSubj, new string(subjBuf[..subjLen]));

            Assert.Equal(VnOk, vn_translation_preserves_statement(
                text.AsSpan(), text.Length, src.AsSpan(), src.Length,
                validTrans.AsSpan(), validTrans.Length, out byte validOk));
            Assert.Equal(1, validOk);

            if (!string.IsNullOrEmpty(invalidTrans))
            {
                Assert.Equal(VnOk, vn_translation_preserves_statement(
                    text.AsSpan(), text.Length, src.AsSpan(), src.Length,
                    invalidTrans.AsSpan(), invalidTrans.Length, out byte invalidOk));
                Assert.Equal(0, invalidOk);
            }
        }

        // Text integrity: unresolved placeholders & cleanText
        var textIntegrity = root.GetProperty("textIntegrity");
        foreach (var item in textIntegrity.GetProperty("unresolvedPlaceholders").EnumerateArray())
        {
            string src = item.GetProperty("src").GetString()!;
            string dst = item.GetProperty("dst").GetString()!;
            bool expected = item.GetProperty("unresolved").GetBoolean();
            Assert.Equal(VnOk, vn_translation_has_unresolved_placeholder(
                src.AsSpan(), src.Length, dst.AsSpan(), dst.Length, out byte actual));
            Assert.Equal(expected, actual != 0);
        }

        Span<char> cleanBuf = stackalloc char[128];
        foreach (var item in textIntegrity.GetProperty("cleanText").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_translation_clean_text(
                input.AsSpan(), input.Length, cleanBuf, cleanBuf.Length, out int cleanLen));
            Assert.Equal(expected, new string(cleanBuf[..cleanLen]));
        }

        // Structured text
        var structured = root.GetProperty("structuredText");
        foreach (var item in structured.GetProperty("containsEmoji").EnumerateArray())
        {
            string input = item.TryGetProperty("inputCodeUnits", out var codeUnits)
                ? new string(codeUnits.EnumerateArray().Select(c => (char)c.GetUInt16()).ToArray())
                : item.GetProperty("input").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_translation_structured_contains_emoji(
                input.AsSpan(), input.Length, out byte actual));
            Assert.Equal(expected, actual != 0);
        }

        Span<VnSubTextSlice> scBuf = stackalloc VnSubTextSlice[16];
        foreach (var item in structured.GetProperty("shortcodes").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string[] expectedCodes = item.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            bool expectedLetter = item.GetProperty("hasLetterOutside").GetBoolean();

            Assert.Equal(VnOk, vn_translation_structured_find_shortcodes(
                input.AsSpan(), input.Length, scBuf, scBuf.Length, out int scCount));
            string[] actualCodes = scBuf[..scCount].ToArray().Select(s => input.Substring(s.Offset, s.Length)).ToArray();
            Assert.Equal(expectedCodes, actualCodes);

            Assert.Equal(VnOk, vn_translation_structured_has_letter_outside_shortcodes(
                input.AsSpan(), input.Length, out byte hasLetter));
            Assert.Equal(expectedLetter, hasLetter != 0);
        }

        // Text formatting
        Span<char> fmtBuf = stackalloc char[512];
        foreach (var item in root.GetProperty("textFormatting").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_translation_format_text(
                input.AsSpan(), input.Length, fmtBuf, fmtBuf.Length, out int fmtLen));
            Assert.Equal(expected, new string(fmtBuf[..fmtLen]));
            Assert.Equal(expected, TranslationTextFormatting.Format(input));
        }
    }

    [Fact]
    public void DateTextIntegrityAndStructured_ProtectRestoreAndErrorPaths()
    {
        // StructuredText social icons & passthrough
        string fbIcon = "[😀](https://scontent.xx.fbcdn.net/images/emoji.php/v9/t1/1/16/1f600.png)";
        Assert.Equal("😀", TranslationStructuredText.NormalizeSocialIcons(fbIcon));
        Assert.True(TranslationStructuredText.IsOnlyIcons("😀 ☀"));
        Assert.False(TranslationStructuredText.IsOnlyIcons("😀 hello"));
        Assert.True(TranslationStructuredText.HasMarkdown("**bold**"));
        Assert.False(TranslationStructuredText.HasMarkdown("plain text"));

        // Buffer too small checks across native helpers
        Span<VnWeekdaySpan> tinySpan = stackalloc VnWeekdaySpan[1];
        Assert.Equal(VnErrBufferTooSmall, vn_translation_date_extract_weekdays(
            "Monday Friday".AsSpan(), 13, "en".AsSpan(), 2, 1, tinySpan, tinySpan.Length, out int dayCount));
        Assert.Equal(2, dayCount);

        Span<VnTextFactSpan> tinyFact = stackalloc VnTextFactSpan[1];
        Assert.Equal(VnErrBufferTooSmall, vn_translation_integrity_extract_facts(
            "10 and 20".AsSpan(), 9, tinyFact, tinyFact.Length, out int factCount));
        Assert.Equal(2, factCount);

        Span<VnSubTextSlice> tinySlice = stackalloc VnSubTextSlice[1];
        Assert.Equal(VnErrBufferTooSmall, vn_translation_structured_find_shortcodes(
            ":a: :b:".AsSpan(), 7, tinySlice, tinySlice.Length, out int scCount));
        Assert.Equal(2, scCount);

        Span<char> tinyChar = stackalloc char[2];
        Assert.Equal(VnErrBufferTooSmall, vn_translation_format_text("Hello world".AsSpan(), 11, tinyChar, tinyChar.Length, out int fmtNeed));
        Assert.Equal(11, fmtNeed);
        Assert.Equal(VnErrBufferTooSmall, vn_translation_clean_text("  Hello  ".AsSpan(), 9, tinyChar, tinyChar.Length, out int cleanNeed));
        Assert.Equal(5, cleanNeed);

        // Invalid args
        Assert.Equal(VnErrInvalidArg, vn_translation_integrity_extract_facts("a".AsSpan(), -1, tinyFact, 1, out _));
        Assert.Equal(VnErrInvalidArg, vn_translation_integrity_inspect("a".AsSpan(), -1, "b".AsSpan(), 1, out _, out _));
        Assert.Equal(VnErrInvalidArg, vn_translation_structured_find_shortcodes("a".AsSpan(), -1, tinySlice, 1, out _));
        Assert.Equal(VnErrInvalidArg, vn_translation_structured_has_letter_outside_shortcodes("a".AsSpan(), -1, out _));

        // Huge (>16k chars) formatting & fact extraction
        string hugeFmt = string.Join("\n", Enumerable.Repeat("Paragraph line", 1500));
        string formattedHuge = TranslationTextFormatting.Format(hugeFmt);
        Assert.True(formattedHuge.Length > 16384);
        Assert.Contains("\n\n", formattedHuge);
    }

    // =========================================================================
    // 3. Glossary, Model Prompts, Languages & Input golden + boundary tests
    // =========================================================================

    [Fact]
    public void GlossaryPromptsLanguagesAndInput_MatchGoldenDataset()
    {
        using var doc = LoadGoldenJson("glossary-prompts-and-languages-cases.json");
        var root = doc.RootElement;

        Span<char> srcBuf = stackalloc char[16];
        Span<char> meaningBuf = stackalloc char[512];
        foreach (var item in root.GetProperty("phraseGlossary").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string source = item.GetProperty("source").GetString()!;
            bool expectedFound = item.GetProperty("found").GetBoolean();
            string expectedOutSource = item.GetProperty("outSource").GetString()!;

            Assert.Equal(VnOk, vn_translation_glossary_find(
                text.AsSpan(), text.Length, source.AsSpan(), source.Length,
                srcBuf, srcBuf.Length, out int srcLen,
                meaningBuf, meaningBuf.Length, out int meaningLen,
                out byte found));
            Assert.Equal(expectedFound, found != 0);
            Assert.Equal(expectedOutSource, new string(srcBuf[..srcLen]));
            if (expectedFound)
            {
                Assert.True(meaningLen > 0);
            }
            else
            {
                Assert.Equal(0, meaningLen);
            }
        }

        foreach (var item in root.GetProperty("hunyuanSupported").EnumerateArray())
        {
            string source = item.GetProperty("source").GetString()!;
            string target = item.GetProperty("target").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_transprompts_is_hunyuan_supported(
                source.AsSpan(), source.Length, target.AsSpan(), target.Length, out byte actual));
            Assert.Equal(expected, actual != 0);
        }

        Span<char> promptBuf = stackalloc char[256];
        foreach (var item in root.GetProperty("sanitizeControlTokens").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_transprompts_sanitize_control_tokens(
                input.AsSpan(), input.Length, promptBuf, promptBuf.Length, out int outLen));
            Assert.Equal(expected, new string(promptBuf[..outLen]));
        }

        foreach (var item in root.GetProperty("hasAtLeastLetters").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            int min = item.GetProperty("min").GetInt32();
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_translation_lang_has_at_least_letters(
                text.AsSpan(), text.Length, min, out byte has));
            Assert.Equal(expected, has != 0);
        }

        Span<char> scriptBuf = stackalloc char[8];
        foreach (var item in root.GetProperty("detectUnambiguousScript").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_translation_lang_detect_unambiguous_script(
                text.AsSpan(), text.Length, scriptBuf, scriptBuf.Length, out int len));
            Assert.Equal(expected, new string(scriptBuf[..len]));
        }

        Span<VnSubTextSlice> sliceBuf = stackalloc VnSubTextSlice[16];
        foreach (var item in root.GetProperty("splitPassthroughSentences").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Equal(VnOk, vn_translation_lang_split_passthrough_sentences(
                text.AsSpan(), text.Length, sliceBuf, sliceBuf.Length, out int count));
            string[] actual = sliceBuf[..count].ToArray().Select(s => text.Substring(s.Offset, s.Length)).ToArray();
            Assert.Equal(expected, actual);
        }

        foreach (var item in root.GetProperty("keyboardMash").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(VnOk, vn_translation_input_is_keyboard_mash(
                text.AsSpan(), text.Length, out byte actual));
            Assert.Equal(expected, actual != 0);
        }
    }

    [Fact]
    public void GlossaryPromptsLanguagesAndInput_ErrorAndManagedPaths()
    {
        // Glossary buffer too small
        Span<char> tiny = stackalloc char[1];
        Assert.Equal(VnErrBufferTooSmall, vn_translation_glossary_find(
            "yêu xa".AsSpan(), 6, "auto".AsSpan(), 4,
            tiny, tiny.Length, out int srcNeed,
            tiny, tiny.Length, out int meaningNeed,
            out byte found));
        Assert.Equal(1, found);
        Assert.Equal(2, srcNeed);
        Assert.True(meaningNeed > 100);

        // Prompt sanitizer buffer too small
        Assert.Equal(VnErrBufferTooSmall, vn_transprompts_sanitize_control_tokens(
            "<bos>hi".AsSpan(), 7, tiny, tiny.Length, out int sanNeed));
        Assert.Equal(9, sanNeed);

        // Languages normalization & catalog fallback
        Assert.Equal("auto", TranslationLanguages.Normalize("invalid", source: true));
        Assert.Equal("vi", TranslationLanguages.Normalize("invalid", source: false));
        Assert.Equal("Filipino", TranslationLanguages.EnglishName("tl"));
        Assert.Equal(TranslationModelProfile.Small100.Id, TranslationModelCatalog.Normalize("missing-id"));

        // Input sanitization & surrogate-safe prefixing & FitTokensWithCount
        Span<char> inBuf = stackalloc char[16];
        Assert.Equal(VnOk, vn_translation_input_sanitize("a\0b\uFFFCc".AsSpan(), 5, inBuf, inBuf.Length, out int inLen));
        Assert.Equal("abc", new string(inBuf[..inLen]));

        string pairs = "😀😀😀"; // 6 UTF-16 code units
        Assert.Equal("😀😀", TranslationInput.Prefix(pairs, 5));
        Assert.Throws<TranslationException>(() => TranslationInput.Prepare("   \0\uFFFC  "));
        Assert.Throws<TranslationException>(() => TranslationInput.Prepare("qwertyuiop"));
        Assert.Throws<TranslationException>(() => TranslationInput.Prepare("..."));

        var fitted = TranslationInput.FitTokensWithCount("Hello world today", s => s.Length, 11);
        Assert.Equal("Hello world", fitted.Text);
        Assert.Equal(11, fitted.TokenCount);
    }

    // =========================================================================
    // 4. Qwen response parser, JSON boundary & engine helpers
    // =========================================================================

    [Fact]
    public void QwenParserAndJsonBoundary_MatchGoldenDataset()
    {
        using var doc = LoadGoldenJson("qwen-parser-and-boundary-cases.json");
        var root = doc.RootElement;

        Span<char> outBuf = stackalloc char[256];
        foreach (var item in root.GetProperty("qwenTryReadOutput").EnumerateArray())
        {
            string json = item.GetProperty("json").GetString()!;
            bool expectedOk = item.GetProperty("ok").GetBoolean();
            string expectedOutput = item.GetProperty("output").GetString()!;

            Assert.Equal(VnOk, vn_qwen_translation_try_read_output(
                json.AsSpan(), json.Length, outBuf, outBuf.Length, out int outLen, out byte ok));
            Assert.Equal(expectedOk, ok != 0);
            Assert.Equal(expectedOutput, new string(outBuf[..outLen]));
        }

        foreach (var item in root.GetProperty("jsonBoundary").EnumerateArray())
        {
            var chunks = item.GetProperty("chunks").EnumerateArray().Select(e => e.GetString()!).ToArray();
            int expectedIdx = item.GetProperty("completedAtChunk").GetInt32();

            var state = default(VnJsonBoundaryState);
            int actualIdx = -1;
            for (int i = 0; i < chunks.Length; i++)
            {
                Assert.Equal(VnOk, vn_json_boundary_append(ref state, chunks[i].AsSpan(), chunks[i].Length, out byte completed));
                if (completed != 0 && actualIdx < 0) actualIdx = i;
            }
            Assert.Equal(expectedIdx, actualIdx);
        }

        foreach (var item in root.GetProperty("requiresNewContext").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_qwen_engine_requires_new_context(
                item.GetProperty("bThreads").GetInt32(), item.GetProperty("aThreads").GetInt32(),
                item.GetProperty("bBatchThreads").GetInt32(), item.GetProperty("aBatchThreads").GetInt32(),
                item.GetProperty("bCtx").GetInt32(), item.GetProperty("aCtx").GetInt32(),
                item.GetProperty("bBatch").GetInt32(), item.GetProperty("aBatch").GetInt32(),
                out byte req));
            Assert.Equal(item.GetProperty("expected").GetBoolean(), req != 0);
        }

        foreach (var item in root.GetProperty("computeOutputBudget").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_qwen_engine_compute_output_budget(
                item.GetProperty("ctx").GetInt32(),
                item.GetProperty("used").GetInt32(),
                item.GetProperty("reserve").GetInt32(),
                item.GetProperty("input").GetInt32(),
                item.GetProperty("maxOut").GetInt32(),
                out int budget, out byte ok));
            Assert.Equal(item.GetProperty("ok").GetBoolean(), ok != 0);
            Assert.Equal(item.GetProperty("budget").GetInt32(), budget);
        }

        foreach (var item in root.GetProperty("trimStopSequenceEnd").EnumerateArray())
        {
            string output = item.GetProperty("output").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(VnOk, vn_qwen_engine_compute_trim_stop_sequence_end(
                output.AsSpan(), output.Length, out int end));
            Assert.Equal(expected, output[..end]);
        }
    }

    [Fact]
    public unsafe void QwenParserAndBoundary_ErrorAndHugePayloadPaths()
    {
        // Buffer too small on Qwen output parser
        string valid = "{\"translation\":\"1234567890\"}";
        Span<char> tiny = stackalloc char[4];
        Assert.Equal(VnErrBufferTooSmall, vn_qwen_translation_try_read_output(
            valid.AsSpan(), valid.Length, tiny, tiny.Length, out int needed, out byte ok));
        Assert.Equal(1, ok);
        Assert.Equal(10, needed);
        Assert.Equal(VnErrInvalidArg, vn_qwen_translation_try_read_output(
            valid.AsSpan(), -1, tiny, tiny.Length, out _, out _));

        // Invalid args on JSON boundary
        Assert.Equal(VnErrInvalidArg, vn_json_boundary_append_raw(null, null, 0, null));
    }

    // =========================================================================
    // 5. LiteTranslationChunks & TranslationShiftShortcut state machine
    // =========================================================================

    [Fact]
    public void LiteChunksAndShiftShortcut_MatchGoldenDataset()
    {
        using var doc = LoadGoldenJson("chunks-and-shortcut-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("liteChunks").EnumerateArray())
        {
            string[] tokens = item.GetProperty("tokens").EnumerateArray().Select(e => e.GetString()!).ToArray();
            int begin = item.GetProperty("begin").GetInt32();
            int budget = item.GetProperty("budget").GetInt32();
            int expectedEnd = item.GetProperty("expectedEnd").GetInt32();
            Assert.Equal(expectedEnd, FindLiteChunkEndReference(tokens, begin, budget));
        }

        // Partition invariance across budgets 1..40 for >16k-equivalent repeated token stream
        string[] sentence = ["▁First", "▁sentence", ".", "▁Next", "▁sentence", "▁continues", "."];
        var stream = new List<string>(sentence.Length * 300);
        for (int i = 0; i < 300; i++) stream.AddRange(sentence);
        for (int budget = 1; budget <= 40; budget += 7)
        {
            int pos = 0, consumed = 0;
            while (pos < stream.Count)
            {
                int end = FindLiteChunkEndReference(stream, pos, budget);
                Assert.True(end > pos && end <= stream.Count && end - pos <= budget);
                consumed += end - pos;
                pos = end;
            }
            Assert.Equal(stream.Count, consumed);
        }

        // Shift shortcut native state machine sequences
        foreach (var seq in root.GetProperty("shiftShortcutSequences").EnumerateArray())
        {
            var state = default(VnShiftTapState);
            Assert.Equal(VnOk, vn_transshift_reset(ref state));

            foreach (var ev in seq.GetProperty("events").EnumerateArray())
            {
                uint key = ev.GetProperty("key").GetUInt32();
                bool down = ev.GetProperty("down").GetBoolean();
                uint time = ev.GetProperty("time").GetUInt32();
                nint window = (nint)ev.GetProperty("window").GetInt64();
                bool blocked = ev.GetProperty("blocked").GetBoolean();
                bool expected = ev.GetProperty("expected").GetBoolean();

                Assert.Equal(VnOk, vn_transshift_process(
                    ref state, key, down ? (byte)1 : (byte)0, time, window, blocked ? (byte)1 : (byte)0, out byte triggered));
                Assert.Equal(expected, triggered != 0);
            }
        }
    }

    // Exact C# mirror of Native/Services/Translation/LiteTranslationChunks.h::FindChunkEnd
    private static int FindLiteChunkEndReference(IReadOnlyList<string> tokens, int begin, int budget)
    {
        if (begin >= tokens.Count || budget <= 0) return begin;
        int hard = begin + Math.Min(budget, tokens.Count - begin);
        if (hard == tokens.Count) return hard;
        int sentence = begin, clause = begin;
        for (int end = begin + 1; end <= hard; end++)
        {
            string piece = tokens[end - 1];
            int after = end;
            while (after < tokens.Count && IsChunkCloser(tokens[after])) after++;
            if (after > hard) continue;
            bool spaced = after == tokens.Count || tokens[after].StartsWith("▁", StringComparison.Ordinal);
            bool unspacedEnd = piece.EndsWith("。", StringComparison.Ordinal) || piece.EndsWith("！", StringComparison.Ordinal) ||
                piece.EndsWith("？", StringComparison.Ordinal) || piece.EndsWith("؟", StringComparison.Ordinal) ||
                piece.EndsWith("۔", StringComparison.Ordinal) || piece.EndsWith("।", StringComparison.Ordinal) ||
                piece.EndsWith("॥", StringComparison.Ordinal);
            if (IsChunkSentenceEnd(piece) && (spaced || unspacedEnd) &&
                (!piece.EndsWith(".", StringComparison.Ordinal) || !IsChunkAbbreviation(tokens, begin, end - 1)))
            {
                sentence = after;
            }
            else if (end >= begin + budget / 2 && (spaced || piece.EndsWith("，", StringComparison.Ordinal) || piece.EndsWith("；", StringComparison.Ordinal)) &&
                (piece.EndsWith(",", StringComparison.Ordinal) || piece.EndsWith(";", StringComparison.Ordinal) ||
                 piece.EndsWith(":", StringComparison.Ordinal) || piece.EndsWith("，", StringComparison.Ordinal) ||
                 piece.EndsWith("；", StringComparison.Ordinal) || piece.EndsWith("،", StringComparison.Ordinal) ||
                 piece.EndsWith("؛", StringComparison.Ordinal)))
            {
                clause = after;
            }
        }
        if (sentence > begin) return sentence;
        if (clause > begin) return clause;
        int word = hard;
        while (word > begin + budget / 2 && !tokens[word].StartsWith("▁", StringComparison.Ordinal)) word--;
        return word > begin + budget / 2 ? word : hard;
    }

    private static bool IsChunkCloser(string piece) =>
        piece is "\"" or "'" or "”" or "’" or ")" or "]" or "}" or "»" or "」" or "』" or "）";

    private static bool IsChunkSentenceEnd(string piece) =>
        piece.EndsWith(".", StringComparison.Ordinal) || piece.EndsWith("!", StringComparison.Ordinal) ||
        piece.EndsWith("?", StringComparison.Ordinal) || piece.EndsWith("。", StringComparison.Ordinal) ||
        piece.EndsWith("！", StringComparison.Ordinal) || piece.EndsWith("？", StringComparison.Ordinal) ||
        piece.EndsWith("؟", StringComparison.Ordinal) || piece.EndsWith("۔", StringComparison.Ordinal) ||
        piece.EndsWith("।", StringComparison.Ordinal) || piece.EndsWith("॥", StringComparison.Ordinal);

    private static bool IsChunkAbbreviation(IReadOnlyList<string> tokens, int begin, int last)
    {
        int first = last;
        while (first > begin && !tokens[first].StartsWith("▁", StringComparison.Ordinal)) first--;
        var sb = new StringBuilder(32);
        for (int i = first; i <= last; i++)
        {
            string p = tokens[i].StartsWith("▁", StringComparison.Ordinal) ? tokens[i][1..] : tokens[i];
            foreach (char c in p)
            {
                if (sb.Length == 32) return false;
                sb.Append(c is >= 'A' and <= 'Z' ? (char)(c + ('a' - 'A')) : c);
            }
        }
        if (sb.Length > 0 && sb[^1] == '.') sb.Length--;
        string val = sb.ToString();
        if (val.Length == 1 && val[0] is >= 'a' and <= 'z') return true;
        return val is "mr" or "mrs" or "ms" or "dr" or "prof" or "sr" or "jr" or "st" or "vs"
            or "etc" or "e.g" or "i.e" or "u.s" or "u.k" or "no" or "fig" or "approx" or "dept" or "inc" or "ltd";
    }

    // =========================================================================
    // 6. Hardware, Options, Cache, Custom Models, Model Store, App Policy,
    //    Selection & Lite/Qwen Engine lifecycle (offline/headless)
    // =========================================================================

    [Fact]
    public unsafe void HardwareOptionsAndCacheHelpers_WorkDeterministically()
    {
        Assert.Equal(VnOk, vn_transhardware_detect_ram_gib(out double ram));
        Assert.True(ram > 0.0);

        Assert.Equal(VnOk, vn_transhardware_fits(7.5, 8, out byte fits75));
        Assert.Equal(1, fits75);
        Assert.Equal(VnOk, vn_transhardware_fits(7.49, 8, out byte fits749));
        Assert.Equal(0, fits749);

        Span<char> idBuf = stackalloc char[32];
        Assert.Equal(VnOk, vn_transhardware_recommended_id(7.0, 24.0, 16, idBuf, idBuf.Length, out int lowLen));
        Assert.Equal(0, lowLen);
        Assert.Equal(VnOk, vn_transhardware_recommended_id(8.0, 4.0, 4, idBuf, idBuf.Length, out int len4b));
        Assert.Equal("translategemma-4b", new string(idBuf[..len4b]));
        Assert.Equal(VnOk, vn_transhardware_recommended_id(16.0, 8.0, 8, idBuf, idBuf.Length, out int len7b));
        Assert.Equal("hunyuan-mt-7b", new string(idBuf[..len7b]));
        Assert.Equal(VnOk, vn_transhardware_recommended_id(24.0, 12.0, 8, idBuf, idBuf.Length, out int len12b));
        Assert.Equal("translategemma-12b", new string(idBuf[..len12b]));
        Assert.Equal(VnOk, vn_transhardware_recommended_id(32.0, 20.0, 8, idBuf, idBuf.Length, out int len26b));
        Assert.Equal("gemma4-26b", new string(idBuf[..len26b]));
        Assert.Equal(VnOk, vn_transhardware_recommended_id(48.0, 24.0, 8, idBuf, idBuf.Length, out int len31b));
        Assert.Equal("gemma4-31b", new string(idBuf[..len31b]));

        Span<char> tinyId = stackalloc char[2];
        Assert.Equal(VnErrBufferTooSmall, vn_transhardware_recommended_id(48.0, 24.0, 8, tinyId, tinyId.Length, out int needId));
        Assert.Equal(10, needId);

        // Options reuse & local cache checks
        Assert.Equal(VnErrInvalidArg, vn_transoptions_can_reuse_cached_raw(null, null, null));
        var optA = new TranslationOptions();
        var optHardwareDiff = optA with { Threads = 8, GpuLayers = 0, ModelIdleMinutes = 15, TimeoutSeconds = 120 };
        var optTempDiff = optA with { TemperaturePercent = 10 };
        Assert.True(optHardwareDiff.CanReuseCachedResults(optA));
        Assert.False(optTempDiff.CanReuseCachedResults(optA));

        Assert.Equal(VnOk, vn_local_translation_should_cache_result(1, 1, 10, out byte shouldCache));
        Assert.Equal(1, shouldCache);
        Assert.Equal(VnOk, vn_local_translation_should_cache_result(0, 1, 10, out byte noLit));
        Assert.Equal(0, noLit);
        Assert.Equal(VnOk, vn_local_translation_should_cache_result(1, 1, 0, out byte noCap));
        Assert.Equal(0, noCap);
        Assert.Equal(VnOk, vn_local_translation_is_cache_entry_expired(100, 100, out byte expEq));
        Assert.Equal(1, expEq);
        Assert.Equal(VnOk, vn_local_translation_is_cache_entry_expired(101, 100, out byte expFuture));
        Assert.Equal(0, expFuture);
    }

    [Fact]
    public async Task CustomModelsAndModelStore_TempDirectoryLifecycle()
    {
        // Native validators for custom models & URIs
        string validId = "custom-0123456789abcdef0123456789abcdef";
        Assert.Equal(VnOk, vn_custom_translation_models_is_valid_id(validId.AsSpan(), validId.Length, out byte okId));
        Assert.Equal(1, okId);
        Assert.Equal(VnOk, vn_custom_translation_models_is_valid_id("custom-ABCD".AsSpan(), 11, out byte badId));
        Assert.Equal(0, badId);

        string sha = new string('a', 64);
        Assert.Equal(VnOk, vn_custom_translation_models_is_valid_sha256_hex(sha.AsSpan(), sha.Length, out byte okSha));
        Assert.Equal(1, okSha);
        Assert.Equal(VnOk, vn_custom_translation_models_is_valid_sha256_hex("xyz".AsSpan(), 3, out byte badSha));
        Assert.Equal(0, badSha);

        Assert.Equal(VnOk, vn_custom_translation_models_is_split_gguf_file_name("m-00001-of-00003.GGUF".AsSpan(), 21, out byte isSplit));
        Assert.Equal(1, isSplit);
        Assert.Equal(VnOk, vn_custom_translation_models_is_split_gguf_file_name("model.gguf".AsSpan(), 10, out byte notSplit));
        Assert.Equal(0, notSplit);

        byte[] gguf = new byte[32];
        gguf[0] = (byte)'G'; gguf[1] = (byte)'G'; gguf[2] = (byte)'U'; gguf[3] = (byte)'F';
        BinaryPrimitives.WriteUInt32LittleEndian(gguf.AsSpan(4, 4), 3);
        BinaryPrimitives.WriteUInt64LittleEndian(gguf.AsSpan(8, 8), 4);
        Assert.Equal(VnOk, vn_custom_translation_models_validate_gguf_header(gguf, gguf.Length, out byte validHdr));
        Assert.Equal(1, validHdr);

        BinaryPrimitives.WriteUInt64LittleEndian(gguf.AsSpan(8, 8), 0);
        Assert.Equal(VnOk, vn_custom_translation_models_validate_gguf_header(gguf, gguf.Length, out byte zeroTensors));
        Assert.Equal(0, zeroTensors);

        // URI allowlists
        Assert.True(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://huggingface.co/a/b")));
        Assert.True(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://cdn-lfs.hf.co/file")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("http://huggingface.co/a")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://evil.example/a")));

        // CustomTranslationModels import + reload in isolated temp dir
        string customRoot = CreateSubDir("custom-models");
        string sourceGguf = Path.Combine(CreateSubDir("gguf-src"), "test-model.gguf");
        BinaryPrimitives.WriteUInt64LittleEndian(gguf.AsSpan(8, 8), 4);
        await File.WriteAllBytesAsync(sourceGguf, gguf);

        var custom = new CustomTranslationModels(customRoot);
        var imported = await custom.ImportAsync(sourceGguf, TranslationPromptKind.General, CancellationToken.None);
        Assert.True(imported.IsCustom);
        Assert.Single(custom.Profiles);

        var reloaded = new CustomTranslationModels(customRoot);
        Assert.Single(reloaded.Profiles);
        Assert.Equal(imported.Id, reloaded.Profiles[0].Id);
        reloaded.Forget(imported.Id);
        Assert.Empty(reloaded.Profiles);

        // TranslationModelStore offline ImportAsync / VerifyAsync / RemoveAsync in temp dir
        string stageDir = CreateSubDir("store-stage");
        string storeDir = CreateSubDir("store-root");
        byte[] assetBytes = Encoding.UTF8.GetBytes("deterministic-lite-asset");
        await File.WriteAllBytesAsync(Path.Combine(stageDir, "asset.bin"), assetBytes);
        string assetHash = Convert.ToHexString(SHA256.HashData(assetBytes));
        var profile = new TranslationModelProfile("test-lite-profile", "test/repo", "rev1",
            [new TranslationModelStore.Asset("asset.bin", "asset.bin", assetBytes.Length, assetHash)])
        { IsLite = true };

        var privacy = new NetworkPrivacy();
        privacy.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        using var dummyClient = new HttpClient(new StubHttpMessageHandler(_ => new HttpResponseMessage(HttpStatusCode.NotFound)));
        var store = new TranslationModelStore(storeDir, dummyClient, profile, privacy: privacy);

        Assert.False(store.IsInstalled);
        await store.ImportAsync(stageDir, CancellationToken.None);
        Assert.True(store.IsInstalled);
        await store.VerifyAsync(CancellationToken.None);

        await store.RemoveAsync(CancellationToken.None);
        Assert.False(store.IsInstalled);
    }

    [Fact]
    public async Task AppPolicySelectionAndEngineErrorPaths_WorkWithoutHardwareOrModels()
    {
        // App policy
        Span<char> appBuf = stackalloc char[128];
        Assert.Equal(VnOk, vn_translation_app_normalize_name("notepad.EXE".AsSpan(), 11, out int trimmedLen));
        Assert.Equal(7, trimmedLen);
        Assert.Equal(VnOk, vn_translation_app_parse_joined("code.exe; Slack.EXE,\n discord ".AsSpan(), 29, appBuf, appBuf.Length, out int appLen));
        Assert.Equal("code\nSlack\ndiscord", new string(appBuf[..appLen]));
        var apps = TranslationAppPolicy.ParseApps("code.exe; Slack.EXE");
        Assert.True(TranslationAppPolicy.ShouldBlock(false, false, apps, "CODE.exe"));
        Assert.False(TranslationAppPolicy.ShouldBlock(false, false, apps, "notepad.exe"));

        // Native selection & text reader
        Assert.Equal(VnOk, vn_native_selection_is_edit("RichEdit20W".AsSpan(), 11, out byte isEdit));
        Assert.Equal(1, isEdit);
        Assert.Equal(VnOk, vn_native_selection_is_scintilla("Scintilla".AsSpan(), 9, out byte isSci));
        Assert.Equal(1, isSci);
        Assert.Equal(VnOk, vn_native_selection_is_combobox("ComboBoxEx32".AsSpan(), 12, out byte isCb));
        Assert.Equal(1, isCb);
        Assert.Equal(VnOk, vn_native_selection_is_listbox("TListBox".AsSpan(), 8, out byte isLb));
        Assert.Equal(1, isLb);

        Assert.Equal(VnOk, vn_native_selection_resolve_range(-1, -1, 0x00050002L, out int rs, out int re, out byte rValid));
        Assert.Equal(1, rValid);
        Assert.Equal(2, rs);
        Assert.Equal(5, re);
        Assert.Equal(VnOk, vn_native_selection_resolve_range(-1, -1, unchecked((long)0xFFFFFFFFU), out _, out _, out byte rInv));
        Assert.Equal(0, rInv);

        Assert.Equal(VnOk, vn_selection_text_reader_valid_bounds(0, 10, 20, 100, 30, out byte bValid));
        Assert.Equal(1, bValid);
        Assert.Equal(VnOk, vn_selection_text_reader_valid_bounds(0, 10, 20, double.NaN, 30, out byte bNan));
        Assert.Equal(0, bNan);
        Assert.Equal("ab", TranslationInput.Sanitize("a\0\uFFFCb"));

        // Unicode input bounds
        string ok4000 = new string('a', 4000);
        string bad4001 = new string('a', 4001);
        Assert.Equal(VnOk, vn_translation_selection_can_send_unicode_input(ok4000.AsSpan(), ok4000.Length, out byte can4000));
        Assert.Equal(1, can4000);
        Assert.Equal(VnOk, vn_translation_selection_can_send_unicode_input(bad4001.AsSpan(), bad4001.Length, out byte can4001));
        Assert.Equal(0, can4001);
        Assert.Equal(VnOk, vn_translation_selection_can_send_unicode_input("a\nb".AsSpan(), 3, out byte canNl));
        Assert.Equal(0, canNl);

        // SelectionAutomationReader invalid args & missing handles
        Span<char> selText = stackalloc char[16];
        Span<double> selRect = stackalloc double[4];
        Assert.Equal(VnErrInvalidArg, vn_selection_read(0, ReadOnlySpan<int>.Empty, 0, 0, 0, 0, 0, 0, selText, 16, out _, selRect, out _, out _, out _, out _));
        Assert.Equal(VnOk, vn_selection_read(0, ReadOnlySpan<int>.Empty, 0, 0, 0, 0, 0, 15, selText, 16, out int selLen, selRect, out _, out _, out _, out long selHandle));
        Assert.Equal(0, selLen);
        Assert.Equal(0, selHandle);
        Assert.Equal(VnErrInvalidArg, vn_selection_close(0));
        Assert.Equal(VnOk, vn_selection_same(0, 0, out byte same));
        Assert.Equal(0, same);
        Assert.Equal(VnOk, vn_selection_prepare_replace(0, "a".AsSpan(), 1, "b".AsSpan(), 1, 0, out int outcome));
        Assert.Equal(0, outcome);

        // Lite native ABI error paths when optional runtime/model absent
        Assert.Equal(VnErrInvalidArg, vn_translation_lite_release_idle(0, -1, out _));
        int openRc = vn_translation_lite_open("nonexistent".AsSpan(), 11, 2, out long liteHandle);
        Assert.True(openRc is VnTranslationRuntime or VnTranslationModel or VnErrInvalidArg);
        Assert.Equal(0, liteHandle);
        int closeRc = vn_translation_lite_close(0);
        Assert.True(closeRc is VnTranslationRuntime or VnOk);

        // Repeated create/dispose of RustTranslationEngine without installed model
        var emptyStore = new TranslationModelStore(CreateSubDir("missing-model"), profile: TranslationModelProfile.Small100);
        for (int i = 0; i < 3; i++)
        {
            using var rustEngine = new RustTranslationEngine(emptyStore);
            var exRust = await Assert.ThrowsAsync<TranslationException>(() => rustEngine.PrepareAsync(CancellationToken.None));
            Assert.Equal("translation.modelMissing", exRust.MessageKey);
            rustEngine.ReleaseIdleResources();
            rustEngine.Dispose();
            await rustEngine.Disposal;
        }
    }

    [Fact]
    public async Task LocalTranslationService_SummarizationAndConcurrentCalls()
    {
        int calls = 0;
        using var engine = new StubTranslationEngine((text, _, _, _) =>
        {
            Interlocked.Increment(ref calls);
            return Task.FromResult("Dịch: " + text);
        });
        using var service = new LocalTranslationService(engine);
        service.Configure(new TranslationOptions { CacheEntries = 2, CacheMinutes = 10 });

        // Concurrent identical translations share gate cleanly
        var tasks = Enumerable.Range(0, 8)
            .Select(_ => service.TranslateAsync("Hello world", "en", "vi", CancellationToken.None))
            .ToArray();
        var results = await Task.WhenAll(tasks);
        Assert.All(results, r => Assert.Equal("Dịch: Hello world", r.Text));
        Assert.Equal(8, calls);

        // Validation guards
        await Assert.ThrowsAsync<TranslationException>(() => service.TranslateAsync("   ", "en", "vi", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() => service.TranslateAsync("$100 EUR", "en", "vi", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() => service.TranslateAsync("Hello", "en", "invalid", CancellationToken.None));

        // Same-language & icon-only bypass
        var icons = await service.TranslateAsync("😀 ☀", "en", "vi", CancellationToken.None);
        Assert.Equal("😀 ☀", icons.Text);
        var sameLang = await service.TranslateAsync("Hello there", "en", "en", CancellationToken.None);
        Assert.Equal("Hello there", sameLang.Text);

        await Assert.ThrowsAsync<TranslationException>(() =>
            service.SummarizeAsync(new TranslationResult("   ", "en", "vi", true), CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.SummarizeAsync(new TranslationResult("Text", "en", "vi", true) { InputTruncated = true }, CancellationToken.None));
    }

    [Fact]
    public void LiveTranslationController_HeadlessSettingsIdleReleaseAndDispose() => SharedStaTestRunner.RunAsync(async _ =>
    {
        string storeDir = CreateSubDir("ctrl-store");
        var store = new TranslationModelStore(storeDir, profile: TranslationModelProfile.Small100);
        int idleReleases = 0;
        int disposedCount = 0;
        using var engine = new StubTranslationEngine(
            (text, _, _, _) => Task.FromResult(text),
            onReleaseIdle: () => Interlocked.Increment(ref idleReleases),
            onDispose: () => Interlocked.Increment(ref disposedCount));

        var controller = new LiveTranslationController(Dispatcher.CurrentDispatcher, () => { }, store, engine);
        try
        {
            var settings = new NotchSettings
            {
                EnableLiveTranslation = false,
                TranslationSourceLanguage = "unknown-src",
                TranslationTargetLanguage = "unknown-tgt",
                TranslationModelId = "unknown-model",
                TranslationModelIdleMinutes = 1
            };
            controller.ApplySettings(settings);
            Assert.False(controller.HasSelectionWatcher);
            Assert.False(controller.HasShiftShortcut);
            Assert.False(controller.HasActivePreparation);
            await controller.PrepareModelAsync();
            Assert.False(controller.HasActivePreparation);

            // ScheduleIdleResourceRelease runs on background thread pool
            var deadline = DateTime.UtcNow.AddSeconds(3);
            while (Volatile.Read(ref idleReleases) == 0 && DateTime.UtcNow < deadline)
            {
                await Task.Delay(20);
            }
            Assert.True(Volatile.Read(ref idleReleases) >= 1);
        }
        finally
        {
            controller.Dispose();
            controller.Dispose();
            await engine.Disposal;
        }
        Assert.Equal(1, Volatile.Read(ref disposedCount));
    });

    [Fact]
    public async Task ParallelNativeStatelessCalls_AreThreadSafe()
    {
        var tasks = Enumerable.Range(0, 16).Select(i => Task.Run(() =>
        {
            Span<char> buf = stackalloc char[128];
            Span<VnTextFactSpan> facts = stackalloc VnTextFactSpan[8];
            for (int iter = 0; iter < 50; iter++)
            {
                Assert.Equal(VnOk, vn_currency_resolve_token("US$".AsSpan(), 3, "en".AsSpan(), 2, Span<char>.Empty, 0, buf, buf.Length, out int len));
                Assert.Equal("USD", new string(buf[..len]));

                Assert.Equal(VnOk, vn_translation_integrity_extract_facts("Order $99.50 at https://a.test".AsSpan(), 28, facts, facts.Length, out int fc));
                Assert.Equal(2, fc);

                Assert.Equal(VnOk, vn_qwen_translation_try_read_output("{\"translation\":\"ok\"}".AsSpan(), 20, buf, buf.Length, out int qLen, out byte qOk));
                Assert.Equal(1, qOk);
                Assert.Equal("ok", new string(buf[..qLen]));
            }
        }));
        await Task.WhenAll(tasks);
    }

    // =========================================================================
    // 7. Language Detection golden dataset, threshold & boundary tests
    // =========================================================================

    [Fact]
    public void LanguageDetection_Detect_MatchesGoldenDataset()
    {
        using var doc = LoadGoldenJson("language-detection-cases.json");
        var errors = new List<string>();
        foreach (var item in doc.RootElement.GetProperty("detectCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            string text = item.GetProperty("text").GetString()!;
            string? expected = item.GetProperty("expected").GetString();

            string? actual = TranslationLanguages.Detect(text);
            if (expected != actual)
            {
                errors.Add($"Detect '{id}': expected '{expected}', got '{actual}'");
            }

            if (item.TryGetProperty("checkFormD", out var formD) && formD.GetBoolean())
            {
                string decomposed = text.Normalize(NormalizationForm.FormD);
                string? actualFormD = TranslationLanguages.Detect(decomposed);
                if (expected != actualFormD)
                {
                    errors.Add($"FormD Detect '{id}': expected '{expected}', got '{actualFormD}'");
                }
            }
        }

        Assert.True(errors.Count == 0, string.Join(" | ", errors));
    }

    [Fact]
    public async Task LanguageDetection_AnalyzeAsync_MatchesGoldenDataset()
    {
        using var doc = LoadGoldenJson("language-detection-cases.json");
        var errors = new List<string>();
        foreach (var item in doc.RootElement.GetProperty("analyzeCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            string text = item.GetProperty("text").GetString()!;
            var analysis = await TranslationLanguages.AnalyzeAsync(text, CancellationToken.None);
            try { AssertGoldenAnalyzeCase(item, id, text, analysis); }
            catch (Exception ex) { errors.Add($"{id} (det={analysis.DetectedLanguage}, conf={analysis.Confidence}, pass={analysis.PassthroughLanguage}): {ex.Message}"); }

            if (item.TryGetProperty("alsoTestFormD", out var formD) && formD.GetBoolean())
            {
                string decomposed = text.Normalize(NormalizationForm.FormD);
                var formDAnalysis = await TranslationLanguages.AnalyzeAsync(decomposed, CancellationToken.None);
                try { AssertGoldenAnalyzeCase(item, id + "-FormD", decomposed, formDAnalysis); }
                catch (Exception ex) { errors.Add($"{id}-FormD (det={formDAnalysis.DetectedLanguage}, conf={formDAnalysis.Confidence}, pass={formDAnalysis.PassthroughLanguage}): {ex.Message}"); }
            }
        }

        Assert.True(errors.Count == 0, string.Join(" | ", errors));
    }

    [Fact]
    public async Task LanguageDetection_DetectForPassthrough_MatchesGoldenDataset()
    {
        using var doc = LoadGoldenJson("language-detection-cases.json");
        foreach (var item in doc.RootElement.GetProperty("passthroughCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            string text = item.GetProperty("text").GetString()!;
            string? expected = item.GetProperty("expectedPassthrough").GetString();
            string matchingTarget = item.GetProperty("matchingTarget").GetString()!;
            string nonMatchingTarget = item.GetProperty("nonMatchingTarget").GetString()!;
            bool expectSame = item.GetProperty("expectSameLanguageOnMatch").GetBoolean();

            string? actual = TranslationLanguages.DetectForPassthrough(text);
            Assert.True(expected == actual, $"DetectForPassthrough mismatch for '{id}': expected '{expected}', got '{actual}'.");

            var sameMatch = LocalTranslationService.TrySameLanguage(text, "auto", matchingTarget);
            Assert.Equal(expectSame, sameMatch != null);
            Assert.Null(LocalTranslationService.TrySameLanguage(text, "auto", nonMatchingTarget));
            Assert.Null(LocalTranslationService.TrySameLanguage(text, "auto", "invalid-target"));

            var analysis = await TranslationLanguages.AnalyzeAsync(text, CancellationToken.None);
            Assert.Equal(expected, analysis.PassthroughLanguage);
        }
    }

    [Fact]
    public async Task LanguageDetection_BoundaryAndHugePayloads_WorkDeterministically()
    {
        Assert.Equal(100, TranslationLanguages.Codes.Length);
        Assert.Equal(TranslationLanguages.Codes.Length, TranslationLanguages.All.Length);
        Assert.True(TranslationLanguages.IsSupported("en"));
        Assert.False(TranslationLanguages.IsSupported(null));
        Assert.False(TranslationLanguages.IsSupported("invalid"));

        string hugeEnglish = string.Join(", ", Enumerable.Repeat("please send the updated invoice before Friday afternoon", 340)) + ".";
        Assert.True(hugeEnglish.Length > 16384);
        Assert.Equal("en", TranslationLanguages.Detect(hugeEnglish));
        Assert.Equal("en", TranslationLanguages.DetectForPassthrough(hugeEnglish));
        var hugeAnalysis = await TranslationLanguages.AnalyzeAsync(hugeEnglish, CancellationToken.None);
        Assert.Equal("en", hugeAnalysis.DetectedLanguage);
        Assert.Equal("en", hugeAnalysis.PassthroughLanguage);

        string multi20 = string.Join(" ", Enumerable.Range(1, 20)
            .Select(i => $"Sentence number {i} is clearly written in standard English so the language detector reaches full confidence every single time."));
        Assert.Equal("en", TranslationLanguages.DetectForPassthrough(multi20));
    }

    [Fact]
    public async Task LanguageDetection_ConcurrentAndCancellationPaths_WorkSafely()
    {
        using var cts = new CancellationTokenSource();
        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => TranslationLanguages.PrepareAsync(cts.Token));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => TranslationLanguages.AnalyzeAsync("Please send the updated invoice.", cts.Token));
        await TranslationLanguages.PrepareAsync(CancellationToken.None);

        var tasks = Enumerable.Range(0, 16).Select(i => Task.Run(async () =>
        {
            string sample = i % 2 == 0
                ? "Please send the updated invoice before Friday afternoon."
                : "Đây là một đoạn văn tiếng Việt đủ dài để kiểm tra việc nhận diện ngôn ngữ tự động.";
            string expected = i % 2 == 0 ? "en" : "vi";
            Assert.Equal(expected, TranslationLanguages.Detect(sample));
            Assert.Equal(expected, TranslationLanguages.DetectForPassthrough(sample));
            var res = await TranslationLanguages.AnalyzeAsync(sample, CancellationToken.None);
            Assert.Equal(expected, res.DetectedLanguage);
            Assert.Equal(expected, res.PassthroughLanguage);
        }));
        await Task.WhenAll(tasks);
    }

    private static void AssertGoldenAnalyzeCase(JsonElement item, string id, string inputText, TranslationLanguageAnalysis analysis)
    {
        if (item.TryGetProperty("checkTextPreserved", out var preserve) && preserve.GetBoolean())
        {
            Assert.Equal(inputText, analysis.Text);
        }

        if (item.TryGetProperty("allowedDetected", out var allowedProp))
        {
            string[] allowed = allowedProp.EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Contains(analysis.DetectedLanguage, allowed);
        }
        else
        {
            string? expectedDetected = item.GetProperty("expectedDetected").GetString();
            Assert.True(expectedDetected == analysis.DetectedLanguage, $"AnalyzeAsync DetectedLanguage mismatch for '{id}'.");
        }

        string expectConf = item.GetProperty("expectConfidence").GetString()!;
        AssertAnalyzeConfidence(id, expectConf, analysis.Confidence);

        string? expectedPassthrough = item.GetProperty("expectedPassthrough").GetString();
        Assert.True(expectedPassthrough == analysis.PassthroughLanguage, $"AnalyzeAsync PassthroughLanguage mismatch for '{id}'.");
    }

    private static void AssertAnalyzeConfidence(string id, string expectation, double? confidence)
    {
        switch (expectation)
        {
            case "null":
                Assert.True(confidence is null, $"Expected null confidence for '{id}', got {confidence}.");
                break;
            case "aboveThreshold":
                Assert.True(confidence >= 0.995, $"Expected confidence >= 0.995 for '{id}', got {confidence}.");
                break;
            case "belowThreshold":
                Assert.True(confidence is < 0.995, $"Expected confidence < 0.995 for '{id}', got {confidence}.");
                break;
            case "nullOrBelowThreshold":
                Assert.True(confidence is null or < 0.995, $"Expected null or < 0.995 confidence for '{id}', got {confidence}.");
                break;
            default:
                Assert.Fail($"Unknown expectConfidence '{expectation}' for '{id}'.");
                break;
        }
    }

    [Fact]
    public unsafe void Abi22SafeHandles_RoundTripErrorPathsAndLeakCheck()
    {
        string modelsDir = CreateSubDir("abi22-models");
        string cacheDir = CreateSubDir("abi22-cache");
        string cfgJson = JsonSerializer.Serialize(new
        {
            modelsRoot = modelsDir,
            cacheDir,
            modelId = "translategemma-4b",
            targetHwnd = 0L,
        });

        using (var engine = TranslationEngineSafeHandle.Create(1, cfgJson))
        {
            engine.Configure("{\"threads\":0,\"batchThreads\":0,\"gpuLayers\":0}");
            Assert.False(engine.ReleaseIdle());
            Assert.Throws<InvalidOperationException>(() => engine.Translate("{invalid-json"));
            Assert.Throws<InvalidOperationException>(() => engine.ImportCustomModel(Path.Combine(modelsDir, "bad.bin"), 0));
            Assert.Throws<InvalidOperationException>(() => engine.DownloadModel(string.Empty));
            ulong badDlJob = engine.DownloadModel("unknown-model-id");
            Assert.True(badDlJob > 0);
            TranslationEngineSafeHandle.EngineEventDto? failedEvent = null;
            DateTime deadline = DateTime.UtcNow.AddSeconds(3);
            while (failedEvent is null && DateTime.UtcNow < deadline)
            {
                failedEvent = engine.DrainEvents().FirstOrDefault(e => e.JobId == badDlJob && e.Kind == "failed");
                if (failedEvent is null) Thread.Sleep(10);
            }
            Assert.NotNull(failedEvent);
            Assert.Equal(VnErrInvalidArg, failedEvent!.Status);
            engine.Cancel(0);
        }

        // Repeated create/destroy leak check (1000 iterations)
        for (int i = 0; i < 1000; i++)
        {
            using var handle = TranslationEngineSafeHandle.Create(i + 1, cfgJson);
            Assert.False(handle.IsInvalid);
        }

        using (var reader = SelectionReaderSafeHandle.Create(1, "{\"automaticWatching\":false,\"enableShiftHook\":false}", 0))
        {
            reader.SetOptions("{\"automaticWatching\":false,\"enableShiftHook\":false}", 0);
            Assert.False(reader.Replace(999_999, "ignored"));
            Assert.Empty(reader.DrainEvents());
        }

        for (int i = 0; i < 200; i++)
        {
            using var reader = SelectionReaderSafeHandle.Create(i + 1, "{\"automaticWatching\":false,\"enableShiftHook\":false}", 0);
            Assert.False(reader.IsInvalid);
        }
    }

    [Fact]
    public unsafe void DualBackend_CppAndRustProduceIdenticalOutputs()
    {
        using var router = new NativeBackendRouter();

        // Date weekday preservation
        var (cppWeekday, rustWeekday) = router.GetExports<VnDatePreservesWeekdaysDelegate>("vn_translation_date_preserves_weekdays");
        string orig = "Ship on Monday";
        string trans = "Gửi vào Thứ Hai";
        fixed (char* pO = orig, pS = "en", pT = trans, pG = "vi")
        {
            byte cppOut = 0, rustOut = 0;
            int cppRc = cppWeekday(pO, orig.Length, pS, 2, pT, trans.Length, pG, 2, &cppOut);
            int rustRc = rustWeekday(pO, orig.Length, pS, 2, pT, trans.Length, pG, 2, &rustOut);
            NativeBackendRouter.CompareStatus("M11", "vn_translation_date_preserves_weekdays", cppRc, rustRc);
            Assert.Equal(cppOut, rustOut);
        }

        // Fact inspection
        var (cppInspect, rustInspect) = router.GetExports<VnIntegrityInspectDelegate>("vn_translation_integrity_inspect");
        string fSrc = "Total $42.50 at https://example.com";
        string fDst = "Tổng $42.50 tại https://example.com";
        fixed (char* pS = fSrc, pD = fDst)
        {
            byte cppLit = 0, cppProt = 0, rustLit = 0, rustProt = 0;
            int cppRc = cppInspect(pS, fSrc.Length, pD, fDst.Length, &cppLit, &cppProt);
            int rustRc = rustInspect(pS, fSrc.Length, pD, fDst.Length, &rustLit, &rustProt);
            NativeBackendRouter.CompareStatus("M11", "vn_translation_integrity_inspect", cppRc, rustRc);
            Assert.Equal(cppLit, rustLit);
            Assert.Equal(cppProt, rustProt);
        }

        // Qwen response parser
        var (cppQwen, rustQwen) = router.GetExports<VnQwenTryReadDelegate>("vn_qwen_translation_try_read_output");
        string qJson = "  {\"translation\":\"Xin chào\"}  ";
        Span<char> cBuf = stackalloc char[64];
        Span<char> rBuf = stackalloc char[64];
        fixed (char* pJ = qJson, pC = cBuf, pR = rBuf)
        {
            int cLen = 0, rLen = 0;
            byte cOk = 0, rOk = 0;
            int cppRc = cppQwen(pJ, qJson.Length, pC, cBuf.Length, &cLen, &cOk);
            int rustRc = rustQwen(pJ, qJson.Length, pR, rBuf.Length, &rLen, &rOk);
            NativeBackendRouter.CompareStatus("M11", "vn_qwen_translation_try_read_output", cppRc, rustRc);
            Assert.Equal(cOk, rOk);
            Assert.Equal(new string(cBuf[..cLen]), new string(rBuf[..rLen]));
        }

        // Text formatting
        var (cppFmt, rustFmt) = router.GetExports<VnTextFormatDelegate>("vn_translation_format_text");
        string rawFmt = "First paragraph.\nSecond paragraph.";
        fixed (char* pF = rawFmt, pC = cBuf, pR = rBuf)
        {
            int cLen = 0, rLen = 0;
            int cppRc = cppFmt(pF, rawFmt.Length, pC, cBuf.Length, &cLen);
            int rustRc = rustFmt(pF, rawFmt.Length, pR, rBuf.Length, &rLen);
            NativeBackendRouter.CompareStatus("M11", "vn_translation_format_text", cppRc, rustRc);
            Assert.Equal(new string(cBuf[..cLen]), new string(rBuf[..rLen]));
        }
    }

    [Fact]
    public async Task RustTranslationEngine_ConvertCurrencyAsync_ParsesRustStringAmounts_HeadlessAndTargetHwnd()
    {
        string modelsDir = CreateSubDir("currency-models");
        string cacheDir = CreateSubDir("currency-cache");
        int unixToday = DateOnly.FromDateTime(DateTime.UtcNow).DayNumber - new DateOnly(1970, 1, 1).DayNumber;
        string rateJson = JsonSerializer.Serialize(new
        {
            @base = "USD",
            quote = "VND",
            rate = 25000.0,
            dateDay = unixToday,
            checkedDay = unixToday,
        });
        await File.WriteAllTextAsync(Path.Combine(cacheDir, "USD-VND.json"), rateJson);

        var store = new TranslationModelStore(Path.Combine(modelsDir, "translategemma-4b"));
        using (var headless = new RustTranslationEngine(store, cacheDir: cacheDir))
        {
            CurrencyConversion res = await headless.ConvertCurrencyAsync(
                new SelectedPrice(10.25m, "USD"),
                new RustTranslationEngine.CurrencyConversionRequest("VND", "en"),
                CancellationToken.None);
            Assert.Equal("VND", res.Target);
            Assert.Equal(256250m, res.Amount);
            Assert.NotNull(res.Rate);
            Assert.Equal(25000m, res.Rate!.Rate);
        }

        SharedStaTestRunner.RunAsync(async ct =>
        {
            using var wakeEngine = new RustTranslationEngine(store, cacheDir: cacheDir);
            CurrencyConversion res = await wakeEngine.ConvertCurrencyAsync(
                new SelectedPrice(2.5m, "USD"),
                new RustTranslationEngine.CurrencyConversionRequest("VND", "en"),
                ct);
            Assert.Equal("VND", res.Target);
            Assert.Equal(62500m, res.Amount);
            Assert.NotNull(res.Rate);
            Assert.Equal(25000m, res.Rate!.Rate);
        });
    }

    [Fact]
    public async Task SelectionReader_ConcurrentReplaceAndDispose_NeverThrowsInvalidOperationException()
    {
        for (int i = 0; i < 64; i++)
        {
            var reader = SelectionReaderSafeHandle.Create(i + 1, "{\"automaticWatching\":false,\"enableShiftHook\":false}", 0);
            using var barrier = new Barrier(2);
            Task replaceTask = Task.Run(() =>
            {
                barrier.SignalAndWait();
                try
                {
                    _ = reader.Replace(999_999, "concurrent");
                }
                catch (ObjectDisposedException)
                {
                    // Expected when Dispose wins the race before DangerousAddRef.
                }
            });
            Task disposeTask = Task.Run(() =>
            {
                barrier.SignalAndWait();
                reader.Dispose();
            });
            await Task.WhenAll(replaceTask, disposeTask);
        }

        for (int i = 0; i < 32; i++)
        {
            var service = new TranslationSelectionService(isBlocked: null, automaticWatching: true, enableShiftHook: false);
            var selection = new TranslationSelection(i + 1, "hello", new System.Windows.Rect(0, 0, 10, 10), IntPtr.Zero, CanReplace: true);
            using var barrier = new Barrier(2);
            Task<bool> replaceTask = Task.Run(async () =>
            {
                barrier.SignalAndWait();
                return await service.ReplaceAsync(selection, "world", CancellationToken.None);
            });
            Task disposeTask = Task.Run(() =>
            {
                barrier.SignalAndWait();
                service.Dispose();
            });
            await Task.WhenAll(replaceTask, disposeTask);
            Assert.False(await replaceTask);
        }
    }

    [Fact]
    public void RustTranslationEngine_TryLookupCache_MissesWithoutLoadingModelWeights()
    {
        string modelsDir = CreateSubDir("cache-lookup-models");
        string cacheDir = CreateSubDir("cache-lookup-cache");
        var store = new TranslationModelStore(Path.Combine(modelsDir, "translategemma-4b"));
        Assert.False(store.IsInstalled);

        using var engine = new RustTranslationEngine(store, cacheDir: cacheDir);
        using var service = new LocalTranslationService(engine);

        Assert.Null(service.TryGetCachedResult("Hello world", "en", "vi", CancellationToken.None));
        Assert.False(engine.IsCpuFallback);
    }

    [Fact]
    public async Task RustTranslationEngine_EnsureVulkanRuntimeAsync_CompletesWhenRuntimeAssetsExist()
    {
        string modelsDir = CreateSubDir("vulkan-models");
        string runtimeDir = CreateSubDir("vulkan-runtime");
        foreach (string assetName in new[] { "llama.dll", "ggml-vulkan.dll", "ggml-base.dll", "ggml.dll" })
        {
            await File.WriteAllBytesAsync(Path.Combine(runtimeDir, assetName), [1, 2, 3, 4]);
        }

        await RustTranslationEngine.EnsureVulkanRuntimeAsync(modelsDir, CancellationToken.None, runtimeDir);

        using var canceledCts = new CancellationTokenSource();
        canceledCts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => RustTranslationEngine.EnsureVulkanRuntimeAsync(modelsDir, canceledCts.Token, runtimeDir));
    }

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private unsafe delegate int VnDatePreservesWeekdaysDelegate(
        char* origPtr, int origLen, char* srcPtr, int srcLen,
        char* transPtr, int transLen, char* tgtPtr, int tgtLen, byte* outPreserved);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private unsafe delegate int VnIntegrityInspectDelegate(
        char* srcPtr, int srcLen, char* dstPtr, int dstLen, byte* outLit, byte* outProt);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private unsafe delegate int VnQwenTryReadDelegate(
        char* jsonPtr, int jsonLen, char* outBuf, int outCap, int* outLen, byte* outOk);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private unsafe delegate int VnTextFormatDelegate(
        char* textPtr, int textLen, char* outBuf, int outCap, int* outLen);

    // =========================================================================
    // Test doubles
    // =========================================================================

    private sealed class StubHttpMessageHandler(Func<HttpRequestMessage, HttpResponseMessage> respond) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            Task.FromResult(respond(request));
    }

    private sealed class StubTranslationEngine(
        Func<string, string, string, CancellationToken, Task<string>> translate,
        Action? onReleaseIdle = null,
        Action? onDispose = null) : ILocalTranslationEngine
    {
        public Task Disposal => Task.CompletedTask;

        public Task<string> TranslateAsync(string text, string sourceLanguage, string targetLanguage, CancellationToken cancellationToken) =>
            translate(text, sourceLanguage, targetLanguage, cancellationToken);

        public void ReleaseIdleResources() => onReleaseIdle?.Invoke();

        public void Dispose() => onDispose?.Invoke();
    }
}
