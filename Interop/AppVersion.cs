using System;
using System.Reflection;
using VNotch.Interop;

namespace VNotch.Services;

public static class AppVersion
{
    public static string Current { get; } = Resolve(
        typeof(AppVersion).Assembly.GetName().Version,
        typeof(AppVersion).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion);

    public static string UserAgent { get; } = $"V-Notch/{Current} (https://github.com/w0otdev/V-Notch)";

    internal static string Resolve(Version? assemblyVersion, string? informationalVersion) =>
        SecurityNative.ResolveAppVersion(assemblyVersion, informationalVersion);
}
