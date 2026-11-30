namespace VNotch.Services;

public struct UiProgressFrame
{
    public TimeSpan Position { get; set; }
    public TimeSpan Duration { get; set; }
    public bool ShowIndeterminate { get; set; }
    public ProgressState State { get; set; }
    public bool DurationJustChanged { get; set; }
}
