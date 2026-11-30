using VNotch.Interop;

namespace VNotch.Services.Translation;

internal static unsafe class TranslationTextFormatting
{
    internal static string Format(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return string.Empty;
        }

        return M11Native.WithUtf8(text, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_format_text_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });
    }
}
