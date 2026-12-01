using VNotch.Interop;

namespace VNotch.Services;

internal sealed class DiagnosticLogCapturePolicy
{
    internal const int MaxEntriesPerSecond = 32;
    private long _windowAndCount = -1;

    internal bool TryCapture(long tickCountMs) =>
        RuntimeLogSafeHandle.TryCaptureDiagnosticLog(ref _windowAndCount, tickCountMs);
}
