using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch.Controllers;

public sealed class NotchTransitionCoordinator : INotchNavigation, IDisposable
{
    private const string LogTag = "NOTCH-COORDINATOR";
    private const uint OpRequestView = 0;
    private const uint OpCompleteTransition = 1;
    private const uint OpCancelTransition = 2;
    private const uint OpBeginSpotlight = 3;
    private const uint OpCompleteSpotlight = 4;
    private const uint OpNotifyCountdown = 5;
    private const uint OpForceState = 6;
    private const uint OpSetEffectivelyVisible = 7;
    private const uint OpNextGeneration = 8;

    private readonly object _lock = new();
    private readonly ShellCoordinatorSafeHandle _coordinator = ShellCoordinatorSafeHandle.Create();
    private bool _isDisposed;
    private NotchTransitionSnapshot? _snapshot;

    // The private handle changes only through dispatch. Even a rejected request
    // can update deferred countdown state, so publish every returned snapshot.
    private (NotchTransitionSnapshot Snapshot, bool Won) DispatchLocked(
        PlatformShellNative.VnShellDispatchRequest request,
        out PlatformShellNative.VnTransitionPlanPod plan)
    {
        var result = _coordinator.Dispatch(request, out plan);
        _snapshot = ToManagedSnapshot(result);
        return (_snapshot, result.Won != 0);
    }

    private NotchTransitionSnapshot SnapshotLocked =>
        _snapshot ??= ToManagedSnapshot(_coordinator.GetSnapshot());

    public Func<NotchView, string, bool>? CanInitiateTransition { get; set; }

    public event EventHandler<NotchTransitionSnapshot>? StateChanged;
    public event EventHandler<TransitionRequestEventArgs>? TransitionRequested;

    public NotchTransitionSnapshot Snapshot
    {
        get
        {
            lock (_lock)
            {
                if (_isDisposed)
                {
                    return new NotchTransitionSnapshot(
                        NotchView.Compact,
                        NotchView.Compact,
                        NotchShapeState.Collapsed,
                        0,
                        false,
                        DisplayOwnership.Notch,
                        NotchView.Compact,
                        false,
                        true);
                }

                return SnapshotLocked;
            }
        }
    }

    public NotchView CurrentView => Snapshot.CurrentView;

    public NotchView TargetView => Snapshot.TargetView;

    public NotchShapeState ShapeState => Snapshot.ShapeState;

    public bool IsExpanded =>
        ShapeState is NotchShapeState.Expanded
            or NotchShapeState.Expanding
            or NotchShapeState.MusicExpanded
            or NotchShapeState.MusicExpanding;

    public bool IsTransitionActive => Snapshot.IsTransitionActive;

    public long ActiveTransitionId => Snapshot.ActiveTransitionId;

    public DisplayOwnership Ownership => Snapshot.Ownership;

    public bool RequestView(NotchView target, string reason, bool isMusic = false)
    {
        TransitionRequestEventArgs? requestArgs = null;
        NotchTransitionSnapshot? newSnapshot = null;

        lock (_lock)
        {
            if (_isDisposed)
            {
                RuntimeLog.Warn(LogTag, $"RequestView({target}) rejected: coordinator is disposed");
                return false;
            }

            if (CanInitiateTransition != null && !CanInitiateTransition(target, reason))
            {
                RuntimeLog.Debug(LogTag, () => $"RequestView({target}) rejected by CanInitiateTransition predicate ({reason})");
                return false;
            }

            bool isCountdownFlag = SnapshotLocked.Ownership == DisplayOwnership.Spotlight
                ? target == NotchView.Timer && reason.Contains("Countdown", StringComparison.OrdinalIgnoreCase)
                : string.Equals(reason, "CountdownCompletion", StringComparison.OrdinalIgnoreCase);

            uint flags = (isMusic ? 1u : 0u) | (isCountdownFlag ? 2u : 0u);
            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpRequestView,
                Flags = flags,
                View = (int)target,
                Shape = 0,
                IdArg = 0
            }, out var plan);

