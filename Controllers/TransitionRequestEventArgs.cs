using VNotch.Models;

namespace VNotch.Controllers;

public sealed class TransitionRequestEventArgs : EventArgs
{
    public long TransitionId { get; }
    public NotchView FromView { get; }
    public NotchShapeState FromShape { get; }
    public NotchView TargetView { get; }
    public NotchShapeState TargetShape { get; }
    public string Reason { get; }

    public TransitionRequestEventArgs(
        long transitionId,
        NotchView fromView,
        NotchView targetView,
        NotchShapeState targetShape,
        string reason,
        NotchShapeState fromShape)
    {
        TransitionId = transitionId;
        FromView = fromView;
        FromShape = fromShape;
        TargetView = targetView;
        TargetShape = targetShape;
        Reason = reason;
    }
}
