using System;
using System.IO;
using VNotch.Interop;

namespace VNotch.Services;

internal static class AppPaths
{
    internal const string DirectoryName = "V-Notch";
    internal const string LegacyDirectoryName = "VNotch";

    internal static string LocalAppDataRoot => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        DirectoryName);

    internal static string LegacyLocalAppDataRoot => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        LegacyDirectoryName);

    internal static string RoamingAppDataRoot => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
        DirectoryName);

    internal static void MigrateLegacyLocalData(string? localAppData = null)
    {
        string parent = Path.GetFullPath(
            localAppData ?? Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
        NativeResult.RequireSuccess(
            SecurityNative.MigrateLegacyLocalData(parent),
            nameof(SecurityNative.MigrateLegacyLocalData));
    }
}
