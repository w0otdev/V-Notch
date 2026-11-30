using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 POD structs, marshalling helpers, and M11 handle P/Invoke declarations backed by <c>vnotch_rust.dll</c>.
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

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        if (string.IsNullOrEmpty(text))
        {
            return callback(ReadOnlySpan<byte>.Empty);
        }

        byte[]? rented = null;
        try
        {
            int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
            Span<byte> stackBuf = stackalloc byte[Utf8StackThreshold];
            Span<byte> buf = maxBytes > stackBuf.Length
                ? (rented = ArrayPool<byte>.Shared.Rent(maxBytes))
                : stackBuf;
            int written = Encoding.UTF8.GetBytes(text, buf);
            return callback(buf[..written]);
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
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
}
