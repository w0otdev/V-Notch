using System.Diagnostics;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Windows.Threading;

namespace VNotch.Services;

/// <summary>
/// A dispatcher-bound schedule. All schedules on one dispatcher share one wake-up
/// timer, which sleeps until the next deadline and stops when no work is due.
/// </summary>
public sealed partial class UiScheduledTimer : VNotch.Contracts.IModuleTimer
{
    private const string NativeDll = Interop.NativeAbi.RustLibraryName;

    [LibraryImport(NativeDll, EntryPoint = "vn_ui_scheduled_timer_compute_due_timestamp")]
    private static partial int NativeComputeDueTimestamp(
        long nowTimestamp,
        double intervalSeconds,
        long stopwatchFrequency,
        out long outDueTimestamp);

    [LibraryImport(NativeDll, EntryPoint = "vn_ui_scheduled_timer_compute_wakeup_delay_ms")]
    private static partial int NativeComputeWakeUpDelayMs(
        long nextTimestamp,
        long nowTimestamp,
        long stopwatchFrequency,
        out double outDelayMs);

    private readonly DispatcherScheduler _scheduler;
    private readonly DispatcherPriority _priority;
    private TimeSpan _interval;
    private bool _enabled;
    private bool _disposed;
    private long _version;
    internal long DueTimestamp { get; private set; }
    internal bool IsPending { get; private set; }

    public Dispatcher Dispatcher { get; }
    public event EventHandler? Tick;

    public UiScheduledTimer() : this(DispatcherPriority.Background, Dispatcher.CurrentDispatcher) { }

    public UiScheduledTimer(DispatcherPriority priority) : this(priority, Dispatcher.CurrentDispatcher) { }

    public UiScheduledTimer(DispatcherPriority priority, Dispatcher dispatcher)
    {
        ArgumentNullException.ThrowIfNull(dispatcher);
        dispatcher.VerifyAccess();
        if (priority is DispatcherPriority.Invalid or DispatcherPriority.Inactive)
            throw new ArgumentOutOfRangeException(nameof(priority));
        Dispatcher = dispatcher;
        _priority = priority;
        _scheduler = DispatcherScheduler.For(dispatcher);
    }

    public UiScheduledTimer(TimeSpan interval, DispatcherPriority priority, EventHandler callback, Dispatcher dispatcher)
        : this(priority, dispatcher)
    {
        Interval = interval;
        Tick += callback;
        Start();
    }

    public TimeSpan Interval
    {
        get => _interval;
        set
        {
            Dispatcher.VerifyAccess();
            if (value < TimeSpan.Zero || value.TotalMilliseconds > int.MaxValue)
                throw new ArgumentOutOfRangeException(nameof(value));
            _interval = value;
            if (_enabled) ScheduleNext();
        }
    }

    public bool IsEnabled
    {
        get => _enabled;
        set { if (value) Start(); else Stop(); }
    }

    public void Start()
    {
        Dispatcher.VerifyAccess();
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_enabled || Dispatcher.HasShutdownStarted) return;
        _enabled = true;
        ScheduleNext();
    }

    public void Stop()
    {
        Dispatcher.VerifyAccess();
        _enabled = false;
        ++_version;
        IsPending = false;
        _scheduler.Remove(this);
    }

    private void ScheduleNext()
    {
        ++_version;
        IsPending = false;
        NativeComputeDueTimestamp(
            Stopwatch.GetTimestamp(),
            _interval.TotalSeconds,
            Stopwatch.Frequency,
            out long dueTimestamp);
        DueTimestamp = dueTimestamp;
        _scheduler.Add(this);
    }

    internal void DispatchTick()
    {
        long version = _version;
        IsPending = true;
        Dispatcher.BeginInvoke(_priority, new Action(() =>
        {
            if (!_enabled || _disposed || version != _version) return;
            try { Tick?.Invoke(this, EventArgs.Empty); }
            finally
            {
                // Stop, restart and interval changes inside a callback take precedence.
                if (_enabled && !_disposed && version == _version) ScheduleNext();
            }
        }));
    }

    public void Dispose()
    {
        if (_disposed) return;
        Stop();
        _disposed = true;
        Tick = null;
    }

    private sealed class DispatcherScheduler
    {
        private static readonly ConditionalWeakTable<Dispatcher, DispatcherScheduler> Schedulers = new();
        private readonly DispatcherTimer _wakeUp;
        private readonly HashSet<UiScheduledTimer> _schedules = [];
        private UiScheduledTimer? _earliest;
        private long _armedDeadline = long.MaxValue;

        private DispatcherScheduler(Dispatcher dispatcher)
        {
            _wakeUp = new DispatcherTimer(DispatcherPriority.Normal, dispatcher);
            _wakeUp.Tick += OnWakeUp;
            dispatcher.ShutdownStarted += (_, _) =>
            {
                _wakeUp.Stop();
                _schedules.Clear();
                _earliest = null;
            };
        }

        internal static DispatcherScheduler For(Dispatcher dispatcher) =>
            Schedulers.GetValue(dispatcher, static value => new DispatcherScheduler(value));

        internal void Add(UiScheduledTimer timer)
        {
            _schedules.Add(timer);
            // A running timer can move its own deadline in either direction.
            if (timer == _earliest || timer.DueTimestamp < _armedDeadline)
                ArmNextDeadline();
        }

        internal void Remove(UiScheduledTimer timer)
        {
            if (_schedules.Remove(timer) && timer == _earliest) ArmNextDeadline();
        }

        private void OnWakeUp(object? sender, EventArgs e)
        {
            _wakeUp.Stop();
            long now = Stopwatch.GetTimestamp();
            foreach (var schedule in _schedules)
            {
                if (!schedule.IsPending && schedule.DueTimestamp <= now)
                    schedule.DispatchTick();
            }
            ArmNextDeadline();
        }

        private void ArmNextDeadline()
        {
            _wakeUp.Stop();
            _earliest = null;
            _armedDeadline = long.MaxValue;
            foreach (var schedule in _schedules)
            {
                if (schedule.IsPending || schedule.DueTimestamp >= _armedDeadline) continue;
                _earliest = schedule;
                _armedDeadline = schedule.DueTimestamp;
            }
            if (_earliest == null || _wakeUp.Dispatcher.HasShutdownStarted) return;
            NativeComputeWakeUpDelayMs(_armedDeadline, Stopwatch.GetTimestamp(), Stopwatch.Frequency, out double delayMs);
            _wakeUp.Interval = TimeSpan.FromMilliseconds(delayMs);
            _wakeUp.Start();
        }
    }
}
