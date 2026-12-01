using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M04 Windows single-instance named mutex in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class SingleInstanceSafeHandle : VNotchSafeHandle
{
    private const int NameStackThreshold = 256;

    private SingleInstanceSafeHandle()
    {
    }

    internal SingleInstanceSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_single_instance_acquire(
        PlatformShellNative.VnSingleInstanceAcquireReq* req,
        out long outHandle,
        out byte outIsOwner);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_single_instance_wait(
        long handle,
        uint timeoutMs,
        out byte outAcquired);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_single_instance_destroy(long handle);

    internal static int DestroyRaw(long handle) => vn_single_instance_destroy(handle);

    internal static (SingleInstanceSafeHandle Handle, bool IsOwner) Acquire(string? mutexName, uint waitForRestartMs)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = string.IsNullOrEmpty(mutexName)
                ? ReadOnlySpan<byte>.Empty
                : PlatformShellNative.EncodeUtf8(mutexName, stackalloc byte[NameStackThreshold], out rented);
            fixed (byte* pName = utf8)
            {
                PlatformShellNative.VnSingleInstanceAcquireReq req = new()
                {
                    MutexNameUtf8 = utf8.IsEmpty ? 0 : (nint)pName,
                    NameLen = (uint)utf8.Length,
                    WaitForRestartMs = waitForRestartMs,
                };
                int rc = vn_single_instance_acquire(&req, out long rawHandle, out byte isOwner);
                NativeResult.RequireSuccess(rc, nameof(vn_single_instance_acquire));
                return (new SingleInstanceSafeHandle(checked((nint)rawHandle)), isOwner != 0);
            }
        }
        finally
        {
            PlatformShellNative.ReturnBuffer(rented);
        }
    }

    internal bool Wait(uint timeoutMs)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_single_instance_wait((long)DangerousGetHandle(), timeoutMs, out byte acquired);
            NativeResult.RequireSuccess(rc, nameof(vn_single_instance_wait));
            return acquired != 0;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() => vn_single_instance_destroy((long)handle) == (int)NativeStatus.Ok;
}
