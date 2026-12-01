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

    protected T WithHandle<T>(Func<long, T> action)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            nint raw = DangerousGetHandle();
            ObjectDisposedException.ThrowIf(raw == IntPtr.Zero || raw == new IntPtr(-1), this);
            return action((long)raw);
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected void WithHandle(Action<long> action) =>
        WithHandle(raw =>
        {
            action(raw);
            return true;
        });
}
