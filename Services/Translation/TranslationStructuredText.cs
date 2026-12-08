using VNotch.Interop;

namespace VNotch.Services.Translation;

internal static class TranslationStructuredText
{
    private const uint ClassifyHasMarkdown = 0;
    private const uint ClassifyIsOnlyIcons = 1;
    private const uint ClassifyHasTranslatableProse = 2;

    private const uint PairIsSocialIcon = 0;
    private const uint PairVerifySignature = 1;

    internal static bool HasMarkdown(string text) =>
        !string.IsNullOrEmpty(text) && Classify(text, ClassifyHasMarkdown);

    internal static unsafe bool IsEmoji(string element)
    {
        if (string.IsNullOrEmpty(element))
        {
            return false;
        }

        return M11Native.WithUtf8(element, static utf8 =>
        {
            byte contains = 0;
            fixed (byte* p = utf8)
            {
                _ = M11Native.vn_translation_structured_contains_emoji_v2(p, (uint)utf8.Length, &contains);
            }

            return contains != 0;
        });
    }

    internal static bool IsOnlyIcons(string text) =>
        !string.IsNullOrEmpty(text) && Classify(text, ClassifyIsOnlyIcons);

    internal static unsafe string NormalizeSocialIcons(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return text;
        }

        return M11Native.WithUtf8(text, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_structured_normalize_social_icons_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return text;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });
    }

    internal static bool IsSocialIcon(string? url, string label) =>
        !string.IsNullOrEmpty(url) && !string.IsNullOrEmpty(label) && EvalPair(url, label, PairIsSocialIcon);

    internal static async Task<string> TranslateAsync(
        string text,
        Func<string, CancellationToken, Task<string>> translate,
        CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        if (string.IsNullOrEmpty(text) || !Classify(text, ClassifyHasTranslatableProse))
        {
            return text;
        }

        string translated = await translate(text, ct).ConfigureAwait(false);
        ct.ThrowIfCancellationRequested();
        if (!EvalPair(text, translated, PairVerifySignature))
        {
            throw new TranslationException("translation.literalsChanged");
        }

        return translated;
    }

    private static unsafe bool Classify(string text, uint mode) =>
        M11Native.WithUtf8(text, utf8 =>
        {
            byte flag = 0;
            byte dummy = 0;
            fixed (byte* p = utf8)
            {
                return M11Native.vn_translation_structured_classify_v2(
                    utf8.IsEmpty ? &dummy : p,
                    (uint)utf8.Length,
                    mode,
                    &flag) == 0 && flag != 0;
            }
        });

    private static unsafe bool EvalPair(string first, string second, uint mode) =>
        M11Native.WithUtf8Pair(first, second, (b0, b1) =>
        {
            byte flag = 0;
            byte dummy = 0;
            fixed (byte* p0 = b0, p1 = b1)
            {
                var req = new M11Native.VnUtf8PairReq
                {
                    FirstUtf8 = b0.IsEmpty ? (nint)(&dummy) : (nint)p0,
                    SecondUtf8 = b1.IsEmpty ? (nint)(&dummy) : (nint)p1,
                    FirstLen = (uint)b0.Length,
                    SecondLen = (uint)b1.Length,
                };
                return M11Native.vn_translation_structured_eval_pair_v2(&req, mode, &flag) == 0 && flag != 0;
            }
        });
}
