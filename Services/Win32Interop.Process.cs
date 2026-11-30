using System.Buffers;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using VNotch.Interop;

namespace VNotch.Services;

// Process, registry, file and trust queries. Native side: Rust vnotch-ffi (m04/win32_abi.rs, m03/updater_abi.rs).
internal static unsafe partial class Win32Interop
{
    [StructLayout(LayoutKind.Sequential)]
    internal struct VnProcessEntry
    {
        public uint ProcessId;
        public uint ParentProcessId;
        public fixed char ExecutableFile[260];
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSendMessageTimeoutRequest
    {
        public long Hwnd;
        public long WParam;
        public long LParam;
        public uint Message;
        public uint Flags;
        public uint TimeoutMs;
        public uint Pad0;
    }

    [LibraryImport(NativeDll, EntryPoint = "vn_process_image_path_equals_utf8")]
    private static partial int NativeProcessImagePathEquals(
        uint processId,
        ReadOnlySpan<byte> expectedUtf8,
        uint expectedLen,
        out byte equal);

    [LibraryImport(NativeDll, EntryPoint = "vn_process_app_user_model_id_equals_utf8")]
    private static partial int NativeProcessAppUserModelIdEquals(
        long processHandle,
        ReadOnlySpan<byte> expectedUtf8,
        uint expectedLen,
        out byte equal);

    [LibraryImport(NativeDll, EntryPoint = "vn_file_create_delete_on_close_utf8")]
    private static partial int NativeFileCreateDeleteOnClose(
        ReadOnlySpan<byte> pathUtf8,
        uint pathLen,
        out long handle,
        out int lastError);

    [LibraryImport(NativeDll, EntryPoint = "vn_update_verify_authenticode_utf8")]
    private static partial int NativeVerifyAuthenticode(
        ReadOnlySpan<byte> pathUtf8,
        uint pathLen,
        out byte trusted);

    [LibraryImport(NativeDll, EntryPoint = "vn_win32_find_window_utf8")]
    private static partial int NativeFindWindow(
        ReadOnlySpan<byte> classUtf8,
        uint classLen,
        out long hwnd);

    [LibraryImport(NativeDll, EntryPoint = "vn_win32_send_message_timeout_v2")]
    private static partial int NativeSendMessageTimeout(
        in VnSendMessageTimeoutRequest req,
        out long result,
        out int lastError);

    /// <summary>Captures every process (id 0 excluded). Returns the number of entries copied into <paramref name="buffer"/>; total is the live count.</summary>
    internal static int CaptureProcessSnapshot(VnProcessEntry[] buffer, out int total)
    {
        total = 0;
        fixed (VnProcessEntry* pinned = buffer)
            return PlatformShellNative.vn_process_snapshot(pinned, buffer.Length, out int written, out total) == 0 ? written : 0;
    }

    /// <summary>True when the process image path equals <paramref name="expectedPath"/> (ordinal, ignore case).</summary>
    internal static bool ProcessImagePathEquals(uint processId, string expectedPath)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(expectedPath, stackalloc byte[512], out rented);
            return NativeProcessImagePathEquals(processId, utf8, (uint)utf8.Length, out byte equal) == 0 && equal != 0;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static bool ProcessAppUserModelIdEquals(IntPtr processHandle, string expected)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(expected, stackalloc byte[256], out rented);
            return NativeProcessAppUserModelIdEquals(processHandle, utf8, (uint)utf8.Length, out byte equal) == 0 && equal != 0;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    /// <summary>CREATE_NEW read handle that deletes the file once every handle is closed; null on failure (last error set).</summary>
    internal static SafeFileHandle? CreateDeleteOnCloseFile(string path)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(path, stackalloc byte[512], out rented);
            if (NativeFileCreateDeleteOnClose(utf8, (uint)utf8.Length, out long handle, out int lastError) == 0)
                return new SafeFileHandle((IntPtr)handle, ownsHandle: true);
            Marshal.SetLastPInvokeError(lastError);
            return null;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static bool HasValidAuthenticodeSignature(string path)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(path, stackalloc byte[512], out rented);
            return NativeVerifyAuthenticode(utf8, (uint)utf8.Length, out byte trusted) == 0 && trusted != 0;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    public static IntPtr FindWindow(string className)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(className, stackalloc byte[256], out rented);
            return NativeFindWindow(utf8, (uint)utf8.Length, out long hwnd) == 0 ? (IntPtr)hwnd : IntPtr.Zero;
        }
        finally
        {
            if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
        }
    }

    /// <summary>SendMessageTimeoutW; returns non-zero when the message was delivered.</summary>
    public static IntPtr SendMessageTimeout(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam, uint flags, uint timeout, out IntPtr result)
    {
        var req = new VnSendMessageTimeoutRequest
        {
            Hwnd = hwnd,
            WParam = wParam,
            LParam = lParam,
            Message = message,
            Flags = flags,
            TimeoutMs = timeout
        };
        int status = NativeSendMessageTimeout(in req, out long raw, out int lastError);
        result = (IntPtr)raw;
        if (status == 0) return (IntPtr)1;
        Marshal.SetLastPInvokeError(lastError);
        return IntPtr.Zero;
    }
}
