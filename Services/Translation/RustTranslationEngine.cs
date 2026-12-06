using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;

namespace VNotch.Services.Translation;

/// <summary>
/// Thin C# facade over Rust M11 <see cref="TranslationEngineSafeHandle"/> (<c>vn_translation_*</c>).
/// </summary>
internal sealed class RustTranslationEngine : ILocalTranslationEngine
{
    private const string LiteModelId = "ct2-lite";
    private const int EventDrainIntervalMs = 15;

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        NumberHandling = JsonNumberHandling.AllowReadingFromString,
    };

    internal readonly record struct TranslateCallOptions(
        string SourceLanguage,
        string TargetLanguage,
        bool BypassCache = false,
        Action<string>? Preview = null,
        TranslationLanguageAnalysis? Language = null);

    internal readonly record struct CurrencyConversionRequest(
        string TargetCurrency,
        string SourceLanguage,
        string? OverrideCurrency = null);

    internal readonly record struct BuiltinDownloadRequest(
        string ModelsRoot,
        string ModelId,
        long TotalBytes,
        IProgress<double>? Progress = null,
        IProgress<TranslationDownloadProgress>? Details = null);

    private readonly record struct JobAwaitOptions(
        Action<string>? Preview = null,
        IProgress<TranslationDownloadProgress>? DownloadProgress = null,
        long TotalBytes = 0);

    private sealed record PendingJob(
        TaskCompletionSource<string> Completion,
        Action<string>? Preview,
        Action<TranslationDownloadProgress>? DownloadProgress,
        long TotalBytes,
        Stopwatch Clock);

    private sealed record EngineConfigDto(
        string ModelsRoot,
        string RuntimeDir,
        string CacheDir,
        string ModelId,
        long TargetHwnd);

    private sealed record EngineConfigureDto(
        string ModelId,
        int ContextSize,
        int BatchSize,
        int OutputTokens,
        int TemperaturePercent,
        int TopPPercent,
        int TopK,
        int ModelIdleMinutes,
        int Threads,
        int BatchThreads,
        int GpuLayers,
        bool EnableHumanizer);

    private sealed record TranslateRequestDto(
        string Text,
        string SourceLang,
        string TargetLang,
        string ModelId,
        string? SourceHint,
        bool BypassCache);

    private sealed record SummarizeRequestDto(
        string Text,
        string Language,
        string ModelId,
        bool InputTruncated);

    private sealed record CurrencyConvertRequestDto(
        string Text,
        string SourceLang,
        string TargetCurrency,
        string OverrideCurrency);

    private sealed record TranslateOutputDto(
        string TranslatedText,
        bool FromCache,
        bool? LiteralsPreserved = null,
        bool? WeekdaysPreserved = null,
        bool UsedCpuFallback = false);
    private sealed record SummarizeOutputDto(string Summary);
    private sealed record CurrencyOutputDto(string SourceAmount, string SourceCurrency, string TargetAmount, string TargetCurrency, decimal? Rate);
    private sealed record CustomProfileDto(string ModelId, string PromptKind, string FileName, string Sha256, long SizeBytes);

    private readonly TranslationModelStore _store;
    private readonly Task? _previousDisposal;
    private readonly string _modelsRoot;
    private readonly string _runtimeDir;
    private readonly string _cacheDir;
    private readonly object _gate = new();
    private readonly object _drainGate = new();
    private readonly ConcurrentDictionary<ulong, PendingJob> _pendingJobs = new();
    private readonly TaskCompletionSource _disposeTcs = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly M11WakeListener? _wakeListener;

    private TranslationEngineSafeHandle? _handle;
    private TranslationOptions _options = new();
    private Task? _drainTask;
    private CancellationTokenSource? _drainCts;
    private volatile bool _disposed;
    private volatile bool _usedCpuFallback;
    private volatile TranslationStage _stage = TranslationStage.Translating;

    internal RustTranslationEngine(
        TranslationModelStore store,
        Task? previousDisposal = null,
        string? cacheDir = null,
        string? runtimeDir = null)
    {
        _store = store;
        _previousDisposal = previousDisposal;
        _modelsRoot = Path.GetDirectoryName(store.Root)
            ?? Path.Combine(AppPaths.LocalAppDataRoot, "translation-models");
        _runtimeDir = runtimeDir ?? Path.GetFullPath(AppContext.BaseDirectory);
        _cacheDir = cacheDir ?? Path.Combine(AppPaths.LocalAppDataRoot, "currency-rates");
        _wakeListener = M11WakeListener.TryCreate(DrainAvailableEvents);
    }

    public Task Disposal => _disposeTcs.Task;
    public TranslationStage Stage => _stage;
    public bool IsCpuFallback => _usedCpuFallback;

    public void Configure(TranslationOptions options)
    {
        _options = options;
        TranslationEngineSafeHandle? handle;
        lock (_gate)
        {
            handle = _handle;
        }

        if (handle is { IsClosed: false, IsInvalid: false })
        {
            ApplyOptions(handle, options);
        }
    }

    public async Task PrepareAsync(CancellationToken ct)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (!_store.IsInstalled)
        {
            throw new TranslationException("translation.modelMissing");
        }

        TranslationEngineSafeHandle handle = await EnsureHandleAsync(ct).ConfigureAwait(false);
        _stage = TranslationStage.LoadingModel;
        ulong jobId = handle.Prepare(ResolveRustModelId(_store.Profile));
        _ = await AwaitJobAsync(handle, jobId, default, ct).ConfigureAwait(false);
    }

    public Task<string> FitInputAsync(string text, CancellationToken ct) =>
        Task.FromResult(TranslationInput.Prepare(text));

    public Task<string> TranslateAsync(string text, string sourceLanguage, string targetLanguage, CancellationToken ct) =>
        TranslateWithPreviewAsync(text, sourceLanguage, targetLanguage, null, ct);

    public async Task<string> TranslateWithPreviewAsync(
        string text,
        string sourceLanguage,
        string targetLanguage,
        Action<string>? preview,
        CancellationToken ct,
        TranslationLanguageAnalysis? language = null)
    {
        var call = new TranslateCallOptions(sourceLanguage, targetLanguage, Preview: preview, Language: language);
        TranslationResult res = await TranslateResultAsync(text, call, ct).ConfigureAwait(false);
        return res.Text;
    }

    internal async Task<TranslationResult> TranslateResultAsync(
        string text,
        TranslateCallOptions options,
        CancellationToken ct)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        TranslationEngineSafeHandle handle = await EnsureHandleAsync(ct).ConfigureAwait(false);
        _stage = TranslationStage.Translating;

        string reqJson = BuildTranslateRequestJson(
            text, options.SourceLanguage, options.TargetLanguage, options.Language?.DetectedLanguage, options.BypassCache);
        TranslationEngineSafeHandle.SubmitOutcome outcome = SubmitTranslate(handle, reqJson);
        string outputJson = outcome.JobId == 0 && outcome.CachedJson != null
            ? outcome.CachedJson
            : await AwaitJobAsync(handle, outcome.JobId, new JobAwaitOptions(options.Preview), ct).ConfigureAwait(false);

        return ParseTranslationResult(outputJson, options.SourceLanguage, options.TargetLanguage, updateCpuFallback: true);
    }

    internal TranslationResult? TryLookupCache(
        string text,
        string sourceLanguage,
        string targetLanguage,
        string? sourceHint = null)
    {
        TranslationEngineSafeHandle? handle = TryGetOpenHandleForCache();
        if (handle is null)
        {
            return null;
        }

        string reqJson = BuildTranslateRequestJson(text, sourceLanguage, targetLanguage, sourceHint, bypassCache: false);
        string? outputJson = handle.LookupCache(reqJson);
        if (string.IsNullOrEmpty(outputJson))
        {
            return null;
        }

        var parsed = JsonSerializer.Deserialize<TranslateOutputDto>(outputJson, JsonOptions);
        return parsed == null || string.IsNullOrWhiteSpace(parsed.TranslatedText)
            ? null
            : BuildTranslationResult(parsed, sourceLanguage, targetLanguage, isCachedOverride: true);
    }

    public async Task<string> SummarizeAsync(string text, string language, CancellationToken ct)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        TranslationEngineSafeHandle handle = await EnsureHandleAsync(ct).ConfigureAwait(false);
        _stage = TranslationStage.Translating;

        string reqJson = JsonSerializer.Serialize(new SummarizeRequestDto(
            text,
            language,
            ResolveRustModelId(_store.Profile),
            false), JsonOptions);

        ulong jobId = SubmitJob(handle, static (h, j) => h.Summarize(j), reqJson);
        string outputJson = await AwaitJobAsync(handle, jobId, default, ct).ConfigureAwait(false);
        var parsed = JsonSerializer.Deserialize<SummarizeOutputDto>(outputJson, JsonOptions);
        if (parsed == null || string.IsNullOrWhiteSpace(parsed.Summary))
        {
            throw new TranslationException("translation.summaryFailed");
        }

        return parsed.Summary;
    }

    internal async Task<CurrencyConversion> ConvertCurrencyAsync(
        SelectedPrice price,
        CurrencyConversionRequest request,
        CancellationToken ct)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        TranslationEngineSafeHandle handle = await EnsureHandleAsync(ct).ConfigureAwait(false);
        _stage = TranslationStage.FetchingRates;

        string amountText = price.Amount.ToString(CultureInfo.InvariantCulture);
        string reqJson = JsonSerializer.Serialize(new CurrencyConvertRequestDto(
            $"{price.Currency} {amountText}",
            request.SourceLanguage,
            request.TargetCurrency,
            request.OverrideCurrency ?? price.Currency), JsonOptions);

        ulong jobId = SubmitJob(handle, static (h, j) => h.ConvertCurrency(j), reqJson);
        string outputJson = await AwaitJobAsync(handle, jobId, default, ct).ConfigureAwait(false);
        var parsed = JsonSerializer.Deserialize<CurrencyOutputDto>(outputJson, JsonOptions);
        if (parsed == null ||
            !decimal.TryParse(parsed.TargetAmount, NumberStyles.Number, CultureInfo.InvariantCulture, out decimal targetAmount))
        {
            throw new TranslationException("translation.currencyUnavailable");
        }

        DateOnly today = DateOnly.FromDateTime(DateTime.Now);
        CurrencyRate? rate = parsed.Rate.HasValue
            ? new CurrencyRate(parsed.SourceCurrency, parsed.TargetCurrency, parsed.Rate.Value, today, today)
            : null;
        return new CurrencyConversion(price, parsed.TargetCurrency, targetAmount, rate, Cached: false);
    }

    internal static async Task DownloadBuiltinModelAsync(
        BuiltinDownloadRequest request,
        CancellationToken ct)
    {
        using var engine = CreateStandalone(request.ModelsRoot, request.ModelId);
        TranslationEngineSafeHandle handle = await engine.EnsureHandleAsync(ct).ConfigureAwait(false);
        request.Details?.Report(new TranslationDownloadProgress(TranslationDownloadStage.Connecting, 0, request.TotalBytes));
        ulong jobId = SubmitJob(handle, static (h, id) => h.DownloadModel(id), request.ModelId);

        var combinedProgress = new Progress<TranslationDownloadProgress>(state =>
        {
            request.Details?.Report(state);
            if (request.TotalBytes > 0)
            {
                request.Progress?.Report(state.DownloadedBytes / (double)request.TotalBytes);
            }
        });

        var options = new JobAwaitOptions(DownloadProgress: combinedProgress, TotalBytes: request.TotalBytes);
        _ = await engine.AwaitJobAsync(handle, jobId, options, ct).ConfigureAwait(false);
    }

    internal static async Task EnsureVulkanRuntimeAsync(
        string modelsRoot,
        CancellationToken ct,
        string? runtimeDir = null)
    {
        using var engine = new RustTranslationEngine(
            new TranslationModelStore(Path.Combine(modelsRoot, LiteModelId)),
            runtimeDir: runtimeDir);
        TranslationEngineSafeHandle handle = await engine.EnsureHandleAsync(ct).ConfigureAwait(false);
        ulong jobId = SubmitJob(handle, static (h, _) => h.EnsureVulkanRuntime(), string.Empty);
        _ = await engine.AwaitJobAsync(handle, jobId, default, ct).ConfigureAwait(false);
    }

    internal static Task<TranslationModelProfile> ImportCustomModelAsync(
        string modelsRoot,
        string sourcePath,
        TranslationPromptKind kind,
        CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        uint promptKind = kind switch
        {
            TranslationPromptKind.General => 0u,
            TranslationPromptKind.TranslateGemma => 1u,
            TranslationPromptKind.Hunyuan => 2u,
            _ => throw new TranslationException("translation.customInvalid"),
        };

        return Task.Run(() => RunCustomImport(modelsRoot, sourcePath, kind, promptKind, ct), ct);
    }

    private static TranslationModelProfile RunCustomImport(
        string modelsRoot,
        string sourcePath,
        TranslationPromptKind kind,
        uint promptKind,
        CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        using var engine = CreateStandalone(modelsRoot, "custom-import");
        TranslationEngineSafeHandle handle = engine.CreateHandleLocked();
        try
        {
            string profileJson = handle.ImportCustomModel(sourcePath, promptKind);
            var dto = JsonSerializer.Deserialize<CustomProfileDto>(profileJson, JsonOptions)
                ?? throw new TranslationException("translation.customInvalid");
            string displayName = Path.GetFileNameWithoutExtension(sourcePath);
            if (displayName.Length > 128)
            {
                displayName = displayName[..128];
            }

            return new TranslationModelProfile(
                dto.ModelId,
                string.Empty,
                dto.Sha256,
                [new TranslationModelStore.Asset(dto.FileName, string.Empty, dto.SizeBytes, dto.Sha256)])
            {
                DisplayName = displayName,
                IsCustom = true,
                PromptKind = kind,
            };
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or DirectoryNotFoundException or UnauthorizedAccessException or FileNotFoundException)
        {
            throw new TranslationException("translation.customInvalid");
        }
    }

    private TranslationEngineSafeHandle? TryGetOpenHandleForCache()
    {
        if (_disposed || _previousDisposal is { IsCompleted: false })
        {
            return null;
        }

        lock (_gate)
        {
            return _disposed ? null : CreateHandleLocked();
        }
    }

    private string BuildTranslateRequestJson(
        string text,
        string sourceLanguage,
        string targetLanguage,
        string? sourceHint,
        bool bypassCache) =>
        JsonSerializer.Serialize(new TranslateRequestDto(
            text,
            sourceLanguage,
            targetLanguage,
            ResolveRustModelId(_store.Profile),
            sourceHint,
            bypassCache), JsonOptions);

    private TranslationResult ParseTranslationResult(
        string outputJson,
        string sourceLanguage,
        string targetLanguage,
        bool updateCpuFallback)
    {
        var parsed = JsonSerializer.Deserialize<TranslateOutputDto>(outputJson, JsonOptions);
        if (parsed == null || string.IsNullOrWhiteSpace(parsed.TranslatedText))
        {
            throw new TranslationException("translation.failed");
        }

        if (updateCpuFallback)
        {
            _usedCpuFallback = parsed.UsedCpuFallback;
        }

        return BuildTranslationResult(parsed, sourceLanguage, targetLanguage, parsed.FromCache);
    }

    private static TranslationResult BuildTranslationResult(
        TranslateOutputDto parsed,
        string sourceLanguage,
        string targetLanguage,
        bool isCachedOverride) =>
        new(
            parsed.TranslatedText,
            sourceLanguage,
            targetLanguage,
            parsed.LiteralsPreserved ?? true,
            parsed.WeekdaysPreserved ?? true)
        {
            IsCached = isCachedOverride,
            UsedCpuFallback = parsed.UsedCpuFallback,
        };

    public void ReleaseIdleResources()
    {
        TranslationEngineSafeHandle? handle;
        lock (_gate)
        {
            handle = _handle;
        }

        if (_disposed || handle is null || handle.IsClosed || handle.IsInvalid)
        {
            return;
        }

        try
        {
            handle.ReleaseIdle();
        }
        catch (ObjectDisposedException)
        {
            // Disposing concurrently is expected during model switch.
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        TranslationEngineSafeHandle? handle;
        CancellationTokenSource? drainCts;
        lock (_gate)
        {
            handle = _handle;
            _handle = null;
        }

        lock (_drainGate)
        {
            drainCts = _drainCts;
            _drainCts = null;
        }

        CancelPendingOnDispose(handle, drainCts);
        handle?.Dispose();
        _wakeListener?.Dispose();
        _disposeTcs.TrySetResult();
    }

    private void CancelPendingOnDispose(TranslationEngineSafeHandle? handle, CancellationTokenSource? drainCts)
    {
        try
        {
            drainCts?.Cancel();
            if (handle is { IsClosed: false, IsInvalid: false })
            {
                handle.Cancel(0);
            }
        }
        catch (Exception ex) when (ex is ObjectDisposedException or InvalidOperationException)
        {
            // Ignore tear-down races.
        }

        foreach (var kv in _pendingJobs)
        {
            if (_pendingJobs.TryRemove(kv.Key, out var pending))
            {
                pending.Completion.TrySetCanceled();
            }
        }
    }

    internal static bool SupportsBuiltinDownload(string modelId) => modelId is
        "translategemma-4b" or
        "hunyuan-mt-7b" or
        "translategemma-12b" or
        "qwen25-14b" or
        "qwen3-14b" or
        "qwen35-27b" or
        "gemma4-26b" or
        "gemma4-31b";

    private static RustTranslationEngine CreateStandalone(string modelsRoot, string modelId)
    {
        var store = new TranslationModelStore(Path.Combine(modelsRoot, modelId));
        return new RustTranslationEngine(store);
    }

    private static string ResolveRustModelId(TranslationModelProfile profile) =>
        profile.IsLite ? LiteModelId : profile.Id;

    private async Task<TranslationEngineSafeHandle> EnsureHandleAsync(CancellationToken ct)
    {
        if (_previousDisposal is { IsCompleted: false } disposal)
        {
            await disposal.WaitAsync(ct).ConfigureAwait(false);
        }

        ct.ThrowIfCancellationRequested();
        ObjectDisposedException.ThrowIf(_disposed, this);

        lock (_gate)
        {
            return CreateHandleLocked();
        }
    }

    private TranslationEngineSafeHandle CreateHandleLocked()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_handle is { IsClosed: false, IsInvalid: false } existing)
        {
            return existing;
        }

        string cfgJson = JsonSerializer.Serialize(new EngineConfigDto(
            _modelsRoot,
            _runtimeDir,
            _cacheDir,
            ResolveRustModelId(_store.Profile),
            _wakeListener?.Hwnd ?? 0), JsonOptions);
        var created = TranslationEngineSafeHandle.Create(M05SessionChannel.Shared.SessionId, cfgJson);
        ApplyOptions(created, _options);
        _handle = created;
        return created;
    }

    private void ApplyOptions(TranslationEngineSafeHandle handle, TranslationOptions options)
    {
        string json = JsonSerializer.Serialize(new EngineConfigureDto(
            ResolveRustModelId(_store.Profile),
            options.ContextSize,
            options.BatchSize,
            options.OutputTokens,
            options.TemperaturePercent,
            options.TopPPercent,
            options.TopK,
            options.ModelIdleMinutes,
            options.Threads,
            options.BatchThreads,
            options.GpuLayers,
            options.EnableHumanizer), JsonOptions);
        handle.Configure(json);
    }

    private static TranslationEngineSafeHandle.SubmitOutcome SubmitTranslate(
        TranslationEngineSafeHandle handle,
        string requestJson)
    {
        try
        {
            return handle.Translate(requestJson);
        }
        catch (ArgumentException ex)
        {
            throw MapNativeSyncError(ex);
        }
        catch (InvalidOperationException ex)
        {
            throw MapNativeSyncError(ex);
        }
    }

    private static ulong SubmitJob(
        TranslationEngineSafeHandle handle,
        Func<TranslationEngineSafeHandle, string, ulong> submit,
        string payload)
    {
        try
        {
            return submit(handle, payload);
        }
        catch (ArgumentException ex)
        {
            throw MapNativeSyncError(ex);
        }
        catch (InvalidOperationException ex)
        {
            throw MapNativeSyncError(ex);
        }
    }

    private async Task<string> AwaitJobAsync(
        TranslationEngineSafeHandle handle,
        ulong jobId,
        JobAwaitOptions options,
        CancellationToken ct)
    {
        Action<TranslationDownloadProgress>? progressHandler = options.DownloadProgress is null
            ? null
            : options.DownloadProgress.Report;
        var pending = new PendingJob(
            new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously),
            options.Preview,
            progressHandler,
            options.TotalBytes,
            Stopwatch.StartNew());
        _pendingJobs[jobId] = pending;
        EnsureDrainRunning(handle);

        using CancellationTokenRegistration reg = RegisterJobCancellation(handle, jobId, ct);
        try
        {
            return await pending.Completion.Task.WaitAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            _pendingJobs.TryRemove(jobId, out _);
        }
    }

    private CancellationTokenRegistration RegisterJobCancellation(
        TranslationEngineSafeHandle handle,
        ulong jobId,
        CancellationToken ct) =>
        ct.Register(() =>
        {
            try
            {
                if (!handle.IsClosed && !handle.IsInvalid)
                {
                    handle.Cancel(jobId);
                }
            }
            catch (ObjectDisposedException)
            {
                // Ignore cancellation during shutdown.
            }

            if (_pendingJobs.TryRemove(jobId, out var removed))
            {
                removed.Completion.TrySetCanceled(ct);
            }
        });

    private void EnsureDrainRunning(TranslationEngineSafeHandle handle)
    {
        if (_wakeListener is not null)
        {
            DrainHandleEvents(handle);
            return;
        }

        lock (_drainGate)
        {
            if (_disposed || _drainTask is { IsCompleted: false })
            {
                return;
            }

            var cts = new CancellationTokenSource();
            _drainCts = cts;
            _drainTask = Task.Run(() => DrainLoopAsync(handle, cts), CancellationToken.None);
        }
    }

    private void DrainAvailableEvents()
    {
        TranslationEngineSafeHandle? handle;
        lock (_gate)
        {
            handle = _handle;
        }

        if (!_disposed && handle is { IsClosed: false, IsInvalid: false })
        {
            DrainHandleEvents(handle);
        }
    }

    private void DrainHandleEvents(TranslationEngineSafeHandle handle)
    {
        IReadOnlyList<TranslationEngineSafeHandle.EngineEventDto> events;
        try
        {
            events = handle.DrainEvents();
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        foreach (TranslationEngineSafeHandle.EngineEventDto ev in events)
        {
            DispatchEvent(ev);
        }
    }

    private async Task DrainLoopAsync(TranslationEngineSafeHandle handle, CancellationTokenSource cts)
    {
        CancellationToken ct = cts.Token;
        try
        {
            while (!ct.IsCancellationRequested && !_disposed && !handle.IsClosed && !handle.IsInvalid)
            {
                DrainHandleEvents(handle);

                if (_pendingJobs.IsEmpty)
                {
                    await Task.Delay(EventDrainIntervalMs, ct).ConfigureAwait(false);
                    lock (_drainGate)
                    {
                        if (_pendingJobs.IsEmpty)
                        {
                            if (ReferenceEquals(_drainCts, cts))
                            {
                                _drainCts = null;
                                _drainTask = null;
                            }
                            break;
                        }
                    }
                }
                else
                {
                    await Task.Delay(EventDrainIntervalMs, ct).ConfigureAwait(false);
                }
            }
        }
        catch (OperationCanceledException)
        {
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("TRANSLATION-DRAIN", ex, "Translation event drain loop failed");
        }
        finally
        {
            lock (_drainGate)
            {
                if (ReferenceEquals(_drainCts, cts))
                {
                    _drainCts = null;
                    _drainTask = null;
                }
            }

            cts.Dispose();
        }
    }

    private void DispatchEvent(TranslationEngineSafeHandle.EngineEventDto ev)
    {
        if (!ev.JobId.HasValue || !_pendingJobs.TryGetValue(ev.JobId.Value, out PendingJob? pending))
        {
            return;
        }

        switch (ev.Kind)
        {
            case "preview":
                if (!string.IsNullOrEmpty(ev.Text))
                {
                    pending.Preview?.Invoke(ev.Text);
                }
                break;
            case "progress":
                ReportDownloadProgress(pending, ev);
                break;
            case "completed":
                _pendingJobs.TryRemove(ev.JobId.Value, out _);
                pending.Completion.TrySetResult(ev.OutputJson ?? "{}");
                break;
            case "failed":
                _pendingJobs.TryRemove(ev.JobId.Value, out _);
                pending.Completion.TrySetException(MapFailureEvent(ev.Status, ev.Code, ev.Detail));
                break;
            case "cancelled":
                _pendingJobs.TryRemove(ev.JobId.Value, out _);
                pending.Completion.TrySetCanceled();
                break;
        }
    }

    private static void ReportDownloadProgress(PendingJob pending, TranslationEngineSafeHandle.EngineEventDto ev)
    {
        if (pending.DownloadProgress is null)
        {
            return;
        }

        long downloaded = checked((long)(ev.DownloadedBytes ?? 0));
        long total = checked((long)(ev.TotalBytes ?? (ulong)pending.TotalBytes));
        double seconds = Math.Max(0.001, pending.Clock.Elapsed.TotalSeconds);
        TranslationDownloadStage stage = ev.Stage switch
        {
            "verifying" => TranslationDownloadStage.Verifying,
            "connecting" => TranslationDownloadStage.Connecting,
            _ => TranslationDownloadStage.Downloading,
        };
        pending.DownloadProgress(new TranslationDownloadProgress(stage, downloaded, total, downloaded / seconds));
    }

    private static Exception MapNativeSyncError(Exception ex)
    {
        if (ex.Message.Contains("translation.", StringComparison.Ordinal))
        {
            int idx = ex.Message.IndexOf("translation.", StringComparison.Ordinal);
            return new TranslationException(ex.Message[idx..].Split(' ', '\'', '"')[0]);
        }

        return new TranslationException("translation.failed");
    }

    private static Exception MapFailureEvent(int? status, string? code, string? detail)
    {
        string text = $"{code} {detail}";
        if (TryExtractTranslationKey(text, out string key))
        {
            return new TranslationException(key);
        }

        if (detail != null && detail.StartsWith("download HTTP status ", StringComparison.Ordinal) &&
            int.TryParse(detail["download HTTP status ".Length..], out int httpCode))
        {
            return new HttpRequestException(detail, null, (HttpStatusCode)httpCode);
        }

        if (detail != null && detail.Contains("download HTTP error", StringComparison.Ordinal))
        {
            return new HttpRequestException(detail);
        }

        if (status == (int)NativeStatus.Cancelled)
        {
            return new OperationCanceledException();
        }

        return new TranslationException("translation.failed");
    }

    private static bool TryExtractTranslationKey(string text, out string key)
    {
        int start = text.IndexOf("translation.", StringComparison.Ordinal);
        if (start < 0)
        {
            key = string.Empty;
            return false;
        }

        int end = start;
        while (end < text.Length && (char.IsLetterOrDigit(text[end]) || text[end] == '.'))
        {
            end++;
        }

        key = text[start..end];
        return key.Length > "translation.".Length;
    }
}
