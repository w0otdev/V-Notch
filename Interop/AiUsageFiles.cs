using System.IO;
using VNotch.Interop;

namespace VNotch.Services.AiUsage;

/// <summary>
/// Thin facade over native Rust M05 reparse-checked bounded file reads and atomic writes.
/// </summary>
internal static class AiUsageFiles
{
    internal static void CheckPath(string path)
    {
        (int rc, _) = M05Native.RunAiUsageFileOp(0, path);
        if (rc != (int)NativeStatus.Ok)
        {
            throw new IOException("Usage files cannot follow symbolic links or junctions.");
        }
    }

    internal static string Read(string path, int maxBytes)
    {
        (int rc, string content) = M05Native.RunAiUsageFileOp(1, path, null, (uint)Math.Max(0, maxBytes));
        if (rc != (int)NativeStatus.Ok)
        {
            throw new IOException(rc == (int)NativeStatus.LimitExceeded ? "Usage file too large." : "Usage file read failed.");
        }

        return content;
    }

    internal static void WriteAtomic(string path, string content)
    {
        (int rc, _) = M05Native.RunAiUsageFileOp(2, path, content);
        if (rc != (int)NativeStatus.Ok)
        {
            throw new IOException("Atomic usage file write failed.");
        }
    }
}
