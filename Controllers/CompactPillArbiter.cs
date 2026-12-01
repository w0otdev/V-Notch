using VNotch.Interop;

namespace VNotch.Controllers;

public sealed class CompactPillArbiter : IDisposable
{
    private const uint OpTryAcquire = 0;
    private const uint OpRelease = 1;
    private const uint OpForceClear = 2;
    private const uint OpCanRestoreMedia = 3;

    private readonly object _gate = new();
    private readonly ShellCoordinatorSafeHandle _coordinator = ShellCoordinatorSafeHandle.Create();
    private CompactPillSlot _lastWinningSlot = CompactPillSlot.None;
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
                return QueryStateLocked(0, out _).Rev;
            }
        }
    }

    public CompactPillSlot ActiveSlot
    {
        get
        {
            lock (_gate)
            {
                QueryStateLocked(0, out var slot);
                return slot;
            }
        }
    }

    public int ActiveToken
    {
        get
        {
            lock (_gate)
            {
                return QueryStateLocked(0, out _).Token;
            }
        }
    }

    public bool CanRestoreMedia(long revision)
    {
        lock (_gate)
        {
            return QueryStateLocked(revision, out _).Ok != 0;
        }
    }

    public bool IsActive(CompactPillSlot slot)
    {
        lock (_gate)
        {
            QueryStateLocked(0, out var activeSlot);
            return activeSlot == slot;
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
            QueryStateLocked(0, out var activeSlot);
            return activeSlot == CompactPillSlot.None || (int)slot >= (int)activeSlot;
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
                Op = OpTryAcquire,
                SlotOrToken = (int)slot
            });
            bool won = result.Ok != 0;
            if (won)
            {
                _lastWinningSlot = slot;
            }

            return new AcquireResult(won, (CompactPillSlot)result.Preempted, result.Token);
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
            var result = _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                ExpectedRev = 0,
                Op = OpRelease,
                SlotOrToken = token
            });
            if (result.Token == 0)
            {
                _lastWinningSlot = CompactPillSlot.None;
            }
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
                Op = OpForceClear,
                SlotOrToken = 0
            });
            _lastWinningSlot = CompactPillSlot.None;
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
            return token == QueryStateLocked(0, out _).Token;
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

    private PlatformShellNative.VnCompactPillOut QueryStateLocked(long expectedRevision, out CompactPillSlot activeSlot)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        var result = _coordinator.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
        {
            ExpectedRev = expectedRevision,
            Op = OpCanRestoreMedia,
            SlotOrToken = 0
        });
        if (result.Token == 0)
        {
            _lastWinningSlot = CompactPillSlot.None;
            activeSlot = CompactPillSlot.None;
        }
        else
        {
            activeSlot = _lastWinningSlot;
        }

        return result;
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
