using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Text.Json;
using System.Threading.Channels;
using Microsoft.Win32.SafeHandles;
using VNotch.Interop;

namespace VNotch.Services;

public sealed class UpdateService : IUpdateService, IDisposable, IAsyncDisposable
{
    private const string LogCategory = "UPDATER";
    private static readonly TimeSpan CheckTimeout = TimeSpan.FromSeconds(30);
    private static readonly TimeSpan DownloadTimeout = TimeSpan.FromMinutes(15);
    internal const string SetupName = "V-Notch-Setup.exe";
    internal const string SelfContainedSetupName = "V-Notch-Setup-SelfContained.exe";

    private sealed class JobSubscription(string terminalKind)
    {
        internal string TerminalKind { get; } = terminalKind;
        internal Channel<UpdaterSafeHandle.UpdaterEventDto> Channel { get; } =
            System.Threading.Channels.Channel.CreateUnbounded<UpdaterSafeHandle.UpdaterEventDto>(
                new UnboundedChannelOptions { SingleReader = true, SingleWriter = true });
    }

    private readonly UpdaterSafeHandle _updater;
    private readonly UpdateSecurityPolicy _securityPolicy;
    private readonly string _manifestPublicKey;
    private readonly bool _hasTestHttpHook;
    private readonly SemaphoreSlim _checkLock = new(1, 1);
    private readonly Lock _disposeGate = new();
    private readonly Lock _dispatchLock = new();
    private readonly ConcurrentDictionary<ulong, JobSubscription> _jobMailboxes = new();
    private readonly CancellationTokenSource _disposeCts = new();
    private readonly NonOwningWaitHandle _wakeWaitHandle;
    private readonly RegisteredWaitHandle _wakeRegistration;
    private readonly ManualResetEvent _waitUnregistered = new(false);
    private IDisposable? _retainedCleanupLease;
    private volatile bool _disposed;

