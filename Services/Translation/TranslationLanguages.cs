using System.Collections.Frozen;
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal sealed record TranslationLanguageAnalysis(
    string Text,
    string? DetectedLanguage,
    double? Confidence,
    string? PassthroughLanguage);

internal static unsafe class TranslationLanguages
{
    internal sealed record Language(string Code, string Name)
    {
        public override string ToString() => Name;
    }

    private sealed record LanguageAnalysisDto(
        [property: JsonPropertyName("text")] string? Text,
        [property: JsonPropertyName("detectedLanguage")] string? DetectedLanguage,
        [property: JsonPropertyName("confidence")] double? Confidence,
        [property: JsonPropertyName("passthroughLanguage")] string? PassthroughLanguage);

    internal static readonly string[] Codes =
        "af am ar ast az ba be bg bn br bs ca ceb cs cy da de el en es et fa ff fi fr fy ga gd gl gu ha he hi hr ht hu hy id ig ilo is it ja jv ka kk km kn ko lb lg ln lo lt lv mg mk ml mn mr ms my ne nl no ns oc or pa pl ps pt ro ru sd si sk sl so sq sr ss su sv sw ta th tl tn tr uk ur uz vi wo xh yi yo zh zu"
            .Split(' ');

    private static readonly FrozenSet<string> SupportedCodes = Codes.ToFrozenSet(StringComparer.Ordinal);

    internal static string EnglishName(string code) => code switch
    {
        "ns" => "Northern Sotho",
        "tl" => "Filipino",
        "ceb" => "Cebuano",
        "ilo" => "Ilocano",
        _ => CultureInfo.GetCultureInfo(code).EnglishName,
    };

    internal static readonly Language[] All = Codes
        .Select(static code => new Language(code, FormatName(code)))
        .OrderBy(static x => x.Name, StringComparer.CurrentCultureIgnoreCase)
        .ToArray();

    internal static bool IsSupported(string? code) => code != null && SupportedCodes.Contains(code);

    internal static string Normalize(string? code, bool source = false)
    {
        if (IsSupported(code))
        {
            return code!;
        }

        return source ? "auto" : "vi";
    }

    internal static Task PrepareAsync(CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        return Task.CompletedTask;
    }

    internal static Task<TranslationLanguageAnalysis> AnalyzeAsync(string text, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        string json = M11Native.WithUtf8(text, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_lang_analyze_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });

        ct.ThrowIfCancellationRequested();
        if (string.IsNullOrEmpty(json))
        {
            return Task.FromResult(new TranslationLanguageAnalysis(text, null, null, null));
        }

        LanguageAnalysisDto? dto = JsonSerializer.Deserialize<LanguageAnalysisDto>(json);
        return Task.FromResult(dto is null
            ? new TranslationLanguageAnalysis(text, null, null, null)
            : new TranslationLanguageAnalysis(dto.Text ?? text, dto.DetectedLanguage, dto.Confidence, dto.PassthroughLanguage));
    }

    internal static string? Detect(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return null;
        }

        string detected = M11Native.WithUtf8(text, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_lang_detect_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });

        return detected.Length > 0 ? detected : null;
    }

    internal static string? DetectForPassthrough(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return null;
        }

        string detected = M11Native.WithUtf8(text, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_lang_detect_for_passthrough_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });

        return detected.Length > 0 ? detected : null;
    }

    internal static string? DetectUnambiguousScript(string text)
    {
        if (string.IsNullOrEmpty(text))
        {
            return null;
        }

        string detected = M11Native.WithUtf8(text, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_lang_detect_unambiguous_script_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });

        return detected.Length > 0 ? detected : null;
    }

    private static string FormatName(string code)
    {
        try
        {
            var culture = CultureInfo.GetCultureInfo(code);
            return $"{culture.NativeName} ({code})";
        }
        catch (CultureNotFoundException)
        {
            return code;
        }
    }
}
