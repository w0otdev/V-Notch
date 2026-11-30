using System;
using System.Collections.Frozen;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using LanguageDetection;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal sealed record TranslationLanguageAnalysis(string Text, string? DetectedLanguage, double? Confidence, string? PassthroughLanguage);

internal static partial class TranslationLanguages
{
    internal sealed record Language(string Code, string Name)
    {
        public override string ToString() => Name;
    }

    internal static readonly string[] Codes = ("af am ar ast az ba be bg bn br bs ca ceb cs cy da de el en es et fa ff fi fr fy ga gd gl gu ha he hi hr ht hu hy id ig ilo is it ja jv ka kk km kn ko lb lg ln lo lt lv mg mk ml mn mr ms my ne nl no ns oc or pa pl ps pt ro ru sd si sk sl so sq sr ss su sv sw ta th tl tn tr uk ur uz vi wo xh yi yo zh zu").Split(' ');
    private static readonly FrozenSet<string> SupportedCodes = Codes.ToFrozenSet(StringComparer.Ordinal);
    private static readonly FrozenDictionary<string, string> DetectorCodeToSupported = BuildDetectorCodeMap();

    private static FrozenDictionary<string, string> BuildDetectorCodeMap()
    {
        var map = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (string candidate in Codes)
        {
            string key;
            try { key = CultureInfo.GetCultureInfo(candidate).ThreeLetterISOLanguageName; }
            catch (CultureNotFoundException) { key = candidate; }
            map.TryAdd(key, candidate);
        }
        return map.ToFrozenDictionary(StringComparer.Ordinal);
    }

    internal static string EnglishName(string code) => code switch
    {
        "ns" => "Northern Sotho",
        "tl" => "Filipino",
        "ceb" => "Cebuano",
        "ilo" => "Ilocano",
        _ => CultureInfo.GetCultureInfo(code).EnglishName
    };
    internal static readonly Language[] All = Codes.Select(code => new Language(code, FormatName(code))).OrderBy(x => x.Name, StringComparer.CurrentCultureIgnoreCase).ToArray();
    internal static bool IsSupported(string? code) => code != null && SupportedCodes.Contains(code);
    internal static string Normalize(string? code, bool source = false)
    {
        if (IsSupported(code)) return code!;
        return source ? "auto" : "vi";
    }
    private static string FormatName(string code)
    {
        try { var culture = CultureInfo.GetCultureInfo(code); return $"{culture.NativeName} ({code})"; }
        catch (CultureNotFoundException) { return code; }
    }

    private static readonly Lazy<LanguageDetector> Detector = new(() =>
    {
        var detector = new LanguageDetector();
        detector.AddAllLanguages();
        return detector;
    });
    private static readonly SemaphoreSlim PassthroughGate = new(1, 1);

