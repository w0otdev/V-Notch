using VNotch.Interop;

namespace VNotch.Presenters;

public static class CalendarScrollMath
{
    static CalendarScrollMath()
    {
        M05Native.VnCalendarGeometryPod geom = M05Native.GetCalendarGeometry();
        TotalDays = geom.TotalDays;
        CellWidth = geom.CellWidth;
        HighlightDiameter = geom.HighlightDiameter;
    }

    public static int TotalDays { get; }

    public static int TodayIndex => TotalDays / 2;

    public static double CellWidth { get; }

    public static double HighlightDiameter { get; }

    public static int ClampIndex(int idx) => M05Native.ClampCalendarIndex(idx);

    public static int GetCenterIndexFromStripX(double stripX) =>
        M05Native.GetCalendarCenterIndexFromStripX(stripX);

    public static double GetHighlightXForIndex(int centerIdx) =>
        M05Native.GetCalendarHighlightX(centerIdx);

    public static double GetStripXForIndex(int centerIdx) =>
        M05Native.GetCalendarStripX(centerIdx);

    public static ScrollStepResult ComputeScrollStep(double accumulator, int delta, int currentCenterIdx)
    {
        M05Native.VnCalendarScrollResultPod res = M05Native.ComputeCalendarScrollStep(
            new M05Native.VnCalendarScrollRequest
            {
                Accumulator = accumulator,
                Delta = delta,
                CurrentCenterIdx = currentCenterIdx,
            });
        return new ScrollStepResult(res.Remaining, res.NewIdx, res.OldIdx, res.StepCount);
    }
}

public readonly record struct ScrollStepResult(
    double ResultAccumulator,
    int NewCenterIdx,
    int OldCenterIdx,
    int StepCount)
{
    public bool HasStep => StepCount > 0;

    public bool IndexChanged => NewCenterIdx != OldCenterIdx;

    public int MovedCells => Math.Abs(NewCenterIdx - OldCenterIdx);
}
