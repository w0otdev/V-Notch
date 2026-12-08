using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// ABI 2.2 POD structs, UTF-8 marshalling helpers, and stateless M14 P/Invoke wrappers backed by <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class M14Native
{
    private const int Utf8StackThreshold = 512;

    internal const uint CliModeMainApp = 0;
    internal const uint CliModeSetup = 1;
    internal const uint CliModeAutoUpdate = 2;
    internal const uint CliModeUninstall = 3;
    internal const uint CliModePreviewQuota = 4;
    internal const uint CliModeRestart = 5;

    internal const uint ValidateModeDirectory = 0;
    internal const uint ValidateModeInstallDirectory = 1;

    internal const uint DialogKindSetupWizard = 0;

    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web)
    {
        PropertyNameCaseInsensitive = true
    };

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal delegate T Utf8PairFunc<out T>(ReadOnlySpan<byte> firstUtf8, ReadOnlySpan<byte> secondUtf8);

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSessionInitPod
    {
        internal ulong NotifyHwnd;
        internal uint WakeMsg;
        internal uint Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCliDecision
    {
        internal uint Mode;
        internal byte IsSilent;
        internal byte HasSetupSource;
        internal byte HasInstallerPath;
        internal byte Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCliParseRequest
    {
        internal byte* ArgvJsonUtf8;
        internal byte* ProcessPathUtf8;
        internal uint ArgvJsonLen;
        internal uint ProcessPathLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnManifestEntryRef
    {
        internal byte* RelPathUtf8;
        internal byte* Sha256Utf8;
        internal uint RelPathLen;
        internal uint Sha256Len;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnDialogModelRequest
    {
        internal byte* ContextJsonUtf8;
        internal uint ContextLen;
        internal uint DialogKind;
    }

    internal sealed record CliParsedArgsDto(
        [property: JsonPropertyName("mode")] string Mode,
        [property: JsonPropertyName("isSetupOrUninstall")] bool IsSetupOrUninstall,
        [property: JsonPropertyName("isSilent")] bool IsSilent,
        [property: JsonPropertyName("setupSource")] string? SetupSource,
        [property: JsonPropertyName("installerPath")] string? InstallerPath,
        [property: JsonPropertyName("previewQuotaArg")] string? PreviewQuotaArg,
        [property: JsonPropertyName("previewQuotaProvider")] string? PreviewQuotaProvider);

    internal sealed record CliParseOutcome(VnCliDecision Decision, CliParsedArgsDto Parsed);

    internal sealed record WizardStepViewDto(
        [property: JsonPropertyName("index")] int Index,
        [property: JsonPropertyName("key")] string Key,
        [property: JsonPropertyName("visible")] bool Visible,
        [property: JsonPropertyName("visibleOrdinal")] int VisibleOrdinal);

    internal sealed record SetupWizardModelDto(
        [property: JsonPropertyName("initialStepIndex")] int InitialStepIndex,
        [property: JsonPropertyName("isUpgrade")] bool IsUpgrade,
        [property: JsonPropertyName("isAutoUpdate")] bool IsAutoUpdate,
        [property: JsonPropertyName("steps")] IReadOnlyList<WizardStepViewDto> Steps);

    internal sealed record CleanupTargetDto(
        [property: JsonPropertyName("relativePath")] string RelativePath,
        [property: JsonPropertyName("fullPath")] string FullPath,
        [property: JsonPropertyName("sha256")] string Sha256);

    internal sealed record CleanupPlanDto(
        [property: JsonPropertyName("installDir")] string InstallDir,
        [property: JsonPropertyName("targets")] IReadOnlyList<CleanupTargetDto> Targets,
        [property: JsonPropertyName("runtimeLogs")] IReadOnlyList<string> RuntimeLogs,
        [property: JsonPropertyName("tempArtifacts")] IReadOnlyList<string> TempArtifacts,
        [property: JsonPropertyName("tempVnotchSubdirs")] IReadOnlyList<string> TempVnotchSubdirs);

    internal sealed record ManifestEntryDto(
        [property: JsonPropertyName("Path")] string Path,
        [property: JsonPropertyName("Sha256")] string Sha256);

    internal sealed record CleanupPolicySpecDto(
        [property: JsonPropertyName("root")] string Root,
        [property: JsonPropertyName("directories")] bool Directories,
        [property: JsonPropertyName("matchKind")] uint MatchKind,
        [property: JsonPropertyName("exactNames")] IReadOnlyList<string> ExactNames,
        [property: JsonPropertyName("retentionTicks")] long RetentionTicks,
        [property: JsonPropertyName("maxBytes")] long MaxBytes,
        [property: JsonPropertyName("minAgeTicks")] long MinAgeTicks);

    internal sealed record CleanupSweepRequestDto(
        [property: JsonPropertyName("policies")] IReadOnlyList<CleanupPolicySpecDto> Policies,
        [property: JsonPropertyName("nowFileTime")] long NowFileTime,
        [property: JsonPropertyName("entryLimit")] int EntryLimit,
        [property: JsonPropertyName("timeLimitMs")] ulong TimeLimitMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_session_create(
        VnSessionInitPod* init,
        byte* initJsonUtf8,
        uint initJsonLen,
        long* outSession);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_session_destroy(long session);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_events_drain(
        long session,
        byte* outBuf,
        uint cap,
        uint* outWritten);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_app_parse_cli(
        VnCliParseRequest* req,
        VnCliDecision* outDecision,
        VnOwnedBytes* outParsedArgsJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_app_migrate_legacy_data(
        byte* localAppdataOverrideUtf8,
        uint overrideLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_select_install_dir(VnOwnedBytes* outDirUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_validate_install_dir(
        byte* dirUtf8,
        uint dirLen,
        uint validationMode,
        VnOwnedBytes* outNormalizedUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_requires_admin(
        byte* dirUtf8,
        uint dirLen,
        byte* outRequiresAdmin,
        byte* outIsAdmin);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_validate_manifest_entry_utf8(
        VnManifestEntryRef* entry,
        byte* outValid);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_plan_cleanup(
        byte* installDirUtf8,
        uint dirLen,
        VnOwnedBytes* outPlanJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_execute_install(
        long session,
        byte* optionsJsonUtf8,
        uint optionsLen,
        ulong* outJobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_cancel_install(long session, ulong jobId);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_execute_uninstall_steps(
        byte* installDirUtf8,
        uint dirLen,
        byte* outHasWarnings,
        VnOwnedBytes* outErrorsJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_build_dialog_model(
        long session,
        VnDialogModelRequest* req,
        VnOwnedBytes* outModelJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_read_manifest(
        byte* dirUtf8,
        uint dirLen,
        VnOwnedBytes* outEntriesJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_setup_cleanup_action(
        uint op,
        byte* dirUtf8,
        uint dirLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_app_file_cleanup_lease_v2(
        uint op,
        byte* pathUtf8,
        uint pathLen,
        byte* outFlag);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_app_file_cleanup_is_safe_path_v2(
        VnManifestEntryRef* pair,
        byte* outSafe);

    [LibraryImport(NativeAbi.RustLibraryName)]
    internal static partial int vn_app_file_cleanup_sweep_v2(
        byte* reqJsonUtf8,
        uint reqLen,
        int* outFilesDeleted,
        long* outBytesDeleted);

    internal static CliParseOutcome ParseCli(string[] args, string? processPath)
    {
        string argvJson = JsonSerializer.Serialize(args ?? []);
        return WithUtf8Pair(argvJson, processPath, static (argvUtf8, procUtf8) =>
        {
            VnCliDecision decision = default;
            VnOwnedBytes owned = default;
            fixed (byte* pArgv = argvUtf8)
            fixed (byte* pProc = procUtf8)
            {
                var req = new VnCliParseRequest
                {
                    ArgvJsonUtf8 = pArgv,
                    ProcessPathUtf8 = procUtf8.IsEmpty ? null : pProc,
                    ArgvJsonLen = (uint)argvUtf8.Length,
                    ProcessPathLen = (uint)procUtf8.Length,
                };
                NativeResult.RequireSuccess(
                    vn_app_parse_cli(&req, &decision, &owned),
                    nameof(vn_app_parse_cli));
            }

            string json = CopyOwnedUtf8AndFree(ref owned);
            CliParsedArgsDto? parsed = JsonSerializer.Deserialize<CliParsedArgsDto>(json, JsonOptions);
            return new CliParseOutcome(
                decision,
                parsed ?? new CliParsedArgsDto("mainApp", false, false, null, null, null, null));
        });
    }

    internal static void MigrateLegacyLocalData(string? localAppDataOverride = null) =>
        WithUtf8(localAppDataOverride, static utf8 =>
        {
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_app_migrate_legacy_data(utf8.IsEmpty ? null : p, (uint)utf8.Length),
                    nameof(vn_app_migrate_legacy_data));
            }

            return 0;
        });

    internal static string SelectDefaultInstallDir()
    {
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            vn_setup_select_install_dir(&owned),
            nameof(vn_setup_select_install_dir));
        return CopyOwnedUtf8AndFree(ref owned);
    }

    internal static string ValidateInstallDir(string? dir, bool requireEmptyOrExe)
    {
        if (dir is null)
        {
            throw new ArgumentException("Cleanup requires a fully qualified local installation directory.", nameof(dir));
        }

        uint mode = requireEmptyOrExe ? ValidateModeInstallDirectory : ValidateModeDirectory;
        (int rc, string normalized) = WithUtf8(dir, utf8 =>
        {
            VnOwnedBytes owned = default;
            int status;
            fixed (byte* p = utf8)
            {
                status = vn_setup_validate_install_dir(p, (uint)utf8.Length, mode, &owned);
            }

            return (status, CopyOwnedUtf8AndFree(ref owned));
        });

        if (rc == (int)NativeStatus.Ok)
        {
            return normalized;
        }

        if (rc == (int)NativeStatus.InvalidArgument)
        {
            throw new ArgumentException(
                requireEmptyOrExe
                    ? "Choose an empty folder or an existing V-Notch installation."
                    : "Invalid installation directory for cleanup.",
                nameof(dir));
        }

        NativeResult.RequireSuccess(rc, nameof(vn_setup_validate_install_dir));
        return normalized;
    }

    internal static (bool RequiresAdmin, bool IsAdmin) CheckRequiresAdmin(string dir)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(dir);
        return WithUtf8(dir, static utf8 =>
        {
            byte requiresAdmin = 0;
            byte isAdmin = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_setup_requires_admin(p, (uint)utf8.Length, &requiresAdmin, &isAdmin),
                    nameof(vn_setup_requires_admin));
            }

            return (requiresAdmin != 0, isAdmin != 0);
        });
    }

    internal static bool ValidateManifestEntry(string? relPath, string? sha256)
    {
        if (relPath is null || sha256 is null)
        {
            return false;
        }

        return WithUtf8Pair(relPath, sha256, static (relUtf8, shaUtf8) =>
        {
            byte valid = 0;
            fixed (byte* pRel = relUtf8)
            fixed (byte* pSha = shaUtf8)
            {
                var entry = new VnManifestEntryRef
                {
                    RelPathUtf8 = pRel,
                    Sha256Utf8 = pSha,
                    RelPathLen = (uint)relUtf8.Length,
                    Sha256Len = (uint)shaUtf8.Length,
                };
                NativeResult.RequireSuccess(
                    vn_setup_validate_manifest_entry_utf8(&entry, &valid),
                    nameof(vn_setup_validate_manifest_entry_utf8));
            }

            return valid != 0;
        });
    }

    internal static CleanupPlanDto PlanCleanup(string installDir)
    {
        string json = WithUtf8(installDir, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                int rc = vn_setup_plan_cleanup(p, (uint)utf8.Length, &owned);
                if (rc == (int)NativeStatus.InvalidArgument)
                {
                    owned.Free();
                    throw new ArgumentException("Invalid installation directory for cleanup.", nameof(installDir));
                }

                if (rc == (int)NativeStatus.Failure)
                {
                    owned.Free();
                    throw new IOException("Could not plan installation cleanup.");
                }

                NativeResult.RequireSuccess(rc, nameof(vn_setup_plan_cleanup));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

        return JsonSerializer.Deserialize<CleanupPlanDto>(json, JsonOptions)
            ?? throw new IOException("Invalid cleanup plan response.");
    }

    internal static bool ExecuteUninstallSteps(string installDir, out IReadOnlyList<string> warnings)
    {
        (int rc, string errorsJson) = WithUtf8(installDir, static utf8 =>
        {
            byte hasWarnings = 0;
            VnOwnedBytes owned = default;
            int status;
            fixed (byte* p = utf8)
            {
                status = vn_setup_execute_uninstall_steps(p, (uint)utf8.Length, &hasWarnings, &owned);
            }

            return (status, CopyOwnedUtf8AndFree(ref owned));
        });

        warnings = string.IsNullOrEmpty(errorsJson)
            ? []
            : JsonSerializer.Deserialize<string[]>(errorsJson, JsonOptions) ?? [];

        if (rc == (int)NativeStatus.Ok)
        {
            return true;
        }

        if (rc == (int)NativeStatus.Failure)
        {
            return false;
        }

        NativeResult.RequireSuccess(rc, nameof(vn_setup_execute_uninstall_steps));
        return false;
    }

    internal static SetupWizardModelDto BuildSetupWizardModel(long session, bool isUpgrade, bool isAutoUpdate)
    {
        string contextJson = JsonSerializer.Serialize(new { isUpgrade, isAutoUpdate });
        string modelJson = WithUtf8(contextJson, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                var req = new VnDialogModelRequest
                {
                    ContextJsonUtf8 = p,
                    ContextLen = (uint)utf8.Length,
                    DialogKind = DialogKindSetupWizard,
                };
                NativeResult.RequireSuccess(
                    vn_setup_build_dialog_model(session, &req, &owned),
                    nameof(vn_setup_build_dialog_model));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

        return JsonSerializer.Deserialize<SetupWizardModelDto>(modelJson, JsonOptions)
            ?? throw new InvalidOperationException("Invalid setup wizard model response.");
    }

    internal static ManifestEntryDto[] ReadInstallManifest(string directory)
    {
        string json = WithUtf8(directory, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                int rc = vn_setup_read_manifest(p, (uint)utf8.Length, &owned);
                if (rc == (int)NativeStatus.LimitExceeded)
                {
                    owned.Free();
                    throw new IOException("Installation manifest is too large.");
                }

                if (rc is (int)NativeStatus.InvalidArgument or (int)NativeStatus.Failure)
                {
                    owned.Free();
                    throw new IOException("Invalid installation manifest.");
                }

                NativeResult.RequireSuccess(rc, nameof(vn_setup_read_manifest));
            }

            return CopyOwnedUtf8AndFree(ref owned);
        });

        return string.IsNullOrEmpty(json)
            ? []
            : JsonSerializer.Deserialize<ManifestEntryDto[]>(json, JsonOptions) ?? [];
    }

    internal static void RunSetupCleanupAction(uint op, string? directory)
    {
        int rc = WithUtf8(directory, utf8 =>
        {
            fixed (byte* p = utf8)
            {
                return vn_setup_cleanup_action(op, utf8.IsEmpty ? null : p, (uint)utf8.Length);
            }
        });

        if (rc == (int)NativeStatus.InvalidArgument)
        {
            throw new ArgumentException("Unsafe cleanup directory.", nameof(directory));
        }

        if (rc == (int)NativeStatus.Failure)
        {
            throw new IOException("Native setup cleanup action failed.");
        }

        NativeResult.RequireSuccess(rc, nameof(vn_setup_cleanup_action));
    }

    internal static bool ManageFileCleanupLease(uint op, string path) =>
        WithUtf8(path, utf8 =>
        {
            byte flag = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_app_file_cleanup_lease_v2(op, p, (uint)utf8.Length, &flag),
                    nameof(vn_app_file_cleanup_lease_v2));
            }

            return flag != 0;
        });

    internal static bool IsSafeCleanupPath(string root, string path) =>
        WithUtf8Pair(root, path, static (rUtf8, pUtf8) =>
        {
            byte safe = 0;
            fixed (byte* pRoot = rUtf8)
            fixed (byte* pPath = pUtf8)
            {
                var pair = new VnManifestEntryRef
                {
                    RelPathUtf8 = pRoot,
                    Sha256Utf8 = pPath,
                    RelPathLen = (uint)rUtf8.Length,
                    Sha256Len = (uint)pUtf8.Length,
                };
                if (vn_app_file_cleanup_is_safe_path_v2(&pair, &safe) != (int)NativeStatus.Ok)
                {
                    return false;
                }
            }

            return safe != 0;
        });

    internal static (int FilesDeleted, long BytesDeleted) ExecuteCleanupSweep(CleanupSweepRequestDto request)
    {
        string json = JsonSerializer.Serialize(request, JsonOptions);
        return WithUtf8(json, static utf8 =>
        {
            int files = 0;
            long bytes = 0;
            fixed (byte* p = utf8)
            {
                NativeResult.RequireSuccess(
                    vn_app_file_cleanup_sweep_v2(p, (uint)utf8.Length, &files, &bytes),
                    nameof(vn_app_file_cleanup_sweep_v2));
            }

            return (files, bytes);
        });
    }

    internal static string CopyOwnedUtf8AndFree(ref VnOwnedBytes owned)
    {
        try
        {
            ReadOnlySpan<byte> span = owned.AsSpan();
            return span.IsEmpty ? string.Empty : Encoding.UTF8.GetString(span);
        }
        finally
        {
            owned.Free();
        }
    }

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        if (string.IsNullOrEmpty(text))
        {
            return callback(ReadOnlySpan<byte>.Empty);
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        byte[]? rented = maxBytes > Utf8StackThreshold ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
        Span<byte> buf = rented ?? stackalloc byte[Utf8StackThreshold];
        try
        {
            int written = Encoding.UTF8.GetBytes(text, buf);
            return callback(buf[..written]);
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal static T WithUtf8Pair<T>(string? first, string? second, Utf8PairFunc<T> callback)
    {
        byte[]? rentedFirst = null;
        byte[]? rentedSecond = null;
        try
        {
            Span<byte> bufFirst = AllocateUtf8Buf(first, ref rentedFirst, stackalloc byte[Utf8StackThreshold]);
            Span<byte> bufSecond = AllocateUtf8Buf(second, ref rentedSecond, stackalloc byte[Utf8StackThreshold]);
            return callback(bufFirst, bufSecond);
        }
        finally
        {
            if (rentedFirst is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedFirst);
            }

            if (rentedSecond is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedSecond);
            }
        }
    }

    private static Span<byte> AllocateUtf8Buf(string? text, ref byte[]? rented, Span<byte> stackBuf)
    {
        if (string.IsNullOrEmpty(text))
        {
            return Span<byte>.Empty;
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        Span<byte> buf = maxBytes > stackBuf.Length
            ? (rented = ArrayPool<byte>.Shared.Rent(maxBytes))
            : stackBuf;
        int written = Encoding.UTF8.GetBytes(text, buf);
        return buf[..written];
    }
}
