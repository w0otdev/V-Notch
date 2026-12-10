using System.Buffers;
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

        int maxBytes = Encoding.UTF8.GetMaxByteCount(input.Length);
        byte[]? rented = null;
        VnOwnedBytes owned = default;
        try
        {
            Span<byte> buf = maxBytes <= 512
                ? stackalloc byte[512]
                : (rented = ArrayPool<byte>.Shared.Rent(maxBytes));
            int written = Encoding.UTF8.GetBytes(input, buf);
            fixed (byte* pIn = buf[..written])
            {
                int rc = vn_settings_search_normalize_utf8(pIn, (uint)written, out owned);
                return rc == (int)NativeStatus.Ok && owned.Len > 0
                    ? Encoding.UTF8.GetString(owned.AsSpan())
                    : string.Empty;
            }
        }
        finally
        {
            owned.Free();
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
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
        int maxT = string.IsNullOrEmpty(titleOrSource) ? 0 : Encoding.UTF8.GetMaxByteCount(titleOrSource.Length);
        int maxC = string.IsNullOrEmpty(content) ? 0 : Encoding.UTF8.GetMaxByteCount(content.Length);
        int maxM = string.IsNullOrEmpty(combined) ? 0 : Encoding.UTF8.GetMaxByteCount(combined.Length);
        int maxQ = string.IsNullOrEmpty(query) ? 0 : Encoding.UTF8.GetMaxByteCount(query.Length);
        int totalMax = maxT + maxC + maxM + maxQ;
        byte[]? rented = null;
        try
        {
            Span<byte> scratch = totalMax <= 1024
                ? stackalloc byte[1024]
                : (rented = ArrayPool<byte>.Shared.Rent(totalMax));
            int off = 0;
            int lenT = maxT == 0 ? 0 : Encoding.UTF8.GetBytes(titleOrSource, scratch.Slice(off, maxT));
            ReadOnlySpan<byte> tSpan = scratch.Slice(off, lenT);
            off += lenT;
            int lenC = maxC == 0 ? 0 : Encoding.UTF8.GetBytes(content, scratch.Slice(off, maxC));
            ReadOnlySpan<byte> cSpan = scratch.Slice(off, lenC);
            off += lenC;
            int lenM = maxM == 0 ? 0 : Encoding.UTF8.GetBytes(combined, scratch.Slice(off, maxM));
            ReadOnlySpan<byte> mSpan = scratch.Slice(off, lenM);
            off += lenM;
            int lenQ = maxQ == 0 ? 0 : Encoding.UTF8.GetBytes(query, scratch.Slice(off, maxQ));
            ReadOnlySpan<byte> qSpan = scratch.Slice(off, lenQ);

            fixed (byte* pT = tSpan)
            fixed (byte* pC = cSpan)
            fixed (byte* pM = mSpan)
            fixed (byte* pQ = qSpan)
            {
                var req = new VnSettingsSearchMatchRequest
                {
                    TitleOrSourceUtf8 = lenT == 0 ? 0 : (nint)pT,
                    ContentUtf8 = lenC == 0 ? 0 : (nint)pC,
                    CombinedUtf8 = lenM == 0 ? 0 : (nint)pM,
                    QueryUtf8 = lenQ == 0 ? 0 : (nint)pQ,
                    TitleOrSourceLen = (uint)lenT,
                    ContentLen = (uint)lenC,
                    CombinedLen = (uint)lenM,
                    QueryLen = (uint)lenQ,
                    Mode = mode,
                    Flags = allowFuzzy ? 1u : 0u
                };
                int rc = vn_settings_search_match_utf8(&req, out int score);
                return rc == (int)NativeStatus.Ok ? score : 0;
            }
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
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
