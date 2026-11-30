using System.Globalization;
using System.Text;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal static unsafe class TranslationInput
{
    internal const int MaxCharacters = 2000;

    internal static string Prepare(string text)
    {
        string sanitized = Sanitize(text);
        string prefix = Prefix(sanitized, MaxCharacters);
        if (string.IsNullOrWhiteSpace(prefix))
        {
            throw new TranslationException("translation.noSelection");
        }

        if ((!prefix.EnumerateRunes().Any(r => Rune.IsLetterOrDigit(r) || Rune.IsSymbol(r)) &&
             !TranslationStructuredText.IsOnlyIcons(prefix)) ||
            IsKeyboardMash(prefix.Trim()))
        {
            throw new TranslationException("translation.invalidSelection");
        }

        return prefix;
    }

    internal static string Sanitize(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return string.Empty;
        }

        if (text.IndexOfAny(['\0', '\uFFFC']) < 0)
        {
            return text;
        }

        return M11Native.WithUtf8(text, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_input_sanitize_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });
    }

    internal static string Prefix(string text, int limit)
    {
        if (text.Length <= limit)
        {
            return text;
        }

        int end = 0;
        int index = 0;
        while (index < text.Length)
        {
            int next = index + StringInfo.GetNextTextElementLength(text, index);
            if (next > limit)
            {
                break;
            }

            end = next;
            index = next;
        }

        return text[..end];
    }

    internal static string FitTokens(string text, Func<string, int> count, int limit) =>
        FitTokensWithCount(text, count, limit).Text;

    internal static (string Text, int TokenCount) FitTokensWithCount(string text, Func<string, int> count, int limit)
    {
        int tokens = count(text);
        if (tokens <= limit)
        {
            return (text, tokens);
        }

        int[] boundaries = StringInfo.ParseCombiningCharacters(text);
        int low = 0;
        int high = boundaries.Length;
        int lowTokens = 0;
        while (low + 1 < high)
        {
            int middle = (low + high) / 2;
            int middleTokens = count(text[..boundaries[middle]]);
            if (middleTokens <= limit)
            {
                low = middle;
                lowTokens = middleTokens;
            }
            else
            {
                high = middle;
            }
        }

        string prefix = text[..boundaries[low]];
        string prepared = Prepare(prefix);
        return (prepared, prepared == prefix ? lowTokens : count(prepared));
    }

    private static bool IsKeyboardMash(string text) =>
        M11Native.WithUtf8(text, static utf8 =>
        {
            byte result = 0;
            fixed (byte* p = utf8)
            {
                _ = M11Native.vn_translation_input_is_keyboard_mash_v2(p, (uint)utf8.Length, &result);
            }

            return result != 0;
        });
}
