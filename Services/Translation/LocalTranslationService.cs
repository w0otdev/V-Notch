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

    internal readonly record struct TranslationRequest(
        string Text,
        string Source,
        string Target,
        TranslationLanguageAnalysis? Language = null,
        Action<string>? Preview = null);

    internal Task<TranslationResult> TranslateAsync(string text, string source, string target, CancellationToken ct) =>
        TranslateCoreAsync(new TranslationRequest(text, source, target), controllerChecked: false, ct);

    internal Task<TranslationResult> TranslateAfterLanguageCheckAsync(
        in TranslationRequest request,
        CancellationToken ct) =>
        TranslateCoreAsync(request, controllerChecked: true, ct);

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

        // The controller applies the user's currency preference before the cache lookup.
        string prepared = PrepareRequest(text, source, target, currencyChecked: true, ct);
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
            ReleaseGate();
        }
    }

    private void ReleaseGate()
    {
        try
        {
            _gate.Release();
        }
        catch (ObjectDisposedException)
        {
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        engine.Dispose();
        if (_gate.Wait(TimeSpan.FromSeconds(1)))
        {
            _gate.Dispose();
        }
    }

    private async Task<TranslationResult> TranslateCoreAsync(
        TranslationRequest request,
        bool controllerChecked,
        CancellationToken ct)
    {
        string prepared = PrepareRequest(request.Text, request.Source, request.Target, controllerChecked, ct);
        bool truncated = prepared.Length < request.Text.Length;
        if (TranslationStructuredText.IsOnlyIcons(prepared))
        {
            return new TranslationResult(prepared, request.Source, request.Target, true) { InputTruncated = truncated };
        }

        TranslationLanguageAnalysis? language = request.Language;
        if (request.Source == "auto" && language?.Text != prepared)
        {
            language = await TranslationLanguages.AnalyzeAsync(prepared, ct).ConfigureAwait(false);
        }

        if (!controllerChecked && TrySameLanguage(prepared, request.Source, request.Target, language) is { } unchanged)
        {
            ct.ThrowIfCancellationRequested();
            return unchanged with { InputTruncated = truncated };
        }

        var effective = new TranslationRequest(prepared, request.Source, request.Target, language, request.Preview);
        return await ExecuteTranslationAsync(effective, truncated, ct).ConfigureAwait(false);
    }

    private async Task<TranslationResult> ExecuteTranslationAsync(
        TranslationRequest request,
        bool truncated,
        CancellationToken ct)
    {
        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (engine is RustTranslationEngine rustEngine)
            {
                var rustOptions = new RustTranslationEngine.TranslateCallOptions(
                    request.Source, request.Target, Preview: request.Preview, Language: request.Language);
                TranslationResult rustResult = await rustEngine.TranslateResultAsync(
                    request.Text, rustOptions, ct).ConfigureAwait(false);
                return rustResult with { InputTruncated = truncated };
            }

            string fitted = await engine.FitInputAsync(request.Text, ct).ConfigureAwait(false);
            bool tokenTruncated = fitted.Length < request.Text.Length;
            string translated = await TranslationStructuredText.TranslateAsync(
                fitted,
                (prose, token) => engine.TranslateWithPreviewAsync(prose, request.Source, request.Target, null, token, request.Language),
                ct).ConfigureAwait(false);
            ct.ThrowIfCancellationRequested();
            return new TranslationResult(translated.Trim(), request.Source, request.Target, true)
            {
                UsedCpuFallback = engine.IsCpuFallback,
                InstantPresentation = engine.InstantPresentation,
                InputTruncated = tokenTruncated || truncated,
            };
        }
        finally
        {
            ReleaseGate();
        }
    }

    private string PrepareRequest(string text, string source, string target, bool currencyChecked, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        ObjectDisposedException.ThrowIf(_disposed, this);
        string prepared = TranslationInput.Prepare(text);
        if (!currencyChecked && TranslationCurrencies.HasConflictingCurrency(prepared, source))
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
