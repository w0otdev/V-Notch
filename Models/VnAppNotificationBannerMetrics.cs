namespace VNotch.Models;

internal struct VnAppNotificationBannerMetrics
{
    public double TargetWidth;
    public double TargetHeight;
    public double TargetCornerRadius;
    public int MorphDurationMs;
    public int ContentFadeMs;
    public int DismissDurationMs;
    public byte HasBody;
    public byte IsMultilineBody;
}
