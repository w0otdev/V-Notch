using System.IO;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin C# lifecycle facade over <see cref="VNotchSessionHandle"/> for session creation, event draining, and async install jobs.
/// </summary>
internal sealed class AppSessionCoordinator : IDisposable, IAsyncDisposable
{
    private const int EventPollIntervalMs = 16;

    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web)
    {
        PropertyNameCaseInsensitive = true
    };

    private readonly VNotchSessionHandle _handle;
    private int _disposed;

    private AppSessionCoordinator(VNotchSessionHandle handle) => _handle = handle;

    internal static AppSessionCoordinator? Current { get; private set; }

    internal long SessionId => Volatile.Read(ref _disposed) == 0 && !_handle.IsInvalid && !_handle.IsClosed
        ? (long)_handle.DangerousGetHandle()
        : 0;

    internal static AppSessionCoordinator Create(
        nint notifyHwnd = 0,
        uint wakeMsg = 0,
        string? language = null,
        string? appVersion = null,
        bool setAsCurrent = true)
    {
        var handle = VNotchSessionHandle.Create(notifyHwnd, wakeMsg, language, appVersion);
        var coordinator = new AppSessionCoordinator(handle);
        if (setAsCurrent)
        {
            Current = coordinator;
        }

        return coordinator;
    }

    internal IReadOnlyList<SessionEventDto> DrainEvents()
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
        string json = _handle.DrainEventsJson();
        if (string.IsNullOrEmpty(json) || json == "[]")
        {
            return [];
        }

        return JsonSerializer.Deserialize<SessionEventDto[]>(json, JsonOptions) ?? [];
    }

    internal M14Native.SetupWizardModelDto BuildSetupWizardModel(bool isUpgrade, bool isAutoUpdate)
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
        return _handle.BuildSetupWizardModel(isUpgrade, isAutoUpdate);
    }

    internal async Task<SetupInstallOutcomeDto?> RunInstallAsync(
        SetupInstallOptions options,
        Action<SetupProgressInfo> reportProgress,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(options);
        ArgumentNullException.ThrowIfNull(reportProgress);
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);

        string optionsJson = JsonSerializer.Serialize(new
        {
            sourceDirectory = options.SourceDirectory,
            installDirectory = options.InstallDirectory,
            startWithWindows = options.StartWithWindows,
            language = options.Language
        });

        ulong jobId = _handle.StartInstallJob(optionsJson);
        using var cancelReg = cancellationToken.Register(() =>
        {
            if (Volatile.Read(ref _disposed) != 0)
            {
                return;
            }

            try
            {
                _handle.CancelInstallJob(jobId);
            }
            catch (ObjectDisposedException)
            {
            }
        });

        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(EventPollIntervalMs));
        while (true)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (TryProcessInstallEvents(DrainEvents(), jobId, reportProgress, out SetupInstallOutcomeDto? outcome))
            {
                return outcome;
            }

            await timer.WaitForNextTickAsync(cancellationToken).ConfigureAwait(false);
        }
    }

    public ValueTask DisposeAsync()
    {
        Dispose();
        return ValueTask.CompletedTask;
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        if (ReferenceEquals(Current, this))
        {
            Current = null;
        }

        _handle.Dispose();
    }

    private static bool TryProcessInstallEvents(
        IReadOnlyList<SessionEventDto> events,
        ulong jobId,
        Action<SetupProgressInfo> reportProgress,
        out SetupInstallOutcomeDto? outcome)
    {
        outcome = null;
        foreach (SessionEventDto ev in events)
        {
            if (ev.JobId != jobId)
            {
                continue;
            }

            if (string.Equals(ev.Kind, "installProgress", StringComparison.Ordinal))
            {
                string statusText = string.IsNullOrEmpty(ev.Detail)
                    ? Loc.Get(ev.StatusKey ?? string.Empty)
                    : Loc.Get(ev.StatusKey ?? string.Empty, ev.Detail);
                reportProgress(new SetupProgressInfo(
                    statusText,
                    ev.CurrentStep,
                    ev.TotalSteps,
                    ev.IsIndeterminate));
                continue;
            }

            if (!string.Equals(ev.Kind, "installFinished", StringComparison.Ordinal))
            {
                continue;
            }

            if (!ev.Succeeded)
            {
                throw new IOException(ev.Error ?? "Installation failed.");
            }

            if (!string.IsNullOrWhiteSpace(ev.Outcome?.PreservedRecoveryDir))
            {
                RuntimeLog.Warn("SETUP", $"Replaced unverified files were preserved at {ev.Outcome.PreservedRecoveryDir}.");
            }

            outcome = ev.Outcome;
            return true;
        }

        return false;
    }

    internal sealed record SetupInstallOutcomeDto(
        [property: JsonPropertyName("installDirectory")] string InstallDirectory,
        [property: JsonPropertyName("installedFileCount")] int InstalledFileCount,
        [property: JsonPropertyName("preservedRecoveryDir")] string? PreservedRecoveryDir);

    internal sealed record SessionEventDto(
        [property: JsonPropertyName("kind")] string Kind,
        [property: JsonPropertyName("job_id")] ulong JobId,
        [property: JsonPropertyName("stage_code")] byte StageCode,
        [property: JsonPropertyName("status_key")] string? StatusKey,
        [property: JsonPropertyName("detail")] string? Detail,
        [property: JsonPropertyName("current_step")] int CurrentStep,
        [property: JsonPropertyName("total_steps")] int TotalSteps,
        [property: JsonPropertyName("is_indeterminate")] bool IsIndeterminate,
        [property: JsonPropertyName("succeeded")] bool Succeeded,
        [property: JsonPropertyName("outcome")] SetupInstallOutcomeDto? Outcome,
        [property: JsonPropertyName("error")] string? Error,
        [property: JsonPropertyName("language")] string? Language);
}
