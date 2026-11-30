using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// Thin ABI 2.2 interop facade for stateless M10 lyrics, artwork, Spotify TOTP, and progress formatting exports in <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M10Native
{
    internal const int LyricKindTtml = 0;
    internal const int LyricKindYouTubeXml = 1;
    internal const int LyricKindTimedJsonStartEnd = 2;
    internal const int LyricKindTimedJsonDuration = 3;
    internal const int LyricKindNetEaseYrc = 4;
    internal const int LyricKindKugouKrc = 5;
    internal const int LyricKindLrc = 6;
    internal const int LyricKindNetEaseJson = 7;
    internal const int LyricKindKugouKrcRaw = 8;

    internal const int LyricEncodingUtf8 = 0;
    internal const int LyricEncodingUtf16Le = 1;

    internal const int TransportToggle = 0;
    internal const int TransportNext = 1;
    internal const int TransportPrev = 2;
    internal const int TransportSeek = 3;

    internal const uint BrowserTabActivate = 0;
    internal const uint BrowserTabNavigateBack = 1;

    private const int Utf8StackThreshold = 256;
    private const int TotpBufferCapacity = 8;
    private const int TimeBufferCapacity = 32;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnProgressTickPod
    {
        public long PositionTicks;
        public long DurationTicks;
        public int State;
        public byte ShowIndeterminate;
        public byte DurationJustChanged;
        public ushort Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricWordPod
    {
        public long StartTicks;
        public long EndTicks;
        public int Utf8Offset;
        public int Utf8Len;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricLinePod
    {
        public long StartTicks;
        public int Utf8Offset;
        public int Utf8Len;
        public int WordOffset;
        public int WordCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTogglePinRequest
    {
        public byte* SessionKeyUtf8;
        public uint KeyLen;
        public byte KeepOnChange;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnArtworkBoundsRequest
    {
        public byte* BgraPixels;
        public double ScaleX;
        public double ScaleY;
        public int PixelsLen;
        public int Stride;
        public int Sw;
        public int Sh;
        public int Width;
        public int Height;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnArtworkBoundsResult
    {
        public int X;
        public int Y;
        public int W;
        public int H;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSubtitleFetchRequest
    {
        public byte* VideoIdUtf8;
        public uint IdLen;
        public byte Force;
        public byte Reserved0;
        public byte Reserved1;
        public byte Reserved2;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnLyricsParseRequest
    {
        public byte* Bytes;
        public uint Len;
        public int Kind;
        public int Encoding;
        public uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnTotpRequest
    {
        public byte* Secret;
        public long TimestampMs;
        public uint SecretLen;
        public uint Reserved;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_artwork_detect_bounds(
        VnArtworkBoundsRequest* req,
        VnArtworkBoundsResult* outBounds);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_lyrics_parse_blob(
        VnLyricsParseRequest* req,
        VnOwnedBytes* outPostcard);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_lyrics_decode_krc(
        byte* krcBytes,
        uint krcLen,
        VnOwnedBytes* outUtf8Text);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_spotify_totp_generate(
        VnTotpRequest* req,
        byte* outDigits6,
        uint cap,
        uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_progress_format_time_utf8(
        long timeTicks,
        byte* outUtf8,
        uint cap,
        uint* outLen);

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        byte[]? rented = null;
        try
        {
            Span<byte> buf = AllocateUtf8Buf(text, ref rented, stackalloc byte[Utf8StackThreshold]);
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

    private static Span<byte> AllocateUtf8Buf(string? text, ref byte[]? rented, Span<byte> stackBuf)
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

    internal static bool TryDetectArtworkBounds(
        ReadOnlySpan<byte> bgraPixels,
        int stride,
        int sw,
        int sh,
        int width,
        int height,
        double scaleX,
        double scaleY,
        out VnArtworkBoundsResult bounds)
    {
        bounds = default;
        fixed (byte* pPixels = bgraPixels)
        {
            var req = new VnArtworkBoundsRequest
            {
                BgraPixels = pPixels,
                ScaleX = scaleX,
                ScaleY = scaleY,
                PixelsLen = bgraPixels.Length,
                Stride = stride,
                Sw = sw,
                Sh = sh,
                Width = width,
                Height = height,
            };
            VnArtworkBoundsResult res = default;
            int rc = vn_media_artwork_detect_bounds(&req, &res);
            if (rc != (int)NativeStatus.Ok)
            {
                return false;
            }

            bounds = res;
            return true;
        }
    }

    internal static VnArtworkBoundsResult DetectArtworkBoundsRaw(
        byte* bgraPixels,
        int pixelsLen,
        int stride,
        int sw,
        int sh,
        int width,
        int height,
        double scaleX,
        double scaleY)
    {
        var req = new VnArtworkBoundsRequest
        {
            BgraPixels = bgraPixels,
            ScaleX = scaleX,
            ScaleY = scaleY,
            PixelsLen = pixelsLen,
            Stride = stride,
            Sw = sw,
            Sh = sh,
            Width = width,
            Height = height,
        };
        VnArtworkBoundsResult res = default;
        NativeResult.RequireSuccess(
            vn_media_artwork_detect_bounds(&req, &res),
            nameof(vn_media_artwork_detect_bounds));
        return res;
    }

    internal static List<LyricLine> ParseLyricsBlob(
        ReadOnlySpan<byte> bytes,
        int kind,
        int encoding = LyricEncodingUtf8)
    {
        if (bytes.IsEmpty)
        {
            return [];
        }

        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pBytes = bytes)
            {
                var req = new VnLyricsParseRequest
                {
                    Bytes = pBytes,
                    Len = (uint)bytes.Length,
                    Kind = kind,
                    Encoding = encoding,
                };
                NativeResult.RequireSuccess(
                    vn_lyrics_parse_blob(&req, &owned),
                    nameof(vn_lyrics_parse_blob));
            }

            return DecodeParsedLyricsPostcard(owned.AsSpan());
        }
        finally
        {
            owned.Free();
        }
    }

    internal static List<LyricLine> ParseLyricsText(string? text, int kind) =>
        WithUtf8(text, utf8 => ParseLyricsBlob(utf8, kind, LyricEncodingUtf8));

    internal static string DecodeKrc(ReadOnlySpan<byte> krcBytes)
    {
        VnOwnedBytes owned = default;
        fixed (byte* pBytes = krcBytes)
        {
            NativeResult.RequireSuccess(
                vn_lyrics_decode_krc(pBytes, (uint)krcBytes.Length, &owned),
                nameof(vn_lyrics_decode_krc));
        }

        return CopyOwnedUtf8AndFree(ref owned);
    }

    internal static string GenerateSpotifyTotp(ReadOnlySpan<byte> secret, long timestampMs)
    {
        byte* buf = stackalloc byte[TotpBufferCapacity];
        uint outLen = 0;
        fixed (byte* pSecret = secret)
        {
            var req = new VnTotpRequest
            {
                Secret = pSecret,
                TimestampMs = timestampMs,
                SecretLen = (uint)secret.Length,
            };
            NativeResult.RequireSuccess(
                vn_spotify_totp_generate(&req, buf, TotpBufferCapacity, &outLen),
                nameof(vn_spotify_totp_generate));
        }

        return Encoding.ASCII.GetString(new ReadOnlySpan<byte>(buf, (int)outLen));
    }

    internal static string FormatProgressTime(TimeSpan time)
    {
        byte* buf = stackalloc byte[TimeBufferCapacity];
        uint outLen = 0;
        NativeResult.RequireSuccess(
            vn_progress_format_time_utf8(time.Ticks, buf, TimeBufferCapacity, &outLen),
            nameof(vn_progress_format_time_utf8));
        return outLen > 0
            ? Encoding.UTF8.GetString(new ReadOnlySpan<byte>(buf, (int)outLen))
            : "0:00";
    }

    internal static List<LyricLine> ConvertParsedLyricsJson(JsonElement lyricsElement)
    {
        if (lyricsElement.ValueKind != JsonValueKind.Object)
        {
            return [];
        }

        string text = lyricsElement.TryGetProperty("text", out var textProp) && textProp.ValueKind == JsonValueKind.String
            ? textProp.GetString() ?? string.Empty
            : string.Empty;

        var lines = ReadLinePodsFromJson(lyricsElement);
        var words = ReadWordPodsFromJson(lyricsElement);
        return BuildLyricLines(lines, words, Encoding.UTF8.GetBytes(text));
    }

    private static VnLyricLinePod[] ReadLinePodsFromJson(JsonElement root)
    {
        if (!root.TryGetProperty("lines", out var arr) || arr.ValueKind != JsonValueKind.Array)
        {
            return [];
        }

        var lines = new VnLyricLinePod[arr.GetArrayLength()];
        int i = 0;
        foreach (var item in arr.EnumerateArray())
        {
            lines[i++] = new VnLyricLinePod
            {
                StartTicks = item.GetProperty("start_ticks").GetInt64(),
                Utf8Offset = item.GetProperty("utf8_offset").GetInt32(),
                Utf8Len = item.GetProperty("utf8_len").GetInt32(),
                WordOffset = item.GetProperty("word_offset").GetInt32(),
                WordCount = item.GetProperty("word_count").GetInt32(),
            };
        }

        return lines;
    }

    private static VnLyricWordPod[] ReadWordPodsFromJson(JsonElement root)
    {
        if (!root.TryGetProperty("words", out var arr) || arr.ValueKind != JsonValueKind.Array)
        {
            return [];
        }

        var words = new VnLyricWordPod[arr.GetArrayLength()];
        int i = 0;
        foreach (var item in arr.EnumerateArray())
        {
            words[i++] = new VnLyricWordPod
            {
                StartTicks = item.GetProperty("start_ticks").GetInt64(),
                EndTicks = item.GetProperty("end_ticks").GetInt64(),
                Utf8Offset = item.GetProperty("utf8_offset").GetInt32(),
                Utf8Len = item.GetProperty("utf8_len").GetInt32(),
            };
        }

        return words;
    }

    private static List<LyricLine> DecodeParsedLyricsPostcard(ReadOnlySpan<byte> payload)
    {
        if (payload.IsEmpty)
        {
            return [];
        }

        int pos = 0;
        int lineCount = checked((int)ReadVarUInt64(payload, ref pos));
        var lines = new VnLyricLinePod[lineCount];
        for (int i = 0; i < lineCount; i++)
        {
            lines[i] = new VnLyricLinePod
            {
                StartTicks = ReadZigZag64(payload, ref pos),
                Utf8Offset = ReadZigZag32(payload, ref pos),
                Utf8Len = ReadZigZag32(payload, ref pos),
                WordOffset = ReadZigZag32(payload, ref pos),
                WordCount = ReadZigZag32(payload, ref pos),
            };
        }

        int wordCount = checked((int)ReadVarUInt64(payload, ref pos));
        var words = new VnLyricWordPod[wordCount];
        for (int i = 0; i < wordCount; i++)
        {
            words[i] = new VnLyricWordPod
            {
                StartTicks = ReadZigZag64(payload, ref pos),
                EndTicks = ReadZigZag64(payload, ref pos),
                Utf8Offset = ReadZigZag32(payload, ref pos),
                Utf8Len = ReadZigZag32(payload, ref pos),
            };
        }

        int textLen = checked((int)ReadVarUInt64(payload, ref pos));
        ReadOnlySpan<byte> textUtf8 = payload.Slice(pos, textLen);
        return BuildLyricLines(lines, words, textUtf8);
    }

    private static List<LyricLine> BuildLyricLines(
        VnLyricLinePod[] lines,
        VnLyricWordPod[] words,
        ReadOnlySpan<byte> textUtf8)
    {
        var result = new List<LyricLine>(lines.Length);
        for (int i = 0; i < lines.Length; i++)
        {
            VnLyricLinePod line = lines[i];
            if (line.Utf8Offset < 0 || line.Utf8Len < 0 || line.Utf8Offset + line.Utf8Len > textUtf8.Length)
            {
                continue;
            }

            ReadOnlySpan<byte> lineUtf8 = textUtf8.Slice(line.Utf8Offset, line.Utf8Len);
            string lineText = Encoding.UTF8.GetString(lineUtf8);
            LyricWord[]? lineWords = BuildLineWords(lineUtf8, words, line.WordOffset, line.WordCount);
            result.Add(new LyricLine(TimeSpan.FromTicks(line.StartTicks), lineText, lineWords));
        }

        return result;
    }

    private static LyricWord[]? BuildLineWords(
        ReadOnlySpan<byte> lineUtf8,
        VnLyricWordPod[] allWords,
        int wordOffset,
        int wordCount)
    {
        if (wordCount <= 0 || wordOffset < 0 || wordOffset + wordCount > allWords.Length)
        {
            return null;
        }

        var result = new LyricWord[wordCount];
        for (int i = 0; i < wordCount; i++)
        {
            VnLyricWordPod w = allWords[wordOffset + i];
            int charOffset = 0;
            int charLen = 0;
            if (w.Utf8Offset >= 0 && w.Utf8Len >= 0 && w.Utf8Offset + w.Utf8Len <= lineUtf8.Length)
            {
                charOffset = Encoding.UTF8.GetCharCount(lineUtf8[..w.Utf8Offset]);
                charLen = Encoding.UTF8.GetCharCount(lineUtf8.Slice(w.Utf8Offset, w.Utf8Len));
            }

            result[i] = new LyricWord(
                TimeSpan.FromTicks(w.StartTicks),
                TimeSpan.FromTicks(w.EndTicks),
                charOffset,
                charLen);
        }

        return result;
    }

    private static ulong ReadVarUInt64(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong value = 0;
        int shift = 0;
        while (pos < data.Length)
        {
            byte b = data[pos++];
            value |= (ulong)(b & 0x7F) << shift;
            if ((b & 0x80) == 0)
            {
                return value;
            }

            shift += 7;
        }

        throw new InvalidDataException("Truncated postcard varint payload.");
    }

    private static long ReadZigZag64(ReadOnlySpan<byte> data, ref int pos)
    {
        ulong raw = ReadVarUInt64(data, ref pos);
        return (long)(raw >> 1) ^ -(long)(raw & 1UL);
    }

    private static int ReadZigZag32(ReadOnlySpan<byte> data, ref int pos)
    {
        uint raw = unchecked((uint)ReadVarUInt64(data, ref pos));
        return (int)(raw >> 1) ^ -(int)(raw & 1U);
    }
}
