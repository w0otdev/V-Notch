using System;
using System.Buffers;
using System.Security.Cryptography;
using System.Text;
using VNotch.Interop;

namespace VNotch.Services;

public static class DataProtection
{
    private const string Prefix = "enc:";
    private const int DpapiCipherEstimatePadding = 512;

    internal static Func<byte[], byte[]> ProtectBytes { get; set; } = DefaultProtectBytes;

    internal static bool HasCustomProtectHook => ProtectBytes != DefaultProtectBytes;

    private static byte[] DefaultProtectBytes(byte[] data) => ProtectBytesNative(data);

    internal static byte[] ProtectBytesNative(ReadOnlySpan<byte> plainBytes) =>
        SecurityNative.ProtectRawBytes(plainBytes);

    internal static byte[] UnprotectBytesNative(ReadOnlySpan<byte> cipherBytes) =>
        SecurityNative.UnprotectRawBytes(cipherBytes);

    public static string Protect(string? plaintext)
    {
        if (string.IsNullOrEmpty(plaintext))
        {
            return string.Empty;
        }

        if (ProtectBytes != DefaultProtectBytes)
        {
            return ProtectWithHook(plaintext);
        }

        int plainByteCount = Encoding.UTF8.GetByteCount(plaintext);
        byte[] plainRented = ArrayPool<byte>.Shared.Rent(plainByteCount);
        byte[] rented = ArrayPool<byte>.Shared.Rent(checked(plainByteCount * 2 + DpapiCipherEstimatePadding));
        try
        {
            int writtenIn = Encoding.UTF8.GetBytes(plaintext.AsSpan(), plainRented);
            int rc = SecurityNative.TryDpapiProtectUtf8(plainRented.AsSpan(0, writtenIn), rented, out uint reqLen);
            if (rc == (int)NativeStatus.BufferTooSmall && reqLen > (uint)rented.Length)
            {
                byte[] grown = ArrayPool<byte>.Shared.Rent(checked((int)reqLen));
                try
                {
                    rc = SecurityNative.TryDpapiProtectUtf8(plainRented.AsSpan(0, writtenIn), grown, out reqLen);
                    if (rc != (int)NativeStatus.Ok)
                    {
                        throw new CryptographicException("DPAPI encryption failed.");
                    }

                    return Encoding.UTF8.GetString(grown.AsSpan(0, checked((int)reqLen)));
                }
                finally
                {
                    CryptographicOperations.ZeroMemory(grown);
                    ArrayPool<byte>.Shared.Return(grown);
                }
            }

            if (rc != (int)NativeStatus.Ok)
            {
                throw new CryptographicException("DPAPI encryption failed.");
            }

            return Encoding.UTF8.GetString(rented.AsSpan(0, checked((int)reqLen)));
        }
        catch (CryptographicException)
        {
            RuntimeLog.Warn("DPAPI", "Protect failed.");
            throw;
        }
        catch (Exception)
        {
            RuntimeLog.Warn("DPAPI", "Protect failed.");
            throw new CryptographicException("DPAPI encryption failed.");
        }
        finally
        {
            CryptographicOperations.ZeroMemory(plainRented);
            CryptographicOperations.ZeroMemory(rented);
            ArrayPool<byte>.Shared.Return(plainRented);
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static string ProtectWithHook(string plaintext)
    {
        byte[] data = Encoding.UTF8.GetBytes(plaintext);
        try
        {
            byte[] encrypted = ProtectBytes(data);
            return Prefix + Convert.ToBase64String(encrypted);
        }
        catch (Exception)
        {
            RuntimeLog.Warn("DPAPI", "Protect failed.");
            throw new CryptographicException("DPAPI encryption failed.");
        }
        finally
        {
            CryptographicOperations.ZeroMemory(data);
        }
    }

    public static string Unprotect(string? stored)
    {
        if (string.IsNullOrEmpty(stored))
        {
            return string.Empty;
        }

        if (!IsEncrypted(stored))
        {
            throw new CryptographicException("Data is not DPAPI-encrypted (missing 'enc:' prefix). Use TryMigrateFromPlaintext for legacy data.");
        }

        int storedByteCount = Encoding.UTF8.GetByteCount(stored);
        byte[] storedRented = ArrayPool<byte>.Shared.Rent(storedByteCount);
        byte[] outRented = ArrayPool<byte>.Shared.Rent(Math.Max(256, storedByteCount));
        try
        {
            int writtenIn = Encoding.UTF8.GetBytes(stored.AsSpan(), storedRented);
            int rc = SecurityNative.TryDpapiUnprotectUtf8(storedRented.AsSpan(0, writtenIn), outRented, out uint reqLen);
            if (rc == (int)NativeStatus.BufferTooSmall && reqLen > (uint)outRented.Length)
            {
                byte[] grown = ArrayPool<byte>.Shared.Rent(checked((int)reqLen));
                try
                {
                    rc = SecurityNative.TryDpapiUnprotectUtf8(storedRented.AsSpan(0, writtenIn), grown, out reqLen);
                    if (rc != (int)NativeStatus.Ok)
                    {
                        throw new CryptographicException("DPAPI decryption failed.");
                    }

                    return Encoding.UTF8.GetString(grown.AsSpan(0, checked((int)reqLen)));
                }
                finally
                {
                    CryptographicOperations.ZeroMemory(grown);
                    ArrayPool<byte>.Shared.Return(grown);
                }
            }

            if (rc != (int)NativeStatus.Ok)
            {
                throw new CryptographicException("DPAPI decryption failed.");
            }

            return Encoding.UTF8.GetString(outRented.AsSpan(0, checked((int)reqLen)));
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("DPAPI", "Unprotect failed.");
            throw new CryptographicException("DPAPI decryption failed.", ex);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(storedRented);
            CryptographicOperations.ZeroMemory(outRented);
            ArrayPool<byte>.Shared.Return(storedRented);
            ArrayPool<byte>.Shared.Return(outRented);
        }
    }

    public static bool IsEncrypted(string? stored) =>
        !string.IsNullOrEmpty(stored) && stored.StartsWith(Prefix, StringComparison.Ordinal);
}
