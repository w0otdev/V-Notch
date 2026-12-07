using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public sealed class DebugWindowOptions
{
    public double? InitialX { get; init; }
    public double? InitialY { get; init; }
    public Action? OnClose { get; init; }
    public Action<double, double>? OnPositionChanged { get; init; }
    public Func<(double Fps, int Hz, double FrameTimeMs, double NetDown, double NetUp)>? LiveMetricsProvider { get; init; }
    public Func<(bool Active, long Submissions, double LatencyMs)>? GlassMetricsProvider { get; init; }
    public Action<bool>? OnLockViewChanged { get; init; }
    public Action<bool>? OnDragNotchChanged { get; init; }
    public Action<string>? OnViewStateChanged { get; init; }
    public Action? OnResetPosition { get; init; }
}

public sealed class DiagnosticLogViewModel
{
    public string FormattedTime { get; init; } = "";
    public string Category { get; init; } = "";
    public string Message { get; init; } = "";
    public string FullText => $"{FormattedTime} [{Category}] {Message}";
    public Brush SeverityBackground { get; init; } = Brushes.Transparent;
    public Brush SeverityForeground { get; init; } = VNotch.Services.UiPalette.PrimaryBrush;
}

public partial class DebugWindow : Window
{
    private readonly Action? _onClose;
    private readonly Action<double, double>? _onPositionChanged;
    private readonly Func<(double Fps, int Hz, double FrameTimeMs, double NetDown, double NetUp)>? _liveMetricsProvider;
    private readonly Func<(bool Active, long Submissions, double LatencyMs)>? _glassMetricsProvider;
    private long _glassSampleTicks, _glassSampleCount;
    private (double Fps, double Latency)? _prevGlassMetrics;
    private readonly Action<bool>? _onLockViewChanged;
    private readonly Action<bool>? _onDragNotchChanged;
    private readonly Action<string>? _onViewStateChanged;
    private readonly Action? _onResetPosition;
    private readonly double? _initialX;
    private readonly double? _initialY;

    private readonly UiScheduledTimer _updateTimer;
    private int _logRefreshCounter = 0;

    // Observable collections for high-performance virtualized ListBoxes
    private readonly ObservableCollection<DiagnosticLogViewModel> _diagnosticLogs = new();
    private readonly ObservableCollection<DiagnosticLogViewModel> _serviceLogs = new();

    private static SolidColorBrush CreateFrozenBrush(byte a, byte r, byte g, byte b)
    {
        var brush = new SolidColorBrush(Color.FromArgb(a, r, g, b));
        brush.Freeze();
        return brush;
    }

    // Brushes for health levels
    private static readonly SolidColorBrush NominalBg = CreateFrozenBrush(0xFF, 0x1B, 0x33, 0x20);
    private static readonly SolidColorBrush NominalBorder = CreateFrozenBrush(0xFF, 0x2E, 0x7D, 0x32);
    private static readonly SolidColorBrush WarningBg = CreateFrozenBrush(0xFF, 0x3E, 0x2B, 0x14);
    private static readonly SolidColorBrush WarningBorder = CreateFrozenBrush(0xFF, 0xF5, 0x7C, 0x00);
    private static readonly SolidColorBrush CriticalBg = CreateFrozenBrush(0xFF, 0x42, 0x14, 0x14);
    private static readonly SolidColorBrush CriticalBorder = CreateFrozenBrush(0xFF, 0xD3, 0x2F, 0x2F);

    private static readonly SolidColorBrush TagNominalBg = CreateFrozenBrush(0x44, 0x2E, 0x7D, 0x32);
    private static readonly SolidColorBrush TagNominalFg = CreateFrozenBrush(0xFF, 0x81, 0xC7, 0x84);
    private static readonly SolidColorBrush TagWarningBg = CreateFrozenBrush(0x44, 0xF5, 0x7C, 0x00);
    private static readonly SolidColorBrush TagWarningFg = CreateFrozenBrush(0xFF, 0xFF, 0xB7, 0x4D);
    private static readonly SolidColorBrush TagCriticalBg = CreateFrozenBrush(0x55, 0xD3, 0x2F, 0x2F);
    private static readonly SolidColorBrush TagCriticalFg = CreateFrozenBrush(0xFF, 0xE5, 0x73, 0x73);
    private static readonly SolidColorBrush TagServiceBg = CreateFrozenBrush(0x44, 0x1E, 0x88, 0xE5);
    private static readonly SolidColorBrush TagServiceFg = CreateFrozenBrush(0xFF, 0x64, 0xD2, 0xFF);
    private static readonly SolidColorBrush TagMemoryBg = CreateFrozenBrush(0x44, 0x8E, 0x24, 0xAA);
    private static readonly SolidColorBrush TagMemoryFg = CreateFrozenBrush(0xFF, 0xCE, 0x93, 0xD8);

