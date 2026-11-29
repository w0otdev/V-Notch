using System.Globalization;
using VNotch.Interop;

namespace VNotch.Services.AiUsage;

// Local preview transport only; never changes provider samples or threshold history.
internal static class AiQuotaPreview
{
    internal static int Send(string threshold, string provider)
    {
        if (!uint.TryParse(threshold, CultureInfo.InvariantCulture, out uint thresholdPct))
        {
            return (int)NativeStatus.InvalidArgument;
        }

        using var handle = AiUsageMonitorHandle.Create(M05SessionChannel.Shared.SessionId);
        return handle.SendPreviewRaw(thresholdPct, provider);
    }

    internal static int Register(nint window, out uint message) =>
        M05Native.TryRegisterAiQuotaPreview(window, out message)
            ? (int)NativeStatus.Ok
            : (int)NativeStatus.InvalidArgument;

    internal static int Unregister(nint window) => M05Native.UnregisterAiQuotaPreview(window);
}
