using System.Windows;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Translation;

internal enum TranslationDownloadStage { Waiting, Connecting, Downloading, Verifying, Completed }

internal sealed record TranslationDownloadProgress(
    TranslationDownloadStage Stage,
    long DownloadedBytes,
    long TotalBytes,
    double BytesPerSecond = 0)
{
    internal double Percent => TotalBytes > 0
        ? Math.Clamp((double)DownloadedBytes * 100.0 / TotalBytes, 0.0, 100.0)
        : 0.0;
}

internal sealed record TranslationOptions
{
    internal int ModelIdleMinutes { get; init; } = 5;
    internal int CacheMinutes { get; init; } = 30;
    internal int CacheEntries { get; init; } = 128;
    internal int GpuLayers { get; init; } = 36;
    internal int Threads { get; init; }
    internal int BatchThreads { get; init; }
    internal int ContextSize { get; init; } = 2048;
    internal int BatchSize { get; init; } = 512;
    internal int OutputTokens { get; init; } = 768;
    internal int TemperaturePercent { get; init; } = 20;
    internal int TopPPercent { get; init; } = 80;
    internal int TopK { get; init; } = 20;
    internal int TimeoutSeconds { get; init; } = 90;
    internal bool EnableHumanizer { get; init; } = true;

    internal static TranslationOptions From(NotchSettings settings) => new()
    {
        ModelIdleMinutes = settings.TranslationModelIdleMinutes,
        CacheMinutes = settings.TranslationCacheMinutes,
        CacheEntries = settings.TranslationCacheEntries,
        GpuLayers = settings.TranslationGpuLayers,
        Threads = settings.TranslationThreads,
        BatchThreads = settings.TranslationBatchThreads,
        ContextSize = settings.TranslationContextSize,
        BatchSize = settings.TranslationBatchSize,
        OutputTokens = settings.TranslationOutputTokens,
        TemperaturePercent = settings.TranslationTemperaturePercent,
        TopPPercent = settings.TranslationTopPPercent,
        TopK = settings.TranslationTopK,
        TimeoutSeconds = settings.TranslationTimeoutSeconds,
        EnableHumanizer = settings.EnableTranslationHumanizer,
    };

    private M11Native.VnTranslationOptionsV2 ToNative() => new()
    {
        ModelIdleMinutes = ModelIdleMinutes,
        CacheMinutes = CacheMinutes,
        CacheEntries = CacheEntries,
        GpuLayers = GpuLayers,
        Threads = Threads,
        BatchThreads = BatchThreads,
        ContextSize = ContextSize,
        BatchSize = BatchSize,
        OutputTokens = OutputTokens,
        TemperaturePercent = TemperaturePercent,
        TopPPercent = TopPPercent,
        TopK = TopK,
        TimeoutSeconds = TimeoutSeconds,
        EnableHumanizer = EnableHumanizer ? (byte)1 : (byte)0,
    };
}

internal sealed record TranslationResult(
    string Text,
    string SourceLanguage,
    string TargetLanguage,
    bool LiteralsPreserved,
    bool WeekdaysPreserved = true)
{
    internal CurrencyConversion? Currency { get; init; }
    internal bool InputTruncated { get; init; }
    internal bool IsCached { get; init; }
    internal bool UsedCpuFallback { get; init; }
    internal bool InstantPresentation { get; init; }
    internal bool IsSummary { get; init; }
    internal bool SummaryReduced { get; init; }
}

internal enum TranslationStage { Waiting, CheckingModel, LoadingModel, Translating, FetchingRates }

internal readonly record struct TranslationEngineInput(string Text, int? TokenCount = null, object? Tokenizer = null);

internal interface ILocalTranslationEngine : IDisposable
{
    Task Disposal => Task.CompletedTask;
    bool InstantPresentation => false;
    void SetEnabled(bool enabled) { }
    void Configure(TranslationOptions options) { }
    Task PrepareAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    Task<string> FitInputAsync(string text, CancellationToken cancellationToken) => Task.FromResult(text);
    async Task<TranslationEngineInput> FitForTranslationAsync(string text, CancellationToken cancellationToken) =>
        new(await FitInputAsync(text, cancellationToken).ConfigureAwait(false));
    TranslationStage Stage => TranslationStage.Translating;
    bool IsCpuFallback => false;
    Task<string> SummarizeAsync(string text, string language, CancellationToken cancellationToken) =>
        Task.FromException<string>(new TranslationException("translation.summaryModelRequired"));
    Task<string> TranslateAsync(string text, string sourceLanguage, string targetLanguage, CancellationToken cancellationToken);
    Task<string> TranslateWithPreviewAsync(string text, string sourceLanguage, string targetLanguage, Action<string>? preview, CancellationToken cancellationToken, TranslationLanguageAnalysis? language = null) =>
        TranslateAsync(text, sourceLanguage, targetLanguage, cancellationToken);
    Task<string> TranslateFittedAsync(TranslationEngineInput input, string sourceLanguage, string targetLanguage, CancellationToken cancellationToken) =>
        TranslateAsync(input.Text, sourceLanguage, targetLanguage, cancellationToken);
    void ReleaseIdleResources();
}

public sealed class TranslationException(string messageKey) : Exception(messageKey)
{
    internal string MessageKey { get; } = messageKey;
}

internal sealed record TranslationSelection(long Id, string Text, Rect Bounds, IntPtr Window, bool CanReplace)
{
    internal bool InputTruncated { get; init; }
}
