using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning an M05 <c>WeatherEngineHandle</c> in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class WeatherEngineHandle : VNotchSafeHandle
{
    private WeatherEngineHandle()
    {
    }

    internal WeatherEngineHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_weather_create(long session, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_weather_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_weather_apply_settings(long handle, byte* settingsJson, uint jsonLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_weather_refresh(long handle, byte* manualCityUtf8, uint cityLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_weather_snapshot(long handle, VnOwnedBytes* outJson);

    internal static int DestroyRaw(long handle) => vn_weather_destroy(handle);

    internal static WeatherEngineHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_weather_create(session, out long rawHandle),
            nameof(vn_weather_create));
        return new WeatherEngineHandle(checked((nint)rawHandle));
    }

    internal void ApplySettingsJson(string settingsJson)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            _ = M05Native.WithUtf8(
                settingsJson,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        NativeResult.RequireSuccess(
                            vn_weather_apply_settings(rawHandle, p, (uint)utf8.Length),
                            nameof(vn_weather_apply_settings));
                    }

                    return 0;
                });
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void Refresh(string? manualCity)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            _ = M05Native.WithUtf8(
                manualCity,
                utf8 =>
                {
                    fixed (byte* p = utf8)
                    {
                        NativeResult.RequireSuccess(
                            vn_weather_refresh(rawHandle, p, (uint)utf8.Length),
                            nameof(vn_weather_refresh));
                    }

                    return 0;
                });
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string SnapshotJson()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            VnOwnedBytes owned = default;
            NativeResult.RequireSuccess(
                vn_weather_snapshot((long)DangerousGetHandle(), &owned),
                nameof(vn_weather_snapshot));
            return M05Native.CopyOwnedUtf8AndFree(ref owned);
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() =>
        vn_weather_destroy((long)handle) == (int)NativeStatus.Ok;
}
