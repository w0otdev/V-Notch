using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M04 <c>ShellEvent</c> queue session in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class ShellEventsSafeHandle : VNotchSafeHandle
{
    internal const int WakeMessage = 0x8101;
    private const uint DefaultMaxEvents = 64;

    internal sealed record ShellEventDto(
        [property: JsonPropertyName("kind")] string Kind,
        [property: JsonPropertyName("action")] int? Action,
        [property: JsonPropertyName("x")] int? X,
        [property: JsonPropertyName("y")] int? Y,
        [property: JsonPropertyName("msg_time")] uint? MsgTime,
        [property: JsonPropertyName("hwnd")] long? Hwnd,
        [property: JsonPropertyName("fullscreen_type")] int? FullscreenType,
        [property: JsonPropertyName("should_hide")] bool? ShouldHide,
        [property: JsonPropertyName("watch_tag")] ulong? WatchTag,
        [property: JsonPropertyName("invisible_mode")] bool? InvisibleMode,
        [property: JsonPropertyName("device_id")] string? DeviceId = null,
        [property: JsonPropertyName("flow")] int? Flow = null,
        [property: JsonPropertyName("reason")] string? Reason = null,
        [property: JsonPropertyName("generation")] ulong? Generation = null,
        [property: JsonPropertyName("message")] string? Message = null);

    private ShellEventsSafeHandle()
    {
    }

    internal ShellEventsSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_events_create(nint targetHwnd, out long outSession);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_events_poll(
        long session,
        uint maxEvents,
        out VnOwnedBytes outJsonUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_events_destroy(long session);

    internal static int DestroyRaw(long session) => vn_shell_events_destroy(session);

    internal static ShellEventsSafeHandle Create(nint targetHwnd)
    {
        NativeResult.RequireSuccess(
            vn_shell_events_create(targetHwnd, out long rawHandle),
            nameof(vn_shell_events_create));
        return new ShellEventsSafeHandle(checked((nint)rawHandle));
    }

    internal IReadOnlyList<ShellEventDto> PollEvents(uint maxEvents = DefaultMaxEvents)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_shell_events_poll((long)DangerousGetHandle(), maxEvents, out owned);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_events_poll));
            if (owned.Len == 0)
            {
                return Array.Empty<ShellEventDto>();
            }

            return JsonSerializer.Deserialize<ShellEventDto[]>(owned.AsSpan()) ?? Array.Empty<ShellEventDto>();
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

    protected override bool ReleaseHandle() => vn_shell_events_destroy((long)handle) == (int)NativeStatus.Ok;
}
