using System;
using VNotch.Interop;

namespace VNotch.Controllers;

// Worker-owned full-frame fingerprint. Every byte participates, including motion
// between the old sampled rows. Retain the digest in native state instead of a second bitmap.
internal sealed class GlassFrameHistory
{
    private M12Native.VnGlassFrameHistoryState _state;

#pragma warning disable S2325
    internal int RetainedPixelBytes => 0;
#pragma warning restore S2325

    internal void Clear() => M12Native.ClearFrameHistory(ref _state);

    internal bool IsUnchanged(IntPtr pixels, int width, int height) =>
        M12Native.StepFrameHistory(ref _state, pixels, width, height);

    internal void Commit(IntPtr pixels, int width, int height)
    {
        _ = IsUnchanged(pixels, width, height);
        CommitCheckedFrame();
    }

    // Capture is stable between comparison and rendering on this worker.
    internal void CommitCheckedFrame() => M12Native.CommitFrameHistory(ref _state);

    internal static UInt128 ComputeHash(ReadOnlySpan<byte> data) =>
        M12Native.ComputeFrameHash128(data);
}
