using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native <c>OrbSequence</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class VnOrbSequenceSafeHandle : VNotchSafeHandle
{
    private VnOrbSequenceSafeHandle()
    {
    }

    internal VnOrbSequenceSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_create(byte hasSeed, int seed, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_clone(long handle, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_next(long handle, out uint outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_destroy(long handle);

    internal static VnOrbSequenceSafeHandle Create(int? seed = null)
    {
        NativeResult.RequireSuccess(
            vn_orb_sequence_create(seed.HasValue ? (byte)1 : (byte)0, seed ?? 0, out long rawHandle),
            nameof(vn_orb_sequence_create));
        return new VnOrbSequenceSafeHandle(checked((nint)rawHandle));
    }

    internal VnOrbSequenceSafeHandle Clone()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_orb_sequence_clone((long)DangerousGetHandle(), out long clonedHandle),
                nameof(vn_orb_sequence_clone));
            return new VnOrbSequenceSafeHandle(checked((nint)clonedHandle));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal uint Next()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            NativeResult.RequireSuccess(
                vn_orb_sequence_next((long)DangerousGetHandle(), out uint state),
                nameof(vn_orb_sequence_next));
            return state;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() =>
        vn_orb_sequence_destroy((long)handle) == (int)NativeStatus.Ok;
}
