using CommunityToolkit.Mvvm.ComponentModel;
using VNotch.Interop;

namespace VNotch.ViewModels;

public partial class TimerViewModel : ObservableObject
{
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(Progress))]
    private TimeSpan _duration = TimeSpan.FromMinutes(25);

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(Progress))]
    private TimeSpan _remaining = TimeSpan.FromMinutes(25);

    [ObservableProperty]
    private bool _isRunning;

    private string _displayText = Format(TimeSpan.FromMinutes(25));

    public string DisplayText => _displayText;

    public double Progress => M05Native.ComputeCountdownProgress(Duration.Ticks, Remaining.Ticks);

    partial void OnDurationChanged(TimeSpan value) => UpdateDisplayText();

    partial void OnRemainingChanged(TimeSpan value) => UpdateDisplayText();

    public void Start()
    {
        if (Remaining <= TimeSpan.Zero)
        {
            Remaining = Duration;
        }

        IsRunning = true;
    }

    public void Pause() => IsRunning = false;

    public void Reset()
    {
        IsRunning = false;
        Remaining = Duration;
    }

    public bool Tick(TimeSpan elapsed)
    {
        if (!IsRunning || elapsed <= TimeSpan.Zero)
        {
            return false;
        }

        Remaining -= elapsed;
        if (Remaining > TimeSpan.Zero)
        {
            return false;
        }

        Remaining = TimeSpan.Zero;
        IsRunning = false;
        return true;
    }

    public bool Adjust(int direction)
    {
        if (IsRunning || direction == 0)
        {
            return false;
        }

        if (!M05Native.TryAdjustCountdownTicks(Duration.Ticks, direction, out long nextTicks))
        {
            return false;
        }

        var next = TimeSpan.FromTicks(nextTicks);
        Duration = next;
        Remaining = next;
        return true;
    }

    public bool SetCustomDuration(TimeSpan time)
    {
        var clamped = TimeSpan.FromTicks(M05Native.ClampCountdownTicks(time.Ticks));
        IsRunning = false;
        Duration = clamped;
        Remaining = clamped;
        return true;
    }

#pragma warning disable S2325
    public bool TryParseCustomTime(string? input, out TimeSpan result)
#pragma warning restore S2325
    {
        if (M05Native.TryParseCountdownDuration(input, out long ticks))
        {
            result = TimeSpan.FromTicks(ticks);
            return true;
        }

        result = TimeSpan.Zero;
        return false;
    }

    internal void ApplySnapshot(TimeSpan duration, TimeSpan remaining, bool isRunning)
    {
        Duration = duration;
        Remaining = remaining;
        IsRunning = isRunning;
    }

    private void UpdateDisplayText()
    {
        string formatted = Format(Remaining);
        if (_displayText != formatted)
        {
            _displayText = formatted;
            OnPropertyChanged(nameof(DisplayText));
        }
    }

    private static string Format(TimeSpan value) => M05Native.FormatCountdownRemaining(value.Ticks);
}
