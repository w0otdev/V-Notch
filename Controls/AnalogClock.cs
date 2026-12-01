using System;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public partial class AnalogClock : FrameworkElement
{
    [StructLayout(LayoutKind.Sequential)]
    private struct VnAnalogClockTicksRequest
    {
        public double CenterX;
        public double CenterY;
        public double Radius;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnClockTickSegmentV2
    {
        public double X1;
        public double Y1;
        public double X2;
        public double Y2;
        public byte IsMajor;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnClockHandAnglesRequest
    {
        public int Hour;
        public int Minute;
        public int Second;
        public int Millisecond;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnClockHandAnglesOut
    {
        public double HourAngle;
        public double MinuteAngle;
        public double SecondAngle;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_analog_clock_calculate_face_radius(
        double width, double height, double facePadding, out double outRadius);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_analog_clock_compute_hand_angles_v2(
        in VnClockHandAnglesRequest req,
        out VnClockHandAnglesOut outAngles);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_analog_clock_compute_ticks_v2(
        in VnAnalogClockTicksRequest req,
        Span<VnClockTickSegmentV2> outSegments, int segmentCap, out int outWritten);

    private static readonly Brush HandBrush = VNotch.Services.UiPalette.PrimaryBrush;
    private static readonly Brush MajorTickBrush = VNotch.Services.UiPalette.PrimaryBrush;
    private static readonly Brush MinorTickBrush = CreateFrozenBrush(0x6E, 0x6E, 0x73);
    private static readonly Brush AccentBrush = CreateFrozenBrush(0xE0, 0x23, 0x1F);
    private static readonly Brush HubHoleBrush = CreateFrozenBrush(0x0A, 0x0A, 0x0A);
    private static readonly Pen MinorTickPen = CreateFrozenPen(MinorTickBrush, 1.0);
    private static readonly Pen MajorRulerPen = CreateFrozenPen(MajorTickBrush, 1.4);
    private static readonly Typeface DateTypeface = new(
        new FontFamily(VNotch.Services.AppFonts.Location + "#SF Pro Display"),
        FontStyles.Normal, FontWeights.Bold, FontStretches.Normal);

    private readonly UiScheduledTimer _timer;
    private readonly UiScheduledTimer _sweepStartDelay;
    private bool _isRunning;

    private const int SweepStartDelayMs = 480;
    private const double FacePadding = 4.0;

    public static readonly DependencyProperty ShowDateProperty =
        DependencyProperty.Register(
            nameof(ShowDate),
            typeof(bool),
            typeof(AnalogClock),
            new FrameworkPropertyMetadata(true, OnShowDateChanged));

    public bool ShowDate
    {
        get => (bool)GetValue(ShowDateProperty);
        set => SetValue(ShowDateProperty, value);
    }

    private static void OnShowDateChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is AnalogClock clock)
        {
            clock._staticFace = null;
            clock.InvalidateVisual();
        }
    }

    private DrawingGroup? _staticFace;
    private double _cachedR = -1, _cachedCx = -1, _cachedCy = -1, _cachedPpd = -1;
    private int _cachedDay = -1;

    private static Brush CreateFrozenBrush(byte r, byte g, byte b)
    {
        var brush = new SolidColorBrush(Color.FromRgb(r, g, b));
        brush.Freeze();
        return brush;
    }

    private static Pen CreateFrozenPen(Brush brush, double thickness)
    {
        var pen = new Pen(brush, thickness) { StartLineCap = PenLineCap.Round, EndLineCap = PenLineCap.Round };
        pen.Freeze();
        return pen;
    }

    public AnalogClock()
    {
        TextOptions.SetTextFormattingMode(this, TextFormattingMode.Ideal);
        TextOptions.SetTextRenderingMode(this, TextRenderingMode.Grayscale);
        TextOptions.SetTextHintingMode(this, TextHintingMode.Animated);

        _timer = new UiScheduledTimer(DispatcherPriority.Render)
        {
            Interval = TimeSpan.FromMilliseconds(33)
        };
        _timer.Tick += (_, _) =>
        {
            if (UpdateFrame(DateTime.Now)) InvalidateVisual();
        };

        _sweepStartDelay = new UiScheduledTimer(DispatcherPriority.Normal)
        {
            Interval = TimeSpan.FromMilliseconds(SweepStartDelayMs)
        };
        _sweepStartDelay.Tick += OnSweepStartDelayElapsed;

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

        InvalidateVisual();
        _sweepStartDelay.Start();
    }

    private void OnSweepStartDelayElapsed(object? sender, EventArgs e)
    {
        _sweepStartDelay.Stop();
        if (!_isRunning) return;
        _timer.Start();
        InvalidateVisual();
    }

    private void StopTimer()
    {
        if (!_isRunning) return;
        _isRunning = false;
        _sweepStartDelay.Stop();
        _timer.Stop();
    }

    protected override void OnRender(DrawingContext drawingContext) =>
        RenderFrame(drawingContext, DateTime.Now);

    protected override void OnDpiChanged(DpiScale oldDpi, DpiScale newDpi)
    {
        base.OnDpiChanged(oldDpi, newDpi);
        _staticFace = null;
        InvalidateVisual();
    }

    // The retained drawing observes these transforms. A normal clock tick only
    // updates resource angles; it does not need a new UIElement render/layout pass.
    internal bool UpdateFrame(DateTime now)
    {
        if (!_hasDrawnHands || _staticFace == null || _cachedDay != now.Day)
            return true;
        UpdateHandAngles(now);
        return false;
    }

    internal void RenderFrame(DrawingContext drawingContext, DateTime now)
    {
        double w = ActualWidth;
        double h = ActualHeight;
        if (w <= 0 || h <= 0) return;

        double r = CalculateFaceRadius(w, h);
        if (r <= 0) return;
        var center = new Point(w / 2.0, h / 2.0);

        double ppd = VisualTreeHelper.GetDpi(this).PixelsPerDip;
        if (_staticFace == null || Math.Abs(_cachedR - r) > 0.001 || Math.Abs(_cachedCx - center.X) > 0.001 ||
            Math.Abs(_cachedCy - center.Y) > 0.001 || _cachedDay != now.Day || Math.Abs(_cachedPpd - ppd) > 0.001)
        {
            _staticFace = BuildStaticFace(center, r, now.Day, ppd);
            _cachedR = r;
            _cachedCx = center.X;
            _cachedCy = center.Y;
            _cachedDay = now.Day;
            _cachedPpd = ppd;
        }

        drawingContext.DrawDrawing(_staticFace);
        DrawHands(drawingContext, center, r, now);
        DrawCenterHub(drawingContext, center, r);
    }

    internal static double CalculateFaceRadius(double width, double height) =>
        vn_analog_clock_calculate_face_radius(width, height, FacePadding, out double radius) == 0 ? radius : 0.0;

    private DrawingGroup BuildStaticFace(Point center, double r, int day, double pixelsPerDip)
    {
        bool showDate = ShowDate;
        var group = new DrawingGroup();
        using (var dc = group.Open())
        {
            DrawTicks(dc, center, r);
            DrawHourMarkers(dc, center, r, skipThree: showDate);
            if (showDate)
                DrawDate(dc, center, r, day, pixelsPerDip);
        }
        group.Freeze();
        return group;
    }

    private static void DrawTicks(DrawingContext dc, Point center, double r)
    {
        Span<VnClockTickSegmentV2> segments = stackalloc VnClockTickSegmentV2[60];
        var req = new VnAnalogClockTicksRequest { CenterX = center.X, CenterY = center.Y, Radius = r };
        if (vn_analog_clock_compute_ticks_v2(in req, segments, segments.Length, out int written) != 0)
            return;

        for (int i = 0; i < written; i++)
        {
            ref readonly var seg = ref segments[i];
            dc.DrawLine(
                seg.IsMajor != 0 ? MajorRulerPen : MinorTickPen,
                new Point(seg.X1, seg.Y1),
                new Point(seg.X2, seg.Y2));
        }
    }

    private static void DrawHourMarkers(DrawingContext dc, Point center, double r, bool skipThree)
    {
        double markerLen = r * 0.18;
        double thickness = Math.Max(2.0, r * 0.075);
        double markerCenter = r * 0.70;

        for (int h = 0; h < 12; h++)
        {
            if (skipThree && h == 3) continue;

            double angle = h * 30.0;
            dc.PushTransform(new RotateTransform(angle, center.X, center.Y));
            var rect = new Rect(
                center.X - thickness / 2.0,
                center.Y - (markerCenter + markerLen / 2.0),
                thickness,
                markerLen);
            dc.DrawRoundedRectangle(MajorTickBrush, null, rect, thickness / 2.0, thickness / 2.0);
            dc.Pop();
        }
    }

    private static void DrawDate(DrawingContext dc, Point center, double r, int day, double pixelsPerDip)
    {
        double fontSize = r * 0.30;
        var text = new FormattedText(
            day.ToString(CultureInfo.InvariantCulture),
            CultureInfo.InvariantCulture,
            FlowDirection.LeftToRight,
            DateTypeface,
            fontSize,
            AccentBrush,
            pixelsPerDip);

        double cx = center.X + r * 0.56;
        double cy = center.Y;
        var origin = new Point(cx - text.Width / 2.0, cy - text.Height / 2.0);
        dc.DrawText(text, origin);
    }

    private bool _hasDrawnHands;
    private readonly RotateTransform _hourRotation = new();
    private readonly RotateTransform _minuteRotation = new();
    private readonly RotateTransform _secondRotation = new();

    private void DrawHands(DrawingContext dc, Point center, double r, DateTime now)
    {
        UpdateHandAngles(now);
        DrawRetainedHand(dc, center, _hourRotation, HandBrush,
            r * 0.52, r * 0.11, Math.Max(2.5, r * 0.085));
        DrawRetainedHand(dc, center, _minuteRotation, HandBrush,
            r * 0.74, r * 0.13, Math.Max(2.0, r * 0.065));
        DrawRetainedHand(dc, center, _secondRotation, AccentBrush,
            r * 0.82, r * 0.22, Math.Max(1.2, r * 0.022));
        _hasDrawnHands = true;
    }

    private void UpdateHandAngles(DateTime now)
    {
        var req = new VnClockHandAnglesRequest
        {
            Hour = now.Hour,
            Minute = now.Minute,
            Second = now.Second,
            Millisecond = now.Millisecond
        };
        if (vn_analog_clock_compute_hand_angles_v2(in req, out var angles) != 0)
            return;

        _hourRotation.Angle = angles.HourAngle;
        _minuteRotation.Angle = angles.MinuteAngle;
        _secondRotation.Angle = angles.SecondAngle;
    }

    private static void DrawRetainedHand(DrawingContext dc, Point center, RotateTransform rotation,
        Brush brush, double length, double tail, double thickness)
    {
        rotation.CenterX = center.X;
        rotation.CenterY = center.Y;
        dc.PushTransform(rotation);
        dc.DrawRoundedRectangle(brush, null,
            new Rect(center.X - thickness / 2.0, center.Y - length, thickness, length + tail),
            thickness / 2.0, thickness / 2.0);
        dc.Pop();
    }

    private static void DrawCenterHub(DrawingContext dc, Point center, double r)
    {
        double hub = Math.Max(2.5, r * 0.06);
        dc.DrawEllipse(AccentBrush, null, center, hub, hub);
        dc.DrawEllipse(HubHoleBrush, null, center, hub * 0.42, hub * 0.42);
    }
}
