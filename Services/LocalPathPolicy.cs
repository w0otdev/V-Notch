using VNotch.Interop;

namespace VNotch.Services;

internal static class LocalPathPolicy
{
    internal static bool IsUncPath(string? path) => SecurityNative.LocalPathIsUnc(path);
}
