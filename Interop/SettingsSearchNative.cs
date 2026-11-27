using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// Stateless ABI 2.2 UTF-8 settings search P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static partial class SettingsSearchNative
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsSearchMatchRequest
    {
        internal nint TitleOrSourceUtf8;
        internal nint ContentUtf8;
        internal nint CombinedUtf8;
        internal nint QueryUtf8;
        internal uint TitleOrSourceLen;
        internal uint ContentLen;
        internal uint CombinedLen;
        internal uint QueryLen;
        internal uint Mode;
        internal uint Flags;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_search_normalize_utf8(
        byte* inputUtf8,
        uint inputLen,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_search_match_utf8(
        VnSettingsSearchMatchRequest* req,
        out int outScore);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_search_eval(
        SettingsStoreSafeHandle.VnSettingsSearchRequest* req,
        SettingsStoreSafeHandle.VnSettingsSearchOutput* ioOut);

    internal static unsafe string NormalizeUtf8(string? input)
    {
        if (string.IsNullOrWhiteSpace(input))
        {
            return string.Empty;
        }

        byte[] utf8 = Encoding.UTF8.GetBytes(input);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pIn = utf8)
            {
                int rc = vn_settings_search_normalize_utf8(pIn, (uint)utf8.Length, out owned);
                return rc == (int)NativeStatus.Ok && owned.Len > 0
                    ? Encoding.UTF8.GetString(owned.AsSpan())
                    : string.Empty;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe int MatchUtf8(
        uint mode,
        string? titleOrSource,
        string? content,
        string? combined,
        string? query,
        bool allowFuzzy)
    {
        byte[] tBytes = string.IsNullOrEmpty(titleOrSource) ? [] : Encoding.UTF8.GetBytes(titleOrSource);
        byte[] cBytes = string.IsNullOrEmpty(content) ? [] : Encoding.UTF8.GetBytes(content);
        byte[] mBytes = string.IsNullOrEmpty(combined) ? [] : Encoding.UTF8.GetBytes(combined);
        byte[] qBytes = string.IsNullOrEmpty(query) ? [] : Encoding.UTF8.GetBytes(query);

        fixed (byte* pT = tBytes)
        fixed (byte* pC = cBytes)
        fixed (byte* pM = mBytes)
        fixed (byte* pQ = qBytes)
        {
            var req = new VnSettingsSearchMatchRequest
            {
                TitleOrSourceUtf8 = tBytes.Length == 0 ? 0 : (nint)pT,
                ContentUtf8 = cBytes.Length == 0 ? 0 : (nint)pC,
                CombinedUtf8 = mBytes.Length == 0 ? 0 : (nint)pM,
                QueryUtf8 = qBytes.Length == 0 ? 0 : (nint)pQ,
                TitleOrSourceLen = (uint)tBytes.Length,
                ContentLen = (uint)cBytes.Length,
                CombinedLen = (uint)mBytes.Length,
                QueryLen = (uint)qBytes.Length,
                Mode = mode,
                Flags = allowFuzzy ? 1u : 0u
            };
            int rc = vn_settings_search_match_utf8(&req, out int score);
            return rc == (int)NativeStatus.Ok ? score : 0;
        }
    }

    internal static unsafe int EvalBatch(
        ReadOnlySpan<byte> arenaUtf8,
        ReadOnlySpan<SettingsStoreSafeHandle.VnSettingsSearchRowSpan> rows,
        ReadOnlySpan<byte> queryUtf8,
        Span<SettingsStoreSafeHandle.VnSettingsSearchMatchResult> results,
        out int written)
    {
        if (rows.IsEmpty || queryUtf8.IsEmpty)
        {
            written = 0;
            return (int)NativeStatus.Ok;
        }

        fixed (byte* pArena = arenaUtf8)
        fixed (SettingsStoreSafeHandle.VnSettingsSearchRowSpan* pRows = rows)
        fixed (byte* pQuery = queryUtf8)
        fixed (SettingsStoreSafeHandle.VnSettingsSearchMatchResult* pRes = results)
        {
            var req = new SettingsStoreSafeHandle.VnSettingsSearchRequest
            {
                ArenaUtf8 = arenaUtf8.IsEmpty ? 0 : (nint)pArena,
                Rows = (nint)pRows,
                QueryUtf8 = (nint)pQuery,
                ArenaLen = (uint)arenaUtf8.Length,
                RowCount = (uint)rows.Length,
                QueryLen = (uint)queryUtf8.Length,
                Pad0 = 0
            };
            var output = new SettingsStoreSafeHandle.VnSettingsSearchOutput
            {
                Results = results.IsEmpty ? 0 : (nint)pRes,
                Cap = (uint)results.Length,
                Written = 0
            };
            int rc = vn_settings_search_eval(&req, &output);
            written = checked((int)output.Written);
            return rc;
        }
    }
}
