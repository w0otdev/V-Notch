using VNotch.Interop;

namespace VNotch.Services;

internal static class StartupGreeting
{
    internal static bool UsesVietnamese(string? language) =>
        language != null && PlatformShellNative.EvaluateStartupGreetingPolicy(language).UsesVietnamese;

    internal static bool UsesEnglishHandwriting(string? language) =>
        language == null || PlatformShellNative.EvaluateStartupGreetingPolicy(language).UsesEnglishHandwriting;
}
