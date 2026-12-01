using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning the root M14 <c>AppSession</c> runtime in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class VNotchSessionHandle : VNotchSafeHandle
{
    private const int InitialEventBufferBytes = 2048;

    private VNotchSessionHandle()
    {
    }

    internal VNotchSessionHandle(nint handle)
        : base(handle)
    {
    }

    internal static int DestroyRaw(long session) => M14Native.vn_session_destroy(session);

    internal static VNotchSessionHandle Create(
        nint notifyHwnd = 0,
        uint wakeMsg = 0,
        string? language = null,
        string? appVersion = null)
    {
        string? initJson = string.IsNullOrWhiteSpace(language) && string.IsNullOrWhiteSpace(appVersion)
            ? null
            : JsonSerializer.Serialize(new { language, appVersion });

        long rawHandle = M14Native.WithUtf8(initJson, utf8 =>
        {
            var localInit = new M14Native.VnSessionInitPod
            {
                NotifyHwnd = (ulong)(long)notifyHwnd,
                WakeMsg = wakeMsg,
                Reserved = 0,
            };
            long sessionId = 0;
            fixed (byte* pJson = utf8)
            {
                int rc = M14Native.vn_session_create(
                    &localInit,
                    utf8.IsEmpty ? null : pJson,
                    (uint)utf8.Length,
                    &sessionId);
                NativeResult.RequireSuccess(rc, nameof(M14Native.vn_session_create));
            }

            return sessionId;
        });

        return new VNotchSessionHandle(checked((nint)rawHandle));
    }

    internal string DrainEventsJson()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        byte[]? rented = null;
        try
        {
            DangerousAddRef(ref addedRef);
            long session = (long)DangerousGetHandle();
            Span<byte> stackBuf = stackalloc byte[InitialEventBufferBytes];
            fixed (byte* pStack = stackBuf)
            {
                uint written = 0;
                int rc = M14Native.vn_events_drain(session, pStack, (uint)stackBuf.Length, &written);
                if (rc == (int)NativeStatus.Ok)
                {
                    return written == 0 ? "[]" : Encoding.UTF8.GetString(stackBuf[..(int)written]);
                }

                if (rc != (int)NativeStatus.BufferTooSmall || written == 0)
                {
                    NativeResult.RequireSuccess(rc, nameof(M14Native.vn_events_drain));
                    return "[]";
                }

                rented = ArrayPool<byte>.Shared.Rent(checked((int)written));
                fixed (byte* pRented = rented)
                {
                    uint retryWritten = 0;
                    int retryRc = M14Native.vn_events_drain(session, pRented, (uint)rented.Length, &retryWritten);
                    NativeResult.RequireSuccess(retryRc, nameof(M14Native.vn_events_drain));
                    return retryWritten == 0 ? "[]" : Encoding.UTF8.GetString(rented, 0, (int)retryWritten);
                }
            }
        }
        finally
        {
            if (rented is not null)
            {
                ArrayPool<byte>.Shared.Return(rented);
            }

            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal ulong StartInstallJob(string optionsJson)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(optionsJson);
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            long session = (long)DangerousGetHandle();
            return M14Native.WithUtf8(optionsJson, utf8 =>
            {
                ulong jobId = 0;
                fixed (byte* pJson = utf8)
                {
                    int rc = M14Native.vn_setup_execute_install(session, pJson, (uint)utf8.Length, &jobId);
                    NativeResult.RequireSuccess(rc, nameof(M14Native.vn_setup_execute_install));
                }

                return jobId;
            });
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void CancelInstallJob(ulong jobId)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = M14Native.vn_setup_cancel_install((long)DangerousGetHandle(), jobId);
            NativeResult.RequireSuccess(rc, nameof(M14Native.vn_setup_cancel_install));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal M14Native.SetupWizardModelDto BuildSetupWizardModel(bool isUpgrade, bool isAutoUpdate)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            return M14Native.BuildSetupWizardModel((long)DangerousGetHandle(), isUpgrade, isAutoUpdate);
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
        M14Native.vn_session_destroy((long)handle) == (int)NativeStatus.Ok;
}