            if (!result.Won || plan.ShouldDispatch == 0)
            {
                return false;
            }

            requestArgs = ToEventArgs(plan, reason);
            newSnapshot = result.Snapshot;
        }

        RuntimeLog.Log(LogTag, $"Transition #{requestArgs.TransitionId} requested: {requestArgs.FromView} -> {requestArgs.TargetView} (Shape: {requestArgs.TargetShape}, Reason: {requestArgs.Reason})");
        StateChanged?.Invoke(this, newSnapshot);

        lock (_lock)
        {
            if (_isDisposed)
            {
                return false;
            }

            var current = SnapshotLocked;
            if (!current.IsTransitionActive || current.ActiveTransitionId != requestArgs.TransitionId)
            {
                return false;
            }
        }

        TransitionRequested?.Invoke(this, requestArgs);
        return true;
    }

    public bool RequestCollapse(string reason, bool isMusic = false) =>
        RequestView(NotchView.Compact, reason, isMusic);

    public long BeginSpotlightHandoff(string reason)
    {
        long sessionId;
        NotchTransitionSnapshot newSnapshot;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return 0;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpBeginSpotlight
            }, out var plan);
            sessionId = plan.TransitionId;
            newSnapshot = result.Snapshot;
        }

        RuntimeLog.Log(LogTag, $"Spotlight handoff session #{sessionId} started ({reason})");
        StateChanged?.Invoke(this, newSnapshot);
        return sessionId;
    }

    public void CompleteSpotlightHandoff(long sessionId, bool restorePreviousView = false)
    {
        NotchTransitionSnapshot? newSnapshot = null;
        TransitionRequestEventArgs? pendingRequest = null;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpCompleteSpotlight,
                IdArg = sessionId,
                Flags = restorePreviousView ? 1u : 0u
            }, out var plan);

            if (!result.Won)
            {
                RuntimeLog.Warn(LogTag, $"CompleteSpotlightHandoff rejected: session #{sessionId}");
                return;
            }

            newSnapshot = result.Snapshot;
            if (plan.ShouldDispatch != 0)
            {
                string followUpReason = plan.IsDeferredCountdown != 0
                    ? "CountdownCompletion"
                    : "SpotlightHandoffRestoration";
                if (CanInitiateTransition != null && !CanInitiateTransition((NotchView)plan.TargetView, followUpReason))
                {
                    var cancelled = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
                    {
                        Op = OpCancelTransition,
                        IdArg = plan.TransitionId
                    }, out _);
                    newSnapshot = cancelled.Snapshot;
                }
                else
                {
                    pendingRequest = ToEventArgs(plan, followUpReason);
                }
            }
        }

        RuntimeLog.Log(LogTag, $"Spotlight handoff session #{sessionId} completed");
        StateChanged?.Invoke(this, newSnapshot);
        DispatchFollowUpIfStillActive(pendingRequest);
    }

    public long NextGeneration()
    {
        lock (_lock)
        {
            if (_isDisposed)
            {
                return 0;
            }

            DispatchLocked(new PlatformShellNative.VnShellDispatchRequest { Op = OpNextGeneration }, out var plan);
            return plan.TransitionId;
        }
    }

    public void NotifyCountdownCompleted()
    {
        NotchTransitionSnapshot? newSnapshot = null;
        TransitionRequestEventArgs? requestArgs = null;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpNotifyCountdown
            }, out var plan);

            if (!result.Won || plan.ShouldDispatch == 0)
            {
                return;
            }

            if (CanInitiateTransition != null && !CanInitiateTransition((NotchView)plan.TargetView, "CountdownCompletion"))
            {
                _ = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
                {
                    Op = OpCancelTransition,
                    IdArg = plan.TransitionId
                }, out _);
                return;
            }

            newSnapshot = result.Snapshot;
            requestArgs = ToEventArgs(plan, "CountdownCompletion");
        }

        StateChanged?.Invoke(this, newSnapshot);
        DispatchFollowUpIfStillActive(requestArgs);
    }

    public void CompleteTransition(long transitionId)
    {
        NotchTransitionSnapshot? newSnapshot = null;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpCompleteTransition,
                IdArg = transitionId
            }, out _);
            if (!result.Won)
            {
                RuntimeLog.Debug(LogTag, () => $"CompleteTransition ignored for stale transition #{transitionId}");
                return;
            }

            newSnapshot = result.Snapshot;
        }

        RuntimeLog.Log(LogTag, $"Transition #{transitionId} completed: View={newSnapshot.CurrentView}, Shape={newSnapshot.ShapeState}");
        StateChanged?.Invoke(this, newSnapshot);
    }

    public void CancelTransition(long transitionId, string reason)
    {
        NotchTransitionSnapshot? newSnapshot = null;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpCancelTransition,
                IdArg = transitionId
            }, out _);
            if (!result.Won)
            {
                RuntimeLog.Debug(LogTag, () => $"CancelTransition ignored for stale transition #{transitionId}");
                return;
            }

            newSnapshot = result.Snapshot;
        }

        RuntimeLog.Log(LogTag, $"Transition #{transitionId} canceled: {reason}");
        StateChanged?.Invoke(this, newSnapshot);
    }

    public void ForceState(NotchView view, NotchShapeState shape, string reason)
    {
        NotchTransitionSnapshot newSnapshot;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpForceState,
                View = (int)view,
                Shape = (int)shape
            }, out _);
            newSnapshot = result.Snapshot;
        }

        RuntimeLog.Warn(LogTag, $"ForceState: View={view}, Shape={shape} ({reason})");
        StateChanged?.Invoke(this, newSnapshot);
    }

    public void SetEffectivelyVisible(bool isVisible, string reason)
    {
        NotchTransitionSnapshot? newSnapshot = null;

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var result = DispatchLocked(new PlatformShellNative.VnShellDispatchRequest
            {
                Op = OpSetEffectivelyVisible,
                Flags = isVisible ? 1u : 0u
            }, out _);
            if (!result.Won)
            {
                return;
            }

            newSnapshot = result.Snapshot;
        }

        RuntimeLog.Log(LogTag, $"Visibility changed to {isVisible} ({reason})");
        StateChanged?.Invoke(this, newSnapshot);
    }

    public void Dispose()
    {
        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            _isDisposed = true;
            _coordinator.Dispose();
        }
    }

    private void DispatchFollowUpIfStillActive(TransitionRequestEventArgs? requestArgs)
    {
        if (requestArgs == null)
        {
            return;
        }

        lock (_lock)
        {
            if (_isDisposed)
            {
                return;
            }

            var current = SnapshotLocked;
            if (!current.IsTransitionActive || current.ActiveTransitionId != requestArgs.TransitionId)
            {
                return;
            }
        }

        TransitionRequested?.Invoke(this, requestArgs);
    }

    private static TransitionRequestEventArgs ToEventArgs(
        PlatformShellNative.VnTransitionPlanPod plan,
        string reason) =>
        new(
            plan.TransitionId,
            (NotchView)plan.FromView,
            (NotchView)plan.TargetView,
            (NotchShapeState)plan.TargetShape,
            reason,
            (NotchShapeState)plan.FromShape);

    private static NotchTransitionSnapshot ToManagedSnapshot(PlatformShellNative.VnTransitionSnapshotPod pod) =>
        new(
            (NotchView)pod.CurrentView,
            (NotchView)pod.TargetView,
            (NotchShapeState)pod.ShapeState,
            pod.ActiveTransitionId,
            pod.IsTransitionActive != 0,
            (DisplayOwnership)pod.Ownership,
            (NotchView)pod.RestoreViewOnSpotlight,
            pod.HasPendingCountdown != 0,
            pod.IsEffectivelyVisible != 0);
}
