using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native <c>UpdaterHost</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class UpdaterSafeHandle : VNotchSafeHandle
{
    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true
    };

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnManifestVerifyRequest
    {
        internal nint Payload;
        internal nint Sig;
        internal nint PubkeyPem;
        internal nint CtxJson;
        internal uint PayloadLen;
        internal uint SigLen;
        internal uint PemLen;
        internal uint CtxLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAuthenticodeVerifyRequest
    {
        internal nint PathUtf8;
        internal nint PolicyJson;
        internal uint PathLen;
        internal uint PolicyLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnVersionCompareRequest
    {
        internal nint LeftUtf8;
        internal nint RightUtf8;
        internal uint LeftLen;
        internal uint RightLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnUpdaterHttpHook
    {
        internal nint FetchFn;
        internal nint FreeFn;
        internal nint Ctx;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnHashCompareRequest
    {
        internal nint LeftUtf8;
        internal nint RightUtf8;
        internal uint LeftLen;
        internal uint RightLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnUpdaterSignatureHook
    {
        internal nint VerifyFn;
        internal nint Ctx;
    }

    private sealed class HttpHookContext(HttpClient client, CancellationToken cancellationToken)
    {
        internal HttpClient Client { get; } = client;
        internal CancellationToken CancellationToken { get; } = cancellationToken;
    }

    private sealed record SelectedAssetItemDto(
        string Name,
        [property: JsonPropertyName("browser_download_url")] string Url);

    private sealed record SelectedAssetsDto(
        SelectedAssetItemDto? Installer,
        SelectedAssetItemDto? Checksum);

    internal sealed record HttpsProbeResponseDto(
        int StatusCode,
        string FinalUrl,
        string? Etag,
        string BodyBase64);

    private sealed record HookHttpRequestDto(
        string? Url,
        string? IfNoneMatch,
        List<string[]>? Headers);

    private sealed record HookHttpResponseDto(
        [property: JsonPropertyName("statusCode")] int StatusCode,
        [property: JsonPropertyName("etag")] string? Etag = null,
        [property: JsonPropertyName("location")] string? Location = null,
        [property: JsonPropertyName("link")] string? Link = null,
        [property: JsonPropertyName("hasMore")] bool? HasMore = null,
        [property: JsonPropertyName("retryAfterSeconds")] long? RetryAfterSeconds = null,
        [property: JsonPropertyName("rateLimitResetEpoch")] long? RateLimitResetEpoch = null,
        [property: JsonPropertyName("retryAfterHeader")] string? RetryAfterHeader = null,
        [property: JsonPropertyName("contentLength")] ulong? ContentLength = null,
        [property: JsonPropertyName("bodyBase64")] string? BodyBase64 = null,
        [property: JsonPropertyName("error")] string? Error = null);

    private const int MaxHookBodyBytes = 20 * 1024 * 1024;
    private GCHandle _httpHookHandle;
    private GCHandle _signatureHookHandle;

    internal sealed record ReleaseInfoDto(
        string Version,
        string ReleaseTag,
        string DownloadUrl,
        string ManifestUrl,
        string ManifestSignatureUrl,
        string InstallerName,
        string ReleaseNotes,
        string PublishedAt,
        bool IsNewerVersion,
        bool IsPrerelease);

    internal sealed record CachedCheckSnapshotDto(
        ReleaseInfoDto? Release,
        string? Etag,
        long LastCheckUnixS,
        long RetryAfterUnixS,
        bool IncludesPrereleases);

    internal sealed class UpdaterEventDto
    {
        [System.Text.Json.Serialization.JsonPropertyName("kind")]
        public string Kind { get; init; } = string.Empty;

        [System.Text.Json.Serialization.JsonPropertyName("job_id")]
        public ulong JobId { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("not_modified")]
        public bool NotModified { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("has_more")]
        public bool HasMore { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("etag")]
        public string? Etag { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("retry_after_seconds")]
        public long RetryAfterSeconds { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("releases")]
        public List<ReleaseInfoDto>? Releases { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("cancelled")]
        public bool Cancelled { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("error_code")]
        public string? ErrorCode { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("error")]
        public string? Error { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("downloaded_bytes")]
        public ulong DownloadedBytes { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("total_bytes")]
        public ulong? TotalBytes { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("verified")]
        public bool Verified { get; init; }

        [System.Text.Json.Serialization.JsonPropertyName("path")]
        public string? Path { get; init; }
    }

    private sealed record ParsedVersionDto(
        bool Valid,
        int Major,
        int Minor,
        int Build,
        int Revision,
        string[] Prerelease);

    internal sealed record ChangelogEntryDto(
        string Version,
        string Label,
        string Content,
        string? Date,
        bool Numbered,
        bool Prerelease,
        bool IsCurrent,
        bool IsLatest,
        bool IsInstalledOnly);

    internal sealed record ChangelogSnapshotDto(
        List<ChangelogEntryDto> Entries,
        uint NextPage,
        bool SelectPublishedCurrent);

    private UpdaterSafeHandle()
    {
    }

    internal UpdaterSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_create(
        long session,
        byte* configJson,
        uint jsonLen,
        out long outUpdater);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_destroy(long updater);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_check_async(
        long updater,
        uint flags,
        out ulong outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_get_changelog_page_async(
        long updater,
        uint page,
        out ulong outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_changelog_snapshot(
        long updater,
        byte* reqJson,
        uint reqLen,
        out VnOwnedBytes outSnapshotJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_download_and_verify_async(
        long updater,
        byte* updateInfoJson,
        uint jsonLen,
        out ulong outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_release_installer(long updater, ulong jobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_cancel(long updater, ulong jobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_poll_events(
        long updater,
        uint maxEvents,
        out VnOwnedBytes outEventsJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_verify_manifest(
        VnManifestVerifyRequest* req,
        out VnOwnedBytes outManifestJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_verify_authenticode(
        VnAuthenticodeVerifyRequest* req,
        out byte outTrusted,
        out VnOwnedBytes outReasonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_get_latest_cached(
        long updater,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_reset_changelog(long updater);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_normalize_thumbprint_utf8(
        byte* thumbprintUtf8,
        uint len,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_parse_atom_releases_utf8(
        byte* xmlUtf8,
        uint xmlLen,
        out VnOwnedBytes outReleasesJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_parse_github_releases_utf8(
        byte* jsonUtf8,
        uint jsonLen,
        out VnOwnedBytes outReleasesJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_html_to_markdown_utf8(
        byte* htmlUtf8,
        uint htmlLen,
        out VnOwnedBytes outMdUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_try_parse_version_utf8(
        byte* verUtf8,
        uint verLen,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_compare_versions_utf8(
        VnVersionCompareRequest* req,
        out int outCmp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_set_http_hook(
        long updater,
        VnUpdaterHttpHook* hook);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_get_wake_handle(
        long updater,
        out nint outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_is_approved_update_utf8(
        byte* releaseJson,
        uint jsonLen,
        out byte outApproved);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_select_release_assets_utf8(
        byte* assetJsonUtf8,
        uint jsonLen,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_hashes_match_utf8(
        VnHashCompareRequest* req,
        out byte outMatched);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_download_raw_async(
        long updater,
        byte* reqJson,
        uint reqLen,
        out ulong outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_send_https_probe_utf8(
        long updater,
        byte* reqJson,
        uint reqLen,
        out VnOwnedBytes outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_updater_set_signature_hook(
        long updater,
        VnUpdaterSignatureHook* hook);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_updater_get_all_releases_async(
        long updater,
        byte includePrereleases,
        out ulong outJobId);

    internal static unsafe UpdaterSafeHandle Create(
        string? currentVersion = null,
        string? cachePath = null,
        nint targetHwnd = 0,
        string? publicKeyPem = null)
    {
        byte[] cfgBytes = string.IsNullOrEmpty(currentVersion)
            && string.IsNullOrEmpty(cachePath)
            && targetHwnd == 0
            && string.IsNullOrEmpty(publicKeyPem)
            ? []
            : JsonSerializer.SerializeToUtf8Bytes(new
            {
                targetHwnd = (long)targetHwnd,
                currentVersion = currentVersion ?? string.Empty,
                cachePath,
                publicKeyPem
            });
        fixed (byte* pCfg = cfgBytes)
        {
            byte* ptr = cfgBytes.Length == 0 ? null : pCfg;
            NativeResult.RequireSuccess(
                vn_updater_create(0, ptr, (uint)cfgBytes.Length, out long rawHandle),
                nameof(vn_updater_create));
            return new UpdaterSafeHandle(checked((nint)rawHandle));
        }
    }

    internal static int DestroyRaw(long handle) => vn_updater_destroy(handle);

    internal unsafe ChangelogSnapshotDto MergeChangelogSnapshot(
        IReadOnlyList<UpdateInfo> releases,
        bool hasMore,
        int pageNumber,
        string currentVersion,
        string currentInstalledText)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        object[] normalizedReleases = new object[releases.Count];
        for (int i = 0; i < releases.Count; i++)
        {
            UpdateInfo r = releases[i];
            normalizedReleases[i] = new
            {
                Version = r.Version ?? string.Empty,
                ReleaseTag = r.ReleaseTag ?? string.Empty,
                DownloadUrl = r.DownloadUrl ?? string.Empty,
                ManifestUrl = r.ManifestUrl ?? string.Empty,
                ManifestSignatureUrl = r.ManifestSignatureUrl ?? string.Empty,
                InstallerName = r.InstallerName ?? string.Empty,
                ReleaseNotes = r.ReleaseNotes ?? string.Empty,
                PublishedAt = r.PublishedAt == default
                    ? string.Empty
                    : r.PublishedAt.ToUniversalTime().ToString("O", CultureInfo.InvariantCulture),
                r.IsNewerVersion,
                r.IsPrerelease
            };
        }

        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            releases = normalizedReleases,
            hasMore,
            pageNumber = (uint)pageNumber,
            currentVersion,
            currentInstalledText
        });

        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pReq = reqBytes)
            {
                NativeResult.RequireSuccess(
                    vn_updater_changelog_snapshot((long)DangerousGetHandle(), pReq, (uint)reqBytes.Length, out owned),
                    nameof(vn_updater_changelog_snapshot));
                return JsonSerializer.Deserialize<ChangelogSnapshotDto>(owned.AsSpan(), JsonOptions)
                    ?? throw new InvalidDataException("Updater returned null changelog snapshot.");
            }
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal ulong GetAllReleasesAsync(bool includePrereleases = true)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_updater_get_all_releases_async(
                    (long)DangerousGetHandle(),
                    includePrereleases ? (byte)1 : (byte)0,
                    out ulong jobId),
                nameof(vn_updater_get_all_releases_async));
            return jobId;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal ulong CheckAsync(bool includePrereleases, bool forceRefresh)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            uint flags = (includePrereleases ? 1u : 0u) | (forceRefresh ? 2u : 0u);
            NativeResult.RequireSuccess(
                vn_updater_check_async((long)DangerousGetHandle(), flags, out ulong jobId),
                nameof(vn_updater_check_async));
            return jobId;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal ulong GetChangelogPageAsync(uint page)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_updater_get_changelog_page_async((long)DangerousGetHandle(), page, out ulong jobId),
                nameof(vn_updater_get_changelog_page_async));
            return jobId;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal IReadOnlyList<UpdaterEventDto> PollEvents(uint maxEvents = 64)
    {
        string json = PollEventsJson(maxEvents);
        return JsonSerializer.Deserialize<List<UpdaterEventDto>>(json, JsonOptions) ?? [];
    }

    internal string PollEventsJson(uint maxEvents = 64)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_updater_poll_events((long)DangerousGetHandle(), maxEvents, out owned),
                nameof(vn_updater_poll_events));
            return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : "[]";
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal CachedCheckSnapshotDto? GetLatestCached()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_updater_get_latest_cached((long)DangerousGetHandle(), out owned),
                nameof(vn_updater_get_latest_cached));
            return JsonSerializer.Deserialize<CachedCheckSnapshotDto>(owned.AsSpan(), JsonOptions);
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void ResetChangelog()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_updater_reset_changelog((long)DangerousGetHandle()),
                nameof(vn_updater_reset_changelog));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe ulong StartDownloadAndVerifyAsync(
        UpdateInfo updateInfo,
        string destinationPath,
        string publicKeyPem,
        string currentVersion,
        UpdateSecurityPolicy securityPolicy,
        string? expectedSha256Override = null)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            downloadUrl = updateInfo.DownloadUrl,
            manifestUrl = updateInfo.ManifestUrl,
            manifestSignatureUrl = updateInfo.ManifestSignatureUrl,
            publicKeyPem,
            expectedVersion = updateInfo.Version,
            expectedInstaller = updateInfo.InstallerName,
            currentVersion,
            destinationPath,
            securityPolicy = new
            {
                allowedPublisherNames = securityPolicy.AllowedPublisherNames,
                allowedCertificateThumbprints = securityPolicy.AllowedCertificateThumbprints
            },
            expectedSha256 = expectedSha256Override
        });

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pReq = reqBytes)
            {
                NativeResult.RequireSuccess(
                    vn_updater_download_and_verify_async((long)DangerousGetHandle(), pReq, (uint)reqBytes.Length, out ulong jobId),
                    nameof(vn_updater_download_and_verify_async));
                return jobId;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal static unsafe string NormalizeThumbprint(string? value)
    {
        if (string.IsNullOrEmpty(value))
        {
            return string.Empty;
        }

        byte[] utf8 = Encoding.UTF8.GetBytes(value);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pIn = utf8)
            {
                int rc = vn_updater_normalize_thumbprint_utf8(pIn, (uint)utf8.Length, out owned);
                return rc == (int)NativeStatus.Ok && owned.Len > 0
                    ? Encoding.UTF8.GetString(owned.AsSpan())
                    : string.Empty;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe List<UpdateInfo> ParseAtomReleases(ReadOnlySpan<byte> xmlUtf8)
    {
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pXml = xmlUtf8)
            {
                int rc = vn_updater_parse_atom_releases_utf8(
                    xmlUtf8.IsEmpty ? null : pXml,
                    (uint)xmlUtf8.Length,
                    out owned);
                if (rc != (int)NativeStatus.Ok)
                {
                    throw new InvalidDataException("Invalid release feed.");
                }

                List<ReleaseInfoDto> dtos = JsonSerializer.Deserialize<List<ReleaseInfoDto>>(owned.AsSpan(), JsonOptions) ?? [];
                return MapReleaseDtos(dtos);
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe List<UpdateInfo> ParseGitHubReleases(ReadOnlySpan<byte> jsonUtf8)
    {
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pJson = jsonUtf8)
            {
                int rc = vn_updater_parse_github_releases_utf8(
                    jsonUtf8.IsEmpty ? null : pJson,
                    (uint)jsonUtf8.Length,
                    out owned);
                if (rc != (int)NativeStatus.Ok)
                {
                    throw new InvalidDataException("Invalid release list JSON.");
                }

                List<ReleaseInfoDto> dtos = JsonSerializer.Deserialize<List<ReleaseInfoDto>>(owned.AsSpan(), JsonOptions) ?? [];
                return MapReleaseDtos(dtos);
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe string HtmlToMarkdown(string? html)
    {
        if (string.IsNullOrEmpty(html))
        {
            return string.Empty;
        }

        byte[] utf8 = Encoding.UTF8.GetBytes(html);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pHtml = utf8)
            {
                int rc = vn_updater_html_to_markdown_utf8(pHtml, (uint)utf8.Length, out owned);
                return rc == (int)NativeStatus.Ok && owned.Len > 0
                    ? Encoding.UTF8.GetString(owned.AsSpan())
                    : string.Empty;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe bool TryParseVersion(string? value, out Version version, out string[] prerelease)
    {
        version = new Version(0, 0, 0, 0);
        prerelease = [];
        if (string.IsNullOrWhiteSpace(value))
        {
            return false;
        }

        byte[] utf8 = Encoding.UTF8.GetBytes(value);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pVer = utf8)
            {
                if (vn_updater_try_parse_version_utf8(pVer, (uint)utf8.Length, out owned) != (int)NativeStatus.Ok)
                {
                    return false;
                }

                ParsedVersionDto? dto = JsonSerializer.Deserialize<ParsedVersionDto>(owned.AsSpan(), JsonOptions);
                if (dto is null || !dto.Valid)
                {
                    return false;
                }

                version = new Version(dto.Major, dto.Minor, dto.Build, dto.Revision);
                prerelease = dto.Prerelease ?? [];
                return true;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe int CompareVersions(string? left, string? right)
    {
        if (string.IsNullOrEmpty(left) || string.IsNullOrEmpty(right))
        {
            return 0;
        }

        byte[] leftUtf8 = Encoding.UTF8.GetBytes(left);
        byte[] rightUtf8 = Encoding.UTF8.GetBytes(right);
        fixed (byte* pLeft = leftUtf8)
        fixed (byte* pRight = rightUtf8)
        {
            var req = new VnVersionCompareRequest
            {
                LeftUtf8 = (nint)pLeft,
                RightUtf8 = (nint)pRight,
                LeftLen = (uint)leftUtf8.Length,
                RightLen = (uint)rightUtf8.Length
            };
            return vn_updater_compare_versions_utf8(&req, out int cmp) == (int)NativeStatus.Ok ? cmp : 0;
        }
    }

    internal static List<UpdateInfo> MapReleaseDtos(IEnumerable<ReleaseInfoDto>? dtos)
    {
        if (dtos is null)
        {
            return [];
        }

        var list = new List<UpdateInfo>();
        foreach (ReleaseInfoDto dto in dtos)
        {
            list.Add(MapReleaseDto(dto));
        }

        return list;
    }

    internal static UpdateInfo MapReleaseDto(ReleaseInfoDto dto)
    {
        DateTime publishedAt = !string.IsNullOrEmpty(dto.PublishedAt) &&
            DateTime.TryParse(dto.PublishedAt, CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind, out DateTime parsed)
            ? parsed
            : DateTime.MinValue;
        return new UpdateInfo
        {
            Version = dto.Version ?? string.Empty,
            ReleaseTag = dto.ReleaseTag,
            DownloadUrl = dto.DownloadUrl ?? string.Empty,
            ManifestUrl = dto.ManifestUrl ?? string.Empty,
            ManifestSignatureUrl = dto.ManifestSignatureUrl ?? string.Empty,
            InstallerName = dto.InstallerName ?? string.Empty,
            ReleaseNotes = dto.ReleaseNotes ?? string.Empty,
            PublishedAt = publishedAt,
            IsNewerVersion = dto.IsNewerVersion,
            IsPrerelease = dto.IsPrerelease
        };
    }

    internal bool ReleaseInstaller(ulong jobId)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return vn_updater_release_installer((long)DangerousGetHandle(), jobId) == (int)NativeStatus.Ok;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal bool CancelJob(ulong jobId)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return vn_updater_cancel((long)DangerousGetHandle(), jobId) == (int)NativeStatus.Ok;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal static unsafe SignedUpdateManifest VerifyManifest(
        ReadOnlySpan<byte> payload,
        ReadOnlySpan<byte> signature,
        string publicKeyPem,
        string expectedVersion,
        string expectedInstaller,
        string currentVersion)
    {
        byte[] pemUtf8 = string.IsNullOrEmpty(publicKeyPem) ? [] : Encoding.UTF8.GetBytes(publicKeyPem);
        byte[] ctxUtf8 = JsonSerializer.SerializeToUtf8Bytes(new
        {
            expectedVersion,
            expectedInstaller,
            currentVersion
        });

        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pPayload = payload)
            fixed (byte* pSig = signature)
            fixed (byte* pPem = pemUtf8)
            fixed (byte* pCtx = ctxUtf8)
            {
                var req = new VnManifestVerifyRequest
                {
                    Payload = payload.IsEmpty ? 0 : (nint)pPayload,
                    Sig = signature.IsEmpty ? 0 : (nint)pSig,
                    PubkeyPem = pemUtf8.Length == 0 ? 0 : (nint)pPem,
                    CtxJson = (nint)pCtx,
                    PayloadLen = (uint)payload.Length,
                    SigLen = (uint)signature.Length,
                    PemLen = (uint)pemUtf8.Length,
                    CtxLen = (uint)ctxUtf8.Length
                };

                int rc = vn_updater_verify_manifest(&req, out owned);
                if (rc != (int)NativeStatus.Ok)
                {
                    throw new InvalidDataException($"Update manifest verification failed (status {rc}).");
                }

                return JsonSerializer.Deserialize<SignedUpdateManifest>(owned.AsSpan(), JsonOptions)
                    ?? throw new InvalidDataException("Update manifest is empty.");
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe bool VerifyAuthenticode(
        string installerPath,
        IReadOnlySet<string> allowedPublisherNames,
        IReadOnlySet<string> allowedCertificateThumbprints,
        out string reason)
    {
        byte[] pathUtf8 = string.IsNullOrEmpty(installerPath) ? [] : Encoding.UTF8.GetBytes(installerPath);
        byte[] policyUtf8 = JsonSerializer.SerializeToUtf8Bytes(new
        {
            allowedPublisherNames,
            allowedCertificateThumbprints
        });

        VnOwnedBytes reasonBytes = default;
        try
        {
            fixed (byte* pPath = pathUtf8)
            fixed (byte* pPolicy = policyUtf8)
            {
                var req = new VnAuthenticodeVerifyRequest
                {
                    PathUtf8 = pathUtf8.Length == 0 ? 0 : (nint)pPath,
                    PolicyJson = (nint)pPolicy,
                    PathLen = (uint)pathUtf8.Length,
                    PolicyLen = (uint)policyUtf8.Length
                };

                int rc = vn_updater_verify_authenticode(&req, out byte trusted, out reasonBytes);
                NativeResult.RequireSuccess(rc, nameof(vn_updater_verify_authenticode));
                reason = reasonBytes.Len > 0 ? Encoding.UTF8.GetString(reasonBytes.AsSpan()) : string.Empty;
                return trusted != 0;
            }
        }
        finally
        {
            reasonBytes.Free();
        }
    }

    internal unsafe void SetHttpHook(HttpClient httpClient, CancellationToken cancellationToken)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        ArgumentNullException.ThrowIfNull(httpClient);

        GCHandle nextHandle = GCHandle.Alloc(new HttpHookContext(httpClient, cancellationToken));
        GCHandle oldHandle = _httpHookHandle;
        bool installed = false;
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            var hook = new VnUpdaterHttpHook
            {
                FetchFn = (nint)(delegate* unmanaged[Stdcall]<nint, byte*, uint, VnOwnedBytes*, int>)&OnHttpHookFetch,
                FreeFn = (nint)(delegate* unmanaged[Stdcall]<nint, byte*, uint, int>)&OnHttpHookFree,
                Ctx = GCHandle.ToIntPtr(nextHandle)
            };
            NativeResult.RequireSuccess(
                vn_updater_set_http_hook((long)DangerousGetHandle(), &hook),
                nameof(vn_updater_set_http_hook));
            _httpHookHandle = nextHandle;
            installed = true;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }

            if (installed && oldHandle.IsAllocated)
            {
                oldHandle.Free();
            }
            else if (!installed && nextHandle.IsAllocated)
            {
                nextHandle.Free();
            }
        }
    }

    internal nint GetWakeHandle()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_updater_get_wake_handle((long)DangerousGetHandle(), out nint wakeHandle),
                nameof(vn_updater_get_wake_handle));
            return wakeHandle;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal static unsafe bool IsApprovedUpdate(UpdateInfo update)
    {
        byte[] jsonUtf8 = JsonSerializer.SerializeToUtf8Bytes(new
        {
            installerName = update.InstallerName ?? string.Empty,
            downloadUrl = update.DownloadUrl ?? string.Empty,
            manifestUrl = update.ManifestUrl ?? string.Empty,
            manifestSignatureUrl = update.ManifestSignatureUrl ?? string.Empty
        });
        fixed (byte* pJson = jsonUtf8)
        {
            return vn_updater_is_approved_update_utf8(pJson, (uint)jsonUtf8.Length, out byte approved) == (int)NativeStatus.Ok &&
                approved != 0;
        }
    }

    internal static unsafe (UpdateService.ReleaseAsset? Installer, UpdateService.ReleaseAsset? Checksum) SelectReleaseAssets(
        JsonElement release)
    {
        byte[] jsonUtf8 = Encoding.UTF8.GetBytes(release.GetRawText());
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pJson = jsonUtf8)
            {
                int rc = vn_updater_select_release_assets_utf8(
                    jsonUtf8.Length == 0 ? null : pJson,
                    (uint)jsonUtf8.Length,
                    out owned);
                if (rc != (int)NativeStatus.Ok || owned.Len == 0)
                {
                    return default;
                }

                SelectedAssetsDto? dto = JsonSerializer.Deserialize<SelectedAssetsDto>(owned.AsSpan(), JsonOptions);
                UpdateService.ReleaseAsset? installer = dto?.Installer is null
                    ? null
                    : new UpdateService.ReleaseAsset(dto.Installer.Name, dto.Installer.Url);
                UpdateService.ReleaseAsset? checksum = dto?.Checksum is null
                    ? null
                    : new UpdateService.ReleaseAsset(dto.Checksum.Name, dto.Checksum.Url);
                return (installer, checksum);
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe bool HashesMatch(string? expected, string? actual)
    {
        byte[] leftUtf8 = string.IsNullOrEmpty(expected) ? [] : Encoding.UTF8.GetBytes(expected);
        byte[] rightUtf8 = string.IsNullOrEmpty(actual) ? [] : Encoding.UTF8.GetBytes(actual);
        fixed (byte* pLeft = leftUtf8)
        fixed (byte* pRight = rightUtf8)
        {
            var req = new VnHashCompareRequest
            {
                LeftUtf8 = leftUtf8.Length == 0 ? 0 : (nint)pLeft,
                RightUtf8 = rightUtf8.Length == 0 ? 0 : (nint)pRight,
                LeftLen = (uint)leftUtf8.Length,
                RightLen = (uint)rightUtf8.Length
            };
            return vn_updater_hashes_match_utf8(&req, out byte matched) == (int)NativeStatus.Ok && matched != 0;
        }
    }

    internal unsafe ulong StartDownloadRawAsync(string downloadUrl, string destinationPath)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            downloadUrl,
            destinationPath
        });
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pReq = reqBytes)
            {
                NativeResult.RequireSuccess(
                    vn_updater_download_raw_async((long)DangerousGetHandle(), pReq, (uint)reqBytes.Length, out ulong jobId),
                    nameof(vn_updater_download_raw_async));
                return jobId;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe HttpsProbeResponseDto SendHttpsProbe(
        string url,
        bool requireReleaseOrigin,
        List<string[]> headers)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            url,
            requireReleaseOrigin,
            headers
        });
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pReq = reqBytes)
            {
                int rc = vn_updater_send_https_probe_utf8(
                    (long)DangerousGetHandle(),
                    pReq,
                    (uint)reqBytes.Length,
                    out owned);
                if (rc == (int)NativeStatus.Unauthorized)
                {
                    throw new InvalidOperationException("Update URL or redirect target is not trusted.");
                }

                if (rc != (int)NativeStatus.Ok)
                {
                    throw new HttpRequestException($"HTTPS probe failed (status {rc}).");
                }

                return JsonSerializer.Deserialize<HttpsProbeResponseDto>(owned.AsSpan(), JsonOptions)
                    ?? throw new InvalidDataException("HTTPS probe returned null payload.");
            }
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe void SetSignatureHook(Func<string, bool> validator)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        ArgumentNullException.ThrowIfNull(validator);

        GCHandle nextHandle = GCHandle.Alloc(validator);
        GCHandle oldHandle = _signatureHookHandle;
        bool installed = false;
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            var hook = new VnUpdaterSignatureHook
            {
                VerifyFn = (nint)(delegate* unmanaged[Stdcall]<nint, byte*, uint, int>)&OnSignatureHookVerify,
                Ctx = GCHandle.ToIntPtr(nextHandle)
            };
            NativeResult.RequireSuccess(
                vn_updater_set_signature_hook((long)DangerousGetHandle(), &hook),
                nameof(vn_updater_set_signature_hook));
            _signatureHookHandle = nextHandle;
            installed = true;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }

            if (installed && oldHandle.IsAllocated)
            {
                oldHandle.Free();
            }
            else if (!installed && nextHandle.IsAllocated)
            {
                nextHandle.Free();
            }
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static unsafe int OnSignatureHookVerify(nint ctxPtr, byte* pathUtf8, uint pathLen)
    {
        if (ctxPtr == 0)
        {
            return 0;
        }

        try
        {
            var validator = (Func<string, bool>)GCHandle.FromIntPtr(ctxPtr).Target!;
            string path = pathUtf8 is null || pathLen == 0
                ? string.Empty
                : Encoding.UTF8.GetString(new ReadOnlySpan<byte>(pathUtf8, checked((int)pathLen)));
            return validator(path) ? 1 : 0;
        }
        catch
        {
            return 0;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static unsafe int OnHttpHookFetch(
        nint ctxPtr,
        byte* reqJsonPtr,
        uint reqLen,
        VnOwnedBytes* outRespJson)
    {
        if (outRespJson is null || ctxPtr == 0)
        {
            return (int)NativeStatus.InvalidArgument;
        }

        *outRespJson = default;
        HookHttpResponseDto dto;
        try
        {
            if (reqJsonPtr is null || reqLen == 0 || reqLen > 1_048_576)
            {
                dto = new HookHttpResponseDto(0, Error: "Invalid HTTP hook request payload.");
            }
            else
            {
                var ctx = (HttpHookContext)GCHandle.FromIntPtr(ctxPtr).Target!;
                HookHttpRequestDto? req = JsonSerializer.Deserialize<HookHttpRequestDto>(
                    new ReadOnlySpan<byte>(reqJsonPtr, checked((int)reqLen)),
                    JsonOptions);
                dto = req is null || string.IsNullOrEmpty(req.Url)
                    ? new HookHttpResponseDto(0, Error: "HTTP hook request missing URL.")
                    : ExecuteHttpHookRequest(ctx, req);
            }
        }
        catch (Exception ex)
        {
            dto = new HookHttpResponseDto(0, Error: ex.Message);
        }

        byte[] respUtf8 = JsonSerializer.SerializeToUtf8Bytes(dto);
        nint unmanaged = Marshal.AllocHGlobal(respUtf8.Length);
        Marshal.Copy(respUtf8, 0, unmanaged, respUtf8.Length);
        *outRespJson = new VnOwnedBytes
        {
            Ptr = unmanaged,
            Len = checked((uint)respUtf8.Length),
            Reserved = 0
        };
        return (int)NativeStatus.Ok;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static unsafe int OnHttpHookFree(nint ctxPtr, byte* ptr, uint len)
    {
        if (ptr is not null)
        {
            Marshal.FreeHGlobal((nint)ptr);
        }

        return (int)NativeStatus.Ok;
    }

    private static HookHttpResponseDto ExecuteHttpHookRequest(HttpHookContext ctx, HookHttpRequestDto req)
    {
        using var message = new HttpRequestMessage(HttpMethod.Get, req.Url);
        if (req.Headers is not null)
        {
            foreach (string[] pair in req.Headers)
            {
                if (pair.Length >= 2 && !string.IsNullOrEmpty(pair[0]))
                {
                    message.Headers.TryAddWithoutValidation(pair[0], pair[1]);
                }
            }
        }

        if (!string.IsNullOrEmpty(req.IfNoneMatch) && !message.Headers.Contains("If-None-Match"))
        {
            message.Headers.TryAddWithoutValidation("If-None-Match", req.IfNoneMatch);
        }

        if (!message.Headers.Contains("User-Agent") && !ctx.Client.DefaultRequestHeaders.UserAgent.Any())
        {
            message.Headers.TryAddWithoutValidation("User-Agent", "V-Notch-Updater");
        }

        using HttpResponseMessage response = ctx.Client
            .SendAsync(message, HttpCompletionOption.ResponseHeadersRead, ctx.CancellationToken)
            .GetAwaiter()
            .GetResult();

        return SerializeHttpHookResponse(response, ctx.CancellationToken);
    }

    private static HookHttpResponseDto SerializeHttpHookResponse(
        HttpResponseMessage response,
        CancellationToken cancellationToken)
    {
        ulong? contentLength = response.Content.Headers.ContentLength is >= 0 and long cl
            ? (ulong)cl
            : null;
        string? bodyBase64 = null;
        if (!IsRedirectStatus(response.StatusCode) && (!contentLength.HasValue || contentLength.Value <= MaxHookBodyBytes))
        {
            bodyBase64 = ReadStreamAsBase64(response.Content, cancellationToken);
        }

        return new HookHttpResponseDto(
            StatusCode: (int)response.StatusCode,
            Etag: response.Headers.ETag?.Tag,
            Location: response.Headers.Location?.OriginalString,
            Link: ReadJoinedHeader(response, "Link"),
            RetryAfterSeconds: response.Headers.RetryAfter?.Delta is { } delta ? (long)delta.TotalSeconds : null,
            RateLimitResetEpoch: TryReadEpochHeader(response, "X-RateLimit-Reset"),
            RetryAfterHeader: ReadJoinedHeader(response, "Retry-After"),
            ContentLength: contentLength,
            BodyBase64: bodyBase64);
    }

    private static string? ReadStreamAsBase64(HttpContent content, CancellationToken cancellationToken)
    {
        using Stream stream = content.ReadAsStreamAsync(cancellationToken).GetAwaiter().GetResult();
        using var memory = new MemoryStream();
        byte[] buffer = new byte[8192];
        int total = 0;
        while (true)
        {
            int read = stream.ReadAsync(buffer, cancellationToken).AsTask().GetAwaiter().GetResult();
            if (read == 0)
            {
                break;
            }

            total += read;
            if (total > MaxHookBodyBytes)
            {
                break;
            }

            memory.Write(buffer, 0, read);
        }

        return memory.Length == 0 ? null : Convert.ToBase64String(memory.GetBuffer(), 0, (int)memory.Length);
    }

    private static string? ReadJoinedHeader(HttpResponseMessage response, string header) =>
        response.Headers.TryGetValues(header, out IEnumerable<string>? values)
            ? string.Join(", ", values)
            : null;

    private static long? TryReadEpochHeader(HttpResponseMessage response, string header)
    {
        if (!response.Headers.TryGetValues(header, out IEnumerable<string>? values))
        {
            return null;
        }

        foreach (string val in values)
        {
            if (long.TryParse(val, CultureInfo.InvariantCulture, out long parsed))
            {
                return parsed;
            }
        }

        return null;
    }

    private static bool IsRedirectStatus(HttpStatusCode status) => status is
        HttpStatusCode.Moved or
        HttpStatusCode.Redirect or
        HttpStatusCode.RedirectMethod or
        HttpStatusCode.TemporaryRedirect or
        HttpStatusCode.PermanentRedirect;

    protected override bool ReleaseHandle()
    {
        int rc = vn_updater_destroy((long)handle);
        if (_httpHookHandle.IsAllocated)
        {
            _httpHookHandle.Free();
        }

        if (_signatureHookHandle.IsAllocated)
        {
            _signatureHookHandle.Free();
        }

        return rc == (int)NativeStatus.Ok;
    }
}
