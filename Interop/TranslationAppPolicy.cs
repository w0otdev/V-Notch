using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Translation;

internal sealed unsafe class TranslationAppPolicy
{
    private sealed record Rules(bool IgnoreFullscreen, HashSet<string> ExcludedApps);

    private Rules _rules = new(true, new HashSet<string>(StringComparer.OrdinalIgnoreCase));

    internal void Configure(NotchSettings settings) => Volatile.Write(
        ref _rules,
        new Rules(settings.TranslationIgnoreFullscreen, ParseApps(settings.TranslationExcludedApps)));

    internal static HashSet<string> ParseApps(string? apps)
    {
        var result = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        if (string.IsNullOrEmpty(apps))
        {
            return result;
        }

        string joined = M11Native.WithUtf8(apps, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_app_parse_joined_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });

        AddJoinedLines(joined.AsSpan(), result);
        return result;
    }

    private static bool IsProtectedSystemProcess(string normalizedName) =>
        string.Equals(normalizedName, "LogonUI", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(normalizedName, "CredentialUIBroker", StringComparison.OrdinalIgnoreCase) ||
        string.Equals(normalizedName, "LockApp", StringComparison.OrdinalIgnoreCase);

    internal static bool ShouldBlock(
        bool ignoreFullscreen,
        bool fullscreen,
        IEnumerable<string> apps,
        string processName)
    {
        if (ignoreFullscreen && fullscreen)
        {
            return true;
        }

        string normalized = NormalizeName(processName);
        return IsProtectedSystemProcess(normalized) ||
            apps.Contains(normalized, StringComparer.OrdinalIgnoreCase);
    }

    internal bool IsBlocked(IntPtr window)
    {
        if (window == IntPtr.Zero)
        {
            return true;
        }

        Rules rules = Volatile.Read(ref _rules);
        bool fullscreen = rules.IgnoreFullscreen && FullscreenDetector.IsForegroundWindowFullscreen(window, IntPtr.Zero);
        string name = !fullscreen ? FullscreenDetector.TryGetProcessName(window) : string.Empty;
        return ShouldBlock(rules.IgnoreFullscreen, fullscreen, rules.ExcludedApps, name);
    }

    private static string NormalizeName(string name)
    {
        if (string.IsNullOrEmpty(name))
        {
            return string.Empty;
        }

        return M11Native.WithUtf8(name, utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_translation_app_normalize_name_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return name;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });
    }

    private static void AddJoinedLines(ReadOnlySpan<char> joined, HashSet<string> target)
    {
        while (!joined.IsEmpty)
        {
            int nl = joined.IndexOf('\n');
            if (nl < 0)
            {
                target.Add(new string(joined));
                break;
            }

            if (nl > 0)
            {
                target.Add(new string(joined[..nl]));
            }

            joined = joined[(nl + 1)..];
        }
    }
}