    public UpdateService()
    {
        _securityPolicy = UpdateSecurityPolicy.ProductionDefault;
        _manifestPublicKey = SignedUpdateManifest.ReadPinnedPublicKey();
        string cachePath = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
            "V-Notch",
            "update-cache.json");
        _updater = UpdaterSafeHandle.Create(CurrentVersion, cachePath, publicKeyPem: _manifestPublicKey);
        _wakeWaitHandle = new NonOwningWaitHandle(_updater.GetWakeHandle());
        _wakeRegistration = ThreadPool.RegisterWaitForSingleObject(
            _wakeWaitHandle,
            static (state, _) => ((UpdateService)state!).OnWakeSignaled(),
            this,
            Timeout.Infinite,
            executeOnlyOnce: false);
    }

    internal UpdateService(
        HttpClient httpClient,
        UpdateSecurityPolicy securityPolicy,
        Func<string, (bool IsValid, string Reason)>? signatureValidator = null,
        string? manifestPublicKey = null,
        string? cachePath = null)
    {
        ArgumentNullException.ThrowIfNull(httpClient);
        ArgumentNullException.ThrowIfNull(securityPolicy);

        _securityPolicy = securityPolicy;
        _manifestPublicKey = manifestPublicKey ?? SignedUpdateManifest.ReadPinnedPublicKey();
        _updater = UpdaterSafeHandle.Create(CurrentVersion, cachePath, publicKeyPem: _manifestPublicKey);
        _updater.SetHttpHook(httpClient, _disposeCts.Token);
        if (signatureValidator is not null)
        {
            _updater.SetSignatureHook(path => signatureValidator(path).IsValid);
        }

        _hasTestHttpHook = true;
        _wakeWaitHandle = new NonOwningWaitHandle(_updater.GetWakeHandle());
        _wakeRegistration = ThreadPool.RegisterWaitForSingleObject(
            _wakeWaitHandle,
            static (state, _) => ((UpdateService)state!).OnWakeSignaled(),
            this,
            Timeout.Infinite,
            executeOnlyOnce: false);
    }

    public string CurrentVersion => AppVersion.Current;

    public event EventHandler<UpdateInfo?>? UpdateCheckCompleted;

    public UpdateInfo? LatestUpdateInfo
    {
        get
        {
            if (_disposed)
            {
                return null;
            }

            UpdaterSafeHandle.CachedCheckSnapshotDto? snapshot = _updater.GetLatestCached();
            return snapshot?.Release is null ? null : UpdaterSafeHandle.MapReleaseDto(snapshot.Release);
        }
    }

    public void Dispose()
    {
        if (!TryBeginDispose())
        {
            return;
        }

        _wakeRegistration.Unregister(_waitUnregistered);
        _waitUnregistered.WaitOne(TimeSpan.FromSeconds(2));
        CompleteDisposalCleanup();
    }

    public async ValueTask DisposeAsync()
    {
        if (!TryBeginDispose())
        {
            return;
        }

        _wakeRegistration.Unregister(_waitUnregistered);
        await WaitForHandleAsync(_waitUnregistered, TimeSpan.FromSeconds(2)).ConfigureAwait(false);
        CompleteDisposalCleanup();
    }

    private bool TryBeginDispose()
    {
        lock (_disposeGate)
        {
            if (_disposed)
            {
                return false;
            }

            _disposed = true;
            _disposeCts.Cancel();
            return true;
        }
    }

    private void CompleteDisposalCleanup()
    {
        lock (_dispatchLock)
        {
            foreach (KeyValuePair<ulong, JobSubscription> pair in _jobMailboxes)
            {
                pair.Value.Channel.Writer.TryComplete(new OperationCanceledException());
            }

            _jobMailboxes.Clear();
        }

        Interlocked.Exchange(ref _retainedCleanupLease, null)?.Dispose();
        _updater.Dispose();
        _waitUnregistered.Dispose();
        _wakeWaitHandle.Dispose();
        _disposeCts.Dispose();
    }

    private static Task WaitForHandleAsync(WaitHandle waitHandle, TimeSpan timeout)
    {
        if (waitHandle.WaitOne(0))
        {
            return Task.CompletedTask;
        }

        var tcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        RegisteredWaitHandle? registration = null;
        registration = ThreadPool.RegisterWaitForSingleObject(
            waitHandle,
            (state, _) =>
            {
                ((TaskCompletionSource)state!).TrySetResult();
            },
            tcs,
            timeout,
            executeOnlyOnce: true);

        return tcs.Task.ContinueWith(
            _ => registration.Unregister(null),
            CancellationToken.None,
            TaskContinuationOptions.ExecuteSynchronously,
            TaskScheduler.Default);
    }

    public async Task<UpdateInfo?> CheckForUpdatesAsync(bool includePrereleases = false, bool forceRefresh = false)
    {
        using CancellationTokenSource? linked = TryCreateLinkedTimeoutCts(CheckTimeout);
        if (linked is null)
        {
            return null;
        }

        if (!_hasTestHttpHook && !NetworkPrivacy.Current.IsAllowed(NetworkFeature.Updates))
        {
            NotifyUpdateCheckCompleted(null, includePrereleases);
            return null;
        }

        UpdateInfo? result = null;
        bool lockAcquired = false;
        try
        {
            await _checkLock.WaitAsync(linked.Token).ConfigureAwait(false);
            lockAcquired = true;
            if (_disposed)
            {
                return null;
            }

            UpdaterSafeHandle.UpdaterEventDto? ev = await RunJobAndWaitAsync(
                () => _updater.CheckAsync(includePrereleases, forceRefresh),
                "checkCompleted",
                linked.Token).ConfigureAwait(false);
            result = ResolveCheckResult(ev);
            return _disposed ? null : result;
        }
        catch (OperationCanceledException)
        {
            return null;
        }
        catch (Exception ex) when (!_disposed)
        {
            RuntimeLog.Warn(LogCategory, $"Update check failed: {ex.GetType().Name}.");
            return null;
        }
        finally
        {
            if (lockAcquired)
            {
                _checkLock.Release();
            }

            NotifyUpdateCheckCompleted(result, includePrereleases);
        }
    }

    public async Task<IReadOnlyList<UpdateInfo>> GetAllReleasesAsync()
    {
        if (_disposed || (!_hasTestHttpHook && !NetworkPrivacy.Current.IsAllowed(NetworkFeature.Updates)))
        {
            return [];
        }

        using CancellationTokenSource? linked = TryCreateLinkedTimeoutCts(CheckTimeout);
        if (linked is null)
        {
            return [];
        }

        try
        {
            UpdaterSafeHandle.UpdaterEventDto? ev = await RunJobAndWaitAsync(
                () => _updater.GetAllReleasesAsync(includePrereleases: true),
                "checkCompleted",
                linked.Token).ConfigureAwait(false);
            if (ev is null || ev.Cancelled || ev.Error is not null || ev.Releases is null)
            {
                return [];
            }

            return UpdaterSafeHandle.MapReleaseDtos(ev.Releases);
        }
        catch (OperationCanceledException)
        {
            return [];
        }
        catch (Exception ex) when (!_disposed)
        {
            RuntimeLog.Warn(LogCategory, $"Failed to fetch release history: {ex.GetType().Name}.");
            return [];
        }
    }

    public async Task<ReleaseHistoryPage> GetChangelogPageAsync(int page, CancellationToken token)
    {
        if (page < 1 || _disposed)
        {
            return new([], false);
        }

        if (!_hasTestHttpHook && !NetworkPrivacy.Current.IsAllowed(NetworkFeature.Updates))
        {
            return new([], false);
        }

        using CancellationTokenSource? linked = TryCreateLinkedTimeoutCts(CheckTimeout, token);
        if (linked is null)
        {
            return new([], false);
        }

        try
        {
            UpdaterSafeHandle.UpdaterEventDto? ev = await RunJobAndWaitAsync(
                () => _updater.GetChangelogPageAsync((uint)page),
                "checkCompleted",
                linked.Token).ConfigureAwait(false);
            if (ev is null || ev.Cancelled || ev.Error is not null || ev.Releases is null)
            {
                return new([], false);
            }

            return new ReleaseHistoryPage(UpdaterSafeHandle.MapReleaseDtos(ev.Releases), ev.HasMore);
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn(LogCategory, $"Release history page {page} failed: {ex.GetType().Name}.");
            return new([], false);
        }
    }

    public Task<bool> DownloadAndInstallUpdateAsync(
        UpdateInfo updateInfo,
        IProgress<double>? progress = null,
        CancellationToken cancellationToken = default)
        => Task.Run(() => DownloadAndInstallUpdateCoreAsync(updateInfo, progress, cancellationToken), cancellationToken);

    internal async Task<bool> DownloadAndInstallUpdateCoreAsync(
        UpdateInfo updateInfo,
        IProgress<double>? progress = null,
        CancellationToken cancellationToken = default,
        Action<string>? installerLauncher = null,
        string? expectedSha256Override = null)
    {
        if (_disposed || (!_hasTestHttpHook && !NetworkPrivacy.Current.IsAllowed(NetworkFeature.Updates)))
        {
            return false;
        }
        if (!string.IsNullOrWhiteSpace(expectedSha256Override) && !_hasTestHttpHook)
        {
            RuntimeLog.Warn(LogCategory, "Ignoring unsigned update hash override outside the test HTTP hook.");
            return false;
        }

        using CancellationTokenSource? linked = TryCreateLinkedTimeoutCts(DownloadTimeout, cancellationToken);
        if (linked is null)
        {
            return false;
        }

        string? directory = null;
        IDisposable? cleanupLease = null;
        bool installerStarted = false;
        ulong jobId = 0;
        try
        {
            linked.Token.ThrowIfCancellationRequested();
            if (!IsApprovedUpdate(updateInfo))
            {
                throw new InvalidOperationException("Update does not reference an approved installer and signed manifest.");
            }

            string installerPath = PrepareStagingPath(updateInfo.InstallerName, out directory, out cleanupLease);
            string verifiedPath = await WaitForVerifiedDownloadPathAsync(
                () =>
                {
                    jobId = _updater.StartDownloadAndVerifyAsync(
                        updateInfo, installerPath, _manifestPublicKey, CurrentVersion, _securityPolicy, expectedSha256Override);
                    return jobId;
                },
                progress,
                linked.Token).ConfigureAwait(false);

            linked.Token.ThrowIfCancellationRequested();
            LaunchVerifiedInstaller(verifiedPath, directory, installerLauncher);
            installerStarted = true;
            RuntimeLog.Log(LogCategory, $"Starting verified installer {updateInfo.InstallerName}.");

            if (installerLauncher is null)
            {
                await App.RequestShutdownAsync().ConfigureAwait(false);
            }

            return true;
        }
        catch (OperationCanceledException)
        {
            RuntimeLog.Warn(LogCategory, "Update download canceled; current application remains open.");
            return false;
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Update download/verification failed; current application remains open");
            return false;
        }
        finally
        {
            if (!installerStarted || installerLauncher is not null)
            {
                TryReleaseInstaller(jobId);
                if (directory is not null)
                {
                    TryDeleteDirectory(directory);
                }

                cleanupLease?.Dispose();
            }
            else if (cleanupLease is not null)
            {
                Interlocked.Exchange(ref _retainedCleanupLease, cleanupLease)?.Dispose();
            }
        }
    }

    internal async Task DownloadAndVerifyInstallerAsync(
        UpdateInfo update,
        string path,
        IProgress<double>? progress,
        CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        using CancellationTokenSource? linked = TryCreateLinkedTimeoutCts(DownloadTimeout, token);
        if (linked is null)
        {
            throw new OperationCanceledException(token);
        }

        ulong jobId = 0;
        try
        {
            _ = await WaitForVerifiedDownloadPathAsync(
                () =>
                {
                    jobId = _updater.StartDownloadAndVerifyAsync(
                        update, path, _manifestPublicKey, CurrentVersion, _securityPolicy);
                    return jobId;
                },
                progress,
                linked.Token).ConfigureAwait(false);
        }
        finally
        {
            TryReleaseInstaller(jobId);
        }
    }

    internal async Task DownloadInstallerAsync(
        string downloadUrl,
        string destinationPath,
        IProgress<double>? progress,
        CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        token.ThrowIfCancellationRequested();
        if (!_hasTestHttpHook)
        {
            throw new InvalidOperationException("Raw installer downloads are available only to test hooks.");
        }

        using CancellationTokenSource? linked = TryCreateLinkedTimeoutCts(DownloadTimeout, token);
        if (linked is null)
        {
            throw new OperationCanceledException(token);
        }

        UpdaterSafeHandle.UpdaterEventDto? finished = await RunJobAndWaitAsync(
            () => _updater.StartDownloadRawAsync(downloadUrl, destinationPath),
            "downloadFinished",
            linked.Token,
            ev => ReportDownloadProgress(ev, progress)).ConfigureAwait(false);

        if (finished is null || finished.Cancelled)
        {
            throw new OperationCanceledException(token);
        }

        if (!string.IsNullOrEmpty(finished.ErrorCode) ||
            !string.IsNullOrEmpty(finished.Error) ||
            string.IsNullOrEmpty(finished.Path))
        {
            ThrowRawDownloadFailure(finished.ErrorCode, finished.Error, token);
        }
    }

    internal Task<HttpResponseMessage> SendHttpsAsync(
        HttpRequestMessage request,
        CancellationToken token,
        bool requireReleaseOrigin = false)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        ArgumentNullException.ThrowIfNull(request);
        token.ThrowIfCancellationRequested();

        var headers = new List<string[]>();
        foreach (KeyValuePair<string, IEnumerable<string>> h in request.Headers)
        {
            headers.Add([h.Key, string.Join(", ", h.Value)]);
        }

        if (!string.IsNullOrEmpty(request.Headers.Host) && !request.Headers.Contains("Host"))
        {
            headers.Add(["Host", request.Headers.Host]);
        }

        UpdaterSafeHandle.HttpsProbeResponseDto probe = _updater.SendHttpsProbe(
            request.RequestUri?.AbsoluteUri ?? string.Empty,
            requireReleaseOrigin,
            headers);

        byte[] body = string.IsNullOrEmpty(probe.BodyBase64) ? [] : Convert.FromBase64String(probe.BodyBase64);
        var response = new HttpResponseMessage((HttpStatusCode)probe.StatusCode)
        {
            Content = new ByteArrayContent(body),
            RequestMessage = new HttpRequestMessage(HttpMethod.Get, probe.FinalUrl)
        };
        if (!string.IsNullOrEmpty(probe.Etag) && EntityTagHeaderValue.TryParse(probe.Etag, out EntityTagHeaderValue? tag))
        {
            response.Headers.ETag = tag;
        }

        return Task.FromResult(response);
    }

    internal sealed record ReleaseAsset(string Name, string Url);

    internal static (ReleaseAsset? Installer, ReleaseAsset? Checksum) SelectReleaseAssets(JsonElement release) =>
        UpdaterSafeHandle.SelectReleaseAssets(release);

    internal static bool HashesMatch(string expected, string actual) =>
        UpdaterSafeHandle.HashesMatch(expected, actual);

    internal static bool IsApprovedUpdate(UpdateInfo update) =>
        UpdaterSafeHandle.IsApprovedUpdate(update);

    internal static int CompareVersions(string left, string right) =>
        UpdaterSafeHandle.CompareVersions(left, right);

    internal static bool TryParseReleaseVersion(string value, out Version version, out string[] prerelease) =>
        UpdaterSafeHandle.TryParseVersion(value, out version, out prerelease);

    private sealed record InstallerLaunchPlan(string FileName, string[] Arguments, string WorkingDirectory);
    internal static ProcessStartInfo CreateInstallerStartInfo(string installerPath, string directory)
    {
        var plan = SetupUtilitiesNative.Execute<InstallerLaunchPlan>(new { operation = "launchPlan", exe = installerPath, directory, mode = "update" });
        var info = new ProcessStartInfo(plan.FileName) { UseShellExecute = false, WorkingDirectory = plan.WorkingDirectory };
        foreach (string argument in plan.Arguments) info.ArgumentList.Add(argument);
        return info;
    }

    private async Task<string> WaitForVerifiedDownloadPathAsync(
        Func<ulong> startJob,
        IProgress<double>? progress,
        CancellationToken token)
    {
        UpdaterSafeHandle.UpdaterEventDto? finished = await RunJobAndWaitAsync(
            startJob,
            "downloadFinished",
            token,
            ev => ReportDownloadProgress(ev, progress)).ConfigureAwait(false);

        if (finished is null || finished.Cancelled)
        {
            throw new OperationCanceledException(token);
        }

        if (!finished.Verified || string.IsNullOrEmpty(finished.Path))
        {
            throw new InvalidDataException(finished.Error ?? "Update verification failed.");
        }

        return finished.Path;
    }

    private static void ThrowRawDownloadFailure(string? errorCode, string? error, CancellationToken token)
    {
        switch (errorCode)
        {
            case "UNTRUSTED_URL":
                throw new InvalidOperationException(error ?? "Untrusted download URL.");
            case "SIZE_LIMIT_EXCEEDED":
                throw new InvalidDataException(error ?? "Installer download exceeded allowed size limit.");
            case "RAW_DOWNLOAD_DISABLED":
                throw new InvalidOperationException(error ?? "Raw installer downloads are disabled.");
            case "CANCELLED":
                throw new OperationCanceledException(token);
            default:
                throw new HttpRequestException(error ?? "Installer download failed.");
        }
    }

    private async Task<UpdaterSafeHandle.UpdaterEventDto?> RunJobAndWaitAsync(
        Func<ulong> startJob,
        string terminalKind,
        CancellationToken token,
        Action<UpdaterSafeHandle.UpdaterEventDto>? onIntermediate = null)
    {
        ulong jobId = 0;
        var subscription = new JobSubscription(terminalKind);
        lock (_dispatchLock)
        {
            if (_disposed)
            {
                throw new OperationCanceledException(token);
            }

            token.ThrowIfCancellationRequested();
            jobId = startJob();
            _jobMailboxes[jobId] = subscription;
            DrainAndRouteEventsLocked();
        }

        try
        {
            await foreach (UpdaterSafeHandle.UpdaterEventDto ev in subscription.Channel.Reader.ReadAllAsync(token).ConfigureAwait(false))
            {
                if (string.Equals(ev.Kind, terminalKind, StringComparison.OrdinalIgnoreCase))
                {
                    return ev;
                }

                onIntermediate?.Invoke(ev);
            }

            return null;
        }
        catch (OperationCanceledException)
        {
            TryCancelJob(jobId);
            throw;
        }
        finally
        {
            if (jobId != 0 && _jobMailboxes.TryRemove(jobId, out JobSubscription? removed))
            {
                removed.Channel.Writer.TryComplete();
            }
        }
    }

    private void OnWakeSignaled()
    {
        if (_disposed)
        {
            return;
        }

        lock (_dispatchLock)
        {
            if (_disposed)
            {
                return;
            }

            DrainAndRouteEventsLocked();
        }
    }

    private void DrainAndRouteEventsLocked()
    {
        while (!_disposed)
        {
            IReadOnlyList<UpdaterSafeHandle.UpdaterEventDto> events = _updater.PollEvents();
            if (events.Count == 0)
            {
                break;
            }

            foreach (UpdaterSafeHandle.UpdaterEventDto ev in events)
            {
                if (!_jobMailboxes.TryGetValue(ev.JobId, out JobSubscription? subscription))
                {
                    continue;
                }

                subscription.Channel.Writer.TryWrite(ev);
                if (string.Equals(ev.Kind, subscription.TerminalKind, StringComparison.OrdinalIgnoreCase))
                {
                    _jobMailboxes.TryRemove(ev.JobId, out _);
                    subscription.Channel.Writer.TryComplete();
                }
            }
        }
    }

    private static void ReportDownloadProgress(
        UpdaterSafeHandle.UpdaterEventDto ev,
        IProgress<double>? progress)
    {
        if (progress is not null
            && string.Equals(ev.Kind, "downloadProgress", StringComparison.OrdinalIgnoreCase)
            && ev.TotalBytes is > 0)
        {
            progress.Report((double)ev.DownloadedBytes / ev.TotalBytes.Value);
        }
    }

    private UpdateInfo? ResolveCheckResult(UpdaterSafeHandle.UpdaterEventDto? ev)
    {
        if (ev is null || ev.Cancelled || ev.Error is not null)
        {
            return null;
        }

        if (ev.Releases is { Count: > 0 })
        {
            UpdateInfo mapped = UpdaterSafeHandle.MapReleaseDto(ev.Releases[0]);
            return ev.Releases.Count == 1 ? mapped : SelectPreferredRelease(ev.Releases);
        }

        UpdaterSafeHandle.CachedCheckSnapshotDto? cached = _updater.GetLatestCached();
        return cached?.Release is null ? null : UpdaterSafeHandle.MapReleaseDto(cached.Release);
    }

    private static UpdateInfo SelectPreferredRelease(List<UpdaterSafeHandle.ReleaseInfoDto> releases)
    {
        foreach (UpdaterSafeHandle.ReleaseInfoDto dto in releases)
        {
            if (dto.IsNewerVersion)
            {
                return UpdaterSafeHandle.MapReleaseDto(dto);
            }
        }

        return UpdaterSafeHandle.MapReleaseDto(releases[0]);
    }

    private static string PrepareStagingPath(
        string installerName,
        out string directory,
        out IDisposable cleanupLease)
    {
        var staging = SetupUtilitiesNative.Execute<StagingPath>(new { operation = "staging", name = installerName });
        directory = staging.Directory;
        cleanupLease = AppFileCleanupService.Protect(directory);
        DesktopMaintenanceNative.EnsureDirectory(directory);
        return staging.Path;
    }

    private sealed record StagingPath(string Directory, string Path);

    private static void LaunchVerifiedInstaller(
        string installerPath,
        string directory,
        Action<string>? installerLauncher)
    {
        if (installerLauncher is not null)
        {
            installerLauncher(installerPath);
            return;
        }

        if (!SetupUtilitiesNative.Execute<bool>(new { operation = "launch", exe = installerPath, directory, mode = "update" }))
        {
            throw new InvalidOperationException("Could not start verified installer.");
        }
    }

    private void NotifyUpdateCheckCompleted(UpdateInfo? result, bool includePrereleases)
    {
        if (_disposed)
        {
            return;
        }

        Delegate[]? handlers = UpdateCheckCompleted?.GetInvocationList();
        if (handlers is null)
        {
            return;
        }

        UpdateInfo? arg = result is not null ? Clone(result) : null;
        if (arg != null) arg.CheckedWithPrereleases = includePrereleases;
        foreach (Delegate d in handlers)
        {
            try
            {
                ((EventHandler<UpdateInfo?>)d)(this, arg);
            }
            catch (Exception ex)
            {
                RuntimeLog.Error(LogCategory, ex, "UpdateCheckCompleted handler threw");
            }
        }
    }

    private CancellationTokenSource? TryCreateLinkedTimeoutCts(TimeSpan timeout, CancellationToken callerToken = default)
    {
        lock (_disposeGate)
        {
            if (_disposed)
            {
                return null;
            }

            var linked = CancellationTokenSource.CreateLinkedTokenSource(_disposeCts.Token, callerToken);
            linked.CancelAfter(timeout);
            return linked;
        }
    }

    private void TryCancelJob(ulong jobId)
    {
        if (jobId == 0 || _updater.IsClosed || _updater.IsInvalid)
        {
            return;
        }

        try
        {
            _updater.CancelJob(jobId);
        }
        catch (ObjectDisposedException)
        {
            // Ignore races during service disposal.
        }
    }

    private void TryReleaseInstaller(ulong jobId)
    {
        if (jobId == 0 || _updater.IsClosed || _updater.IsInvalid)
        {
            return;
        }

        try
        {
            _updater.ReleaseInstaller(jobId);
        }
        catch (ObjectDisposedException)
        {
            // Ignore races during service disposal.
        }
    }

    private static void TryDeleteDirectory(string directory)
    {
        try
        {
            SafeFileDeletion.DeleteDirectory(directory);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn(LogCategory, $"Could not remove temporary update files: {ex.GetType().Name}.");
        }
    }

    private static UpdateInfo Clone(UpdateInfo source) => new()
    {
        Version = source.Version,
        ReleaseTag = source.ReleaseTag,
        DownloadUrl = source.DownloadUrl,
        ManifestUrl = source.ManifestUrl,
        ManifestSignatureUrl = source.ManifestSignatureUrl,
        InstallerName = source.InstallerName,
        ReleaseNotes = source.ReleaseNotes,
        PublishedAt = source.PublishedAt,
        IsNewerVersion = source.IsNewerVersion,
        IsPrerelease = source.IsPrerelease
    };

    private sealed class NonOwningWaitHandle : WaitHandle
    {
        internal NonOwningWaitHandle(nint existingHandle) =>
            SafeWaitHandle = new SafeWaitHandle(existingHandle, ownsHandle: false);
    }
}
