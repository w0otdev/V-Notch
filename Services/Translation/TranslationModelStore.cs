using System.Collections.Concurrent;
using System.IO;
using System.Linq;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services.Translation;

/// <summary>
/// Thin facade over native Rust M11 model download, streaming SHA-256 verification, atomic folder import, and removal.
/// </summary>
internal sealed class TranslationModelStore
{
    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web);

    internal sealed record Asset(string Name, string RemotePath, long Size, string Sha256);

    private sealed record AssetSpecDto(string Name, string RemotePath, ulong Size, string Sha256);

    private sealed record StoreFsRequestDto(
        string Root,
        string Repository,
        string Revision,
        bool IsCustom,
        string? SourceFolder,
        IReadOnlyList<AssetSpecDto> Assets);

    internal TranslationModelProfile Profile { get; }

    private Asset[] Assets => Profile.Assets;

    internal long TotalBytes => Assets.Sum(static a => a.Size);

    internal static TranslationModelStore Shared { get; } = new(profile: TranslationModelProfile.Small100);

    private static readonly ConcurrentDictionary<string, TranslationModelStore> Stores = new();

    internal static TranslationModelStore For(string? id) => For(TranslationModelCatalog.Find(id));

    internal static TranslationModelStore For(TranslationModelProfile profile, string? root = null) =>
        profile.Id == Shared.Profile.Id ? Shared : Stores.GetOrAdd(profile.Id, _ => new(root: root, profile: profile));

    private readonly NetworkPrivacy _privacy;
    private readonly SemaphoreSlim _verificationGate = new(1, 1);

    internal SemaphoreSlim Gate { get; } = new(1, 1);

    internal string Root { get; }

    internal event Action? Changed;

    internal TranslationModelStore(
        string? root = null,
        TranslationModelProfile? profile = null,
        NetworkPrivacy? privacy = null)
    {
        Profile = profile ?? TranslationModelProfile.QwenInstruct;
        Root = Path.GetFullPath(root ?? Path.Combine(AppPaths.LocalAppDataRoot, "translation-models", Profile.Id));
        _privacy = privacy ?? NetworkPrivacy.Current;
    }

    internal bool IsInstalled
    {
        get
        {
            (int rc, bool installed) = M11Native.RunModelStoreFsOp(0, BuildRequestJson());
            return rc == (int)NativeStatus.Ok && installed;
        }
    }

    internal async Task VerifyAsync(CancellationToken ct)
    {
        await _verificationGate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            ct.ThrowIfCancellationRequested();
            string reqJson = BuildRequestJson();
            (int rc, _) = await Task.Run(() => M11Native.RunModelStoreFsOp(1, reqJson), ct).ConfigureAwait(false);
            ThrowIfStoreFsError(rc);
        }
        finally
        {
            _verificationGate.Release();
        }
    }

    internal static async Task VerifyAssetAsync(string path, Asset asset, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        string reqJson = JsonSerializer.Serialize(
            new StoreFsRequestDto(
                path,
                string.Empty,
                string.Empty,
                false,
                null,
                [new AssetSpecDto(asset.Name, asset.RemotePath, (ulong)Math.Max(0, asset.Size), asset.Sha256)]),
            JsonOptions);
        (int rc, _) = await Task.Run(() => M11Native.RunModelStoreFsOp(4, reqJson), ct).ConfigureAwait(false);
        ThrowIfStoreFsError(rc);
    }

    internal async Task DownloadAsync(
        IProgress<double>? progress,
        CancellationToken ct,
        IProgress<TranslationDownloadProgress>? details = null)
    {
        if (Profile.IsCustom)
        {
            throw new TranslationException("translation.customInvalid");
        }

        if (!_privacy.IsAllowed(NetworkFeature.TranslationModels))
        {
            throw new OperationCanceledException("Network access disabled by privacy settings.", ct);
        }

        using var permission = CancellationTokenSource.CreateLinkedTokenSource(ct, _privacy.Acquire(NetworkFeature.TranslationModels));
        ct = permission.Token;
        details?.Report(new TranslationDownloadProgress(TranslationDownloadStage.Waiting, 0, TotalBytes));
        await Gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            VNotch.Interop.DesktopMaintenanceNative.EnsureDirectory(Root);
            using var _ = AppFileCleanupService.Protect(Root);
            string modelsRoot = Path.GetDirectoryName(Root) ?? Root;
            string modelSelector = RustTranslationEngine.SupportsBuiltinDownload(Profile.Id)
                ? Profile.Id
                : BuildRequestJson();
            var request = new RustTranslationEngine.BuiltinDownloadRequest(
                modelsRoot,
                modelSelector,
                TotalBytes,
                progress,
                details);
            await RustTranslationEngine.DownloadBuiltinModelAsync(request, ct).ConfigureAwait(false);
            await TryEnsureVulkanRuntimeAsync(ct).ConfigureAwait(false);
            details?.Report(new TranslationDownloadProgress(TranslationDownloadStage.Completed, TotalBytes, TotalBytes));
            progress?.Report(1d);
        }
        finally
        {
            Gate.Release();
            Changed?.Invoke();
        }
    }

    internal static unsafe bool IsAllowedDownloadUri(Uri uri)
    {
        int userInfoLen = uri.UserInfo.Length;
        byte isDefaultPort = uri.IsDefaultPort ? (byte)1 : (byte)0;
        return M11Native.WithUtf8Pair(uri.Scheme, uri.Host, (schemeUtf8, hostUtf8) =>
        {
            byte allowed = 0;
            fixed (byte* pS = schemeUtf8, pH = hostUtf8)
            {
                var req = new M11Native.VnTranslationUriCheckReq
                {
                    SchemeUtf8 = (nint)pS,
                    HostUtf8 = (nint)pH,
                    SchemeLen = (uint)schemeUtf8.Length,
                    HostLen = (uint)hostUtf8.Length,
                    UserInfoLen = userInfoLen,
                    IsDefaultPort = isDefaultPort,
                };
                return M11Native.vn_translation_model_store_is_allowed_uri_v2(&req, &allowed) == 0 && allowed != 0;
            }
        });
    }

    internal async Task ImportAsync(string folder, CancellationToken ct)
    {
        await Gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            using var cleanupLease = AppFileCleanupService.Protect(Root);
            string reqJson = BuildRequestJson(Path.GetFullPath(folder));
            (int rc, _) = await Task.Run(() => M11Native.RunModelStoreFsOp(2, reqJson), ct).ConfigureAwait(false);
            ThrowIfStoreFsError(rc);
            await TryEnsureVulkanRuntimeAsync(ct).ConfigureAwait(false);
        }
        finally
        {
            Gate.Release();
            Changed?.Invoke();
        }
    }

    internal async Task TryEnsureVulkanRuntimeAsync(CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        if (Profile.IsLite || !_privacy.IsAllowed(NetworkFeature.TranslationModels))
        {
            return;
        }

        try
        {
            if (!_privacy.IsAllowed(NetworkFeature.TranslationModels))
            {
                throw new OperationCanceledException("Network access disabled by privacy settings.", ct);
            }

            using var permission = CancellationTokenSource.CreateLinkedTokenSource(ct, _privacy.Acquire(NetworkFeature.TranslationModels));
            string modelsRoot = Path.GetDirectoryName(Root) ?? Root;
            await RustTranslationEngine.EnsureVulkanRuntimeAsync(modelsRoot, permission.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested)
        {
            throw;
        }
        catch (Exception ex)
        {
            // CPU avx2 fallback remains available when network or NuGet is unreachable.
            RuntimeLog.Warn("TRANSLATION", $"Vulkan runtime download skipped; falling back to CPU ({ex.GetType().Name}).");
        }
    }

    internal async Task RemoveAsync(CancellationToken ct = default)
    {
        await Gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            string reqJson = BuildRequestJson();
            (int rc, _) = await Task.Run(() => M11Native.RunModelStoreFsOp(3, reqJson), ct).ConfigureAwait(false);
            ThrowIfStoreFsError(rc);
            if (Profile.IsCustom)
            {
                Stores.TryRemove(Profile.Id, out _);
                CustomTranslationModels.Shared.Forget(Profile.Id);
            }
        }
        finally
        {
            Gate.Release();
            Changed?.Invoke();
        }
    }

    private string BuildRequestJson(string? sourceFolder = null)
    {
        var dto = new StoreFsRequestDto(
            Root,
            Profile.Repository,
            Profile.Revision,
            Profile.IsCustom,
            sourceFolder,
            Assets.Select(static a => new AssetSpecDto(a.Name, a.RemotePath, (ulong)Math.Max(0, a.Size), a.Sha256)).ToArray());
        return JsonSerializer.Serialize(dto, JsonOptions);
    }

    private static void ThrowIfStoreFsError(int rc)
    {
        if (rc == (int)NativeStatus.Ok)
        {
            return;
        }

        if (rc == (int)NativeStatus.Unauthorized)
        {
            throw new UnauthorizedAccessException("Permission denied modifying model store.");
        }

        if (rc is (int)NativeStatus.InvalidArgument or (int)NativeStatus.TranslationModel)
        {
            throw new TranslationException("translation.modelInvalid");
        }

        throw new IOException($"Native model store operation failed ({rc}).");
    }
}
