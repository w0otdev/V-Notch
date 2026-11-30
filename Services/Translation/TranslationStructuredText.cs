using System.Globalization;
using System.Net;
using System.Runtime.InteropServices;
using System.Text;
using VNotch.Controls;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal static partial class TranslationStructuredText
{
    private const int BufferTooSmallStatus = -2;

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSubTextSlice
    {
        public int Offset;
        public int Length;
    }

    internal static bool HasMarkdown(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return false;
        }

        List<MarkdownIrOp> ops = AiMarkdown.ParseIr(text, linkImages: true);
        for (int i = 0; i < ops.Count; i++)
        {
            if (ops[i].Kind is not (
                MarkdownIrOpKind.StartParagraph or
                MarkdownIrOpKind.EndParagraph or
                MarkdownIrOpKind.Text or
                MarkdownIrOpKind.SoftBreak or
                MarkdownIrOpKind.HardBreak))
            {
                return true;
            }
        }

        return false;
    }

    internal static bool IsEmoji(string element) => ContainsEmoji(element.AsSpan());

    internal static bool IsOnlyIcons(string text) => ContainsOnlyIcons(text, allowWhitespace: true);

    internal static string NormalizeSocialIcons(string text)
    {
        if (string.IsNullOrEmpty(text) || !text.Contains("fbcdn.net", StringComparison.OrdinalIgnoreCase))
        {
            return text;
        }

        List<MarkdownIrOp> ops = AiMarkdown.ParseIr(text, linkImages: true);
        List<(string Label, string Url)> icons = CollectSocialIconLinks(ops);
        if (icons.Count == 0)
        {
            return text;
        }

        return ReplaceSocialIconTokens(text, icons);
    }

    internal static bool IsSocialIcon(string? url, string label)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) ||
            uri.Scheme != "https" ||
            !(uri.Host.Equals("fbcdn.net", StringComparison.OrdinalIgnoreCase) ||
              uri.Host.EndsWith(".fbcdn.net", StringComparison.OrdinalIgnoreCase)) ||
            !uri.AbsolutePath.StartsWith("/images/emoji.php/", StringComparison.Ordinal))
        {
            return false;
        }

        return ContainsOnlyIcons(label, allowWhitespace: false);
    }

    internal static async Task<string> TranslateAsync(
        string text,
        Func<string, CancellationToken, Task<string>> translate,
        CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        string[]? sourceSignature = SourceSignature(text);
        if (sourceSignature == null)
        {
            return text;
        }

        string translated = await translate(text, ct).ConfigureAwait(false);
        ct.ThrowIfCancellationRequested();
        if (!sourceSignature.SequenceEqual(Signature(translated)))
        {
            throw new TranslationException("translation.literalsChanged");
        }

        return translated;
    }

    private static unsafe bool ContainsEmoji(ReadOnlySpan<char> element)
    {
        if (element.IsEmpty)
        {
            return false;
        }

        fixed (char* ptr = element)
        {
            vn_translation_structured_contains_emoji(ptr, element.Length, out byte contains);
            return contains != 0;
        }
    }

    private static bool ContainsOnlyIcons(string text, bool allowWhitespace)
    {
        bool any = false;
        for (int index = 0; index < text.Length;)
        {
            int length = StringInfo.GetNextTextElementLength(text, index);
            ReadOnlySpan<char> element = text.AsSpan(index, length);
            index += length;
            if (allowWhitespace && element.IsWhiteSpace())
            {
                continue;
            }

            if (!ContainsEmoji(element))
            {
                return false;
            }

            any = true;
        }

        return any;
    }

    private static List<(string Label, string Url)> CollectSocialIconLinks(List<MarkdownIrOp> ops)
    {
        var result = new List<(string Label, string Url)>();
        bool inCodeBlock = false;
        for (int i = 0; i < ops.Count; i++)
        {
            MarkdownIrOp op = ops[i];
            if (op.Kind == MarkdownIrOpKind.StartCodeBlock) { inCodeBlock = true; continue; }
            if (op.Kind == MarkdownIrOpKind.EndCodeBlock) { inCodeBlock = false; continue; }
            if (inCodeBlock || op.Kind != MarkdownIrOpKind.StartLink) continue;

            string? label = ReadTextOnlyLinkLabel(ops, ref i);
            if (label != null && IsSocialIcon(op.Text, label))
            {
                result.Add((label, op.Text!));
            }
        }

        return result;
    }

    private static string? ReadTextOnlyLinkLabel(List<MarkdownIrOp> ops, ref int index)
    {
        var sb = new StringBuilder();
        bool valid = true;
        while (++index < ops.Count)
        {
            MarkdownIrOp child = ops[index];
            if (child.Kind == MarkdownIrOpKind.EndLink)
            {
                return valid ? sb.ToString() : null;
            }

            if (child.Kind == MarkdownIrOpKind.Text)
            {
                sb.Append(child.Text);
            }
            else
            {
                valid = false;
            }
        }

        return null;
    }

    private static string ReplaceSocialIconTokens(string text, List<(string Label, string Url)> icons)
    {
        string updated = text;
        foreach ((string label, string url) in icons)
        {
            updated = ReplaceOutsideBackticks(updated, $"![{label}]({url})", label);
            updated = ReplaceOutsideBackticks(updated, $"[{label}]({url})", label);
        }

        return updated;
    }

    private static string ReplaceOutsideBackticks(string text, string pattern, string replacement)
    {
        var sb = new StringBuilder(text.Length);
        int i = 0;
        while (i < text.Length)
        {
            if (text[i] == '`')
            {
                int close = text.IndexOf('`', i + 1);
                int spanEnd = close >= 0 ? close + 1 : text.Length;
                sb.Append(text, i, spanEnd - i);
                i = spanEnd;
                continue;
            }

            if (text.AsSpan(i).StartsWith(pattern, StringComparison.Ordinal))
            {
                sb.Append(replacement);
                i += pattern.Length;
                continue;
            }

            sb.Append(text[i]);
            i++;
        }

        return sb.ToString();
    }

    private static string[]? SourceSignature(string text)
    {
        List<MarkdownIrOp> ops = AiMarkdown.ParseIr(text, linkImages: true);
        if (!HasProseOutsideCodeAndAutolinks(ops))
        {
            return null;
        }

        return Signature(text);
    }

    private static bool HasProseOutsideCodeAndAutolinks(List<MarkdownIrOp> ops)
    {
        bool inCodeBlock = false;
        for (int i = 0; i < ops.Count; i++)
        {
            MarkdownIrOp op = ops[i];
            if (op.Kind == MarkdownIrOpKind.StartCodeBlock) { inCodeBlock = true; continue; }
            if (op.Kind == MarkdownIrOpKind.EndCodeBlock) { inCodeBlock = false; continue; }
            if (inCodeBlock) continue;

            if (op.Kind == MarkdownIrOpKind.StartLink)
            {
                if (HasLinkProse(ops, ref i, op.Text)) return true;
                continue;
            }

            if (op.Kind == MarkdownIrOpKind.Text && HasLetterOutsideShortcodes((op.Text ?? string.Empty).AsSpan()))
            {
                return true;
            }
        }

        return false;
    }

    private static bool HasLinkProse(List<MarkdownIrOp> ops, ref int index, string? url)
    {
        string? textOnly = ReadTextOnlyLinkLabel(ops, ref index);
        if (textOnly == null)
        {
            return true;
        }

        return !string.Equals(textOnly, url, StringComparison.Ordinal) &&
               HasLetterOutsideShortcodes(textOnly.AsSpan());
    }

    private static bool HasLetterOutsideShortcodes(ReadOnlySpan<char> text)
    {
        if (text.IsEmpty)
        {
            return false;
        }

        return vn_translation_structured_has_letter_outside_shortcodes(text, text.Length, out byte has) == 0 &&
               has != 0;
    }

    private static string[] Signature(string text)
    {
        text = NormalizeSocialIcons(text);
        List<MarkdownIrOp> ops = AiMarkdown.ParseIr(text, linkImages: true);
        var parts = new List<string>();
        CollectStructuralParts(ops, parts);
        CollectEmojis(text, parts);
        CollectShortcodes(text, parts);
        parts.Sort(StringComparer.Ordinal);
        return parts.ToArray();
    }

    private static void CollectStructuralParts(List<MarkdownIrOp> ops, List<string> parts)
    {
        bool inCodeBlock = false;
        var codeBlock = new StringBuilder();
        for (int i = 0; i < ops.Count; i++)
        {
            MarkdownIrOp op = ops[i];
            if (op.Kind == MarkdownIrOpKind.StartCodeBlock)
            {
                inCodeBlock = true;
                codeBlock.Clear();
                continue;
            }

            if (op.Kind == MarkdownIrOpKind.EndCodeBlock)
            {
                inCodeBlock = false;
                parts.Add("block:" + codeBlock);
                continue;
            }

            if (inCodeBlock)
            {
                if (op.Kind == MarkdownIrOpKind.Text) codeBlock.Append(op.Text);
                continue;
            }

            string? marker = MapStructuralOp(op);
            if (marker != null)
            {
                parts.Add(marker);
            }
        }
    }

    private static string? MapStructuralOp(MarkdownIrOp op) => op.Kind switch
    {
        MarkdownIrOpKind.CodeInline => "code:" + op.Text,
        MarkdownIrOpKind.StartLink => $"link:{op.Text}:{op.SecondaryText}",
        MarkdownIrOpKind.StartEmphasis => "emphasis:1",
        MarkdownIrOpKind.StartStrong => "emphasis:2",
        MarkdownIrOpKind.StartHeading => "heading:" + op.Param,
        MarkdownIrOpKind.StartBlockQuote => "quote",
        MarkdownIrOpKind.StartTable => "table",
        MarkdownIrOpKind.StartTableHead => "thead",
        MarkdownIrOpKind.StartTableRow => "trow",
        MarkdownIrOpKind.StartTableCell => "tcell",
        MarkdownIrOpKind.StartStrikethrough => "strike",
        MarkdownIrOpKind.Rule => "rule",
        MarkdownIrOpKind.TaskCheck => "task:" + op.Param,
        _ => null,
    };

    private static void CollectEmojis(string text, List<string> parts)
    {
        string decoded = WebUtility.HtmlDecode(text);
        for (int index = 0; index < decoded.Length;)
        {
            int length = StringInfo.GetNextTextElementLength(decoded, index);
            ReadOnlySpan<char> element = decoded.AsSpan(index, length);
            if (ContainsEmoji(element))
            {
                parts.Add(string.Concat("emoji:".AsSpan(), element));
            }

            index += length;
        }
    }

    private static void CollectShortcodes(string text, List<string> parts)
    {
        ReadOnlySpan<char> textSpan = text.AsSpan();
        Span<VnSubTextSlice> stackSlices = stackalloc VnSubTextSlice[16];
        VnSubTextSlice[]? heapSlices = null;
        int rc = vn_translation_structured_find_shortcodes(textSpan, textSpan.Length, stackSlices, stackSlices.Length, out int count);
        if (rc == BufferTooSmallStatus && count > stackSlices.Length)
        {
            heapSlices = new VnSubTextSlice[count];
            rc = vn_translation_structured_find_shortcodes(textSpan, textSpan.Length, heapSlices, heapSlices.Length, out count);
        }

        if (rc != 0 || count <= 0)
        {
            return;
        }

        ReadOnlySpan<VnSubTextSlice> slices = heapSlices != null ? heapSlices.AsSpan(0, count) : stackSlices[..count];
        for (int i = 0; i < slices.Length; i++)
        {
            VnSubTextSlice s = slices[i];
            parts.Add(string.Concat("shortcode:".AsSpan(), textSpan.Slice(s.Offset, s.Length)));
        }
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_translation_structured_contains_emoji(
        char* elemPtr, int elemLen, out byte outContains);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_structured_find_shortcodes(
        ReadOnlySpan<char> textPtr,
        int textLen,
        Span<VnSubTextSlice> outSlices,
        int sliceCap,
        out int outCount);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_structured_has_letter_outside_shortcodes(
        ReadOnlySpan<char> textPtr,
        int textLen,
        out byte outHasLetter);
}
