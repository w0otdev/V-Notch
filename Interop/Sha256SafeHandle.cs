using System.Runtime.InteropServices;
using System.Text;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native streaming SHA-256 hasher instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class Sha256SafeHandle : VNotchSafeHandle
{
    private Sha256SafeHandle()
    {
    }

    internal Sha256SafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sec_sha256_create(out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_sha256_update(
        long handle,
        byte* dataPtr,
        uint dataLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sec_sha256_finish_hex(
        long handle,
        out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_sec_sha256_destroy(long handle);

    internal static int DestroyRaw(long handle) => vn_sec_sha256_destroy(handle);

    internal static Sha256SafeHandle Create()
    {
        NativeResult.RequireSuccess(vn_sec_sha256_create(out long rawHandle), nameof(vn_sec_sha256_create));
        return new Sha256SafeHandle(checked((nint)rawHandle));
    }

    internal unsafe void Update(ReadOnlySpan<byte> data)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            byte dummy = 0;
            fixed (byte* pData = data)
            {
                byte* ptr = data.IsEmpty ? &dummy : pData;
                int rc = vn_sec_sha256_update((long)DangerousGetHandle(), ptr, (uint)data.Length);
                NativeResult.RequireSuccess(rc, nameof(vn_sec_sha256_update));
            }
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal string FinishHex()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        VnOwnedBytes owned = default;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_sec_sha256_finish_hex((long)DangerousGetHandle(), out owned);
            NativeResult.RequireSuccess(rc, nameof(vn_sec_sha256_finish_hex));
            return owned.Len > 0 ? Encoding.UTF8.GetString(owned.AsSpan()) : string.Empty;
        }
        finally
        {
            owned.Free();
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() =>
        vn_sec_sha256_destroy((long)handle) == (int)NativeStatus.Ok;
}
