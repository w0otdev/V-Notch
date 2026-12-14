using System.Runtime.InteropServices;
using System.Text;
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

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightEntranceSizeReq
    {
        internal double MeasureWidth;
        internal double DesiredHeight;
        internal double ActualHeight;
        internal double MarginLeft;
        internal double MarginTop;
        internal double MarginRight;
        internal double MarginBottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightEntranceSizeOut
    {
        internal double Width;
        internal double Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSpotlightFallbackReq
    {
        internal byte* TextUtf8;
        internal uint TextLen;
        internal uint Pad0;
        internal byte* KeyUtf8;
        internal uint KeyLen;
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
    private static partial int vn_spotlight_layout_resolve_measure_width_v2(
        double actualWidth,
        double configuredWidth,
        double* outWidth);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_layout_calculate_entrance_size_v2(
        VnSpotlightEntranceSizeReq* req,
        VnSpotlightEntranceSizeOut* outSize);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_system_catalog_extract_fallback_len_v2(
        byte* keywordsUtf8,
        uint keywordsLen,
        uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_system_catalog_should_use_fallback_v2(
        VnSpotlightFallbackReq* req,
        byte* outUseFallback);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_launcher_is_target_string_safe_v2(
        byte* targetUtf8,
        uint targetLen,
        byte* outSafe);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotlight_launcher_is_apps_folder_target_v2(
        byte* targetUtf8,
        uint targetLen,
        byte* outIsAppsFolder);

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
        double width = 0;
        NativeResult.RequireSuccess(
            vn_spotlight_layout_resolve_measure_width_v2(actualWidth, configuredWidth, &width),
            nameof(vn_spotlight_layout_resolve_measure_width_v2));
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
        var req = new VnSpotlightEntranceSizeReq
        {
            MeasureWidth = measureWidth,
            DesiredHeight = desiredHeight,
            ActualHeight = actualHeight,
            MarginLeft = marginLeft,
            MarginTop = marginTop,
            MarginRight = marginRight,
            MarginBottom = marginBottom,
        };
        VnSpotlightEntranceSizeOut size = default;
        NativeResult.RequireSuccess(
            vn_spotlight_layout_calculate_entrance_size_v2(&req, &size),
            nameof(vn_spotlight_layout_calculate_entrance_size_v2));
        return (size.Width, size.Height);
    }

    internal static int ExtractCatalogFallbackLength(string keywords) =>
        M05Native.WithUtf8(keywords, static utf8 =>
        {
            uint utf8ByteLen = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_spotlight_system_catalog_extract_fallback_len_v2(p, (uint)utf8.Length, &utf8ByteLen),
                    nameof(vn_spotlight_system_catalog_extract_fallback_len_v2));
            }

            int clamped = (int)Math.Min(utf8ByteLen, (uint)utf8.Length);
            return Encoding.UTF8.GetCharCount(utf8[..clamped]);
        });

    internal static bool ShouldUseCatalogFallback(string text, string key) =>
        M05Native.WithUtf8Pair(text, key, static (t, k) =>
        {
            byte useFallback = 0;
            fixed (byte* pText = t, pKey = k)
            {
                var req = new VnSpotlightFallbackReq
                {
                    TextUtf8 = pText,
                    TextLen = (uint)t.Length,
                    KeyUtf8 = pKey,
                    KeyLen = (uint)k.Length,
                };
                NativeResult.RequireSuccess(
                    vn_spotlight_system_catalog_should_use_fallback_v2(&req, &useFallback),
                    nameof(vn_spotlight_system_catalog_should_use_fallback_v2));
            }

            return useFallback != 0;
        });

    internal static bool IsTargetStringSafe(string target) =>
        M05Native.WithUtf8(target, static utf8 =>
        {
            byte safe = 0;
            fixed (byte* p = utf8)
            {
                return vn_spotlight_launcher_is_target_string_safe_v2(p, (uint)utf8.Length, &safe) ==
                       (int)NativeStatus.Ok && safe != 0;
            }
        });

    internal static bool IsAppsFolderTarget(string target) =>
        M05Native.WithUtf8(target, static utf8 =>
        {
            byte isApps = 0;
            fixed (byte* p = utf8)
            {
                return vn_spotlight_launcher_is_apps_folder_target_v2(p, (uint)utf8.Length, &isApps) ==
                       (int)NativeStatus.Ok && isApps != 0;
            }
        });
}
