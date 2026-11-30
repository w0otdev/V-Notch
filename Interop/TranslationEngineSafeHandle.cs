using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M11 <c>TranslationEngine</c> actor in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe class TranslationEngineSafeHandle : VNotchSafeHandle
{
    private const uint DefaultMaxEvents = 256;

    internal sealed record SubmitOutcome(ulong JobId, string? CachedJson);

    internal sealed record EngineEventDto(
        [property: JsonPropertyName("kind")] string Kind,
        [property: JsonPropertyName("job_id")] ulong? JobId,
        [property: JsonPropertyName("text")] string? Text,
        [property: JsonPropertyName("output_json")] string? OutputJson,
        [property: JsonPropertyName("status")] int? Status,
        [property: JsonPropertyName("code")] string? Code,
        [property: JsonPropertyName("detail")] string? Detail,
        [property: JsonPropertyName("stage")] string? Stage,
        [property: JsonPropertyName("downloaded_bytes")] ulong? DownloadedBytes,
        [property: JsonPropertyName("total_bytes")] ulong? TotalBytes);

    private TranslationEngineSafeHandle()
    {
    }

    internal TranslationEngineSafeHandle(nint handle)
        : base(handle)
    {
    }

    internal static TranslationEngineSafeHandle Create(long sessionId, string? configJson = null) =>
        M11Native.WithUtf8(configJson, utf8 =>
        {
            long rawHandle = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    M11Native.vn_translation_engine_create(sessionId, p, (uint)utf8.Length, &rawHandle),
                    nameof(M11Native.vn_translation_engine_create));
            }

            return new TranslationEngineSafeHandle(checked((nint)rawHandle));
        });

    internal void Configure(string optionsJson)
    {
        EnsureOpen();
        M11Native.WithUtf8(optionsJson, utf8 =>
        {
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    M11Native.vn_translation_configure((long)handle, p, (uint)utf8.Length),
                    nameof(M11Native.vn_translation_configure));
            }

            return true;
        });
    }

    internal ulong Prepare(string? modelId)
    {
        EnsureOpen();
        return M11Native.WithUtf8(modelId, utf8 =>
        {
            ulong jobId = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    M11Native.vn_translation_prepare((long)handle, p, (uint)utf8.Length, &jobId),
                    nameof(M11Native.vn_translation_prepare));
            }

            return jobId;
        });
    }

    internal SubmitOutcome Translate(string requestJson)
    {
        EnsureOpen();
        return M11Native.WithUtf8(requestJson, utf8 =>
        {
            M11Native.VnTranslationSubmitResult result = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    M11Native.vn_translation_translate((long)handle, p, (uint)utf8.Length, &result),
                    nameof(M11Native.vn_translation_translate));
            }

            string cached = M11Native.CopyOwnedUtf8AndFree(ref result.CachedJson);
            return new SubmitOutcome(result.JobId, string.IsNullOrEmpty(cached) ? null : cached);
        });
    }

    internal string? LookupCache(string requestJson)
    {
        EnsureOpen();
        return M11Native.WithUtf8(requestJson, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    M11Native.vn_translation_cache_lookup((long)handle, p, (uint)utf8.Length, &owned),
                    nameof(M11Native.vn_translation_cache_lookup));
            }

            string cached = M11Native.CopyOwnedUtf8AndFree(ref owned);
            return string.IsNullOrEmpty(cached) ? null : cached;
        });
    }

    internal ulong EnsureVulkanRuntime()
    {
        EnsureOpen();
        ulong jobId = 0;
        NativeResult.RequireSuccess(
            M11Native.vn_translation_ensure_vulkan_runtime_v2((long)handle, &jobId),
            nameof(M11Native.vn_translation_ensure_vulkan_runtime_v2));
        return jobId;
    }

    internal ulong Summarize(string requestJson)
    {
        EnsureOpen();
        return SubmitJsonJob(requestJson, M11Native.vn_translation_summarize, nameof(M11Native.vn_translation_summarize));
    }

    internal ulong ConvertCurrency(string requestJson)
    {
        EnsureOpen();
        return SubmitJsonJob(requestJson, M11Native.vn_translation_convert_currency, nameof(M11Native.vn_translation_convert_currency));
    }

    internal ulong DownloadModel(string modelId)
    {
        EnsureOpen();
        return SubmitJsonJob(modelId, M11Native.vn_translation_model_download, nameof(M11Native.vn_translation_model_download));
    }

    internal void Cancel(ulong jobId)
    {
        EnsureOpen();
        NativeResult.RequireSuccess(
            M11Native.vn_translation_cancel((long)handle, jobId),
            nameof(M11Native.vn_translation_cancel));
    }

    internal bool ReleaseIdle()
    {
        EnsureOpen();
        byte released = 0;
        NativeResult.RequireSuccess(
            M11Native.vn_translation_release_idle((long)handle, &released),
            nameof(M11Native.vn_translation_release_idle));
        return released != 0;
    }

    internal string ImportCustomModel(string sourcePath, uint promptKind)
    {
        EnsureOpen();
        return M11Native.WithUtf8(sourcePath, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                var req = new M11Native.VnCustomModelImportRequest
                {
                    PathUtf8 = (nint)p,
                    PathLen = (uint)utf8.Length,
                    PromptKind = promptKind,
                };
                NativeResult.RequireSuccess(
                    M11Native.vn_translation_model_import_custom((long)handle, &req, &owned),
                    nameof(M11Native.vn_translation_model_import_custom));
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });
    }

    internal IReadOnlyList<EngineEventDto> DrainEvents(uint maxEvents = DefaultMaxEvents)
    {
        EnsureOpen();
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            M11Native.vn_translation_events_drain((long)handle, maxEvents, &owned),
            nameof(M11Native.vn_translation_events_drain));
        string json = M11Native.CopyOwnedUtf8AndFree(ref owned);
        if (string.IsNullOrEmpty(json) || json == "[]")
        {
            return [];
        }

        return JsonSerializer.Deserialize<EngineEventDto[]>(json) ?? [];
    }

    private delegate int SubmitJobFn(long engine, byte* payload, uint len, ulong* outJobId);

    private ulong SubmitJsonJob(
        string payload,
        SubmitJobFn submitFn,
        string entryPoint) =>
        M11Native.WithUtf8(payload, utf8 =>
        {
            ulong jobId = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    submitFn((long)handle, p, (uint)utf8.Length, &jobId),
                    entryPoint);
            }

            return jobId;
        });

    private void EnsureOpen() => ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);

    protected override bool ReleaseHandle()
    {
        if (IsInvalid)
        {
            return true;
        }

        _ = M11Native.vn_translation_engine_destroy((long)handle);
        SetHandle(IntPtr.Zero);
        return true;
    }
}
