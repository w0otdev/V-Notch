using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using VNotch.Services;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native <c>RuntimeLogEngine</c> instance in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed partial class RuntimeLogSafeHandle : VNotchSafeHandle
{
    private const uint DefaultShutdownTimeoutMs = 2000;
    private const int StackScrubBufferBytes = 1024;
    private int _disposedOrDestroyed;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnRuntimeLogCreateRequest
    {
        internal nint LogPathUtf8;
        internal uint PathLen;
        internal int MinLevel;
        internal uint Flags;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnRuntimeLogWriteRequest
    {
        internal nint CatUtf8;
        internal nint MsgUtf8;
        internal nint OutScrubbedBuf;
        internal int Level;
        internal uint CatLen;
        internal uint MsgLen;
        internal uint ScrubbedCap;
    }

    private RuntimeLogSafeHandle()
    {
    }

    internal RuntimeLogSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_log_create(
        VnRuntimeLogCreateRequest* req,
        out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_log_destroy(long handle, uint timeoutMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_log_write(
        long handle,
        VnRuntimeLogWriteRequest* req,
        uint* outScrubbedLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_log_flush(long handle, uint timeoutMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_log_set_level(long handle, int minLevel, byte diskEnabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_log_clear(
        long handle,
        byte* crashPathUtf8,
        uint crashLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_diagnostic_log_try_capture(
        ref long stateWindowAndCount,
        long tickCountMs,
        out byte outCaptured);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_runtime_log_should_forward(
        uint level,
        out byte outForward);

    internal static int DestroyRaw(long handle, uint timeoutMs = DefaultShutdownTimeoutMs) =>
        vn_log_destroy(handle, timeoutMs);

    internal static bool ShouldForwardLevel(LogLevel level) =>
        vn_runtime_log_should_forward((uint)level, out byte forward) == (int)NativeStatus.Ok
        && forward != 0;

    internal static bool TryCaptureDiagnosticLog(ref long stateWindowAndCount, long tickCountMs) =>
        vn_diagnostic_log_try_capture(ref stateWindowAndCount, tickCountMs, out byte captured) == (int)NativeStatus.Ok
        && captured != 0;

    internal static unsafe RuntimeLogSafeHandle Create(string logPath, LogLevel minLevel, bool forceRotate)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(logPath);
        byte[] pathBytes = Encoding.UTF8.GetBytes(logPath);
        fixed (byte* pPath = pathBytes)
        {
            var req = new VnRuntimeLogCreateRequest
            {
                LogPathUtf8 = (nint)pPath,
                PathLen = (uint)pathBytes.Length,
                MinLevel = (int)minLevel,
                Flags = forceRotate ? 1u : 0u,
                Pad0 = 0
            };
            NativeResult.RequireSuccess(vn_log_create(&req, out long rawHandle), nameof(vn_log_create));
            return new RuntimeLogSafeHandle(checked((nint)rawHandle));
        }
    }

    internal unsafe bool Write(LogLevel level, string category, string message, bool returnScrubbed, out string scrubbedMessage)
    {
        scrubbedMessage = string.Empty;
        if (IsClosed || IsInvalid)
        {
            return false;
        }

        bool addedRef = false;
        byte[]? rentedCat = null;
        byte[]? rentedMsg = null;
        try
        {
            DangerousAddRef(ref addedRef);
            long rawHandle = (long)DangerousGetHandle();
            int maxCat = string.IsNullOrEmpty(category) ? 0 : Encoding.UTF8.GetMaxByteCount(category.Length);
            int maxMsg = string.IsNullOrEmpty(message) ? 0 : Encoding.UTF8.GetMaxByteCount(message.Length);
            Span<byte> catBuf = maxCat <= 128
                ? stackalloc byte[128]
                : (rentedCat = ArrayPool<byte>.Shared.Rent(maxCat));
            Span<byte> msgBuf = maxMsg <= 512
                ? stackalloc byte[512]
                : (rentedMsg = ArrayPool<byte>.Shared.Rent(maxMsg));
            ReadOnlySpan<byte> catSpan = maxCat == 0 ? [] : catBuf[..Encoding.UTF8.GetBytes(category, catBuf)];
            ReadOnlySpan<byte> msgSpan = maxMsg == 0 ? [] : msgBuf[..Encoding.UTF8.GetBytes(message, msgBuf)];
            return returnScrubbed
                ? WriteAndReadScrubbed(rawHandle, level, catSpan, msgSpan, out scrubbedMessage)
                : WriteFireAndForget(rawHandle, level, catSpan, msgSpan);
        }
        catch (ObjectDisposedException)
        {
            return false;
        }
        finally
        {
            if (rentedMsg is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedMsg);
            }

            if (rentedCat is not null)
            {
                ArrayPool<byte>.Shared.Return(rentedCat);
            }

            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    private static unsafe bool WriteFireAndForget(long rawHandle, LogLevel level, ReadOnlySpan<byte> catBytes, ReadOnlySpan<byte> msgBytes)
    {
        fixed (byte* pCat = catBytes)
        fixed (byte* pMsg = msgBytes)
        {
            byte dummy = 0;
            var req = new VnRuntimeLogWriteRequest
            {
                CatUtf8 = catBytes.Length == 0 ? (nint)(&dummy) : (nint)pCat,
                MsgUtf8 = msgBytes.Length == 0 ? (nint)(&dummy) : (nint)pMsg,
                OutScrubbedBuf = 0,
                Level = (int)level,
                CatLen = (uint)catBytes.Length,
                MsgLen = (uint)msgBytes.Length,
                ScrubbedCap = 0
            };
            return vn_log_write(rawHandle, &req, null) == (int)NativeStatus.Ok;
        }
    }

    private static unsafe bool WriteAndReadScrubbed(
        long rawHandle,
        LogLevel level,
        ReadOnlySpan<byte> catBytes,
        ReadOnlySpan<byte> msgBytes,
        out string scrubbedMessage)
    {
        scrubbedMessage = string.Empty;
        int initialCap = Math.Max(StackScrubBufferBytes, msgBytes.Length + 64);
        byte[]? rented = initialCap > StackScrubBufferBytes ? ArrayPool<byte>.Shared.Rent(initialCap) : null;
        try
        {
            Span<byte> outBuf = rented is not null ? rented : stackalloc byte[StackScrubBufferBytes];
            fixed (byte* pCat = catBytes)
            fixed (byte* pMsg = msgBytes)
            fixed (byte* pOut = outBuf)
            {
                byte dummy = 0;
                uint outLen = 0;
                var req = new VnRuntimeLogWriteRequest
                {
                    CatUtf8 = catBytes.Length == 0 ? (nint)(&dummy) : (nint)pCat,
                    MsgUtf8 = msgBytes.Length == 0 ? (nint)(&dummy) : (nint)pMsg,
                    OutScrubbedBuf = (nint)pOut,
                    Level = (int)level,
                    CatLen = (uint)catBytes.Length,
                    MsgLen = (uint)msgBytes.Length,
                    ScrubbedCap = (uint)outBuf.Length
                };
                int rc = vn_log_write(rawHandle, &req, &outLen);
                if (rc == (int)NativeStatus.BufferTooSmall && outLen > (uint)outBuf.Length)
                {
                    byte[] grown = ArrayPool<byte>.Shared.Rent(checked((int)outLen));
                    try
                    {
                        fixed (byte* pGrown = grown)
                        {
                            req.OutScrubbedBuf = (nint)pGrown;
                            req.ScrubbedCap = (uint)grown.Length;
                            rc = vn_log_write(rawHandle, &req, &outLen);
                            if (rc == (int)NativeStatus.Ok && outLen > 0)
                            {
                                scrubbedMessage = Encoding.UTF8.GetString(grown.AsSpan(0, (int)outLen));
                            }

                            return rc == (int)NativeStatus.Ok;
                        }
                    }
                    finally
                    {
                        ArrayPool<byte>.Shared.Return(grown);
                    }
                }

                if (rc == (int)NativeStatus.Ok && outLen > 0)
                {
                    scrubbedMessage = Encoding.UTF8.GetString(outBuf[..(int)outLen]);
                }

                return rc == (int)NativeStatus.Ok;
            }
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }
        }
    }

    internal bool Flush(uint timeoutMs = DefaultShutdownTimeoutMs)
    {
        if (IsClosed || IsInvalid)
        {
            return false;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return vn_log_flush((long)DangerousGetHandle(), timeoutMs) == (int)NativeStatus.Ok;
        }
        catch (ObjectDisposedException)
        {
            return false;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void SetLevel(LogLevel minLevel, bool diskEnabled)
    {
        if (IsClosed || IsInvalid)
        {
            return;
        }

        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            _ = vn_log_set_level((long)DangerousGetHandle(), (int)minLevel, diskEnabled ? (byte)1 : (byte)0);
        }
        catch (ObjectDisposedException)
        {
            // Ignore races during concurrent shutdown.
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal unsafe bool Clear(string? crashPath)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            byte[] crashBytes = string.IsNullOrEmpty(crashPath) ? [] : Encoding.UTF8.GetBytes(crashPath);
            fixed (byte* pCrash = crashBytes)
            {
                return vn_log_clear(
                    (long)DangerousGetHandle(),
                    crashBytes.Length == 0 ? null : pCrash,
                    (uint)crashBytes.Length) == (int)NativeStatus.Ok;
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

    internal bool ShutdownAndDispose(uint timeoutMs)
    {
        if (Interlocked.Exchange(ref _disposedOrDestroyed, 1) != 0 || IsClosed || IsInvalid)
        {
            Dispose();
            return true;
        }

        nint rawHandle = DangerousGetHandle();
        SetHandleAsInvalid();
        bool ok = vn_log_destroy((long)rawHandle, timeoutMs) == (int)NativeStatus.Ok;
        Dispose();
        return ok;
    }

    protected override bool ReleaseHandle()
    {
        if (Interlocked.Exchange(ref _disposedOrDestroyed, 1) != 0)
        {
            return true;
        }

        return vn_log_destroy((long)handle, DefaultShutdownTimeoutMs) == (int)NativeStatus.Ok;
    }
}
