using System.ComponentModel;
using System.IO;
using VNotch.Interop;

namespace VNotch.Services;

public sealed unsafe class WindowsStartupManager : IStartupManager
{
    private const int PathStackThreshold = 512;

    public bool IsAutoStartEnabled() =>
        PlatformShellNative.vn_startup_is_enabled(out byte enabled) == (int)NativeStatus.Ok && enabled != 0;

    public void SetAutoStart(bool enable)
    {
        string exePath = enable
            ? (Environment.ProcessPath ?? Path.Combine(AppContext.BaseDirectory, "V-Notch.exe"))
            : string.Empty;

        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = enable
                ? PlatformShellNative.EncodeUtf8(exePath, stackalloc byte[PathStackThreshold], out rented)
                : ReadOnlySpan<byte>.Empty;

            fixed (byte* pExe = utf8)
            {
                int status = PlatformShellNative.vn_startup_set_enabled_utf8(
                    enable ? (byte)1 : (byte)0,
                    utf8.IsEmpty ? null : pExe,
                    (uint)utf8.Length,
                    out int win32Err);
                EnsureChangeSucceeded(status, win32Err);
            }
        }
        finally
        {
            PlatformShellNative.ReturnBuffer(rented);
        }
    }

    internal static void EnsureChangeSucceeded(int status, int win32Error)
    {
        if (win32Error != 0)
        {
            throw new Win32Exception(win32Error);
        }

        if (status != 0)
        {
            throw new InvalidOperationException($"Startup settings failed (native status {status}).");
        }
    }
}
