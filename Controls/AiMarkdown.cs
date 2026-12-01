using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows;
using System.Windows.Documents;
using System.Windows.Media;
using VNotch.Interop;

namespace VNotch.Controls;

internal static partial class AiMarkdown
{
    private const uint StreamCloseSpansFlag = 4;
    private const uint LinkImagesFlag = 8;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMarkdownWordSlice
    {
        public int Start;
        public int Length;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMarkdownBoundarySummary
    {
        public byte HasUnclosedFence;
        public byte FenceChar;
        public byte FenceCount;
        public byte HasUnclosedInlineCode;
        public byte InlineCodeTicks;
        public byte HasUnclosedBold;
        public byte BoldChar;
        public byte HasUnclosedItalic;
        public byte ItalicChar;
        public byte BoldOuter;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnMarkdownBoundarySummaryV2
    {
        public byte HasUnclosedFence;
        public byte FenceChar;
        public byte FenceCount;
        public byte HasUnclosedInlineCode;
        public byte InlineCodeTicks;
        public byte HasUnclosedBold;
        public byte BoldChar;
        public byte HasUnclosedItalic;
        public byte ItalicChar;
        public byte BoldOuter;
        private byte _pad0;
        private byte _pad1;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMarkdownWordSpansOutV2
    {
        public VnMarkdownWordSlice* Spans;
        public uint Cap;
        public uint Written;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_markdown_scan_word_spans_utf8_v2(
        ReadOnlySpan<byte> md,
        uint mdLen,
        ref VnMarkdownWordSpansOutV2 ioOut);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_markdown_scan_span_boundaries_utf8_v2(
        ReadOnlySpan<byte> md,
        uint mdLen,
        out VnMarkdownBoundarySummaryV2 outSummary);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_markdown_plain_preview_utf8(
        ReadOnlySpan<byte> md,
        uint mdLen,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_markdown_parse_ir_utf8(
        ReadOnlySpan<byte> md,
        uint mdLen,
        uint flags,
        out VnOwnedBytes outPostcardIr);

    private static readonly FontFamily FallbackBodyFont = VNotch.Services.AppFonts.Get();
    private static readonly MarkdownFlowOptions CachedMediumOptions = CreateAiFlowOptions(FallbackBodyFont, normalBody: false);
    private static readonly MarkdownFlowOptions CachedNormalOptions = CreateAiFlowOptions(FallbackBodyFont, normalBody: true);
    private static readonly MarkdownFlowOptions CachedBoldOptions = CreateAiFlowOptions(FallbackBodyFont, normalBody: false, uniformBold: true);

    internal static unsafe int ScanWordSpans(
        ReadOnlySpan<char> text,
        Span<VnMarkdownWordSlice> outSpans,
        out int outWritten)
    {
        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        byte[]? rented = maxBytes > 2048 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> utf8 = rented is null ? stackalloc byte[2048] : rented;
        try
        {
            int byteLen = Encoding.UTF8.GetBytes(text, utf8);
            ReadOnlySpan<byte> utf8Slice = utf8[..byteLen];
            fixed (VnMarkdownWordSlice* pSpans = outSpans)
            {
                var ioOut = new VnMarkdownWordSpansOutV2
                {
                    Spans = outSpans.IsEmpty ? null : pSpans,
                    Cap = (uint)outSpans.Length,
                    Written = 0
                };
                int status = vn_markdown_scan_word_spans_utf8_v2(utf8Slice, (uint)byteLen, ref ioOut);
                outWritten = (int)ioOut.Written;
                if (status != 0) return status;

                int bytePos = 0;
                int charPos = 0;
                for (int i = 0; i < outWritten; i++)
                {
                    int bStart = outSpans[i].Start;
                    int bEnd = bStart + outSpans[i].Length;
                    if (bStart > bytePos)
                    {
                        charPos += Encoding.UTF8.GetCharCount(utf8Slice[bytePos..bStart]);
                    }
                    int cStart = charPos;
                    int cLen = bEnd > bStart ? Encoding.UTF8.GetCharCount(utf8Slice[bStart..bEnd]) : 0;
                    outSpans[i] = new VnMarkdownWordSlice { Start = cStart, Length = cLen };
                    bytePos = bEnd;
                    charPos += cLen;
                }
                return status;
            }
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static VnMarkdownBoundarySummaryV2 ScanSpanBoundariesV2(ReadOnlySpan<char> markdown)
    {
        int maxBytes = Encoding.UTF8.GetMaxByteCount(markdown.Length);
        byte[]? rented = maxBytes > 2048 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> utf8 = rented is null ? stackalloc byte[2048] : rented;
        try
        {
            int len = Encoding.UTF8.GetBytes(markdown, utf8);
            vn_markdown_scan_span_boundaries_utf8_v2(utf8[..len], (uint)len, out var summary);
            return summary;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static VnMarkdownBoundarySummary ScanSpanBoundaries(ReadOnlySpan<char> markdown)
    {
        var summary = ScanSpanBoundariesV2(markdown);
        return new VnMarkdownBoundarySummary
        {
            HasUnclosedFence = summary.HasUnclosedFence,
            FenceChar = summary.FenceChar,
            FenceCount = summary.FenceCount,
            HasUnclosedInlineCode = summary.HasUnclosedInlineCode,
            InlineCodeTicks = summary.InlineCodeTicks,
            HasUnclosedBold = summary.HasUnclosedBold,
            BoldChar = summary.BoldChar,
            HasUnclosedItalic = summary.HasUnclosedItalic,
            ItalicChar = summary.ItalicChar,
            BoldOuter = summary.BoldOuter
        };
    }

    internal static List<MarkdownIrOp> ParseIr(
        string markdown,
        bool httpsOnlyLinks = false,
        bool softBreakAsSpace = false,
        bool streamCloseSpans = false,
        bool linkImages = false)
    {
        if (string.IsNullOrEmpty(markdown))
        {
            return [];
        }

        uint flags = (httpsOnlyLinks ? 1u : 0u) |
                     (softBreakAsSpace ? 2u : 0u) |
                     (streamCloseSpans ? StreamCloseSpansFlag : 0u) |
                     (linkImages ? LinkImagesFlag : 0u);
        int maxBytes = Encoding.UTF8.GetMaxByteCount(markdown.Length);
        byte[]? rented = maxBytes > 2048 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> utf8 = rented is null ? stackalloc byte[2048] : rented;
        VnOwnedBytes owned = default;
        try
        {
            int len = Encoding.UTF8.GetBytes(markdown, utf8);
            NativeResult.RequireSuccess(
                vn_markdown_parse_ir_utf8(utf8[..len], (uint)len, flags, out owned),
                nameof(vn_markdown_parse_ir_utf8));
            return MarkdownIrReader.Decode(owned.AsSpan());
        }
        finally
        {
            owned.Free();
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static MarkdownFlowOptions ResolveFlowOptions(FontFamily? fontFamily, bool normalBody, bool uniformBold)
    {
        var font = fontFamily
            ?? (FontFamily?)Application.Current?.TryFindResource("SFProDisplay")
            ?? FallbackBodyFont;

        return ReferenceEquals(font, FallbackBodyFont)
            ? (uniformBold ? CachedBoldOptions : normalBody ? CachedNormalOptions : CachedMediumOptions)
            : CreateAiFlowOptions(font, normalBody, uniformBold);
    }

    private static MarkdownFlowOptions CreateAiFlowOptions(FontFamily font, bool normalBody, bool uniformBold = false)
    {
        var defaults = MarkdownFlowOptions.Default;
        return new()
        {
            BodyFont = font,
            BodyFontWeight = uniformBold ? FontWeights.Bold : normalBody ? FontWeights.Normal : FontWeights.Medium,
            CodeFont = uniformBold ? font : defaults.CodeFont,
            CodeFontWeight = uniformBold ? FontWeights.Bold : defaults.CodeFontWeight,
            BodyForeground = SpotlightChatPalette.Primary,
            CodeForeground = SpotlightChatPalette.Primary,
            CodeBackground = SpotlightChatPalette.Surface,
            InlineCodeForeground = SpotlightChatPalette.Primary,
            InlineCodeBackground = SpotlightChatPalette.Surface,
            QuoteForeground = SpotlightChatPalette.Secondary,
            LinkForeground = SpotlightChatPalette.Link,
            LinkMode = MarkdownLinkMode.LabelWithUrlSuffix
        };
    }

    internal static string ToPlainTextPreview(string markdown)
    {
        if (string.IsNullOrWhiteSpace(markdown)) return string.Empty;

        int maxBytes = Encoding.UTF8.GetMaxByteCount(markdown.Length);
        byte[]? rented = maxBytes > 2048 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> utf8 = rented is null ? stackalloc byte[2048] : rented;
        VnOwnedBytes owned = default;
        try
        {
            int len = Encoding.UTF8.GetBytes(markdown, utf8);
            NativeResult.RequireSuccess(
                vn_markdown_plain_preview_utf8(utf8[..len], (uint)len, out owned),
                nameof(vn_markdown_plain_preview_utf8));
            return Encoding.UTF8.GetString(owned.AsSpan());
        }
        finally
        {
            owned.Free();
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static FlowDocument Render(string markdown, FontFamily? fontFamily = null, bool normalBody = false,
        bool uniformBold = false) =>
        MarkdownWpfRenderer.RenderFlowDocument(markdown, ResolveFlowOptions(fontFamily, normalBody, uniformBold));
}
