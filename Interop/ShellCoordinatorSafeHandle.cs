using System.Runtime.InteropServices;

namespace VNotch.Interop;

/// <summary>
/// SafeHandle owning a native M04 <c>ShellCoordinator</c> handle in <c>vnotch_rust.dll</c>.
/// </summary>
internal sealed unsafe partial class ShellCoordinatorSafeHandle : VNotchSafeHandle
{
    private ShellCoordinatorSafeHandle()
    {
    }

    internal ShellCoordinatorSafeHandle(nint handle)
        : base(handle)
    {
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_coordinator_create(long session, out long outCoord);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_coordinator_destroy(long coord);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_coordinator_dispatch(
        long coord,
        PlatformShellNative.VnShellDispatchRequest* req,
        PlatformShellNative.VnTransitionPlanPod* outPlan,
        PlatformShellNative.VnTransitionSnapshotPod* outSnapshot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_coordinator_snapshot(
        long coord,
        PlatformShellNative.VnTransitionSnapshotPod* outSnapshot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_compact_pill_command(
        long coord,
        PlatformShellNative.VnCompactPillRequest* req,
        PlatformShellNative.VnCompactPillOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_hover_configure(
        long coord,
        PlatformShellNative.VnHoverConfigureRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_step_hover(
        long coord,
        PlatformShellNative.VnHoverStepRequest* req,
        PlatformShellNative.VnHoverStepOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_step_idle_hide(
        long coord,
        PlatformShellNative.VnIdleHideStepRequest* req,
        PlatformShellNative.VnIdleHideStepOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_shell_eval_fullscreen(
        long coord,
        PlatformShellNative.VnFullscreenEvalRequest* req,
        PlatformShellNative.VnFullscreenEvalOut* outRes);

    internal static int DestroyRaw(long coord) => vn_shell_coordinator_destroy(coord);

    internal static int ConfigureHoverRaw(long coord, PlatformShellNative.VnHoverConfigureRequest req) =>
        vn_shell_hover_configure(coord, &req);

    internal static ShellCoordinatorSafeHandle Create(long session = 0)
    {
        NativeResult.RequireSuccess(
            vn_shell_coordinator_create(session, out long rawHandle),
            nameof(vn_shell_coordinator_create));
        return new ShellCoordinatorSafeHandle(checked((nint)rawHandle));
    }

    internal PlatformShellNative.VnTransitionSnapshotPod Dispatch(
        PlatformShellNative.VnShellDispatchRequest request,
        out PlatformShellNative.VnTransitionPlanPod plan)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            PlatformShellNative.VnTransitionPlanPod outPlan = default;
            PlatformShellNative.VnTransitionSnapshotPod outSnap = default;
            int rc = vn_shell_coordinator_dispatch(
                (long)DangerousGetHandle(),
                &request,
                &outPlan,
                &outSnap);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_coordinator_dispatch));
            plan = outPlan;
            return outSnap;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal PlatformShellNative.VnTransitionSnapshotPod GetSnapshot()
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            PlatformShellNative.VnTransitionSnapshotPod outSnap = default;
            int rc = vn_shell_coordinator_snapshot((long)DangerousGetHandle(), &outSnap);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_coordinator_snapshot));
            return outSnap;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal PlatformShellNative.VnCompactPillOut ExecuteCompactPillCommand(
        PlatformShellNative.VnCompactPillRequest request)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            PlatformShellNative.VnCompactPillOut outRes = default;
            int rc = vn_shell_compact_pill_command((long)DangerousGetHandle(), &request, &outRes);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_compact_pill_command));
            return outRes;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal void ConfigureHover(PlatformShellNative.VnHoverConfigureRequest request)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            int rc = vn_shell_hover_configure((long)DangerousGetHandle(), &request);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_hover_configure));
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal PlatformShellNative.VnHoverStepOut StepHover(
        PlatformShellNative.VnHoverStepRequest request)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            PlatformShellNative.VnHoverStepOut outRes = default;
            int rc = vn_shell_step_hover((long)DangerousGetHandle(), &request, &outRes);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_step_hover));
            return outRes;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal PlatformShellNative.VnIdleHideStepOut StepIdleHide(
        PlatformShellNative.VnIdleHideStepRequest request)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            PlatformShellNative.VnIdleHideStepOut outRes = default;
            int rc = vn_shell_step_idle_hide((long)DangerousGetHandle(), &request, &outRes);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_step_idle_hide));
            return outRes;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    internal PlatformShellNative.VnFullscreenEvalOut EvaluateFullscreen(
        PlatformShellNative.VnFullscreenEvalRequest request)
    {
        ObjectDisposedException.ThrowIf(IsClosed || IsInvalid, this);
        bool addedRef = false;
        try
        {
            DangerousAddRef(ref addedRef);
            PlatformShellNative.VnFullscreenEvalOut outRes = default;
            int rc = vn_shell_eval_fullscreen((long)DangerousGetHandle(), &request, &outRes);
            NativeResult.RequireSuccess(rc, nameof(vn_shell_eval_fullscreen));
            return outRes;
        }
        finally
        {
            if (addedRef)
            {
                DangerousRelease();
            }
        }
    }

    protected override bool ReleaseHandle() => vn_shell_coordinator_destroy((long)handle) == (int)NativeStatus.Ok;
}
