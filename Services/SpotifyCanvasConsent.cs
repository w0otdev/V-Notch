using VNotch.Models;

namespace VNotch.Services;

internal static class SpotifyCanvasConsent
{
    internal const int CurrentNoticeVersion = 1;

    internal static bool HasAccepted(NotchSettings settings) =>
        settings is not null && settings.SpotifyCanvasConsentVersion == CurrentNoticeVersion;

    internal static bool TryEnable(NotchSettings settings, Func<bool> confirmConsent)
    {
        ArgumentNullException.ThrowIfNull(settings);
        ArgumentNullException.ThrowIfNull(confirmConsent);

        if (!HasAccepted(settings) && !confirmConsent())
        {
            Revoke(settings);
            return false;
        }

        settings.SpotifyCanvasConsentVersion = CurrentNoticeVersion;
        settings.EnableSpotifyCanvas = true;
        settings.AllowOnlineCanvas = true;
        return true;
    }

    internal static void Revoke(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        settings.SpotifyCanvasConsentVersion = 0;
        settings.EnableSpotifyCanvas = false;
        settings.AllowOnlineCanvas = false;
    }
}
