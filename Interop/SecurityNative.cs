using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// Stateless ABI 2.2 UTF-8 security, path, version, integrity, and crash-report P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static partial class SecurityNative
{
    private const int ScrubStackByteThreshold = 1024;
    private const int ScrubExtraSlack = 64;
    private const int Sha256HexLength = 64;
    private const int VersionBufferLength = 128;

    private const uint UrlModeTrustedDownloadUri = 0;
    private const uint UrlModeOfficialReleaseUrl = 1;
    private const uint UrlModeReleaseAssetHost = 2;
    private const uint UrlModeTrustedReleaseRedirect = 3;

    internal const uint SafeDeleteFlagValid = 1u;
    internal const uint SafeDeleteFlagBlockedReparse = 2u;
    internal const uint SafeDeleteFlagExists = 4u;
    internal const uint SafeDeleteFlagIsDir = 8u;

    private sealed record ZoneDetailsDto(
        [property: JsonPropertyName("hostUrl")] string? HostUrl,
        [property: JsonPropertyName("referrerUrl")] string? ReferrerUrl);

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnBufferTransformRequest
    {
        internal nint InPtr;
        internal nint OutBuf;
        internal uint InLen;
        internal uint OutCap;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCrashReportWriteRequest
    {
        internal nint CrashPathUtf8;
        internal nint RawReportUtf8;
        internal uint PathLen;
        internal uint ReportLen;
        internal uint Flags;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSafeDeleteRequest
    {
        internal nint PathUtf8;
        internal nint AllowedRootsJson;
        internal uint PathLen;
        internal uint RootsLen;
        internal uint Mode;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSafeDeleteValidateRequest
    {
        internal nint PathUtf8;
        internal nint AllowedRootsJson;
        internal uint PathLen;
        internal uint RootsLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPathsOverlapRequest
    {
        internal nint LeftUtf8;
        internal nint RightUtf8;
        internal uint LeftLen;
        internal uint RightLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnUrlEvalRequest
    {
        internal nint UrlUtf8;
        internal uint UrlLen;
        internal uint Mode;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnAppVersionResolveRequest
    {
        internal nint InfoUtf8;
        internal nint OutBuf;
        internal uint InfoLen;
        internal uint OutCap;
        internal int Major;
        internal int Minor;
        internal int Build;
        internal int Rev;
        internal byte HasVer;
        internal byte Reserved0;
        internal byte Reserved1;
        internal byte Reserved2;
        internal byte Reserved3;
        internal byte Reserved4;
        internal byte Reserved5;
        internal byte Reserved6;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_scrub_utf8(
        VnBufferTransformRequest* req,
        out uint outLen,
        out byte outChanged);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_protect_utf8(
        VnBufferTransformRequest* req,
        out uint outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_unprotect_utf8(
        VnBufferTransformRequest* req,
        out uint outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_protect_bytes(
        VnBufferTransformRequest* req,
        out VnOwnedBytes outBytes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_unprotect_bytes(
        VnBufferTransformRequest* req,
        out VnOwnedBytes outBytes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_crash_reporter_write_utf8(
        VnCrashReportWriteRequest* req,
        out VnOwnedBytes outScrubbedReport);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_crash_reporter_format_duration_utf8(
        double seconds,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_check_origin_utf8(
        byte* filePathUtf8,
        uint pathLen,
        out byte outIsTrusted,
        out VnOwnedBytes outUntrustedUrl);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_parse_zone_utf8(
        byte* contentUtf8,
        uint contentLen,
        out VnOwnedBytes outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_eval_url_utf8(
        VnUrlEvalRequest* req,
        out byte outAllowed);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_sha256_file_utf8(
        VnBufferTransformRequest* req,
        out uint outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_local_path_is_unc_utf8(
        byte* pathUtf8,
        uint pathLen,
        out byte outIsUnc);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_path_utf8(
        VnSafeDeleteRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_validate_utf8(
        VnSafeDeleteValidateRequest* req,
        out uint outFlags);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_paths_overlap_utf8(
        VnPathsOverlapRequest* req,
        out byte outOverlaps);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sec_safe_delete_is_blocked_reparse_tag(
        uint tag,
        out byte outBlocked);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_is_drive_root_utf8(
        byte* pathUtf8,
        uint pathLen,
        out byte outIsRoot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_launcher_validate_url_utf8(
        byte* urlUtf8,
        uint urlLen,
        out byte outAllowed,
        out int outClass);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_app_paths_migrate_legacy_utf8(
        byte* localAppDataUtf8,
        uint len);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_app_version_resolve_utf8(
        VnAppVersionResolveRequest* req,
        out uint outLen);

    internal static unsafe string ScrubSensitiveText(string? input)
    {
        if (string.IsNullOrEmpty(input))
        {
            return string.Empty;
        }

        int maxInBytes = Encoding.UTF8.GetMaxByteCount(input.Length);
        byte[]? rentedIn = maxInBytes > ScrubStackByteThreshold ? ArrayPool<byte>.Shared.Rent(maxInBytes) : null;
        byte[]? rentedOut = null;
        try
        {
            Span<byte> inBuf = rentedIn is not null ? rentedIn : stackalloc byte[ScrubStackByteThreshold];
            int inLen = Encoding.UTF8.GetBytes(input.AsSpan(), inBuf);
            int initialOutCap = Math.Max(ScrubStackByteThreshold, inLen + ScrubExtraSlack);
            rentedOut = initialOutCap > ScrubStackByteThreshold ? ArrayPool<byte>.Shared.Rent(initialOutCap) : null;
            Span<byte> outBuf = rentedOut is not null ? rentedOut : stackalloc byte[ScrubStackByteThreshold];

            return ScrubUtf8Core(input, inBuf[..inLen], ref rentedOut, outBuf);
        }
        finally
        {
            if (rentedIn is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedIn);
            }

            if (rentedOut is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedOut);
            }
        }
    }

    private static unsafe string ScrubUtf8Core(
        string original,
        Span<byte> utf8In,
        ref byte[]? rentedOut,
        Span<byte> outBuf)
    {
        fixed (byte* pIn = utf8In)
        fixed (byte* pOut = outBuf)
        {
            var req = new VnBufferTransformRequest
            {
                InPtr = (nint)pIn,
                OutBuf = (nint)pOut,
                InLen = (uint)utf8In.Length,
                OutCap = (uint)outBuf.Length
            };
            int rc = vn_sec_scrub_utf8(&req, out uint outLen, out byte changed);
            if (changed == 0 && rc == (int)NativeStatus.Ok)
            {
                return original;
            }

            if (rc == (int)NativeStatus.BufferTooSmall && outLen > (uint)outBuf.Length)
            {
                byte[] grown = ArrayPool<byte>.Shared.Rent(checked((int)outLen));
                if (rentedOut is not null)
                {
                    ArrayPool<byte>.Shared.Return(rentedOut);
                }

                rentedOut = grown;
                fixed (byte* pGrown = grown)
                {
                    req.OutBuf = (nint)pGrown;
                    req.OutCap = (uint)grown.Length;
                    rc = vn_sec_scrub_utf8(&req, out outLen, out changed);
                }

                if (rc != (int)NativeStatus.Ok)
                {
                    return "[REDACTION_FAILED]";
                }

                if (changed == 0)
                {
                    return original;
                }

                return outLen > 0 ? Encoding.UTF8.GetString(grown.AsSpan(0, (int)outLen)) : string.Empty;
            }

            if (rc != (int)NativeStatus.Ok)
            {
                return "[REDACTION_FAILED]";
            }

            return outLen > 0 ? Encoding.UTF8.GetString(outBuf[..(int)outLen]) : string.Empty;
        }
    }

    internal static unsafe int TryDpapiProtectUtf8(
        ReadOnlySpan<byte> plainUtf8,
        Span<byte> outBuf,
        out uint requiredLen)
    {
        fixed (byte* pIn = plainUtf8)
        fixed (byte* pOut = outBuf)
        {
            byte dummy = 0;
            var req = new VnBufferTransformRequest
            {
                InPtr = plainUtf8.IsEmpty ? (nint)(&dummy) : (nint)pIn,
                OutBuf = outBuf.IsEmpty ? (nint)(&dummy) : (nint)pOut,
                InLen = (uint)plainUtf8.Length,
                OutCap = (uint)outBuf.Length
            };
            return vn_sec_dpapi_protect_utf8(&req, out requiredLen);
        }
    }

    internal static unsafe int TryDpapiUnprotectUtf8(
        ReadOnlySpan<byte> storedUtf8,
        Span<byte> outBuf,
        out uint requiredLen)
    {
        fixed (byte* pIn = storedUtf8)
        fixed (byte* pOut = outBuf)
        {
            byte dummy = 0;
            var req = new VnBufferTransformRequest
            {
                InPtr = storedUtf8.IsEmpty ? (nint)(&dummy) : (nint)pIn,
                OutBuf = outBuf.IsEmpty ? (nint)(&dummy) : (nint)pOut,
                InLen = (uint)storedUtf8.Length,
                OutCap = (uint)outBuf.Length
            };
            return vn_sec_dpapi_unprotect_utf8(&req, out requiredLen);
        }
    }

    internal static unsafe byte[] ProtectRawBytes(ReadOnlySpan<byte> plainBytes)
    {
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pPlain = plainBytes)
            {
                byte dummy = 0;
                var req = new VnBufferTransformRequest
                {
                    InPtr = plainBytes.IsEmpty ? (nint)(&dummy) : (nint)pPlain,
                    OutBuf = 0,
                    InLen = (uint)plainBytes.Length,
                    OutCap = 0
                };
                if (vn_sec_dpapi_protect_bytes(&req, out owned) != (int)NativeStatus.Ok)
                {
                    throw new CryptographicException("DPAPI encryption failed.");
                }

                return owned.Len > 0 ? owned.AsSpan().ToArray() : [];
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe byte[] UnprotectRawBytes(ReadOnlySpan<byte> cipherBytes)
    {
        if (cipherBytes.IsEmpty)
        {
            throw new CryptographicException("DPAPI decryption failed.");
        }

        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pCipher = cipherBytes)
            {
                var req = new VnBufferTransformRequest
                {
                    InPtr = (nint)pCipher,
                    OutBuf = 0,
                    InLen = (uint)cipherBytes.Length,
                    OutCap = 0
                };
                if (vn_sec_dpapi_unprotect_bytes(&req, out owned) != (int)NativeStatus.Ok)
                {
                    throw new CryptographicException("DPAPI decryption failed.");
                }

                return owned.Len > 0 ? owned.AsSpan().ToArray() : [];
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static string FormatDuration(double seconds)
    {
        VnOwnedBytes owned = default;
        try
        {
            int rc = vn_crash_reporter_format_duration_utf8(seconds, out owned);
            return rc == (int)NativeStatus.Ok && owned.Len > 0
                ? Encoding.UTF8.GetString(owned.AsSpan())
                : "0.0s";
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe string WriteCrashReport(string? crashPath, string rawReport, bool writeDisk)
    {
        byte[] pathBytes = string.IsNullOrEmpty(crashPath) ? [] : Encoding.UTF8.GetBytes(crashPath);
        byte[] reportBytes = string.IsNullOrEmpty(rawReport) ? [] : Encoding.UTF8.GetBytes(rawReport);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pPath = pathBytes)
            fixed (byte* pReport = reportBytes)
            {
                var req = new VnCrashReportWriteRequest
                {
                    CrashPathUtf8 = pathBytes.Length == 0 ? 0 : (nint)pPath,
                    RawReportUtf8 = reportBytes.Length == 0 ? 0 : (nint)pReport,
                    PathLen = (uint)pathBytes.Length,
                    ReportLen = (uint)reportBytes.Length,
                    Flags = writeDisk ? 1u : 0u,
                    Pad0 = 0
                };
                int rc = vn_crash_reporter_write_utf8(&req, out owned);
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

    internal static unsafe (bool IsTrusted, string? UntrustedUrl) CheckDownloadOrigin(string filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath))
        {
            return (true, null);
        }

        byte[] pathBytes = Encoding.UTF8.GetBytes(filePath);
        VnOwnedBytes untrusted = default;
        try
        {
            fixed (byte* pPath = pathBytes)
            {
                int rc = vn_sec_integrity_check_origin_utf8(pPath, (uint)pathBytes.Length, out byte isTrusted, out untrusted);
                if (rc != (int)NativeStatus.Ok)
                {
                    return (false, null);
                }

                string? url = untrusted.Len > 0 ? Encoding.UTF8.GetString(untrusted.AsSpan()) : null;
                return (isTrusted != 0, url);
            }
        }
        finally
        {
            untrusted.Free();
        }
    }

    internal static unsafe string ComputeFileSha256(string filePath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(filePath);
        byte[] pathBytes = Encoding.UTF8.GetBytes(filePath);
        Span<byte> outHex = stackalloc byte[Sha256HexLength];
        fixed (byte* pPath = pathBytes)
        fixed (byte* pOut = outHex)
        {
            var req = new VnBufferTransformRequest
            {
                InPtr = (nint)pPath,
                OutBuf = (nint)pOut,
                InLen = (uint)pathBytes.Length,
                OutCap = (uint)outHex.Length
            };
            int rc = vn_sec_integrity_sha256_file_utf8(&req, out uint outLen);
            if (rc != (int)NativeStatus.Ok)
            {
                throw new IOException($"SHA-256 computation failed for '{filePath}' (status={rc}).");
            }

            return Encoding.UTF8.GetString(outHex[..(int)outLen]);
        }
    }

    internal static unsafe (string? HostUrl, string? ReferrerUrl) ParseZoneIdentifier(string content)
    {
        if (string.IsNullOrWhiteSpace(content))
        {
            return (null, null);
        }

        byte[] contentBytes = Encoding.UTF8.GetBytes(content);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pContent = contentBytes)
            {
                int rc = vn_sec_integrity_parse_zone_utf8(pContent, (uint)contentBytes.Length, out owned);
                if (rc != (int)NativeStatus.Ok || owned.Len == 0)
                {
                    return (null, null);
                }

                ZoneDetailsDto? dto = JsonSerializer.Deserialize<ZoneDetailsDto>(owned.AsSpan());
                return (dto?.HostUrl, dto?.ReferrerUrl);
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static bool IsTrustedDownloadDomain(string? url) =>
        EvalIntegrityUrl(url ?? string.Empty, UrlModeTrustedDownloadUri);

    internal static bool IsOfficialReleaseUrl(Uri? uri) =>
        uri is { IsAbsoluteUri: true } && EvalIntegrityUrl(uri.AbsoluteUri, UrlModeOfficialReleaseUrl);

    internal static bool IsReleaseAssetHost(string? host) =>
        !string.IsNullOrEmpty(host) && EvalIntegrityUrl(host, UrlModeReleaseAssetHost);

    internal static bool IsTrustedReleaseRedirect(Uri? uri) =>
        uri is { IsAbsoluteUri: true } && EvalIntegrityUrl(uri.AbsoluteUri, UrlModeTrustedReleaseRedirect);

    private static unsafe bool EvalIntegrityUrl(string value, uint mode)
    {
        byte[] utf8 = value.Length == 0 ? [] : Encoding.UTF8.GetBytes(value);
        fixed (byte* pUtf8 = utf8)
        {
            byte dummy = 0;
            var req = new VnUrlEvalRequest
            {
                UrlUtf8 = utf8.Length == 0 ? (nint)(&dummy) : (nint)pUtf8,
                UrlLen = (uint)utf8.Length,
                Mode = mode
            };
            return vn_sec_integrity_eval_url_utf8(&req, out byte allowed) == (int)NativeStatus.Ok
                && allowed != 0;
        }
    }

    internal static unsafe bool TryInspectDeletePath(string? path, string[] allowedUncRoots, out uint flags)
    {
        flags = 0;
        if (string.IsNullOrWhiteSpace(path))
        {
            return false;
        }

        byte[] pathBytes = Encoding.UTF8.GetBytes(path);
        byte[] rootsBytes = allowedUncRoots.Length == 0
            ? []
            : JsonSerializer.SerializeToUtf8Bytes(allowedUncRoots);

        fixed (byte* pPath = pathBytes)
        fixed (byte* pRoots = rootsBytes)
        {
            var req = new VnSafeDeleteValidateRequest
            {
                PathUtf8 = (nint)pPath,
                AllowedRootsJson = rootsBytes.Length == 0 ? 0 : (nint)pRoots,
                PathLen = (uint)pathBytes.Length,
                RootsLen = (uint)rootsBytes.Length
            };
            return vn_sec_safe_delete_validate_utf8(&req, out flags) == (int)NativeStatus.Ok;
        }
    }

    internal static unsafe bool PathsOverlap(string? first, string? second)
    {
        if (string.IsNullOrWhiteSpace(first) || string.IsNullOrWhiteSpace(second))
        {
            return false;
        }

        byte[] leftBytes = Encoding.UTF8.GetBytes(first);
        byte[] rightBytes = Encoding.UTF8.GetBytes(second);
        fixed (byte* pLeft = leftBytes)
        fixed (byte* pRight = rightBytes)
        {
            var req = new VnPathsOverlapRequest
            {
                LeftUtf8 = (nint)pLeft,
                RightUtf8 = (nint)pRight,
                LeftLen = (uint)leftBytes.Length,
                RightLen = (uint)rightBytes.Length
            };
            return vn_sec_safe_delete_paths_overlap_utf8(&req, out byte overlaps) == (int)NativeStatus.Ok
                && overlaps != 0;
        }
    }

    internal static bool IsBlockedReparseTag(uint reparseTag) =>
        vn_sec_safe_delete_is_blocked_reparse_tag(reparseTag, out byte blocked) == (int)NativeStatus.Ok
        && blocked != 0;

    internal static unsafe bool IsDriveRoot(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return false;
        }

        byte[] pathBytes = Encoding.UTF8.GetBytes(path);
        fixed (byte* pPath = pathBytes)
        {
            return vn_sec_safe_delete_is_drive_root_utf8(pPath, (uint)pathBytes.Length, out byte isRoot) == (int)NativeStatus.Ok
                && isRoot != 0;
        }
    }

    internal static unsafe bool LocalPathIsUnc(string? path)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            return false;
        }

        byte[] pathBytes = Encoding.UTF8.GetBytes(path);
        fixed (byte* pPath = pathBytes)
        {
            return vn_sec_local_path_is_unc_utf8(pPath, (uint)pathBytes.Length, out byte isUnc) == (int)NativeStatus.Ok
                && isUnc != 0;
        }
    }

    internal static unsafe int TrySafeDeletePath(string path, string[] allowedUncRoots, uint mode)
    {
        byte[] pathBytes = Encoding.UTF8.GetBytes(path);
        byte[] rootsBytes = allowedUncRoots.Length == 0
            ? []
            : JsonSerializer.SerializeToUtf8Bytes(allowedUncRoots);

        fixed (byte* pPath = pathBytes)
        fixed (byte* pRoots = rootsBytes)
        {
            byte dummy = 0;
            var req = new VnSafeDeleteRequest
            {
                PathUtf8 = pathBytes.Length == 0 ? (nint)(&dummy) : (nint)pPath,
                AllowedRootsJson = rootsBytes.Length == 0 ? 0 : (nint)pRoots,
                PathLen = (uint)pathBytes.Length,
                RootsLen = (uint)rootsBytes.Length,
                Mode = mode,
                Pad0 = 0
            };
            return vn_sec_safe_delete_path_utf8(&req);
        }
    }

    internal static unsafe bool ValidateLauncherUrl(string? url, out int urlClass)
    {
        urlClass = 0;
        if (string.IsNullOrWhiteSpace(url))
        {
            return false;
        }

        byte[] urlBytes = Encoding.UTF8.GetBytes(url);
        fixed (byte* pUrl = urlBytes)
        {
            int rc = vn_sec_safe_launcher_validate_url_utf8(
                pUrl,
                (uint)urlBytes.Length,
                out byte allowed,
                out urlClass);
            return rc == (int)NativeStatus.Ok && allowed != 0;
        }
    }

    internal static unsafe int MigrateLegacyLocalData(string? localAppData)
    {
        byte[] pathBytes = string.IsNullOrEmpty(localAppData) ? [] : Encoding.UTF8.GetBytes(localAppData);
        fixed (byte* pPath = pathBytes)
        {
            return vn_sec_app_paths_migrate_legacy_utf8(
                pathBytes.Length == 0 ? null : pPath,
                (uint)pathBytes.Length);
        }
    }

    internal static unsafe string ResolveAppVersion(Version? assemblyVersion, string? informationalVersion)
    {
        byte[] infoBytes = string.IsNullOrEmpty(informationalVersion)
            ? []
            : Encoding.UTF8.GetBytes(informationalVersion);
        Span<byte> outBuf = stackalloc byte[VersionBufferLength];
        fixed (byte* pInfo = infoBytes)
        fixed (byte* pOut = outBuf)
        {
            var req = new VnAppVersionResolveRequest
            {
                InfoUtf8 = infoBytes.Length == 0 ? 0 : (nint)pInfo,
                OutBuf = (nint)pOut,
                InfoLen = (uint)infoBytes.Length,
                OutCap = (uint)outBuf.Length,
                Major = assemblyVersion?.Major ?? 0,
                Minor = assemblyVersion?.Minor ?? 0,
                Build = assemblyVersion?.Build ?? 0,
                Rev = assemblyVersion?.Revision ?? 0,
                HasVer = assemblyVersion is not null ? (byte)1 : (byte)0
            };
            int rc = vn_sec_app_version_resolve_utf8(&req, out uint outLen);
            if (rc == (int)NativeStatus.BufferTooSmall && outLen > (uint)outBuf.Length)
            {
                byte[] grown = new byte[checked((int)outLen)];
                fixed (byte* pGrown = grown)
                {
                    req.OutBuf = (nint)pGrown;
                    req.OutCap = (uint)grown.Length;
                    rc = vn_sec_app_version_resolve_utf8(&req, out outLen);
                }

                NativeResult.RequireSuccess(rc, nameof(vn_sec_app_version_resolve_utf8));
                return Encoding.UTF8.GetString(grown.AsSpan(0, (int)outLen));
            }

            NativeResult.RequireSuccess(rc, nameof(vn_sec_app_version_resolve_utf8));
            return Encoding.UTF8.GetString(outBuf[..(int)outLen]);
        }
    }
}
