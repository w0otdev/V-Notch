using System.Globalization;
using System.Net;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Controls;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal static class TranslationStructuredText
{
    private sealed record SubSliceDto(
        [property: JsonPropertyName("offset")] int Offset,
        [property: JsonPropertyName("length")] int Length);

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

        Span<byte> utf8Buf = stackalloc byte[64];
        byte[]? rented = null;
        int maxBytes = Encoding.UTF8.GetMaxByteCount(element.Length);
        Span<byte> target = maxBytes > utf8Buf.Length
            ? (rented = System.Buffers.ArrayPool<byte>.Shared.Rent(maxBytes))
            : utf8Buf;
        try
        {
            int written = Encoding.UTF8.GetBytes(element, target);
            byte contains = 0;
            fixed (byte* p = target[..written])
            {
                _ = M11Native.vn_translation_structured_contains_emoji_v2(p, (uint)written, &contains);
            }

            return contains != 0;
        }
        finally
        {
            if (rented is not null)
            {
                System.Buffers.ArrayPool<byte>.Shared.Return(rented);
            }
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

            if (op.Kind == MarkdownIrOpKind.Text && HasLetterOutsideShortcodes(op.Text ?? string.Empty))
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
               HasLetterOutsideShortcodes(textOnly);
    }

    private static unsafe bool HasLetterOutsideShortcodes(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return false;
        }

        return M11Native.WithUtf8(text, static utf8 =>
        {
            byte has = 0;
            fixed (byte* p = utf8)
            {
                return M11Native.vn_translation_structured_has_letter_outside_shortcodes_v2(
                    p, (uint)utf8.Length, &has) == 0 && has != 0;
            }
        });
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

    private static unsafe void CollectShortcodes(string text, List<string> parts) =>
        M11Native.WithUtf8(text, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_structured_find_shortcodes_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return true;
                }
            }

            string json = M11Native.CopyOwnedUtf8AndFree(ref owned);
            if (string.IsNullOrEmpty(json) || json == "[]")
            {
                return true;
            }

            SubSliceDto[]? slices = JsonSerializer.Deserialize<SubSliceDto[]>(json);
            if (slices is null)
            {
                return true;
            }

            foreach (SubSliceDto slice in slices)
            {
                if (slice.Offset >= 0 && slice.Length > 0 && slice.Offset + slice.Length <= utf8.Length)
                {
                    parts.Add("shortcode:" + Encoding.UTF8.GetString(utf8.Slice(slice.Offset, slice.Length)));
                }
            }

            return true;
        });
}
