using System.IO;
using VNotch.Interop;

namespace VNotch.Services;

internal static class SafeFileDeletion
{
    private const uint ModeFile = 0;
    private const uint ModeDirectory = 1;
    private const uint ModeShortcutDirectory = 2;

    internal static bool IsBlockedReparseTag(uint reparseTag) =>
        SecurityNative.IsBlockedReparseTag(reparseTag);

    internal static bool HasBlockedReparsePoint(string current) =>
        string.IsNullOrWhiteSpace(current)
        || SecurityNative.IsDriveRoot(current)
        || !SecurityNative.TryInspectDeletePath(current, GetAllowedUncRoots(), out uint flags)
        || (flags & SecurityNative.SafeDeleteFlagBlockedReparse) != 0;

    internal static bool PathsOverlap(string first, string second) =>
        SecurityNative.PathsOverlap(first, second);

    internal static void ValidatePath(string path)
    {
        if (!SecurityNative.TryInspectDeletePath(path, GetAllowedUncRoots(), out uint flags)
            || (flags & SecurityNative.SafeDeleteFlagValid) == 0)
        {
            throw new IOException("Refusing deletion at an unsafe path.");
        }
    }

    internal static void DeleteFile(string path) => ExecuteDelete(path, ModeFile);

    internal static void DeleteDirectory(string path) => ExecuteDelete(path, ModeDirectory);

    internal static void DeleteShortcutDirectory(string path) => ExecuteDelete(path, ModeShortcutDirectory);

    private static void ExecuteDelete(string path, uint mode)
    {
        if (string.IsNullOrWhiteSpace(path))
        {
            throw new IOException("Refusing deletion at an unsafe path.");
        }

        int rc = SecurityNative.TrySafeDeletePath(path, GetAllowedUncRoots(), mode);
        if (rc != (int)NativeStatus.Ok)
        {
            throw new IOException($"Refusing deletion at an unsafe path (status={rc}).");
        }
    }

    private static string[] GetAllowedUncRoots() =>
        [AppPaths.RoamingAppDataRoot, AppPaths.LocalAppDataRoot, AppPaths.LegacyLocalAppDataRoot];
}