    internal static async Task PrepareAsync(CancellationToken ct)
    {
        if (Detector.IsValueCreated) return;
        await PassthroughGate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            await Task.Run(() => { ct.ThrowIfCancellationRequested(); _ = Detector.Value; }, ct).ConfigureAwait(false);
        }
        finally { PassthroughGate.Release(); }
    }

    internal static async Task<TranslationLanguageAnalysis> AnalyzeAsync(string text, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        string normalized = text.Normalize(NormalizationForm.FormC);
        string? scriptHint = FindGlossarySource(normalized) ?? DetectUnambiguousScript(normalized);
        // Short sentences can be identified confidently too. Requiring 40 letters
        // sent already-translated selections through model loading and inference.
        if (!HasAtLeastLetters(normalized, 12))
            return new(text, scriptHint, null, null);
        await PassthroughGate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            return await Task.Run(() =>
            {
                ct.ThrowIfCancellationRequested();
                string? hint = scriptHint;
                var best = DetectBestLocked(normalized);
                string? detected = FromDetectorCode(best?.Language);
                hint ??= detected;
                double? confidence = hint == detected ? best?.Probability : null;
                string? confident = confidence >= 0.995 ? detected : null;
                ct.ThrowIfCancellationRequested();
                string? passthrough = confident != null
                    ? DetectForPassthroughCore(normalized, ct, confident) : null;
                return new TranslationLanguageAnalysis(text, hint, confidence, passthrough);
            }, ct).ConfigureAwait(false);
        }
        finally { PassthroughGate.Release(); }
    }

    internal static string? Detect(string text)
    {
        text = text.Normalize(NormalizationForm.FormC);
        if (FindGlossarySource(text) is { } glossarySource) return glossarySource;
        string? script = DetectUnambiguousScript(text);
        if (script != null) return script;
        if (!HasAtLeastLetters(text, 12)) return null;
        string? code;
        lock (Detector)
        {
            code = Detector.Value.Detect(text);
        }
        return FromDetectorCode(code);
    }

    internal static string? DetectForPassthrough(string text)
    {
        text = text.Normalize(NormalizationForm.FormC);
        if (!HasAtLeastLetters(text, 12)) return null;
        return DetectForPassthroughCore(text, default);
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSubTextSlice
    {
        public int offset;
        public int length;
    }

    private static string? DetectForPassthroughCore(string text, CancellationToken ct, string? knownConfidentLanguage = null)
    {
        ct.ThrowIfCancellationRequested();
        string? language = knownConfidentLanguage ?? ConfidentLanguage(text);
        ct.ThrowIfCancellationRequested();
        if (language == null) return null;

        ReadOnlySpan<char> textSpan = text.AsSpan();
        Span<VnSubTextSlice> stackSlices = stackalloc VnSubTextSlice[16];
        VnSubTextSlice[]? heapSlices = null;
        int rc = vn_translation_lang_split_passthrough_sentences(textSpan, textSpan.Length, stackSlices, stackSlices.Length, out int count);
        if (rc == -2 && count > stackSlices.Length)
        {
            heapSlices = new VnSubTextSlice[count];
            rc = vn_translation_lang_split_passthrough_sentences(textSpan, textSpan.Length, heapSlices, heapSlices.Length, out count);
        }
        if (rc != 0 || count <= 0) return language;

        ReadOnlySpan<VnSubTextSlice> slices = heapSlices != null ? heapSlices.AsSpan(0, count) : stackSlices[..count];
        for (int i = 0; i < slices.Length; i++)
        {
            ct.ThrowIfCancellationRequested();
            VnSubTextSlice s = slices[i];
            if (s.length == text.Length) continue;
            ReadOnlySpan<char> sentence = textSpan.Slice(s.offset, s.length);
            if (!HasAtLeastLettersSpan(sentence, 12)) continue;
            string? sentenceLanguage = ConfidentLanguage(text.Substring(s.offset, s.length));
            // Headings and short list items (e.g. "Project management") can be
            // ambiguous in isolation. Use the confidently detected document as
            // context, but still reject another language or uncertain full prose.
            if (sentenceLanguage != null ? sentenceLanguage != language : HasAtLeastLettersSpan(sentence, 40))
                return null;
        }
        return language;
    }

    private static bool HasAtLeastLetters(string text, int minimum) =>
        string.IsNullOrEmpty(text) ? minimum <= 0 : HasAtLeastLettersSpan(text.AsSpan(), minimum);

    private static unsafe bool HasAtLeastLettersSpan(ReadOnlySpan<char> span, int minimum)
    {
        if (span.IsEmpty) return minimum <= 0;
        fixed (char* ptr = span)
        {
            vn_translation_lang_has_at_least_letters(ptr, span.Length, minimum, out byte has);
            return has != 0;
        }
    }

    private static (string? Language, double Probability)? DetectBestLocked(string text)
    {
        lock (Detector)
        {
            var best = Detector.Value.DetectAll(text).MaxBy(x => x.Probability);
            return best is null ? null : (best.Language, best.Probability);
        }
    }

    private static string? ConfidentLanguage(string text)
    {
        var best = DetectBestLocked(text);
        return best?.Probability >= 0.995 ? FromDetectorCode(best.Value.Language) : null;
    }

    private static string? FromDetectorCode(string? code) =>
        code != null && DetectorCodeToSupported.TryGetValue(code, out string? supported) ? supported : null;

    internal static unsafe string? DetectUnambiguousScript(string text)
    {
        if (string.IsNullOrEmpty(text)) return null;
        Span<char> buf = stackalloc char[8];
        fixed (char* ptr = text)
        fixed (char* pOut = buf)
        {
            int rc = vn_translation_lang_detect_unambiguous_script(ptr, text.Length, pOut, buf.Length, out int len);
            return rc == 0 && len > 0 ? new string(buf[..len]) : null;
        }
    }

    private static unsafe string? FindGlossarySource(string text)
    {
        if (string.IsNullOrEmpty(text)) return null;
        const string AutoSource = "auto";
        Span<char> srcBuf = stackalloc char[16];
        Span<char> meaningBuf = stackalloc char[512];
        fixed (char* pText = text)
        fixed (char* pSrc = AutoSource)
        fixed (char* pOutSrc = srcBuf)
        fixed (char* pOutMeaning = meaningBuf)
        {
            int rc = vn_translation_glossary_find(
                pText, text.Length,
                pSrc, AutoSource.Length,
                pOutSrc, srcBuf.Length, out int outSrcLen,
                pOutMeaning, meaningBuf.Length, out int outMeaningLen,
                out byte found);
            return rc == 0 && found != 0 && outSrcLen > 0 && outMeaningLen > 0
                ? new string(srcBuf[..outSrcLen])
                : null;
        }
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_translation_glossary_find(
        char* text_ptr, int text_len,
        char* src_ptr, int src_len,
        char* out_src_buf, int out_src_cap, out int out_src_len,
        char* out_meaning_buf, int out_meaning_cap, out int out_meaning_len,
        out byte out_found);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_translation_lang_has_at_least_letters(
        char* text_ptr, int text_len, int minimum, out byte out_has);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_translation_lang_detect_unambiguous_script(
        char* text_ptr, int text_len,
        char* out_buf, int out_cap, out int out_len);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_translation_lang_split_passthrough_sentences(
        ReadOnlySpan<char> textPtr,
        int textLen,
        Span<VnSubTextSlice> outSlices,
        int sliceCap,
        out int outCount);
}