    // Compare metric values before allocating their display strings.
    // Nullable caches force the first sample to populate every field, including zero.
    private double? _prevFps;
    private int? _prevHz;
    private double? _prevFrameTime;
    private double? _prevVNotchCpu;
    private (int Threads, int Handles)? _prevVNotchCpuThreads;
    private double? _prevGlobalCpu;
    private ulong? _prevVNotchRam;
    private ulong? _prevVNotchPrivateRam;
    private long? _prevGcHeap;
    private double? _prevAllocRate;
    private (int Gen0, int Gen1, int Gen2)? _prevGcGen;
    private (bool Available, ulong Used, double Percent)? _prevGlobalRam;
    private ulong? _prevGlobalRamAvail;
    private double? _prevVNotchGpu;
    private (double FrameTime, double DispatcherLatency)? _prevRenderLatency;
    private double? _prevGlobalGpu;
    private (string Name, ulong Vram)? _prevGpuName;
    private double? _prevNetDown;
    private double? _prevNetUp;
    private string _prevHealthSummary = "";
    private IDisposable? _serviceLogCapture;
    private PerformanceHealthLevel _prevHealthLevel = PerformanceHealthLevel.Nominal;

    public DebugWindow(DebugWindowOptions? options = null)
    {
        _initialX = options?.InitialX;
        _initialY = options?.InitialY;
        _onClose = options?.OnClose;
        _onPositionChanged = options?.OnPositionChanged;
        _liveMetricsProvider = options?.LiveMetricsProvider;
        _glassMetricsProvider = options?.GlassMetricsProvider;
        _onLockViewChanged = options?.OnLockViewChanged;
        _onDragNotchChanged = options?.OnDragNotchChanged;
        _onViewStateChanged = options?.OnViewStateChanged;
        _onResetPosition = options?.OnResetPosition;

        InitializeComponent();
        Loaded += DebugWindow_Loaded;
        IsVisibleChanged += DebugWindow_IsVisibleChanged;
        Closed += (_, _) =>
        {
            _localizationClosed = true;
            Loc.LanguageChanged -= OnLanguageChanged;
            if (_updateTimer != null)
            {
                _updateTimer.Stop();
                _updateTimer.Tick -= UpdateTimer_Tick;
                if (CopyAllLogsBtn?.Tag is UiScheduledTimer copyAllTimer)
                {
                    copyAllTimer.Stop();
                    copyAllTimer.Dispose();
                    CopyAllLogsBtn.Tag = null;
                }
                if (CopyServiceLogsBtn?.Tag is UiScheduledTimer copyServiceTimer)
                {
                    copyServiceTimer.Stop();
                    copyServiceTimer.Dispose();
                    CopyServiceLogsBtn.Tag = null;
                }
                _updateTimer.Dispose();
            }
            _serviceLogCapture?.Dispose();
            _serviceLogCapture = null;
        };

        _updateTimer = new UiScheduledTimer(DispatcherPriority.Background)
        {
            Interval = TimeSpan.FromMilliseconds(200)
        };
        _updateTimer.Tick += UpdateTimer_Tick;
        RefreshLocalization();
        Loc.LanguageChanged += OnLanguageChanged;
    }

    private void DebugWindow_Loaded(object sender, RoutedEventArgs e)
    {
        var hwnd = new WindowInteropHelper(this).Handle;
        if (hwnd != IntPtr.Zero)
        {
            int exStyle = Win32Interop.GetWindowLong(hwnd, Win32Interop.GWL_EXSTYLE);
            Win32Interop.SetWindowLong(hwnd, Win32Interop.GWL_EXSTYLE, exStyle | Win32Interop.WS_EX_TOOLWINDOW);
        }

        if (_initialX.HasValue && _initialY.HasValue && double.IsFinite(_initialX.Value) && double.IsFinite(_initialY.Value))
        {
            var (clampedX, clampedY) = ClampToVisibleWorkArea(_initialX.Value, _initialY.Value, ActualWidth > 0 ? ActualWidth : 360, ActualHeight > 0 ? ActualHeight : 240);
            Left = clampedX;
            Top = clampedY;
        }
        else
        {
            Left = Math.Max(10, SystemParameters.WorkArea.Right - 840);
            Top = Math.Max(10, SystemParameters.WorkArea.Top + 24);
        }

        DiagnosticLogsListBox.ItemsSource = _diagnosticLogs;
        ServiceLogsListBox.ItemsSource = _serviceLogs;

        RefreshDiagnosticLogs();
        RefreshServiceLogs();

        if (IsVisible && !_updateTimer.IsEnabled)
            _updateTimer.Start();
    }

