using System;
using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Threading.Tasks;

namespace VNotch.Services;

internal static partial class AppProcessShutdown
{
    private const uint WmClose = 0x0010;
    private const int GracefulShutdownSeconds = 8;

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static unsafe partial bool EnumWindows(delegate* unmanaged[Stdcall]<nint, nint, int> callback, nint parameter);

    [LibraryImport("user32.dll")]
    private static partial uint GetWindowThreadProcessId(nint window, out uint processId);

    [LibraryImport("user32.dll", EntryPoint = "PostMessageW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool PostMessage(nint window, uint message, nint wParam, nint lParam);

    internal static async Task StopAsync(Process process)
    {
        if (process.HasExited)
        {
            return;
        }

        if (!process.CloseMainWindow())
        {
            PostCloseToProcessWindows(process.Id);
        }

        // Abort setup rather than kill an app that may still be flushing user data.
        await process.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(GracefulShutdownSeconds)).ConfigureAwait(false);
    }

    private static unsafe void PostCloseToProcessWindows(int processId) =>
        _ = EnumWindows(&OnEnumWindow, processId);

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvStdcall)])]
    private static int OnEnumWindow(nint window, nint targetProcessId)
    {
        _ = GetWindowThreadProcessId(window, out uint owner);
        if (owner == (uint)targetProcessId)
        {
            _ = PostMessage(window, WmClose, 0, 0);
        }

        return 1;
    }
}
