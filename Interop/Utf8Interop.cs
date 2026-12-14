using System.Buffers;
using System.Text;

namespace VNotch.Interop;

internal static class Utf8Interop
{
    internal const int StackThreshold = 256;

    internal delegate T Utf8Func<out T>(ReadOnlySpan<byte> utf8);

    internal delegate T Utf8PairFunc<out T>(ReadOnlySpan<byte> firstUtf8, ReadOnlySpan<byte> secondUtf8);

    internal delegate T Utf8QuadFunc<out T>(
        ReadOnlySpan<byte> s0Utf8,
        ReadOnlySpan<byte> s1Utf8,
        ReadOnlySpan<byte> s2Utf8,
        ReadOnlySpan<byte> s3Utf8);

    internal static ReadOnlySpan<byte> Encode(string? text, Span<byte> stackBuffer, out byte[]? rented) =>
        Encode(text is null ? ReadOnlySpan<char>.Empty : text.AsSpan(), stackBuffer, out rented);

    internal static ReadOnlySpan<byte> Encode(ReadOnlySpan<char> text, Span<byte> stackBuffer, out byte[]? rented)
    {
        if (text.IsEmpty)
        {
            rented = null;
            return ReadOnlySpan<byte>.Empty;
        }

        int maxBytes = Encoding.UTF8.GetMaxByteCount(text.Length);
        if (maxBytes <= stackBuffer.Length)
        {
            rented = null;
            int len = Encoding.UTF8.GetBytes(text, stackBuffer);
            return stackBuffer[..len];
        }

        rented = ArrayPool<byte>.Shared.Rent(maxBytes);
        int written = Encoding.UTF8.GetBytes(text, rented);
        return rented.AsSpan(0, written);
    }

    internal static void ReturnBuffer(byte[]? rented)
    {
        if (rented is not null)
        {
            Array.Clear(rented, 0, rented.Length);
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    internal static string CopyOwnedAndFree(ref VnOwnedBytes owned)
    {
        try
        {
            ReadOnlySpan<byte> span = owned.AsSpan();
            return span.IsEmpty ? string.Empty : Encoding.UTF8.GetString(span);
        }
        finally
        {
            owned.Free();
        }
    }

    internal static T WithUtf8<T>(string? text, Utf8Func<T> callback)
    {
        byte[]? rented = null;
        try
        {
            ReadOnlySpan<byte> buf = Encode(text, stackalloc byte[StackThreshold], out rented);
            return callback(buf);
        }
        finally
        {
            ReturnBuffer(rented);
        }
    }

    internal static T WithUtf8Pair<T>(string? first, string? second, Utf8PairFunc<T> callback)
    {
        byte[]? r0 = null;
        byte[]? r1 = null;
        try
        {
            ReadOnlySpan<byte> b0 = Encode(first, stackalloc byte[StackThreshold], out r0);
            ReadOnlySpan<byte> b1 = Encode(second, stackalloc byte[StackThreshold], out r1);
            return callback(b0, b1);
        }
        finally
        {
            ReturnBuffer(r0);
            ReturnBuffer(r1);
        }
    }

    internal static T WithUtf8Quad<T>(
        string? s0,
        string? s1,
        string? s2,
        string? s3,
        Utf8QuadFunc<T> callback)
    {
        byte[]? r0 = null;
        byte[]? r1 = null;
        byte[]? r2 = null;
        byte[]? r3 = null;
        try
        {
            ReadOnlySpan<byte> b0 = Encode(s0, stackalloc byte[StackThreshold], out r0);
            ReadOnlySpan<byte> b1 = Encode(s1, stackalloc byte[StackThreshold], out r1);
            ReadOnlySpan<byte> b2 = Encode(s2, stackalloc byte[StackThreshold], out r2);
            ReadOnlySpan<byte> b3 = Encode(s3, stackalloc byte[StackThreshold], out r3);
            return callback(b0, b1, b2, b3);
        }
        finally
        {
            ReturnBuffer(r0);
            ReturnBuffer(r1);
            ReturnBuffer(r2);
            ReturnBuffer(r3);
        }
    }
}
