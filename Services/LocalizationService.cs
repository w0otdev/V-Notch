using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Threading;
using VNotch.Interop;

namespace VNotch.Services;

public static class Loc
{
    private const string FallbackLanguage = "en";
    internal const long MaxExternalLocaleFileBytes = 2 * 1024 * 1024;

    private static readonly object _sync = new();
    private static readonly List<string> _externalDirs =
    [
        Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "Locales"),
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "V-Notch", "Locales")
    ];

    private static readonly LocaleSafeHandle _handle = LocaleSafeHandle.Create(_externalDirs);
    private static volatile string _currentLanguage = FallbackLanguage;
    private static volatile CultureInfo _currentCulture = CultureInfo.GetCultureInfo("en-US");

    public static string CurrentLanguage => _currentLanguage;

    public static event Action? LanguageChanged;

    public static void PrewarmTranslationIndex() =>
        ThreadPool.QueueUserWorkItem(static _ =>
        {
            try
            {
                _ = _handle.FindTranslations("a");
            }
            catch
            {
                // Best-effort prewarm; the next lookup retries automatically.
            }
        });

    public static void ReleaseTranslationIndex()
    {
        // Reverse translation index is managed and evicted inside Rust LocaleService.
    }

    public static void SetLanguage(string language)
    {
        ArgumentNullException.ThrowIfNull(language);

        string previous;
        string next;
        lock (_sync)
        {
            previous = _currentLanguage;
            next = _handle.ResolveCanonicalLanguage(language);
            string cultureTag = _handle.SetLanguage(next);
            _currentLanguage = next;
            _currentCulture = ResolveCultureInfo(cultureTag);
        }

        if (!string.Equals(previous, next, StringComparison.OrdinalIgnoreCase))
        {
            LanguageChanged?.Invoke();
        }
    }

    public static CultureInfo GetCulture() => _currentCulture;

    public static List<(string Code, string Name)> GetAvailableLanguages() =>
        _handle.GetAvailableLanguages();

    public static string Get(string key) => _handle.Get(key);

    public static string Get(string key, params object[] args)
    {
        string template = Get(key);
        try
        {
            return string.Format(GetCulture(), template, args);
        }
        catch
        {
            return template;
        }
    }

    public static List<string> GetAllTranslations(string text) =>
        _handle.FindTranslations(text);

    internal static void DiscoverExternalDirectory(string dir)
    {
        if (string.IsNullOrWhiteSpace(dir) || !VNotch.Interop.DesktopMaintenanceNative.DirectoryExists(dir))
        {
            return;
        }

        lock (_sync)
        {
            foreach (string existing in _externalDirs)
            {
                if (string.Equals(existing, dir, StringComparison.OrdinalIgnoreCase))
                {
                    return;
                }
            }

            _externalDirs.Add(dir);
            _handle.DiscoverDirectory(dir);
            string active = _handle.ResolveCanonicalLanguage(_currentLanguage);
            string cultureTag = _handle.SetLanguage(active);
            _currentLanguage = active;
            _currentCulture = ResolveCultureInfo(cultureTag);
        }
    }

    internal static bool IsValidExternalLocaleFile(string filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath))
        {
            return false;
        }

        try
        {
            var info = new FileInfo(filePath);
            return info.Exists && info.Length > 0 && info.Length <= MaxExternalLocaleFileBytes;
        }
        catch
        {
            return false;
        }
    }

    internal static IReadOnlyCollection<string> GetKeys(string language) =>
        _handle.GetKeys(language);

    private static CultureInfo ResolveCultureInfo(string cultureTag)
    {
        if (!string.IsNullOrWhiteSpace(cultureTag))
        {
            try
            {
                return CultureInfo.GetCultureInfo(cultureTag);
            }
            catch
            {
                // Fall back to en-US when an external community file specifies an invalid culture tag.
            }
        }

        return CultureInfo.GetCultureInfo("en-US");
    }
}
