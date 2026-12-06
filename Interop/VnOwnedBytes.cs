using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// Matches native <c>VnOwnedBytes</c> (<c>#[repr(C)]</c>: 16 bytes on win-x64) for native-allocated byte payloads.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
internal partial struct VnOwnedBytes
{
    internal nint Ptr;
    internal uint Len;
    internal uint Reserved;

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_free_bytes")]
    private static partial int FreeBytesNative(nint ptr, uint len);

    internal readonly unsafe ReadOnlySpan<byte> AsSpan()
    {
        if (Ptr == 0 || Len == 0)
        {
            return ReadOnlySpan<byte>.Empty;
        }

        return new ReadOnlySpan<byte>((void*)Ptr, checked((int)Len));
    }

    internal void Free()
    {
        nint ptr = Ptr;
        uint len = Len;
        Ptr = 0;
        Len = 0;
        Reserved = 0;
        if (ptr == 0 && len == 0)
        {
            return;
        }

        NativeResult.RequireSuccess(FreeBytesNative(ptr, len), "vn_free_bytes");
    }

    internal void FreeBestEffort()
    {
        try
        {
            Free();
        }
        catch
        {
            // Best-effort native cleanup inside finally blocks must not drop subsequent frees or mask exceptions.
        }
    }
}
