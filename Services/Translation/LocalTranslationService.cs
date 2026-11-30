namespace VNotch.Services.Translation;

internal sealed class LocalTranslationService(ILocalTranslationEngine engine) : IDisposable
{
    private readonly SemaphoreSlim _gate = new(1, 1);
    private volatile bool _disposed;

    internal Task Disposal => engine.Disposal;
    internal bool InstantPresentation => engine.InstantPresentation;
    internal void SetEnabled(bool enabled) => engine.SetEnabled(enabled);
    internal TranslationStage Stage => engine.Stage;
    internal bool IsCpuFallback => engine.IsCpuFallback;
    internal RustTranslationEngine? RustEngine => engine as RustTranslationEngine;

    internal void Configure(TranslationOptions options) => engine.Configure(options);

    internal async Task PrepareAsync(CancellationToken ct)
    {
        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            await engine.PrepareAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _gate.Release();
        }
    }

    internal Task<TranslationResult> TranslateAsync(string text, string source, string target, CancellationToken ct) =>
        TranslateCoreAsync(text, source, target, ct, sameLanguageChecked: false);

    internal Task<TranslationResult> TranslateAfterLanguageCheckAsync(
        string text,
        string source,
        string target,
        CancellationToken ct,
        Action<string>? preview = null,
        TranslationLanguageAnalysis? language = null) =>
        TranslateCoreAsync(text, source, target, ct, sameLanguageChecked: true, preview, language);

    internal TranslationResult? TryGetCachedResult(
        string text,
        string source,
        string target,
        CancellationToken ct)
    {
        if (engine is not RustTranslationEngine rustEngine)
        {
            return null;
        }

        string prepared = PrepareRequest(text, source, target, ct);
        TranslationResult? cached = rustEngine.TryLookupCache(prepared, source, target);
        return cached is null ? null : cached with { InputTruncated = prepared.Length < text.Length };
    }

    internal static TranslationResult? TrySameLanguage(
        string text,
        string source,
        string target,
        TranslationLanguageAnalysis? analysis = null)
    {
        if (!TranslationLanguages.IsSupported(target))
        {
            return null;
        }

        string? language = source != "auto"
            ? source
            : analysis?.Text == text
                ? analysis.PassthroughLanguage
                : TranslationLanguages.DetectForPassthrough(text);
        return language == target ? new TranslationResult(text, language, target, true) : null;
    }

    internal async Task<TranslationResult> SummarizeAsync(TranslationResult input, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        if (string.IsNullOrWhiteSpace(input.Text))
        {
            throw new TranslationException("translation.summaryNoSelection");
        }

        if (input.InputTruncated)
        {
            throw new TranslationException("translation.summaryIncompleteInput");
        }

        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            string summary = await engine.SummarizeAsync(input.Text, input.TargetLanguage, ct).ConfigureAwait(false);
            ct.ThrowIfCancellationRequested();
            if (string.IsNullOrWhiteSpace(summary))
            {
                throw new TranslationException("translation.summaryFailed");
            }

            string trimmed = summary.Trim();
            return input with
            {
                Text = trimmed,
                IsSummary = true,
                SummaryReduced = trimmed.Length < input.Text.Length,
                IsCached = false,
                UsedCpuFallback = engine.IsCpuFallback,
                InstantPresentation = engine.InstantPresentation,
                Currency = null,
            };
        }
        finally
        {
            _gate.Release();
        }
    }

    internal void ReleaseIdleResources()
    {
        if (_disposed || !_gate.Wait(0))
        {
            return;
        }

        try
        {
            if (!_disposed)
            {
                engine.ReleaseIdleResources();
            }
        }
        finally
        {
            _gate.Release();
        }
    }

    public void Dispose()
    {
        _disposed = true;
        engine.Dispose();
    }

    private async Task<TranslationResult> TranslateCoreAsync(
        string text,
        string source,
        string target,
        CancellationToken ct,
        bool sameLanguageChecked,
        Action<string>? preview = null,
        TranslationLanguageAnalysis? language = null)
    {
        string prepared = PrepareRequest(text, source, target, ct);
        bool truncated = prepared.Length < text.Length;
        text = prepared;
        if (TranslationStructuredText.IsOnlyIcons(text))
        {
            return new TranslationResult(text, source, target, true) { InputTruncated = truncated };
        }

        if (source == "auto" && language?.Text != text)
        {
            language = await TranslationLanguages.AnalyzeAsync(text, ct).ConfigureAwait(false);
        }

        if (!sameLanguageChecked && TrySameLanguage(text, source, target, language) is { } unchanged)
        {
            ct.ThrowIfCancellationRequested();
            return unchanged with { InputTruncated = truncated };
        }

        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (engine is RustTranslationEngine rustEngine)
            {
                TranslationResult rustResult = await rustEngine.TranslateResultAsync(
                    text, source, target, false, preview, ct, language).ConfigureAwait(false);
                return rustResult with { InputTruncated = truncated };
            }

            string fitted = await engine.FitInputAsync(text, ct).ConfigureAwait(false);
            bool tokenTruncated = fitted.Length < text.Length;
            string translated = await TranslationStructuredText.TranslateAsync(
                fitted,
                (prose, token) => engine.TranslateWithPreviewAsync(prose, source, target, preview, token, language),
                ct).ConfigureAwait(false);
            ct.ThrowIfCancellationRequested();
            return new TranslationResult(translated.Trim(), source, target, true)
            {
                UsedCpuFallback = engine.IsCpuFallback,
                InstantPresentation = engine.InstantPresentation,
                InputTruncated = tokenTruncated || truncated,
            };
        }
        finally
        {
            _gate.Release();
        }
    }

    private string PrepareRequest(string text, string source, string target, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        ObjectDisposedException.ThrowIf(_disposed, this);
        string prepared = TranslationInput.Prepare(text);
        if (TranslationCurrencies.HasConflictingCurrency(prepared, source))
        {
            throw new TranslationException("translation.currencyAmbiguous");
        }

        if (!TranslationLanguages.IsSupported(target))
        {
            throw new TranslationException("translation.languageUnsupported");
        }

        if (source != "auto" && !TranslationLanguages.IsSupported(source))
        {
            throw new TranslationException("translation.languageUnsupported");
        }

        ct.ThrowIfCancellationRequested();
        ObjectDisposedException.ThrowIf(_disposed, this);
        return prepared;
    }
}