    private void DebugWindow_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        if (IsVisible)
        {
            _serviceLogCapture ??= PerformanceDiagnosticService.Instance.BeginVerboseServiceLogCapture();
            RefreshDiagnosticLogs();
            RefreshServiceLogs();
            if (!_updateTimer.IsEnabled) _updateTimer.Start();
        }
        else
        {
            _serviceLogCapture?.Dispose();
            _serviceLogCapture = null;
            if (_updateTimer.IsEnabled) _updateTimer.Stop();
        }
    }

    private void UpdateTimer_Tick(object? sender, EventArgs e)
    {
        if (!IsVisible) return;

        try
        {
            var (fps, hz, frameTimeMs, netDown, netUp) = _liveMetricsProvider?.Invoke() ?? (0, 0, 0, 0, 0);
            var snapshot = PerformanceDiagnosticService.Instance.SampleSnapshot(fps, hz, frameTimeMs, netDown, netUp);
            UpdateSnapshot(snapshot);
            if (_glassMetricsProvider is { } glassProvider)
            {
                var glass = glassProvider();
                UpdateGlassMetrics(glass.Active, glass.Submissions, glass.LatencyMs, Stopwatch.GetTimestamp());
            }

            _logRefreshCounter++;
            if (_logRefreshCounter % 2 == 0) // Refresh log UI every ~400ms
            {
                if (BottlenecksContent.Visibility == Visibility.Visible)
                {
                    RefreshDiagnosticLogs();
                }

                if (ServiceLogsPanel.Visibility == Visibility.Visible)
                {
                    RefreshServiceLogs();
                }
            }
        }
        catch (Exception ex)
        {
            // Telemetry tick errors are logged and safely caught to prevent debug overlay disruption
            RuntimeLog.Log("DEBUG-WINDOW", $"Telemetry update tick error: {ex.Message}");
        }
    }

    private void Window_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.OriginalSource is DependencyObject dep)
        {
            var parent = dep;
            while (parent != null && parent != this)
            {
                if (parent is System.Windows.Controls.TextBox or
                    System.Windows.Controls.Button or
                    System.Windows.Controls.ComboBox or
                    System.Windows.Controls.Primitives.ScrollBar or
                    System.Windows.Controls.Primitives.Thumb or
                    System.Windows.Controls.CheckBox)
                {
                    return;
                }
                parent = WindowInteraction.Parent(parent);
            }
        }

        if (e.ButtonState == MouseButtonState.Pressed)
        {
            try
            {
                DragMove();
                _onPositionChanged?.Invoke(Left, Top);
            }
            catch (Exception)
            {
                // DragMove can throw InvalidOperationException if mouse button is released early
            }
        }
    }

    public void UpdateFps(double fps)
    {
        double rounded = Math.Round(fps);
        if (FpsSummaryText != null && HasChanged(ref _prevFps, rounded))
        {
            FpsSummaryText.Text = $"UI {rounded} FPS";
        }
    }

    internal void UpdateGlassMetrics(bool active, long count, double latencyMs, long now)
    {
        GlassSummaryText.Visibility = active ? Visibility.Visible : Visibility.Collapsed;
        if (!active || _glassSampleTicks == 0 || count < _glassSampleCount)
        {
            _glassSampleTicks = active ? now : 0;
            _glassSampleCount = count;
            _prevGlassMetrics = null;
            GlassSummaryText.Text = Loc.Get("debug.glassWaiting");
            return;
        }
        double elapsed = (now - _glassSampleTicks) / (double)Stopwatch.Frequency;
        if (elapsed < 0.4) return;
        double fps = Math.Round((count - _glassSampleCount) / elapsed);
        double latency = fps > 0 ? Math.Round(latencyMs, 1) : 0;
        if (_prevGlassMetrics != (fps, latency))
        {
            GlassSummaryText.Text = FormatGlassMetrics(fps, latency);
            _prevGlassMetrics = (fps, latency);
        }
        _glassSampleTicks = now;
        _glassSampleCount = count;
    }

    public void UpdateRefreshRate(int hz)
    {
        if (HzSummaryText != null && HasChanged(ref _prevHz, Math.Max(0, hz)))
        {
            HzSummaryText.Text = hz > 0 ? $"({hz} Hz)" : "(-- Hz)";
        }
    }

    public void UpdateSnapshot(PerformanceDebugSnapshot snapshot)
    {
        if (snapshot == null) return;
        _lastSnapshot = snapshot;

        UpdateHealthBanner(snapshot);
        UpdateVNotchCpuSection(snapshot);
        UpdateVNotchRamSection(snapshot);
        UpdateManagedGcSection(snapshot);
        UpdateVNotchGpuSection(snapshot);
        UpdateGlobalUsageSection(snapshot);
        UpdateNetworkSection(snapshot);
        UpdateFooterSummary(snapshot);
    }

    private void UpdateHealthBanner(PerformanceDebugSnapshot snapshot)
    {
        if (snapshot.HealthLevel == _prevHealthLevel && snapshot.HealthStatusSummary == _prevHealthSummary)
            return;

        _prevHealthLevel = snapshot.HealthLevel;
        _prevHealthSummary = snapshot.HealthStatusSummary;

        switch (snapshot.HealthLevel)
        {
            case PerformanceHealthLevel.Critical:
                HealthBanner.Background = CriticalBg;
                HealthBanner.BorderBrush = CriticalBorder;
                HealthBadgeBorder.Background = CriticalBorder;
                HealthBadgeText.Text = Loc.Get("debug.critical");
                break;
            case PerformanceHealthLevel.Warning:
                HealthBanner.Background = WarningBg;
                HealthBanner.BorderBrush = WarningBorder;
                HealthBadgeBorder.Background = WarningBorder;
                HealthBadgeText.Text = Loc.Get("debug.warning");
                break;
            default:
                HealthBanner.Background = NominalBg;
                HealthBanner.BorderBrush = NominalBorder;
                HealthBadgeBorder.Background = NominalBorder;
                HealthBadgeText.Text = Loc.Get("debug.nominal");
                break;
        }
        HealthSummaryText.Text = snapshot.HealthStatusKey is { } key
            ? Loc.Get(key, snapshot.HealthStatusArguments)
            : snapshot.HealthStatusSummary == "Performance Nominal"
                ? Loc.Get("debug.performanceNominal") : snapshot.HealthStatusSummary;
    }

    private void UpdateVNotchCpuSection(PerformanceDebugSnapshot snapshot)
    {
        if (VNotchCpuText != null && HasChanged(ref _prevVNotchCpu, snapshot.ProcessCpuPercent))
        {
            VNotchCpuText.Text = $"{snapshot.ProcessCpuPercent:0.0}%";
        }
        SetBarPercent(VNotchCpuScale, snapshot.ProcessCpuPercent);

        if (VNotchCpuThreadsText != null && HasChanged(ref _prevVNotchCpuThreads,
            (snapshot.ProcessThreadCount, snapshot.ProcessHandleCount)))
        {
            VNotchCpuThreadsText.Text = Loc.Get("debug.cpuThreads", snapshot.ProcessThreadCount, snapshot.ProcessHandleCount);
        }
    }

    private void UpdateVNotchRamSection(PerformanceDebugSnapshot snapshot)
    {
        if (VNotchRamText != null && HasChanged(ref _prevVNotchRam, snapshot.ProcessWorkingSetBytes))
        {
            VNotchRamText.Text = $"{FormatMb(snapshot.ProcessWorkingSetBytes)} MB";
        }
        double vRamPercent = Math.Clamp((snapshot.ProcessWorkingSetBytes / 1024.0 / 1024.0) / 512.0 * 100.0, 0, 100);
        SetBarPercent(VNotchRamScale, vRamPercent);

        if (VNotchPrivateRamText != null && HasChanged(ref _prevVNotchPrivateRam, snapshot.ProcessPrivateBytes))
        {
            VNotchPrivateRamText.Text = Loc.Get("debug.privateRam", FormatMb(snapshot.ProcessPrivateBytes));
        }
    }

    private void UpdateManagedGcSection(PerformanceDebugSnapshot snapshot)
    {
        if (GcHeapText != null && HasChanged(ref _prevGcHeap, snapshot.ManagedHeapBytes))
        {
            GcHeapText.Text = Loc.Get("debug.heap", FormatMb((ulong)snapshot.ManagedHeapBytes));
        }

        if (AllocRateText != null && HasChanged(ref _prevAllocRate, Math.Max(0, snapshot.AllocBytesPerSec)))
        {
            AllocRateText.Text = $"({FormatRate(snapshot.AllocBytesPerSec)})";
        }

        if (GcGenText != null && HasChanged(ref _prevGcGen,
            (snapshot.GcGen0Count, snapshot.GcGen1Count, snapshot.GcGen2Count)))
        {
            GcGenText.Text = $"GC ({snapshot.GcGen0Count}/{snapshot.GcGen1Count}/{snapshot.GcGen2Count})";
        }
    }

    private void UpdateVNotchGpuSection(PerformanceDebugSnapshot snapshot)
    {
        if (VNotchGpuText != null && HasChanged(ref _prevVNotchGpu, snapshot.ProcessGpuPercent))
        {
            VNotchGpuText.Text = $"{snapshot.ProcessGpuPercent:0.0}%";
        }
        SetBarPercent(VNotchGpuScale, snapshot.ProcessGpuPercent);

        if (RenderLatencyText != null && HasChanged(ref _prevRenderLatency,
            (snapshot.FrameTimeMs, snapshot.DispatcherLatencyMs)))
        {
            RenderLatencyText.Text = $"WPF ({snapshot.FrameTimeMs:0.0}ms / {snapshot.DispatcherLatencyMs:0.0}ms UI)";
        }
    }

    private void UpdateGlobalUsageSection(PerformanceDebugSnapshot snapshot)
    {
        if (GlobalCpuText != null && HasChanged(ref _prevGlobalCpu, Math.Round(snapshot.GlobalCpuPercent)))
        {
            GlobalCpuText.Text = $"{Math.Round(snapshot.GlobalCpuPercent)}%";
        }
        SetBarPercent(GlobalCpuScale, snapshot.GlobalCpuPercent);

        var ram = snapshot.GlobalRamTotalBytes > 0
            ? (true, snapshot.GlobalRamUsedBytes, Math.Round(snapshot.GlobalRamPercent))
            : (false, 0UL, 0.0);
        if (GlobalRamText != null && HasChanged(ref _prevGlobalRam, ram))
        {
            GlobalRamText.Text = snapshot.GlobalRamTotalBytes > 0
                ? $"{FormatGb(snapshot.GlobalRamUsedBytes)} GB ({Math.Round(snapshot.GlobalRamPercent)}%)"
                : "—";
        }
        SetBarPercent(GlobalRamScale, snapshot.GlobalRamPercent);

        if (GlobalRamAvailText != null && HasChanged(ref _prevGlobalRamAvail, snapshot.GlobalRamAvailBytes))
        {
            GlobalRamAvailText.Text = Loc.Get("debug.availableRam", FormatGb(snapshot.GlobalRamAvailBytes));
        }

        if (GlobalGpuText != null && HasChanged(ref _prevGlobalGpu, Math.Round(snapshot.GlobalGpuPercent)))
        {
            GlobalGpuText.Text = $"{Math.Round(snapshot.GlobalGpuPercent)}%";
        }
        SetBarPercent(GlobalGpuScale, snapshot.GlobalGpuPercent);

        if (GpuNameText != null && HasChanged(ref _prevGpuName, (snapshot.GpuName, snapshot.DedicatedVramBytes)))
        {
            GpuNameText.Text = snapshot.DedicatedVramBytes > 0
                ? $"{snapshot.GpuName} ({FormatGb(snapshot.DedicatedVramBytes)} GB)"
                : snapshot.GpuName;
        }
    }

    private void UpdateNetworkSection(PerformanceDebugSnapshot snapshot)
    {
        if (NetDownText != null && HasChanged(ref _prevNetDown, Math.Max(0, snapshot.NetDownBytesPerSec)))
        {
            NetDownText.Text = FormatRate(snapshot.NetDownBytesPerSec);
        }

        if (NetUpText != null && HasChanged(ref _prevNetUp, Math.Max(0, snapshot.NetUpBytesPerSec)))
        {
            NetUpText.Text = FormatRate(snapshot.NetUpBytesPerSec);
        }
    }

    private void UpdateFooterSummary(PerformanceDebugSnapshot snapshot)
    {
        if (snapshot.Fps > 0)
        {
            UpdateFps(snapshot.Fps);
        }

        if (snapshot.RefreshRateHz > 0)
        {
            UpdateRefreshRate(snapshot.RefreshRateHz);
        }

        if (FrameTimeSummaryText != null && HasChanged(ref _prevFrameTime, snapshot.FrameTimeMs))
        {
            FrameTimeSummaryText.Text = $" • {snapshot.FrameTimeMs:0.0}ms";
        }
    }

    private static bool HasChanged<T>(ref T? previous, T value) where T : struct
    {
        if (previous.HasValue && EqualityComparer<T>.Default.Equals(previous.Value, value))
            return false;

        previous = value;
        return true;
    }

    #region Collapsible Section Handlers

    private static readonly Geometry DownArrowGeometry = Geometry.Parse("M 0 0 L 4 5 L 8 0 Z");
    private static readonly Geometry RightArrowGeometry = Geometry.Parse("M 0 0 L 5 4 L 0 8 Z");

    private void ToggleProcessUsage_Click(object sender, MouseButtonEventArgs e)
    {
        bool isVisible = ProcessUsageContent.Visibility == Visibility.Visible;
        ProcessUsageContent.Visibility = isVisible ? Visibility.Collapsed : Visibility.Visible;
        ProcessUsageArrow.Data = isVisible ? RightArrowGeometry : DownArrowGeometry;
    }

    private void ToggleGlobalUsage_Click(object sender, MouseButtonEventArgs e)
    {
        bool isVisible = GlobalUsageContent.Visibility == Visibility.Visible;
        GlobalUsageContent.Visibility = isVisible ? Visibility.Collapsed : Visibility.Visible;
        GlobalUsageArrow.Data = isVisible ? RightArrowGeometry : DownArrowGeometry;
    }

    private void ToggleBottlenecks_Click(object sender, MouseButtonEventArgs e)
    {
        bool isVisible = BottlenecksContent.Visibility == Visibility.Visible;
        BottlenecksContent.Visibility = isVisible ? Visibility.Collapsed : Visibility.Visible;
        BottlenecksArrow.Data = isVisible ? RightArrowGeometry : DownArrowGeometry;
        if (!isVisible)
        {
            RefreshDiagnosticLogs();
        }
    }

    private void ToggleServiceLogsBtn_Click(object sender, RoutedEventArgs e)
    {
        bool isVisible = ServiceLogsPanel.Visibility == Visibility.Visible;
        ServiceLogsPanel.Visibility = isVisible ? Visibility.Collapsed : Visibility.Visible;
        RefreshServiceLogsToggle();
        if (!isVisible)
        {
            RefreshServiceLogs();
        }
    }

    private void CloseServiceLogsBtn_Click(object sender, RoutedEventArgs e)
    {
        ServiceLogsPanel.Visibility = Visibility.Collapsed;
        RefreshServiceLogsToggle();
    }

    #endregion

    #region Log Viewers (Bottlenecks & Services)

    private int _lastLogCount = -1;
    private DateTime _lastLogTimestamp = DateTime.MinValue;

    private int _lastServiceLogCount = -1;
    private DateTime _lastServiceLogTimestamp = DateTime.MinValue;
    private string _lastActiveFilter = "";

    private static DiagnosticLogViewModel MapToViewModel(DiagnosticLogEntry l, bool isService = false)
    {
        bool isMemory = l.Category is "MEMORY" or "GC" or "SMART-CROP" or "CROP";
        var (bg, fg) = GetSeverityBrushes(l.Severity, isService, isMemory);

        return new DiagnosticLogViewModel
        {
            FormattedTime = l.Timestamp.ToString("HH:mm:ss"),
            Category = l.Category,
            Message = l.Message,
            SeverityBackground = bg,
            SeverityForeground = fg
        };
    }

    private static (SolidColorBrush Background, SolidColorBrush Foreground) GetSeverityBrushes(
        PerformanceHealthLevel severity,
        bool isService,
        bool isMemory)
    {
        if (severity == PerformanceHealthLevel.Critical)
            return (TagCriticalBg, TagCriticalFg);
        if (severity == PerformanceHealthLevel.Warning)
            return (TagWarningBg, TagWarningFg);
        if (!isService)
            return (TagNominalBg, TagNominalFg);

        return isMemory
            ? (TagMemoryBg, TagMemoryFg)
            : (TagServiceBg, TagServiceFg);
    }

    private void RefreshDiagnosticLogs()
    {
        if (BottlenecksContent.Visibility != Visibility.Visible) return;

        try
        {
            var rawLogs = PerformanceDiagnosticService.Instance.GetRecentLogs();
            if (rawLogs.Count == _lastLogCount && rawLogs.Count > 0 && rawLogs[^1].Timestamp == _lastLogTimestamp)
            {
                return;
            }

            int previousCount = _lastLogCount;
            _lastLogCount = rawLogs.Count;
            _lastLogTimestamp = rawLogs.Count > 0 ? rawLogs[^1].Timestamp : DateTime.MinValue;

            bool wasAtBottom = previousCount <= 0 || IsListPinnedToBottom(DiagnosticLogsListBox);
            if (previousCount <= 0 || rawLogs.Count < _diagnosticLogs.Count)
            {
                _diagnosticLogs.Clear();
                foreach (var log in rawLogs)
                {
                    _diagnosticLogs.Add(MapToViewModel(log));
                }
            }
            else if (rawLogs.Count > previousCount)
            {
                for (int i = previousCount; i < rawLogs.Count; i++)
                {
                    _diagnosticLogs.Add(MapToViewModel(rawLogs[i]));
                }
            }

            while (_diagnosticLogs.Count > 200)
            {
                _diagnosticLogs.RemoveAt(0);
            }

            if (wasAtBottom && _diagnosticLogs.Count > 0)
            {
                DiagnosticLogsListBox.ScrollIntoView(_diagnosticLogs[^1]);
            }
        }
        catch (Exception)
        {
            // Diagnostic log collection retrieval or UI binding update errors are safely ignored
        }
    }

    private void RefreshServiceLogs()
    {
        if (ServiceLogsPanel.Visibility != Visibility.Visible) return;

        try
        {
            var rawLogs = PerformanceDiagnosticService.Instance.GetRecentServiceLogs();
            string filter = ServiceCategoryFilterComboBox?.SelectedItem is ComboBoxItem cbi && cbi.Tag is string filterId ? filterId : "";

            bool filterChanged = filter != _lastActiveFilter;
            _lastActiveFilter = filter;

            if (IsServiceLogsUpToDate(rawLogs, filterChanged))
                return;

            int previousRawCount = _lastServiceLogCount;
            _lastServiceLogCount = rawLogs.Count;
            _lastServiceLogTimestamp = rawLogs.Count > 0 ? rawLogs[^1].Timestamp : DateTime.MinValue;

            bool wasAtBottom = filterChanged || previousRawCount <= 0 || IsListPinnedToBottom(ServiceLogsListBox);
            PopulateServiceLogs(rawLogs, filter, filterChanged, previousRawCount);
            TrimAndScrollServiceLogsCore(wasAtBottom);
        }
        catch (Exception)
        {
            // Service log collection or binding update errors are safely ignored
        }
    }

    private bool IsServiceLogsUpToDate(IReadOnlyList<DiagnosticLogEntry> rawLogs, bool filterChanged)
    {
        return !filterChanged &&
               rawLogs.Count == _lastServiceLogCount &&
               rawLogs.Count > 0 &&
               rawLogs[^1].Timestamp == _lastServiceLogTimestamp;
    }

    private void PopulateServiceLogs(IReadOnlyList<DiagnosticLogEntry> rawLogs, string filter, bool filterChanged, int previousRawCount)
    {
        if (filterChanged || previousRawCount <= 0 || rawLogs.Count < previousRawCount)
        {
            _serviceLogs.Clear();
            foreach (var log in FilterServiceLogs(rawLogs, filter))
            {
                _serviceLogs.Add(MapToViewModel(log, isService: true));
            }
        }
        else if (rawLogs.Count > previousRawCount)
        {
            bool hasFilter = !string.IsNullOrEmpty(filter) && filter != "All Categories";
            for (int i = previousRawCount; i < rawLogs.Count; i++)
            {
                var entry = rawLogs[i];
                if (!hasFilter || MatchesServiceFilter(entry, filter))
                {
                    _serviceLogs.Add(MapToViewModel(entry, isService: true));
                }
            }
        }
    }

    private void TrimAndScrollServiceLogs() => TrimAndScrollServiceLogsCore(scrollToBottom: true);

    private void TrimAndScrollServiceLogsCore(bool scrollToBottom)
    {
        while (_serviceLogs.Count > 500)
        {
            _serviceLogs.RemoveAt(0);
        }

        if (ServiceLogCountText != null)
        {
            ServiceLogCountText.Text = Loc.Get("debug.serviceCount", _serviceLogs.Count);
        }

        if (scrollToBottom && _serviceLogs.Count > 0)
        {
            ServiceLogsListBox.ScrollIntoView(_serviceLogs[^1]);
        }
    }

    private static bool IsListPinnedToBottom(ListBox listBox)
    {
        var scrollViewer = FindVisualChild<ScrollViewer>(listBox);
        if (scrollViewer == null || scrollViewer.ScrollableHeight <= 0)
            return true;
        return scrollViewer.VerticalOffset >= scrollViewer.ScrollableHeight - 24;
    }

    private static T? FindVisualChild<T>(DependencyObject parent) where T : DependencyObject
    {
        int count = VisualTreeHelper.GetChildrenCount(parent);
        for (int i = 0; i < count; i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is T typed) return typed;
            var nested = FindVisualChild<T>(child);
            if (nested != null) return nested;
        }
        return null;
    }

    private static (double X, double Y) ClampToVisibleWorkArea(double x, double y, double width, double height)
    {
        double vLeft = SystemParameters.VirtualScreenLeft;
        double vTop = SystemParameters.VirtualScreenTop;
        double vRight = vLeft + SystemParameters.VirtualScreenWidth;
        double vBottom = vTop + SystemParameters.VirtualScreenHeight;
        if (x < vLeft || x > vRight - 80 || y < vTop || y > vBottom - 60)
        {
            var wa = SystemParameters.WorkArea;
            x = Math.Clamp(x, wa.Left + 10, Math.Max(wa.Left + 10, wa.Right - width - 10));
            y = Math.Clamp(y, wa.Top + 10, Math.Max(wa.Top + 10, wa.Bottom - height - 10));
        }
        return (x, y);
    }

    private static bool MatchesServiceFilter(DiagnosticLogEntry log, string filter) => filter switch
    {
        "Media (Playback & Track)" => log.Category.StartsWith("MEDIA", StringComparison.OrdinalIgnoreCase),
        "Audio Mixer" => log.Category.StartsWith("AUDIO", StringComparison.OrdinalIgnoreCase),
        "Battery & Power" => log.Category.StartsWith("BATTERY", StringComparison.OrdinalIgnoreCase),
        "Bluetooth" => log.Category.StartsWith("BLUETOOTH", StringComparison.OrdinalIgnoreCase),
        "Spotify" => log.Category.StartsWith("SPOTIFY", StringComparison.OrdinalIgnoreCase),
        "Weather" => log.Category.StartsWith("WEATHER", StringComparison.OrdinalIgnoreCase),
        "Spotlight Search" => log.Category.StartsWith("SPOTLIGHT", StringComparison.OrdinalIgnoreCase),
        "Subtitles & Lyrics" => log.Category.StartsWith("SUBTITLE", StringComparison.OrdinalIgnoreCase) || log.Category.StartsWith("LYRICS", StringComparison.OrdinalIgnoreCase),
        "Liquid Glass" => log.Category.StartsWith("LIQUIDGLASS", StringComparison.OrdinalIgnoreCase) || log.Category.StartsWith("GLASS", StringComparison.OrdinalIgnoreCase),
        "Memory & GC" => log.Category.StartsWith("MEMORY", StringComparison.OrdinalIgnoreCase) || log.Category.StartsWith("GC", StringComparison.OrdinalIgnoreCase) || log.Category.StartsWith("CROP", StringComparison.OrdinalIgnoreCase),
        _ => true
    };

    private static IEnumerable<DiagnosticLogEntry> FilterServiceLogs(IReadOnlyList<DiagnosticLogEntry> rawLogs, string filter) =>
        rawLogs.Where(l => MatchesServiceFilter(l, filter));

    private void ServiceCategoryFilterComboBox_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _lastServiceLogCount = -1;
        RefreshServiceLogs();
    }

    private void CopyAllLogsBtn_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var rawLogs = PerformanceDiagnosticService.Instance.GetRecentLogs();
            if (rawLogs.Count == 0) return;

            var sb = new System.Text.StringBuilder();
            foreach (var log in rawLogs)
            {
                sb.AppendLine($"{log.Timestamp:HH:mm:ss} [{log.Category}] {log.Message}");
            }

            Clipboard.SetText(sb.ToString());
            var btn = CopyAllLogsBtn;
            if (btn.Tag is UiScheduledTimer existingTimer)
            {
                existingTimer.Stop();
                existingTimer.Dispose();
                btn.Tag = null;
            }
            btn.Content = Loc.Get("debug.copied");

            var timer = new UiScheduledTimer { Interval = TimeSpan.FromSeconds(1.5) };
            timer.Tick += (s, ev) =>
            {
                timer.Stop();
                timer.Dispose();
                if (CopyAllLogsBtn != null)
                {
                    if (ReferenceEquals(CopyAllLogsBtn.Tag, timer))
                    {
                        CopyAllLogsBtn.Tag = null;
                    }
                    CopyAllLogsBtn.Content = Loc.Get("clipboard.copy");
                }
            };
            btn.Tag = timer;
            timer.Start();
        }
        catch (Exception ex)
        {
            RuntimeLog.Log("DEBUG-WINDOW", $"Clipboard copy failed: {ex.Message}");
        }
    }

    private void CopyServiceLogsBtn_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var rawLogs = PerformanceDiagnosticService.Instance.GetRecentServiceLogs();
            if (rawLogs.Count == 0) return;

            var sb = new System.Text.StringBuilder();
            foreach (var log in rawLogs)
            {
                sb.AppendLine($"{log.Timestamp:HH:mm:ss} [{log.Category}] {log.Message}");
            }

            Clipboard.SetText(sb.ToString());
            var btn = CopyServiceLogsBtn;
            if (btn.Tag is UiScheduledTimer existingTimer)
            {
                existingTimer.Stop();
                existingTimer.Dispose();
                btn.Tag = null;
            }
            btn.Content = Loc.Get("debug.copied");

            var timer = new UiScheduledTimer { Interval = TimeSpan.FromSeconds(1.5) };
            timer.Tick += (s, ev) =>
            {
                timer.Stop();
                timer.Dispose();
                if (CopyServiceLogsBtn != null)
                {
                    if (ReferenceEquals(CopyServiceLogsBtn.Tag, timer))
                    {
                        CopyServiceLogsBtn.Tag = null;
                    }
                    CopyServiceLogsBtn.Content = Loc.Get("debug.copyAll");
                }
            };
            btn.Tag = timer;
            timer.Start();
        }
        catch (Exception ex)
        {
            RuntimeLog.Log("DEBUG-WINDOW", $"Clipboard copy failed: {ex.Message}");
        }
    }

    private void ClearServiceLogsBtn_Click(object sender, RoutedEventArgs e)
    {
        PerformanceDiagnosticService.Instance.ClearServiceLogs();
        _lastServiceLogCount = -1;
        _serviceLogs.Clear();
        RefreshServiceLogs();
    }

    #endregion

    private static void SetBarPercent(ScaleTransform? scale, double percent)
    {
        if (scale == null) return;
        double clamped = Math.Clamp(percent / 100.0, 0.0, 1.0);
        if (Math.Abs(scale.ScaleX - clamped) > 0.005)
        {
            scale.ScaleX = clamped;
        }
    }

    private static string FormatMb(ulong bytes) =>
        (bytes / 1024.0 / 1024.0).ToString("0.0", Loc.GetCulture());

    private static string FormatGb(ulong bytes) =>
        (bytes / (1024.0 * 1024.0 * 1024.0)).ToString("0.0", Loc.GetCulture());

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

    private void CloseButton_Click(object sender, RoutedEventArgs e)
    {
        _updateTimer.Stop();
        _onClose?.Invoke();
    }

    private void LockStateCheckBox_Checked(object sender, RoutedEventArgs e)
    {
        _onLockViewChanged?.Invoke(true);
    }

    private void LockStateCheckBox_Unchecked(object sender, RoutedEventArgs e)
    {
        _onLockViewChanged?.Invoke(false);
    }

    private void DragNotchCheckBox_Checked(object sender, RoutedEventArgs e)
    {
        _onDragNotchChanged?.Invoke(true);
    }

    private void DragNotchCheckBox_Unchecked(object sender, RoutedEventArgs e)
    {
        _onDragNotchChanged?.Invoke(false);
    }

    private void ViewStateComboBox_SelectionChanged(object sender, System.Windows.Controls.SelectionChangedEventArgs e)
    {
        if (ViewStateComboBox.SelectedItem is System.Windows.Controls.ComboBoxItem item &&
            item.Tag is string tag && !string.IsNullOrEmpty(tag) &&
            tag != "Current" &&
            LockStateCheckBox is { IsChecked: not true })
        {
            LockStateCheckBox.IsChecked = true;
        }

        _onViewStateChanged?.Invoke((ViewStateComboBox.SelectedItem as System.Windows.Controls.ComboBoxItem)?.Tag as string ?? "Current");
    }

    private void ResetPositionBtn_Click(object sender, RoutedEventArgs e)
    {
        _onResetPosition?.Invoke();
    }

    private void ClearLogsBtn_Click(object sender, RoutedEventArgs e)
    {
        PerformanceDiagnosticService.Instance.ClearLogs();
        _lastLogCount = -1;
        _lastLogTimestamp = DateTime.MinValue;
        _diagnosticLogs.Clear();
        RefreshDiagnosticLogs();
    }
}
