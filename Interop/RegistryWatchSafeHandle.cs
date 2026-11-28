using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M04 Win32 registry change watcher in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class RegistryWatchSafeHandle : VNotchSafeHandle
{
    private const int SubkeyStackThreshold = 512;

    private RegistryWatchSafeHandle()
    {
    }

    internal RegistryWatchSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_registry_watch_create_utf8(
        PlatformShellNative.VnRegistryWatchCreateRequest* req,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_registry_watch_consume(long handle, out byte outChanged);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_registry_watch_destroy(long handle);

    internal static int DestroyRaw(long handle) => vn_registry_watch_destroy(handle);

    internal static RegistryWatchSafeHandle Create(uint hiveId, string subkey, long session = 0, ulong watchTag = 0)
    {
        ArgumentException.ThrowIfNullOrEmpty(subkey);
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> utf8 = PlatformShellNative.EncodeUtf8(
                subkey,
                stackalloc byte[SubkeyStackThreshold],
                out rented);
            fixed (byte* pSubkey = utf8)
            {
                PlatformShellNative.VnRegistryWatchCreateRequest req = new()
                {
                    SubkeyUtf8 = (nint)pSubkey,
                    Session = session,
                    WatchTag = watchTag,
                    HiveId = hiveId,
                    SubkeyLen = (uint)utf8.Length,
                };
                NativeResult.RequireSuccess(
                    vn_registry_watch_create_utf8(&req, out long rawHandle),
                    nameof(vn_registry_watch_create_utf8));
                return new RegistryWatchSafeHandle(checked((nint)rawHandle));
            }
        }
        finally
        {
            PlatformShellNative.ReturnBuffer(rented);
        }
    }

    internal bool ConsumeChanged()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_registry_watch_consume((long)DangerousGetHandle(), out byte changed);
            NativeResult.RequireSuccess(rc, nameof(vn_registry_watch_consume));
            return changed != 0;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() => vn_registry_watch_destroy((long)handle) == (int)NativeStatus.Ok;
}
