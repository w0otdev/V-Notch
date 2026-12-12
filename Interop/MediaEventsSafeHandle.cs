using System.Runtime.InteropServices;
using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M10 <c>MediaEvent</c> queue session in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class MediaEventsSafeHandle : VNotchSafeHandle
{
    private const uint DefaultMaxEvents = 128;

    private MediaEventsSafeHandle()
    {
    }

    internal MediaEventsSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_events_create(nint targetHwnd, out long outSession);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_events_destroy(long session);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_events_drain(
        long session,
        uint maxEvents,
        VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_events_set_wake_hwnd(
        long session,
        nint hwnd);

    internal static int DestroyRaw(long session) => vn_media_events_destroy(session);

    internal static MediaEventsSafeHandle Create(nint targetHwnd = 0)
    {
        NativeResult.RequireSuccess(
            vn_media_events_create(targetHwnd, out long rawHandle),
            nameof(vn_media_events_create));
        return new MediaEventsSafeHandle(checked((nint)rawHandle));
    }

    internal IReadOnlyList<(string Kind, JsonElement Root)> DrainEvents(uint maxEvents = DefaultMaxEvents)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_media_events_drain((long)DangerousGetHandle(), maxEvents, &owned);
            NativeResult.RequireSuccess(rc, nameof(vn_media_events_drain));
            return ParseEvents(owned.AsSpan());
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

    internal void SetWakeHwnd(nint hwnd)
    {
        if (IsClosed || IsInvalid)
        {
            return;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_media_events_set_wake_hwnd((long)DangerousGetHandle(), hwnd);
            NativeResult.RequireSuccess(rc, nameof(vn_media_events_set_wake_hwnd));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal static IReadOnlyList<(string Kind, JsonElement Root)> ParseEvents(ReadOnlySpan<byte> utf8)
    {
        if (utf8.IsEmpty || utf8.SequenceEqual("[]"u8))
        {
            return [];
        }

        // Parse owns a managed copy, so subscriber elements survive the native
        // buffer release without cloning every event in the batch.
        var batch = JsonElement.Parse(utf8);
        if (batch.ValueKind != JsonValueKind.Array || batch.GetArrayLength() == 0)
        {
            return [];
        }

        var result = new List<(string Kind, JsonElement Root)>(batch.GetArrayLength());
        foreach (JsonElement item in batch.EnumerateArray())
        {
            string? kind = item.TryGetProperty("kind", out JsonElement kindProp)
                ? kindProp.GetString()
                : null;
            if (!string.IsNullOrEmpty(kind))
            {
                result.Add((kind, item));
            }
        }

        return result;
    }

    protected override bool ReleaseHandle() => vn_media_events_destroy((long)handle) == (int)NativeStatus.Ok;
}
