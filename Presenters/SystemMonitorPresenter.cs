using System;
using System.Collections.Generic;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Services;

namespace VNotch.Presenters;

public sealed record SystemMonitorViewRefs(
    TextBlock CpuValueText,
    Border CpuBar,
    TextBlock RamValueText,
    Border RamBar,
    TextBlock NetDownText,
    TextBlock NetUpText)
{
    public FrameworkElement? Section { get; init; }
    public SystemMonitorShelfViewRefs? Shelf { get; init; }
}

public sealed record SystemMonitorShelfViewRefs(
    FrameworkElement Section,
    TextBlock CpuValueText,
    Border CpuBar,
    TextBlock RamValueText,
    Border RamBar,
    TextBlock NetDownText,
    TextBlock NetUpText);

public sealed class SystemMonitorPresenter : IDisposable
{
    private static readonly CubicEase _easeCubicOut = CreateFrozenCubicOut();

    private static CubicEase CreateFrozenCubicOut()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        ease.Freeze();
        return ease;
    }

    private readonly SystemMonitorModule _module;
    private readonly IDispatcherService _dispatcher;
    private readonly List<FrameworkElement> _trackedTracks = new(4);
    private SystemMonitorViewRefs? _refs;
    private SystemMonitorInfo? _lastStats;
    private int _disposed;
    private ulong _cachedRamTotalBytes;
    private string _cachedRamTotalGb = "";

    public double LastNetDownBytesPerSec { get; private set; }
    public double LastNetUpBytesPerSec { get; private set; }

    public SystemMonitorPresenter(SystemMonitorModule module, IDispatcherService dispatcher, SystemMonitorViewRefs refs)
    {
        _module = module ?? throw new ArgumentNullException(nameof(module));
        _dispatcher = dispatcher ?? throw new ArgumentNullException(nameof(dispatcher));
        _refs = refs ?? throw new ArgumentNullException(nameof(refs));

        _module.StatsUpdated += OnStatsUpdated;
        if (refs.Section != null) refs.Section.IsVisibleChanged += OnVisibilityChanged;
        if (refs.Shelf != null) refs.Shelf.Section.IsVisibleChanged += OnVisibilityChanged;
        AttachTrack(refs.CpuBar);
        AttachTrack(refs.RamBar);
        if (refs.Shelf != null)
        {
            AttachTrack(refs.Shelf.CpuBar);
            AttachTrack(refs.Shelf.RamBar);
        }
    }

    private void OnStatsUpdated(object? sender, SystemMonitorInfo e)
    {
        if (Volatile.Read(ref _disposed) != 0) return;
        if (_dispatcher.CheckAccess())
        {
            UpdateSystemMonitorUI(e);
        }
        else
        {
            _dispatcher.BeginInvoke(() => UpdateSystemMonitorUI(e));
        }
    }

    private void UpdateSystemMonitorUI(SystemMonitorInfo stats)
    {
        var refs = _refs;
        if (Volatile.Read(ref _disposed) != 0 || stats == null || refs == null) return;
        _lastStats = stats;
        LastNetDownBytesPerSec = stats.NetDownBytesPerSec;
        LastNetUpBytesPerSec = stats.NetUpBytesPerSec;

        bool primaryVisible = refs.Section?.IsVisible ?? true;
        bool shelfVisible = refs.Shelf?.Section.IsVisible == true;
        if (!primaryVisible && !shelfVisible) return;
        string cpuText = $"{Math.Round(stats.CpuPercent)}%";

        string? usedGb = null;
        if (stats.RamTotalBytes > 0)
        {
            usedGb = FormatGb(stats.RamUsedBytes);
            if (_cachedRamTotalBytes != stats.RamTotalBytes)
            {
                _cachedRamTotalBytes = stats.RamTotalBytes;
                _cachedRamTotalGb = FormatGb(stats.RamTotalBytes);
            }
        }
        string downText = FormatRate(stats.NetDownBytesPerSec);
        string upText = FormatRate(stats.NetUpBytesPerSec);
        if (primaryVisible)
        {
            refs.CpuValueText.Text = cpuText;
            AttachTrack(refs.CpuBar);
            SetUsageBar(refs.CpuBar, stats.CpuPercent);
            refs.RamValueText.Text = usedGb != null ? $"{usedGb} / {_cachedRamTotalGb} GB" : "—";
            AttachTrack(refs.RamBar);
            SetUsageBar(refs.RamBar, stats.RamPercent);
            refs.NetDownText.Text = downText;
            refs.NetUpText.Text = upText;
        }

        if (shelfVisible && refs.Shelf is { } shelf)
        {
            shelf.CpuValueText.Text = cpuText;
            AttachTrack(shelf.CpuBar);
            SetUsageBar(shelf.CpuBar, stats.CpuPercent);
            shelf.RamValueText.Text = usedGb != null ? $"{usedGb} GB" : "—";
            AttachTrack(shelf.RamBar);
            SetUsageBar(shelf.RamBar, stats.RamPercent);
            shelf.NetDownText.Text = $"↓ {downText}";
            shelf.NetUpText.Text = $"↑ {upText}";
        }
    }

    private void AttachTrack(FrameworkElement? bar)
    {
        if (bar?.Parent is not FrameworkElement track) return;
        if (_trackedTracks.Contains(track)) return;
        _trackedTracks.Add(track);
        track.SizeChanged += OnTrackSizeChanged;
        track.Loaded += OnTrackLoaded;
    }

    private void OnTrackSizeChanged(object sender, SizeChangedEventArgs e) =>
        ReapplyBarsIfReady(sender as FrameworkElement);

    private void OnTrackLoaded(object sender, RoutedEventArgs e) =>
        ReapplyBarsIfReady(sender as FrameworkElement);

    private void ReapplyBarsIfReady(FrameworkElement? track)
    {
        if (Volatile.Read(ref _disposed) != 0 || _refs is not { } refs || _lastStats is not { } stats) return;
        if (track == null || !double.IsFinite(track.ActualWidth) || track.ActualWidth <= 0) return;

        bool primaryVisible = refs.Section?.IsVisible ?? true;
        if (primaryVisible)
        {
            if (ReferenceEquals(refs.CpuBar.Parent, track))
                SetUsageBar(refs.CpuBar, stats.CpuPercent);
            if (ReferenceEquals(refs.RamBar.Parent, track))
                SetUsageBar(refs.RamBar, stats.RamPercent);
        }

        bool shelfVisible = refs.Shelf?.Section.IsVisible == true;
        if (shelfVisible && refs.Shelf is { } shelf)
        {
            if (ReferenceEquals(shelf.CpuBar.Parent, track))
                SetUsageBar(shelf.CpuBar, stats.CpuPercent);
            if (ReferenceEquals(shelf.RamBar.Parent, track))
                SetUsageBar(shelf.RamBar, stats.RamPercent);
        }
    }

    private void OnVisibilityChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (e.NewValue is true || _refs is not { } refs) return;
        if (ReferenceEquals(sender, refs.Section))
        {
            StopUsageBar(refs.CpuBar);
            StopUsageBar(refs.RamBar);
        }
        if (refs.Shelf is { } shelf && ReferenceEquals(sender, shelf.Section))
        {
            StopUsageBar(shelf.CpuBar);
            StopUsageBar(shelf.RamBar);
        }
    }

    private static void StopUsageBar(FrameworkElement bar)
    {
        double width = bar.Width;
        bar.BeginAnimation(FrameworkElement.WidthProperty, null);
        bar.Width = width;
    }

    private static void SetUsageBar(FrameworkElement? bar, double percent)
    {
        if (bar?.Parent is not FrameworkElement track) return;

        double trackWidth = track.ActualWidth;
        if (!double.IsFinite(percent) || !double.IsFinite(trackWidth) || trackWidth <= 0) return;

        double clamped = Math.Clamp(percent, 0, 100);
        double target = trackWidth * (clamped / 100.0);

        double current = double.IsNaN(bar.Width) ? bar.ActualWidth : bar.Width;

        if (AnimationConfig.ReduceMotion || Math.Abs(target - current) < 0.5)
        {
            bar.BeginAnimation(FrameworkElement.WidthProperty, null);
            bar.Width = target;
            return;
        }

        var anim = new DoubleAnimation
        {
            From = current,
            To = target,
            Duration = TimeSpan.FromMilliseconds(550),
            EasingFunction = _easeCubicOut,
            FillBehavior = FillBehavior.HoldEnd
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(anim, VNotch.Services.AnimationConfig.TargetFps);
        bar.BeginAnimation(FrameworkElement.WidthProperty, anim);
    }

    private static string FormatGb(ulong bytes) =>
        (bytes / 1024.0 / 1024.0 / 1024.0).ToString("0.0");

    private static string FormatRate(double bytesPerSec)
    {
        if (bytesPerSec < 0) bytesPerSec = 0;

        const double kb = 1024.0;
        const double mb = kb * 1024.0;

        if (bytesPerSec >= mb)
            return $"{bytesPerSec / mb:0.0} MB/s";
        if (bytesPerSec >= kb)
            return $"{bytesPerSec / kb:0.0} KB/s";
        return $"{bytesPerSec:0} B/s";
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        _module.StatsUpdated -= OnStatsUpdated;
        foreach (var track in _trackedTracks)
        {
            track.SizeChanged -= OnTrackSizeChanged;
            track.Loaded -= OnTrackLoaded;
        }
        _trackedTracks.Clear();
        _lastStats = null;
        var refs = _refs;
        _refs = null;
        if (refs == null) return;
        if (refs.Section != null) refs.Section.IsVisibleChanged -= OnVisibilityChanged;
        refs.CpuBar.BeginAnimation(FrameworkElement.WidthProperty, null);
        refs.RamBar.BeginAnimation(FrameworkElement.WidthProperty, null);
        if (refs.Shelf is { } shelf)
        {
            shelf.Section.IsVisibleChanged -= OnVisibilityChanged;
            shelf.CpuBar.BeginAnimation(FrameworkElement.WidthProperty, null);
            shelf.RamBar.BeginAnimation(FrameworkElement.WidthProperty, null);
        }
    }
}
