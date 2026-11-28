using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M04 OS-thread input or foreground hook in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class InputHookSafeHandle : VNotchSafeHandle
{
    private InputHookSafeHandle()
    {
    }

    internal InputHookSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_input_hook_create_keyboard(
        long session,
        byte captureSpotlight,
        out long outHandle,
        out int outWin32Err);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_input_hook_set_spotlight_config(long hookHandle, uint flags);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_input_hook_create_raw_mouse(
        long session,
        out long outHandle,
        out int outWin32Err);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_input_hook_create_foreground(
        long session,
        long notchHwnd,
        uint hideFlags,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_input_hook_set_raw_mouse_excluded_hwnd(
        long hookHandle,
        nint excludedHwnd);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_input_hook_destroy(long hookHandle);

    internal static int DestroyRaw(long hookHandle) => vn_input_hook_destroy(hookHandle);

    internal static InputHookSafeHandle CreateKeyboard(long session, bool captureSpotlight, out int win32Error)
    {
        int rc = vn_input_hook_create_keyboard(
            session,
            captureSpotlight ? (byte)1 : (byte)0,
            out long rawHandle,
            out win32Error);
        NativeResult.RequireSuccess(rc, nameof(vn_input_hook_create_keyboard));
        return new InputHookSafeHandle(checked((nint)rawHandle));
    }

    internal static bool TryCreateKeyboard(
        long session,
        bool captureSpotlight,
        out InputHookSafeHandle? handle,
        out int win32Error)
    {
        int rc = vn_input_hook_create_keyboard(
            session,
            captureSpotlight ? (byte)1 : (byte)0,
            out long rawHandle,
            out win32Error);
        if (rc == (int)NativeStatus.Ok && rawHandle != 0)
        {
            handle = new InputHookSafeHandle(checked((nint)rawHandle));
            return true;
        }

        handle = null;
        return false;
    }

    internal static InputHookSafeHandle CreateRawMouse(long session, out int win32Error)
    {
        int rc = vn_input_hook_create_raw_mouse(session, out long rawHandle, out win32Error);
        NativeResult.RequireSuccess(rc, nameof(vn_input_hook_create_raw_mouse));
        return new InputHookSafeHandle(checked((nint)rawHandle));
    }

    internal static bool TryCreateRawMouse(
        long session,
        out InputHookSafeHandle? handle,
        out int win32Error)
    {
        int rc = vn_input_hook_create_raw_mouse(session, out long rawHandle, out win32Error);
        if (rc == (int)NativeStatus.Ok && rawHandle != 0)
        {
            handle = new InputHookSafeHandle(checked((nint)rawHandle));
            return true;
        }

        handle = null;
        return false;
    }

    internal static InputHookSafeHandle CreateForeground(long session, nint notchHwnd, uint hideFlags)
    {
        int rc = vn_input_hook_create_foreground(session, notchHwnd, hideFlags, out long rawHandle);
        NativeResult.RequireSuccess(rc, nameof(vn_input_hook_create_foreground));
        return new InputHookSafeHandle(checked((nint)rawHandle));
    }

    internal static bool TryCreateForeground(
        long session,
        nint notchHwnd,
        uint hideFlags,
        out InputHookSafeHandle? handle)
    {
        int rc = vn_input_hook_create_foreground(session, notchHwnd, hideFlags, out long rawHandle);
        if (rc == (int)NativeStatus.Ok && rawHandle != 0)
        {
            handle = new InputHookSafeHandle(checked((nint)rawHandle));
            return true;
        }

        handle = null;
        return false;
    }

    internal void SetSpotlightConfig(uint flags)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_input_hook_set_spotlight_config((long)DangerousGetHandle(), flags);
            NativeResult.RequireSuccess(rc, nameof(vn_input_hook_set_spotlight_config));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal static int SetRawMouseExcludedHwndRaw(long hookHandle, nint excludedHwnd) =>
        vn_input_hook_set_raw_mouse_excluded_hwnd(hookHandle, excludedHwnd);

    internal void SetRawMouseExcludedHwnd(nint excludedHwnd)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_input_hook_set_raw_mouse_excluded_hwnd((long)DangerousGetHandle(), excludedHwnd);
            NativeResult.RequireSuccess(rc, nameof(vn_input_hook_set_raw_mouse_excluded_hwnd));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() => vn_input_hook_destroy((long)handle) == (int)NativeStatus.Ok;
}
