using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization.Metadata;
using VNotch.Models;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native <c>SettingsStoreHost</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class SettingsStoreSafeHandle : VNotchSafeHandle
{
    internal const uint OpLoad = 0;
    internal const uint OpSaveAsync = 1;
    internal const uint OpSaveSync = 2;
    internal const uint OpExportString = 3;
    internal const uint OpImportString = 4;
    internal const uint OpNormalize = 5;
    internal const uint OpEditPreview = 6;
    internal const uint OpEditCommit = 7;
    internal const uint OpEditRevert = 8;
    internal const uint OpEditReset = 9;
    internal const uint OpEditCommitInvisibleMode = 10;
    internal const uint OpEditCommitCpp26NoticeSeen = 11;
    internal const uint OpEditEnsureCustomGlass = 12;
    internal const uint OpMigrate = 13;
    private const uint OpNotchAppearance = 14;

    internal const uint PresetOpGetStatus = 0;
    internal const uint PresetOpPrepareSelect = 1;
    internal const uint PresetOpCommitPresetApplied = 2;
    internal const uint PresetOpPrepareRollback = 3;
    internal const uint PresetOpCommitRollbackApplied = 4;
    internal const uint PresetOpNotifyExternalChanged = 5;
    internal const uint PresetOpSetBackupPathOverride = 6;
    internal const uint PresetOpEnsureDiskBackupLoaded = 7;

    internal static readonly JsonSerializerOptions FfiJsonOptions = CreateFfiJsonOptions();

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsCommandRequest
    {
        internal nint ReqJson;
        internal uint Op;
        internal uint ReqLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnPresetSessionRequest
    {
        internal nint PayloadUtf8;
        internal uint Op;
        internal int PresetId;
        internal uint PayloadLen;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsSearchRowSpan
    {
        internal int TitleOffset;
        internal int TitleLen;
        internal int ContentOffset;
        internal int ContentLen;
        internal int CombinedOffset;
        internal int CombinedLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsSearchMatchResult
    {
        internal int RowIndex;
        internal int Score;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsSearchRequest
    {
        internal nint ArenaUtf8;
        internal nint Rows;
        internal nint QueryUtf8;
        internal uint ArenaLen;
        internal uint RowCount;
        internal uint QueryLen;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsSearchOutput
    {
        internal nint Results;
        internal uint Cap;
        internal uint Written;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnCsvAppendRequest
    {
        internal nint CsvUtf8;
        internal nint TokenUtf8;
        internal uint CsvLen;
        internal uint TokenLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnRestartCheckRequest
    {
        internal nint ImportedPriorityUtf8;
        internal nint CurrentPriorityUtf8;
        internal int ImportedGpuPreference;
        internal int CurrentGpuPreference;
        internal uint ImportedPriorityLen;
        internal uint CurrentPriorityLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnSettingsProtectHook
    {
        internal nint TransformFn;
        internal nint FreeFn;
        internal nint Ctx;
    }

    private readonly Lock _hookGate = new();
    private GCHandle _protectHookHandle;

    private SettingsStoreSafeHandle()
    {
    }

    internal SettingsStoreSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_store_create(
        long session,
        byte* settingsPathUtf8,
        uint pathLen,
        out long outStore);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_settings_store_destroy(long store);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_store_command(
        long store,
        VnSettingsCommandRequest* req,
        out VnOwnedBytes outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_store_set_protect_hook(
        long store,
        VnSettingsProtectHook* hook);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_preset_session_command(
        long store,
        VnPresetSessionRequest* req,
        out VnOwnedBytes outStateJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_store_search(
        long store,
        VnSettingsSearchRequest* req,
        VnSettingsSearchOutput* ioOut);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_migrate_json(
        byte* rawJsonUtf8,
        uint jsonLen,
        out VnOwnedBytes outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_stateless_command(
        VnSettingsCommandRequest* req,
        out VnOwnedBytes outRespJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_create_mutex_name_utf8(
        byte* pathUtf8,
        uint pathLen,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_migrator_append_csv_token_utf8(
        VnCsvAppendRequest* req,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_service_check_requires_restart_utf8(
        VnRestartCheckRequest* req,
        out byte outRequired);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_settings_is_generated_backup_name_utf8(
        byte* pathUtf8,
        uint pathLen,
        out byte outIsBackup);

    internal static unsafe int TryMigrateJson(string rawJson, out string responseJson)
    {
        responseJson = string.Empty;
        byte[] rawUtf8 = string.IsNullOrEmpty(rawJson) ? [] : Encoding.UTF8.GetBytes(rawJson);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pRaw = rawUtf8)
            {
                int rc = vn_settings_migrate_json(
                    rawUtf8.Length == 0 ? null : pRaw,
                    (uint)rawUtf8.Length,
                    out owned);
                if (owned.Len > 0)
                {
                    responseJson = Encoding.UTF8.GetString(owned.AsSpan());
                }

                return rc;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe string CreateMutexName(string settingsPath)
    {
        byte[] pathUtf8 = string.IsNullOrEmpty(settingsPath) ? [] : Encoding.UTF8.GetBytes(settingsPath);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pPath = pathUtf8)
            {
                int rc = vn_settings_create_mutex_name_utf8(
                    pathUtf8.Length == 0 ? null : pPath,
                    (uint)pathUtf8.Length,
                    out owned);
                NativeResult.RequireSuccess(rc, nameof(vn_settings_create_mutex_name_utf8));
                return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : string.Empty;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe string AppendCsvTokenIfMissing(string? csv, string? token)
    {
        if (string.IsNullOrEmpty(token))
        {
            return csv ?? string.Empty;
        }

        byte[] csvUtf8 = string.IsNullOrEmpty(csv) ? [] : Encoding.UTF8.GetBytes(csv);
        byte[] tokenUtf8 = Encoding.UTF8.GetBytes(token);
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pCsv = csvUtf8)
            fixed (byte* pToken = tokenUtf8)
            {
                var req = new VnCsvAppendRequest
                {
                    CsvUtf8 = csvUtf8.Length == 0 ? 0 : (nint)pCsv,
                    TokenUtf8 = (nint)pToken,
                    CsvLen = (uint)csvUtf8.Length,
                    TokenLen = (uint)tokenUtf8.Length
                };
                int rc = vn_settings_migrator_append_csv_token_utf8(&req, out owned);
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

    internal static unsafe bool CheckRequiresRestart(
        int importedGpuPreference,
        string? importedPriority,
        int currentGpuPreference,
        string? currentPriority)
    {
        byte[] impUtf8 = string.IsNullOrEmpty(importedPriority) ? [] : Encoding.UTF8.GetBytes(importedPriority);
        byte[] curUtf8 = string.IsNullOrEmpty(currentPriority) ? [] : Encoding.UTF8.GetBytes(currentPriority);
        fixed (byte* pImp = impUtf8)
        fixed (byte* pCur = curUtf8)
        {
            var req = new VnRestartCheckRequest
            {
                ImportedPriorityUtf8 = impUtf8.Length == 0 ? 0 : (nint)pImp,
                CurrentPriorityUtf8 = curUtf8.Length == 0 ? 0 : (nint)pCur,
                ImportedGpuPreference = importedGpuPreference,
                CurrentGpuPreference = currentGpuPreference,
                ImportedPriorityLen = (uint)impUtf8.Length,
                CurrentPriorityLen = (uint)curUtf8.Length
            };
            return vn_settings_service_check_requires_restart_utf8(&req, out byte required) == (int)NativeStatus.Ok &&
                required != 0;
        }
    }

    internal static unsafe bool IsGeneratedBackupName(string path)
    {
        if (string.IsNullOrEmpty(path))
        {
            return false;
        }

        byte[] pathUtf8 = Encoding.UTF8.GetBytes(path);
        fixed (byte* pPath = pathUtf8)
        {
            return vn_settings_is_generated_backup_name_utf8(pPath, (uint)pathUtf8.Length, out byte matched) == (int)NativeStatus.Ok &&
                matched != 0;
        }
    }

    internal sealed record NotchAppearance(
        string IdleWidget, bool ShowTime, bool ShowWeather,
        bool ShowIdleOptions, bool ShowSeconds, bool ShowDate, bool HoverOnly, double WidgetOpacity,
        string Fill, string Border, bool ValidFill, bool ValidBorder,
        bool DarkInk, string ActiveFill);

    internal static NotchAppearance ResolveNotchAppearance(
        NotchSettings settings, string? fill = null, string? border = null)
    {
        var payload = JsonSerializer.SerializeToUtf8Bytes(new
        {
            settings.IdleWidget,
            settings.IdleShowSeconds,
            settings.IdleShowDate,
            settings.IdleHoverOnly,
            settings.IdleOpacity,
            settings.NotchStyle,
            NotchFillColor = fill ?? settings.NotchFillColor,
            NotchBorderColor = border ?? settings.NotchBorderColor
        });
        NativeResult.RequireSuccess(
            TryExecuteStatelessCommand(OpNotchAppearance, payload, out string response),
            nameof(ResolveNotchAppearance));
        return JsonSerializer.Deserialize<NotchAppearance>(response)
            ?? throw new JsonException("Missing notch appearance response.");
    }

    internal static unsafe int TryExecuteStatelessCommand(
        uint op,
        ReadOnlySpan<byte> payloadUtf8,
        out string responseJson)
    {
        responseJson = string.Empty;
        VnOwnedBytes owned = default;
        try
        {
            fixed (byte* pReq = payloadUtf8)
            {
                var req = new VnSettingsCommandRequest
                {
                    ReqJson = payloadUtf8.IsEmpty ? 0 : (nint)pReq,
                    Op = op,
                    ReqLen = (uint)payloadUtf8.Length
                };
                int rc = vn_settings_stateless_command(&req, out owned);
                if (rc == (int)NativeStatus.Ok && owned.Len > 0)
                {
                    responseJson = Encoding.UTF8.GetString(owned.AsSpan());
                }

                return rc;
            }
        }
        finally
        {
            owned.Free();
        }
    }

    internal static unsafe SettingsStoreSafeHandle Create(string settingsPath)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(settingsPath);
        byte[] pathUtf8 = Encoding.UTF8.GetBytes(settingsPath);
        fixed (byte* pPath = pathUtf8)
        {
            byte dummy = 0;
            byte* ptr = pathUtf8.Length == 0 ? &dummy : pPath;
            NativeResult.RequireSuccess(
                vn_settings_store_create(0, ptr, (uint)pathUtf8.Length, out long rawHandle),
                nameof(vn_settings_store_create));
            return new SettingsStoreSafeHandle(checked((nint)rawHandle));
        }
    }

    internal static int DestroyRaw(long handle) => vn_settings_store_destroy(handle);

    internal string ExecuteCommand(uint op, string payloadJson = "")
    {
        byte[] payloadUtf8 = string.IsNullOrEmpty(payloadJson) ? [] : Encoding.UTF8.GetBytes(payloadJson);
        int status = TryExecuteCommand(op, payloadUtf8, out string responseJson);
        NativeResult.RequireSuccess(status, nameof(vn_settings_store_command));
        return responseJson;
    }

    internal unsafe int TryExecuteCommand(uint op, ReadOnlySpan<byte> payloadUtf8, out string responseJson)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        responseJson = string.Empty;
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pPayload = payloadUtf8)
            {
                var req = new VnSettingsCommandRequest
                {
                    ReqJson = payloadUtf8.IsEmpty ? 0 : (nint)pPayload,
                    Op = op,
                    ReqLen = (uint)payloadUtf8.Length
                };
                int rc = vn_settings_store_command((long)DangerousGetHandle(), &req, out owned);
                if (rc == (int)NativeStatus.Ok && owned.Len > 0)
                {
                    responseJson = Encoding.UTF8.GetString(owned.AsSpan());
                }

                return rc;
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

    internal unsafe string ExecutePresetCommand(uint op, int presetId, string payloadJson = "")
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        byte[] payloadUtf8 = string.IsNullOrEmpty(payloadJson) ? [] : Encoding.UTF8.GetBytes(payloadJson);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pPayload = payloadUtf8)
            {
                var req = new VnPresetSessionRequest
                {
                    PayloadUtf8 = payloadUtf8.Length == 0 ? 0 : (nint)pPayload,
                    Op = op,
                    PresetId = presetId,
                    PayloadLen = (uint)payloadUtf8.Length,
                    Pad0 = 0
                };
                NativeResult.RequireSuccess(
                    vn_settings_preset_session_command((long)DangerousGetHandle(), &req, out owned),
                    nameof(vn_settings_preset_session_command));
                return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : string.Empty;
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

    internal unsafe int Search(
        ReadOnlySpan<byte> arenaUtf8,
        ReadOnlySpan<VnSettingsSearchRowSpan> rows,
        ReadOnlySpan<byte> queryUtf8,
        Span<VnSettingsSearchMatchResult> results,
        out int written)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        written = 0;
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            fixed (byte* pArena = arenaUtf8)
            fixed (VnSettingsSearchRowSpan* pRows = rows)
            fixed (byte* pQuery = queryUtf8)
            fixed (VnSettingsSearchMatchResult* pRes = results)
            {
                var req = new VnSettingsSearchRequest
                {
                    ArenaUtf8 = arenaUtf8.IsEmpty ? 0 : (nint)pArena,
                    Rows = rows.IsEmpty ? 0 : (nint)pRows,
                    QueryUtf8 = queryUtf8.IsEmpty ? 0 : (nint)pQuery,
                    ArenaLen = (uint)arenaUtf8.Length,
                    RowCount = (uint)rows.Length,
                    QueryLen = (uint)queryUtf8.Length,
                    Pad0 = 0
                };
                var output = new VnSettingsSearchOutput
                {
                    Results = results.IsEmpty ? 0 : (nint)pRes,
                    Cap = (uint)results.Length,
                    Written = 0
                };
                int rc = vn_settings_store_search((long)DangerousGetHandle(), &req, &output);
                written = checked((int)output.Written);
                return rc;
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

    internal static void SanitizeNonFiniteOptionals(NotchSettings settings)
    {
        if (settings.DebugWindowX.HasValue && !double.IsFinite(settings.DebugWindowX.Value))
        {
            settings.DebugWindowX = null;
        }

        if (settings.DebugWindowY.HasValue && !double.IsFinite(settings.DebugWindowY.Value))
        {
            settings.DebugWindowY = null;
        }
    }

    protected override bool ReleaseHandle()
    {
        bool ok = vn_settings_store_destroy((long)handle) == (int)NativeStatus.Ok;
        FreeProtectHookHandle();
        return ok;
    }

    internal unsafe void SetProtectHook(Func<byte[], byte[]>? protectBytes)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        GCHandle oldHandle = default;
        GCHandle nextHandle = default;
        bool committed = false;
        try
        {
            lock (_hookGate)
            {
                DangerousAddRef(ref addedRef);
                long rawStore = (long)DangerousGetHandle();
                if (protectBytes is null)
                {
                    if (_protectHookHandle.IsAllocated)
                    {
                        NativeResult.RequireSuccess(
                            vn_settings_store_set_protect_hook(rawStore, null),
                            nameof(vn_settings_store_set_protect_hook));
                        oldHandle = _protectHookHandle;
                        _protectHookHandle = default;
                    }

                    committed = true;
                    return;
                }

                if (_protectHookHandle.IsAllocated && ReferenceEquals(_protectHookHandle.Target, protectBytes))
                {
                    committed = true;
                    return;
                }

                nextHandle = GCHandle.Alloc(protectBytes);
                var hook = new VnSettingsProtectHook
                {
                    TransformFn = (nint)(delegate* unmanaged[Stdcall]<nint, uint, byte*, uint, byte**, uint*, int>)&OnProtectHookTransform,
                    FreeFn = (nint)(delegate* unmanaged[Stdcall]<nint, byte*, uint, void>)&OnProtectHookFree,
                    Ctx = GCHandle.ToIntPtr(nextHandle)
                };
                NativeResult.RequireSuccess(
                    vn_settings_store_set_protect_hook(rawStore, &hook),
                    nameof(vn_settings_store_set_protect_hook));
                oldHandle = _protectHookHandle;
                _protectHookHandle = nextHandle;
                committed = true;
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }

            if (committed && oldHandle.IsAllocated)
            {
                oldHandle.Free();
            }
            else if (!committed && nextHandle.IsAllocated)
            {
                nextHandle.Free();
            }
        }
    }

    private void FreeProtectHookHandle()
    {
        GCHandle oldHandle;
        lock (_hookGate)
        {
            oldHandle = _protectHookHandle;
            _protectHookHandle = default;
        }

        if (oldHandle.IsAllocated)
        {
            oldHandle.Free();
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static unsafe int OnProtectHookTransform(
        nint ctx,
        uint op,
        byte* inPtr,
        uint inLen,
        byte** outPtr,
        uint* outLen)
    {
        if (outPtr is null || outLen is null || ctx == 0)
        {
            return (int)NativeStatus.InvalidArgument;
        }

        *outPtr = null;
        *outLen = 0;

        try
        {
            var protectFn = (Func<byte[], byte[]>?)GCHandle.FromIntPtr(ctx).Target;
            if (protectFn is null)
            {
                return (int)NativeStatus.InvalidArgument;
            }

            byte[] input = inLen > 0 && inPtr is not null
                ? new ReadOnlySpan<byte>(inPtr, checked((int)inLen)).ToArray()
                : [];
            byte[] output = op == 0
                ? protectFn(input)
                : DataProtection.UnprotectBytesNative(input);

            if (output.Length > 0)
            {
                nint mem = Marshal.AllocHGlobal(output.Length);
                Marshal.Copy(output, 0, mem, output.Length);
                *outPtr = (byte*)mem;
                *outLen = checked((uint)output.Length);
            }

            return (int)NativeStatus.Ok;
        }
        catch (CryptographicException)
        {
            return (int)NativeStatus.Unauthorized;
        }
        catch
        {
            return (int)NativeStatus.Failure;
        }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static unsafe void OnProtectHookFree(nint ctx, byte* ptr, uint len)
    {
        if (ptr is not null)
        {
            Marshal.FreeHGlobal((nint)ptr);
        }
    }

    private static JsonSerializerOptions CreateFfiJsonOptions()
    {
        var resolver = new DefaultJsonTypeInfoResolver();
        resolver.Modifiers.Add(static typeInfo =>
        {
            if (typeInfo.Type != typeof(NotchSettings) && typeInfo.Type != typeof(LiquidGlassConfig))
            {
                return;
            }

            foreach (JsonPropertyInfo prop in typeInfo.Properties)
            {
                if (prop.CustomConverter is DpapiJsonConverter)
                {
                    prop.CustomConverter = null;
                }

                if (prop.PropertyType == typeof(double))
                {
                    prop.ShouldSerialize = static (_, val) => val is double d && double.IsFinite(d);
                }
                else if (prop.PropertyType == typeof(double?))
                {
                    prop.ShouldSerialize = static (_, val) => val is not double d || double.IsFinite(d);
                }
            }
        });
        return new JsonSerializerOptions
        {
            PropertyNameCaseInsensitive = true,
            TypeInfoResolver = resolver
        };
    }
}
