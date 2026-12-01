using VNotch.Interop;

namespace VNotch.Services;

internal static class ProcessNameResolver
{
    internal static string? TryGetName(uint processId)
    {
        var (name, _) = TryGetNameAndExecutable(processId);
        return name.Length == 0 ? null : name;
    }

    internal static (string Name, string Executable) TryGetNameAndExecutable(uint processId)
    {
        if (processId == 0)
        {
            return (string.Empty, string.Empty);
        }

        return PlatformShellNative.ResolveProcessNameAndExec(processId) ?? (string.Empty, string.Empty);
    }
}
