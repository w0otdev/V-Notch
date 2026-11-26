using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// Canonical base <see cref="SafeHandle"/> for native V-Notch opaque handles.
/// </summary>
internal abstract class VNotchSafeHandle : SafeHandle
{
    protected VNotchSafeHandle()
        : base(IntPtr.Zero, ownsHandle: true)
    {
    }

    protected VNotchSafeHandle(nint existingHandle)
        : base(IntPtr.Zero, ownsHandle: true) => SetHandle(existingHandle);

    public override bool IsInvalid => handle == IntPtr.Zero || handle == new IntPtr(-1);
}
