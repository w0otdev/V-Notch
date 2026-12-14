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
    private static volatile Dictionary<string, string> _templates = new(StringComparer.Ordinal);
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
            catch (Exception ex)
            {
                // Best-effort prewarm; the next lookup retries automatically.
                RuntimeLog.Debug("LOC", $"Translation index prewarm skipped: {ex.GetType().Name}");
            }
        });

    public static void ReleaseTranslationIndex() => _handle.ReleaseTranslationIndex();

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
            _templates = new Dictionary<string, string>(StringComparer.Ordinal);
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

    public static string Get(string key)
    {
        if (_templates.TryGetValue(key, out var template)) return template;

        lock (_sync)
        {
            var current = _templates;
            if (current.TryGetValue(key, out template)) return template;
            template = _handle.Get(key);
            // Bound retained text even when keys come from community locales.
            if (current.Count < 2048 && key.Length <= 128 && template.Length <= 2048 && template != key)
            {
                var updated = new Dictionary<string, string>(current, StringComparer.Ordinal)
                {
                    [key] = template
                };
                _templates = updated;
            }
            return template;
        }
    }

    public static string Get(string key, params object[] args)
    {
        string template = Get(key);
        try
        {
            return string.Format(GetCulture(), template, args);
        }
        catch (FormatException ex)
        {
            RuntimeLog.Warn("LOC", $"Invalid localization format for key '{key}': {ex.Message}");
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
            _templates = new Dictionary<string, string>(StringComparer.Ordinal);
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
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or NotSupportedException or ArgumentException or System.Security.SecurityException)
        {
            RuntimeLog.Debug("LOC", $"External locale file rejected ('{filePath}'): {ex.GetType().Name}");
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
            catch (CultureNotFoundException ex)
            {
                // Fall back to en-US when an external community file specifies an invalid culture tag.
                RuntimeLog.Debug("LOC", $"Invalid culture tag '{cultureTag}', falling back to en-US: {ex.Message}");
            }
        }

        return CultureInfo.GetCultureInfo("en-US");
    }
}
