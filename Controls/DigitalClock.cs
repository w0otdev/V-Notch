using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using VNotch.Services;

namespace VNotch.Controls;

public class DigitalClock : NumberFlowText
{
    private readonly UiScheduledTimer _timer;
    private bool _isRunning;
    private bool _showSeconds;
    private bool _showDate;

    internal void SetDisplayOptions(bool showSeconds, bool showDate)
    {
        if (_showSeconds == showSeconds && _showDate == showDate) return;
        _showSeconds = showSeconds;
        _showDate = showDate;
        UpdateText();
        if (_isRunning) ScheduleNextTick();
    }

    public static readonly DependencyProperty IsStackedProperty =
        DependencyProperty.Register(
            nameof(IsStacked),
            typeof(bool),
            typeof(DigitalClock),
            new PropertyMetadata(false, OnIsStackedChanged));

    public bool IsStacked
    {
        get => (bool)GetValue(IsStackedProperty);
        set => SetValue(IsStackedProperty, value);
    }

    private static void OnIsStackedChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is DigitalClock clock)
        {
            clock.UpdateText();
        }
    }

    public DigitalClock()
    {
        TextAlignment = TextAlignment.Center;
        _timer = new UiScheduledTimer(DispatcherPriority.Normal)
        {
            Interval = ComputeNextMinuteDelay(DateTime.Now)
        };
        _timer.Tick += (_, _) => OnTimerTick();

        Loaded += (_, _) => UpdateRunningState();
        Unloaded += (_, _) => StopTimer();
        IsVisibleChanged += (_, _) => UpdateRunningState();
    }

    private void UpdateRunningState()
    {
        if (IsVisible && IsLoaded)
            StartTimer();
        else
            StopTimer();
    }

    private void StartTimer()
    {
        if (_isRunning) return;
        _isRunning = true;
        UpdateText();
        ScheduleNextTick();
    }

    private void StopTimer()
    {
        if (!_isRunning) return;
        _isRunning = false;
        _timer.Stop();
    }

    private void OnTimerTick()
    {
        if (!_isRunning) return;
        UpdateText();
        ScheduleNextTick();
    }

    private void ScheduleNextTick()
    {
        _timer.Stop();
        DateTime now = DateTime.Now;
        _timer.Interval = _showSeconds
            ? TimeSpan.FromMilliseconds(1015 - now.Millisecond)
            : ComputeNextMinuteDelay(now);
        _timer.Start();
    }

    private static TimeSpan ComputeNextMinuteDelay(DateTime now)
    {
        int remainingMs = 60_000 - (now.Second * 1000 + now.Millisecond) + 15;
        return TimeSpan.FromMilliseconds(Math.Clamp(remainingMs, 25, 60_050));
    }

    private void UpdateText()
    {
        DateTime now = DateTime.Now;

        if (IsStacked)
        {
            Text = $"{now:HH}\n{now:mm}";
        }
        else
        {
            string time = now.ToString(_showSeconds ? "HH:mm:ss" : "HH:mm");
            Text = _showDate ? $"{time}  {now:d}" : time;
        }
    }
}
