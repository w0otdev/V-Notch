using System;
using System.Diagnostics;
using VNotch.Interop;

namespace VNotch.Services;

public static class SafeLauncher
{
    private const string LogCategory = "SAFE-LAUNCHER";

    public static bool IsSafeUrl(string? url, out Uri? uri)
    {
        uri = null;
        if (!SecurityNative.ValidateLauncherUrl(url, out _))
        {
            return false;
        }

        return Uri.TryCreate(url, UriKind.Absolute, out uri);
    }

    public static bool TryOpenUrl(string? url)
    {
        if (!IsSafeUrl(url, out Uri? uri) || uri is null)
        {
            RuntimeLog.Warn(LogCategory, $"Blocked attempt to launch unsafe or invalid URL: {url}");
            return false;
        }

        return LaunchValidatedUri(uri);
    }

    public static bool TryOpenUrl(Uri? uri)
    {
        if (!IsSafeUri(uri))
        {
            RuntimeLog.Warn(LogCategory, $"Blocked attempt to launch unsafe URI: {uri}");
            return false;
        }

        return LaunchValidatedUri(uri!);
    }

    internal static bool IsSafeUri(Uri? uri)
    {
        if (uri is not { IsAbsoluteUri: true })
        {
            return false;
        }

        return SecurityNative.ValidateLauncherUrl(uri.OriginalString, out _);
    }

    private static bool LaunchValidatedUri(Uri uri) =>
        LauncherNative.TryOpenUrl(uri.AbsoluteUri, NetworkPrivacy.Current.IsAllowed(NetworkFeature.ExternalLinks));

}
