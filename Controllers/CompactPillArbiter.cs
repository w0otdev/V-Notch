using VNotch.Interop;

namespace VNotch.Controllers;

public sealed class CompactPillArbiter : IDisposable
{
    private readonly object _gate = new();
    private readonly ShellCoordinatorSafeHandle _coordinator = ShellCoordinatorSafeHandle.Create();
    private bool _disposed;

    internal bool IsDisposed
    {
        get
        {
            lock (_gate)
            {
                return _disposed;
            }
        }
    }

    public long Revision
    {
        get
        {
            lock (_gate)
            {
                return QueryStateLocked(0).Rev;
            }
        }
    }

    public CompactPillSlot ActiveSlot
    {
        get
        {
            lock (_gate)
            {
                return (CompactPillSlot)QueryStateLocked(0).ActiveSlot;
            }
        }
    }

    public int ActiveToken
    {
        get
        {
            lock (_gate)
            {
                return QueryStateLocked(0).Token;
            }
        }
    }

    public bool CanRestoreMedia(long revision)
    {
        lock (_gate)
        {
            return QueryStateLocked(revision).Ok != 0;
        }
    }

    public bool IsActive(CompactPillSlot slot)
    {
        lock (_gate)
        {
            return (CompactPillSlot)QueryStateLocked(0).ActiveSlot == slot;
        }
    }

    public bool CanAcquire(CompactPillSlot slot)
    {
        if (slot == CompactPillSlot.None)
        {
            return false;
        }

        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            var result = _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                ExpectedRev = 0,
                Op = PlatformShellNative.CompactPillOpCanAcquire,
                SlotOrToken = (int)slot
            });
            return result.Ok != 0;
        }
    }

    public AcquireResult TryAcquire(CompactPillSlot slot)
    {
        if (slot == CompactPillSlot.None)
        {
            return new AcquireResult(false, CompactPillSlot.None, 0);
        }

        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            var result = _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                ExpectedRev = 0,
                Op = PlatformShellNative.CompactPillOpTryAcquire,
                SlotOrToken = (int)slot
            });
            return new AcquireResult(result.Ok != 0, (CompactPillSlot)result.Preempted, result.Token);
        }
    }

    public void Release(int token)
    {
        if (token == 0)
        {
            return;
        }

        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _ = _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                ExpectedRev = 0,
                Op = PlatformShellNative.CompactPillOpRelease,
                SlotOrToken = token
            });
        }
    }

    public void ForceClear()
    {
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _ = _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                ExpectedRev = 0,
                Op = PlatformShellNative.CompactPillOpForceClear,
                SlotOrToken = 0
            });
        }
    }

    public bool IsTokenCurrent(int token)
    {
        if (token == 0)
        {
            return false;
        }

        lock (_gate)
        {
            return token == QueryStateLocked(0).Token;
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _coordinator.Dispose();
        }
    }

    private PlatformShellNative.VnCompactPillOut QueryStateLocked(long expectedRevision)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        return _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
        {
            ExpectedRev = expectedRevision,
            Op = PlatformShellNative.CompactPillOpCanRestoreMedia,
            SlotOrToken = 0
        });
    }

    public readonly struct AcquireResult
    {
        public AcquireResult(bool won, CompactPillSlot preempted, int token)
        {
            Won = won;
            Preempted = preempted;
            Token = token;
        }

        public bool Won { get; }

        public CompactPillSlot Preempted { get; }

        public int Token { get; }
    }
}
