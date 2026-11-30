using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Services.Spotlight;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 POD structs and stateless M09 P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M09Native
{
    internal const uint PrefsOpGetSnapshot = 0;
    internal const uint PrefsOpSetApp = 1;
    internal const uint PrefsOpSetExcludedFolders = 2;
    internal const uint PrefsOpAddExcludedFolder = 3;
    internal const uint PrefsOpRemoveExcludedFolder = 4;
    internal const uint PrefsOpFlush = 5;

    internal const uint UsageOpGetStats = 0;
    internal const uint UsageOpSetEnabled = 1;
    internal const uint UsageOpClearHistory = 2;
    internal const uint UsageOpFlush = 3;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightQueryReq
    {
        internal byte* QueryUtf8;
        internal uint QueryLen;
        internal int Limit;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightExecuteReq
    {
        internal byte* TargetUtf8;
        internal uint TargetLen;
        internal byte RevealInExplorer;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnChatRepoCreateReq
    {
        internal byte* StoreDirUtf8;
        internal uint DirLen;
        internal uint Pad0;
        internal byte* LegacyPathUtf8;
        internal uint LegacyLen;
        internal uint Pad1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnChatRepoLoadReq
    {
        internal byte* ChatIdUtf8;
        internal uint IdLen;
        internal int Before;
        internal int Count;
        internal uint Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnChatRepoLatestReq
    {
        internal byte* ProviderUtf8;
        internal uint ProviderLen;
        internal uint Pad0;
        internal byte* ModelUtf8;
        internal uint ModelLen;
        internal uint Pad1;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightPrefsCmdReq
    {
        internal uint Op;
        internal uint PayloadLen;
        internal byte* PayloadJsonUtf8;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightUsageCmdReq
    {
        internal uint Op;
        internal byte Enabled;
        internal fixed byte Reserved[3];
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightModelFormatReq
    {
        internal byte* ModelUtf8;
        internal uint ModelLen;
        internal uint Pad0;
        internal byte* ProviderUtf8;
        internal uint ProviderLen;
        internal uint Pad1;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_prune_context(
        byte* messagesJsonUtf8,
        uint jsonLen,
        VnOwnedBytes* outPrunedJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_ai_format_model_name(
        VnSpotlightModelFormatReq* req,
        VnOwnedBytes* outNameUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_layout_resolve_measure_width(
        double actualWidth,
        double configuredWidth,
        out double outWidth);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_layout_calculate_entrance_size(
        double measureWidth,
        double desiredHeight,
        double actualHeight,
        double marginLeft,
        double marginTop,
        double marginRight,
        double marginBottom,
        out double outWidth,
        out double outHeight);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_system_catalog_extract_fallback_len(
        ReadOnlySpan<char> keywordsPtr,
        int keywordsLen,
        out int outLen);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_system_catalog_should_use_fallback(
        ReadOnlySpan<char> textPtr,
        int textLen,
        ReadOnlySpan<char> keyPtr,
        int keyLen,
        out byte outUseFallback);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_launcher_is_target_string_safe(
        ReadOnlySpan<char> target,
        int targetLen,
        out byte outSafe);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_spotlight_launcher_is_apps_folder_target(
        ReadOnlySpan<char> target,
        int targetLen,
        out byte outIsAppsFolder);

    internal static string FormatModelName(string? model, string? provider) =>
        M05Native.WithUtf8Pair(model, provider, static (m, p) =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* pModel = m, pProv = p)
            {
                var req = new VnSpotlightModelFormatReq
                {
                    ModelUtf8 = pModel,
                    ModelLen = (uint)m.Length,
                    ProviderUtf8 = pProv,
                    ProviderLen = (uint)p.Length,
                };
                NativeResult.RequireSuccess(
                    vn_spotlight_ai_format_model_name(&req, &owned),
                    nameof(vn_spotlight_ai_format_model_name));
            }

            return M05Native.CopyOwnedUtf8AndFree(ref owned);
        });

    internal static List<SpotlightAiMessage> PruneAiContext(IReadOnlyList<SpotlightAiMessage> messages)
    {
        if (messages.Count == 0)
        {
            return [];
        }

        string json = JsonSerializer.Serialize(messages);
        string prunedJson = M05Native.WithUtf8(json, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_spotlight_ai_prune_context(p, (uint)utf8.Length, &owned),
                    nameof(vn_spotlight_ai_prune_context));
            }

            return M05Native.CopyOwnedUtf8AndFree(ref owned);
        });
        return JsonSerializer.Deserialize<List<SpotlightAiMessage>>(prunedJson) ?? [];
    }

    internal static double ResolveMeasureWidth(double actualWidth, double configuredWidth)
    {
        NativeResult.RequireSuccess(
            vn_spotlight_layout_resolve_measure_width(actualWidth, configuredWidth, out double width),
            nameof(vn_spotlight_layout_resolve_measure_width));
        return width;
    }

    internal static (double Width, double Height) CalculateEntranceSize(
        double measureWidth,
        double desiredHeight,
        double actualHeight,
        double marginLeft,
        double marginTop,
        double marginRight,
        double marginBottom)
    {
        NativeResult.RequireSuccess(
            vn_spotlight_layout_calculate_entrance_size(
                measureWidth,
                desiredHeight,
                actualHeight,
                marginLeft,
                marginTop,
                marginRight,
                marginBottom,
                out double width,
                out double height),
            nameof(vn_spotlight_layout_calculate_entrance_size));
        return (width, height);
    }

    internal static int ExtractCatalogFallbackLength(string keywords)
    {
        ReadOnlySpan<char> span = keywords.AsSpan();
        NativeResult.RequireSuccess(
            vn_spotlight_system_catalog_extract_fallback_len(span, span.Length, out int len),
            nameof(vn_spotlight_system_catalog_extract_fallback_len));
        return len;
    }

    internal static bool ShouldUseCatalogFallback(string text, string key)
    {
        ReadOnlySpan<char> textSpan = text.AsSpan();
        ReadOnlySpan<char> keySpan = key.AsSpan();
        NativeResult.RequireSuccess(
            vn_spotlight_system_catalog_should_use_fallback(
                textSpan,
                textSpan.Length,
                keySpan,
                keySpan.Length,
                out byte useFallback),
            nameof(vn_spotlight_system_catalog_should_use_fallback));
        return useFallback != 0;
    }

    internal static bool IsTargetStringSafe(string target)
    {
        ReadOnlySpan<char> span = target.AsSpan();
        return vn_spotlight_launcher_is_target_string_safe(span, span.Length, out byte safe) == 0 && safe != 0;
    }

    internal static bool IsAppsFolderTarget(string target)
    {
        ReadOnlySpan<char> span = target.AsSpan();
        return vn_spotlight_launcher_is_apps_folder_target(span, span.Length, out byte isApps) == 0 && isApps != 0;
    }
}
