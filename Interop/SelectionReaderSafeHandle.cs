using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M11 <c>SelectionReaderHandle</c> actor in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe class SelectionReaderSafeHandle : VNotchSafeHandle
{
    private const uint DefaultMaxEvents = 128;

    internal sealed record SelectionEventDto(
        [property: JsonPropertyName("kind")] string Kind,
        [property: JsonPropertyName("selection_id")] long? SelectionId,
        [property: JsonPropertyName("text")] string? Text,
        [property: JsonPropertyName("bounds")] double[]? Bounds,
        [property: JsonPropertyName("editable")] bool? Editable,
        [property: JsonPropertyName("truncated")] bool? Truncated,
        [property: JsonPropertyName("protected_input")] bool? ProtectedInput,
        [property: JsonPropertyName("manual_version")] ulong? ManualVersion,
        [property: JsonPropertyName("window_hwnd")] long? WindowHwnd,
        [property: JsonPropertyName("outcome")] int? Outcome);

    private SelectionReaderSafeHandle()
    {
    }

    internal SelectionReaderSafeHandle(nint handle)
        : base(handle)
    {
    }

    internal static SelectionReaderSafeHandle Create(
        long sessionId,
        string? policyJson = null,
        uint flags = 0) =>
        M11Native.WithUtf8(policyJson, utf8 =>
        {
            long rawHandle = 0;
            fixed (byte* p = utf8)
            {
                var cfg = new M11Native.VnSelectionReaderConfigPod
                {
                    PolicyJsonUtf8 = (nint)p,
                    PolicyLen = (uint)utf8.Length,
                    Flags = flags,
                };
                NativeResult.RequireSuccess(
                    M11Native.vn_selection_reader_create(sessionId, &cfg, &rawHandle),
                    nameof(M11Native.vn_selection_reader_create));
            }

            return new SelectionReaderSafeHandle(checked((nint)rawHandle));
        });

    internal void SetOptions(string? policyJson, uint flags = 0)
    {
        EnsureOpen();
        M11Native.WithUtf8(policyJson, utf8 =>
        {
            fixed (byte* p = utf8)
            {
                var cfg = new M11Native.VnSelectionReaderConfigPod
                {
                    PolicyJsonUtf8 = (nint)p,
                    PolicyLen = (uint)utf8.Length,
                    Flags = flags,
                };
                NativeResult.RequireSuccess(
                    M11Native.vn_selection_reader_set_options((long)handle, &cfg),
                    nameof(M11Native.vn_selection_reader_set_options));
            }

            return true;
        });
    }

    internal ulong RequestManual()
    {
        EnsureOpen();
        ulong version = 0;
        NativeResult.RequireSuccess(
            M11Native.vn_selection_reader_request_manual((long)handle, &version),
            nameof(M11Native.vn_selection_reader_request_manual));
        return version;
    }

    internal bool Replace(long selectionId, string replacement)
    {
        EnsureOpen();
        return M11Native.WithUtf8(replacement, utf8 =>
        {
            byte replaced = 0;
            fixed (byte* p = utf8)
            {
                var req = new M11Native.VnSelectionReplaceRequest
                {
                    SelectionId = checked((ulong)selectionId),
                    ReplacementUtf8 = (nint)p,
                    ReplacementLen = (uint)utf8.Length,
                    Reserved = 0,
                };
                NativeResult.RequireSuccess(
                    M11Native.vn_selection_reader_replace((long)handle, &req, &replaced),
                    nameof(M11Native.vn_selection_reader_replace));
            }

            return replaced != 0;
        });
    }

    internal IReadOnlyList<SelectionEventDto> DrainEvents(uint maxEvents = DefaultMaxEvents)
    {
        EnsureOpen();
        VnOwnedBytes owned = default;
        NativeResult.RequireSuccess(
            M11Native.vn_selection_reader_events_drain((long)handle, maxEvents, &owned),
            nameof(M11Native.vn_selection_reader_events_drain));
        string json = M11Native.CopyOwnedUtf8AndFree(ref owned);
        if (string.IsNullOrEmpty(json) || json == "[]")
        {
            return [];
        }

        return JsonSerializer.Deserialize<SelectionEventDto[]>(json) ?? [];
    }

    private void EnsureOpen() => ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);

    protected override bool ReleaseHandle()
    {
        if (IsInvalid)
        {
            return true;
        }

        _ = M11Native.vn_selection_reader_destroy((long)handle);
        SetHandle(IntPtr.Zero);
        return true;
    }
}
