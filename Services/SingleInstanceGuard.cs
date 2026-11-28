using System.Security.Principal;
using VNotch.Interop;

namespace VNotch.Services;

public sealed class SingleInstanceGuard : IDisposable
{
    private SingleInstanceSafeHandle? _handle;
    private bool _ownsMutex;
    private bool _disposed;

    public string MutexName { get; }

    public bool IsOwned => _ownsMutex;

    public SingleInstanceGuard(string mutexName) => MutexName = mutexName;

    internal static string GetCurrentUserMutexName()
    {
        using var identity = WindowsIdentity.GetCurrent();
        var sid = identity.User?.Value ?? throw new InvalidOperationException("The current user SID is unavailable.");
        return $@"Local\VNotch_SingleInstance_{sid}";
    }

    public bool TryAcquire()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        _handle?.Dispose();
        (_handle, _ownsMutex) = SingleInstanceSafeHandle.Acquire(MutexName, waitForRestartMs: 0);
        return _ownsMutex;
    }

    public bool TryWaitForPreviousInstance(TimeSpan timeout)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_handle is null or { IsInvalid: true } or { IsClosed: true })
        {
            return false;
        }

        uint timeoutMs = timeout <= TimeSpan.Zero
            ? 0u
            : (uint)Math.Min(uint.MaxValue, (long)timeout.TotalMilliseconds);
        if (!_handle.Wait(timeoutMs))
        {
            return false;
        }

        _ownsMutex = true;
        return true;
    }

    public void Release()
    {
        if (_handle == null)
        {
            return;
        }

        _handle.Dispose();
        _handle = null;
        _ownsMutex = false;
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        Release();
        _disposed = true;
    }
}
