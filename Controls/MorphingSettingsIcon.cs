using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

public partial class MorphingSettingsIcon : FrameworkElement
{
    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMorphSampleContourRequest
    {
        public double* RawXy;
        public double* Matrix6;
        public int RawPointCount;
        public int SampleCount;
        public byte IsClosed;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSampledContourStatsOut
    {
        public double CenterX;
        public double CenterY;
        public double MinX;
        public double BboxArea;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMorphComputePointsRequest
    {
        public double* FromXy;
        public double* ToXy;
        public double CenterX;
        public double CenterY;
        public double Progress;
        public int FromPointCount;
        public int ToPointCount;
        public int SampleCount;
        private int _pad0;
    }

    private static unsafe bool TrySampleContour(
        ReadOnlySpan<double> rawXy,
        int rawPointCount,
        ReadOnlySpan<double> matrix6,
        bool isClosed,
        Span<double> sampledXy,
        out VnSampledContourStatsOut stats)
    {
        fixed (double* pRaw = rawXy, pMatrix = matrix6, pOut = sampledXy)
        {
            var req = new VnMorphSampleContourRequest
            {
                RawXy = pRaw,
                Matrix6 = pMatrix,
                RawPointCount = rawPointCount,
                SampleCount = Samples,
                IsClosed = isClosed ? (byte)1 : (byte)0
            };
            return vn_morph_settings_icon_sample_contour_v2(in req, pOut, sampledXy.Length, out stats) == 0;
        }
    }

    private static unsafe void ComputeInterpolatedPoints(
        ReadOnlySpan<double> source,
        ReadOnlySpan<double> destination,
        Point center,
        double progress,
        Span<double> coords)
    {
        fixed (double* pFrom = source, pTo = destination, pOut = coords)
        {
            var req = new VnMorphComputePointsRequest
            {
                FromXy = pFrom,
                ToXy = pTo,
                CenterX = center.X,
                CenterY = center.Y,
                Progress = progress,
                FromPointCount = source.Length / 2,
                ToPointCount = destination.Length / 2,
                SampleCount = Samples
            };
            _ = vn_morph_settings_icon_compute_points_v2(in req, pOut, coords.Length, out _);
        }
    }

    protected virtual bool IsTextGeometry => false;
    private const int Samples = 96;
    private Geometry? _target;
    private Geometry? _display;
    private Func<double, Geometry>? _geometryAtProgress;
    private Transform _morphTransform = Transform.Identity;
    private Point[][] _from = Array.Empty<Point[]>();
    private Point[][] _to = Array.Empty<Point[]>();
    private Point[] _collapseCenters = Array.Empty<Point>();
    private PointCollection[] _framePoints = Array.Empty<PointCollection>();
    private static readonly PointCollection EmptyPoints = CreateEmptyPoints();
    private PathGeometry? _morphGeometry;
    private GeometryGroup? _progressGeometry;
    private Transform _renderTransform = Transform.Identity;
    private double _lastDrawProgress = double.NaN;
    private int _morphVersion;

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_morph_settings_icon_sample_contour_v2(
        in VnMorphSampleContourRequest req,
        double* outSampledXy,
        int capDoubles,
        out VnSampledContourStatsOut outStats);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_morph_settings_icon_compute_points_v2(
        in VnMorphComputePointsRequest req,
        double* outXy,
        int capDoubles,
        out int outPointCount);

    private static readonly DependencyProperty ProgressProperty = DependencyProperty.Register(
        "Progress", typeof(double), typeof(MorphingSettingsIcon),
        new FrameworkPropertyMetadata(1d, FrameworkPropertyMetadataOptions.AffectsRender));

    public static readonly DependencyProperty BrushProperty = DependencyProperty.Register(
        nameof(Brush), typeof(Brush), typeof(MorphingSettingsIcon),
        new FrameworkPropertyMetadata(null, FrameworkPropertyMetadataOptions.AffectsRender));

    public Brush? Brush
    {
        get => (Brush?)GetValue(BrushProperty);
        set => SetValue(BrushProperty, value);
    }

    public static readonly DependencyProperty GeometryProperty = DependencyProperty.Register(
        nameof(Geometry), typeof(Geometry), typeof(MorphingSettingsIcon),
        new FrameworkPropertyMetadata(null, (d, e) =>
        {
            if (d is MorphingSettingsIcon icon && e.NewValue is Geometry g)
            {
                icon.MorphTo(g, animate: icon.IsLoaded && !AnimationConfig.ReduceMotion);
            }
        }));

    public Geometry? Geometry
    {
        get => (Geometry?)GetValue(GeometryProperty);
        set => SetValue(GeometryProperty, value);
    }

    public MorphingSettingsIcon()
    {
        Unloaded += (_, _) =>
        {
            ++_morphVersion;
            BeginAnimation(ProgressProperty, null);
            SetValue(ProgressProperty, 1d);
            _display = _target;
            ReleaseMorphResources();
        };
    }

    protected override System.Windows.Automation.Peers.AutomationPeer OnCreateAutomationPeer() =>
        new System.Windows.Automation.Peers.FrameworkElementAutomationPeer(this);

    public void MorphTo(Geometry geometry, bool animate = true, Rect? viewport = null,
        TimeSpan? duration = null, IEasingFunction? easing = null,
        Func<double, Geometry>? geometryAtProgress = null)
    {
        var next = geometry.IsFrozen ? geometry : geometry.Clone();
        Rect bounds = viewport ?? next.Bounds;
        if (bounds.IsEmpty || bounds.Width <= 0 || bounds.Height <= 0) return;
        double scale = 48 / Math.Max(bounds.Width, bounds.Height);
        var matrix = Matrix.Identity;
        matrix.Translate(-bounds.X - bounds.Width / 2, -bounds.Y - bounds.Height / 2);
        matrix.Scale(scale, scale);
        matrix.Translate(28, 28);
        if (IsTextGeometry) matrix = Matrix.Identity;
        var normalized = new GeometryGroup { FillRule = FillRule.Nonzero, Transform = new MatrixTransform(matrix) };
        normalized.Children.Add(next);
        normalized.Freeze();

        var previous = _display;
        int version = ++_morphVersion;
        ReleaseMorphResources();
        _lastDrawProgress = double.NaN;
        _target = normalized;
        BeginAnimation(ProgressProperty, null);
        SetValue(ProgressProperty, 1d);
        if (!animate || !IsLoaded || previous == null || AnimationConfig.ReduceMotion)
        {
            _display = _target;
            InvalidateVisual();
            return;
        }
        _geometryAtProgress = geometryAtProgress;
        _morphTransform = normalized.Transform;
        if (geometryAtProgress == null)
        {
            _from = Sample(previous, out var fromCenters);
            _to = Sample(normalized, out var toCenters);
            _collapseCenters = new Point[Math.Max(_from.Length, _to.Length)];
            _framePoints = new PointCollection[_collapseCenters.Length];
            _morphGeometry = new PathGeometry { FillRule = FillRule.Nonzero };
            for (int i = 0; i < _collapseCenters.Length; i++)
            {
                var segment = new PolyLineSegment { IsStroked = false };
                var points = new PointCollection(Samples - 1);
                for (int point = 1; point < Samples; point++) points.Add(default);
                _framePoints[i] = points;
                segment.Points = points;
                var figure = new PathFigure { IsFilled = true, IsClosed = true };
                figure.Segments.Add(segment);
                _morphGeometry.Figures.Add(figure);
                if (i < _from.Length && i < _to.Length) continue;
                _collapseCenters[i] = i < _from.Length ? fromCenters[i] : toCenters[i];
            }
        }
        else
        {
            _progressGeometry = new GeometryGroup { Transform = _morphTransform };
        }
        var animation = new DoubleAnimation(0, 1, duration ?? TimeSpan.FromMilliseconds(420))
        {
            EasingFunction = easing ?? new CubicEase { EasingMode = EasingMode.EaseOut }
        };
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        animation.Completed += (_, _) =>
        {
            if (version != _morphVersion) return;
            BeginAnimation(ProgressProperty, null);
            SetValue(ProgressProperty, 1d);
            _display = _target;
            ReleaseMorphResources();
            InvalidateVisual();
        };
        SetValue(ProgressProperty, 0d);
        BeginAnimation(ProgressProperty, animation);
    }

    private void ReleaseMorphResources()
    {
        _geometryAtProgress = null;
        _from = Array.Empty<Point[]>();
        _to = Array.Empty<Point[]>();
        _framePoints = Array.Empty<PointCollection>();
        _collapseCenters = Array.Empty<Point>();
        _morphGeometry = null;
        _progressGeometry = null;
        _morphTransform = Transform.Identity;
    }

    private static PointCollection CreateEmptyPoints()
    {
        var points = new PointCollection();
        points.Freeze();
        return points;
    }

    private Point[][] Sample(Geometry geometry, out Point[] sortedCenters)
    {
        var flat = geometry.GetFlattenedPathGeometry(0.1, ToleranceType.Absolute);
        Matrix transform = flat.Transform?.Value ?? Matrix.Identity;
        Span<double> matrix6 = stackalloc double[6]
        {
            transform.M11,
            transform.M12,
            transform.M21,
            transform.M22,
            transform.OffsetX,
            transform.OffsetY
        };

        var contours = new List<Point[]>(flat.Figures.Count);
        var centers = new List<Point>(flat.Figures.Count);
        var sortKeys = new List<double>(flat.Figures.Count);
        Span<double> sampledXy = stackalloc double[Samples * 2];
        Span<double> stackRawXy = stackalloc double[512];

        for (int f = 0; f < flat.Figures.Count; f++)
        {
            var figure = flat.Figures[f];
            int rawCount = 1;
            for (int s = 0; s < figure.Segments.Count; s++)
            {
                var segment = figure.Segments[s];
                if (segment is LineSegment) rawCount++;
                else if (segment is PolyLineSegment polyline) rawCount += polyline.Points.Count;
            }
            if (rawCount < 2) continue;

            Span<double> rawXy = rawCount <= 256 ? stackRawXy[..(rawCount * 2)] : new double[rawCount * 2];

            int writeIdx = 0;
            rawXy[writeIdx++] = figure.StartPoint.X;
            rawXy[writeIdx++] = figure.StartPoint.Y;
            for (int s = 0; s < figure.Segments.Count; s++)
            {
                var segment = figure.Segments[s];
                if (segment is LineSegment line)
                {
                    rawXy[writeIdx++] = line.Point.X;
                    rawXy[writeIdx++] = line.Point.Y;
                }
                else if (segment is PolyLineSegment polyline)
                {
                    var pts = polyline.Points;
                    for (int p = 0; p < pts.Count; p++)
                    {
                        var pt = pts[p];
                        rawXy[writeIdx++] = pt.X;
                        rawXy[writeIdx++] = pt.Y;
                    }
                }
            }

            if (!TrySampleContour(rawXy, writeIdx / 2, matrix6, figure.IsClosed, sampledXy, out var stats))
            {
                continue;
            }

            var points = new Point[Samples];
            sampledXy.CopyTo(MemoryMarshal.Cast<Point, double>(points.AsSpan()));
            contours.Add(points);
            centers.Add(new Point(stats.CenterX, stats.CenterY));
            sortKeys.Add(IsTextGeometry ? stats.MinX : -stats.BboxArea);
        }

        int count = contours.Count;
        if (count == 0)
        {
            sortedCenters = Array.Empty<Point>();
            return Array.Empty<Point[]>();
        }

        var resultContours = contours.ToArray();
        sortedCenters = centers.ToArray();
        Span<int> order = count <= 64 ? stackalloc int[count] : new int[count];
        for (int i = 0; i < count; i++) order[i] = i;

        // Stable insertion sort matching Enumerable.OrderBy / OrderByDescending
        for (int i = 1; i < count; i++)
        {
            int pos = order[i];
            double key = sortKeys[pos];
            int j = i - 1;
            while (j >= 0 && sortKeys[order[j]] > key)
            {
                order[j + 1] = order[j];
                j--;
            }
            order[j + 1] = pos;
        }

        var orderedContours = new Point[count][];
        var orderedCenters = new Point[count];
        for (int i = 0; i < count; i++)
        {
            int srcIdx = order[i];
            orderedContours[i] = resultContours[srcIdx];
            orderedCenters[i] = sortedCenters[srcIdx];
        }

        sortedCenters = orderedCenters;
        return orderedContours;
    }

    protected override void OnRenderSizeChanged(SizeChangedInfo sizeInfo)
    {
        base.OnRenderSizeChanged(sizeInfo);
        var transform = new ScaleTransform(sizeInfo.NewSize.Width / 56, sizeInfo.NewSize.Height / 56);
        transform.Freeze();
        _renderTransform = transform;
    }

    protected override void OnRender(DrawingContext drawingContext)
    {
        if (_target == null) return;
        double progress = (double)GetValue(ProgressProperty);
        if (progress >= 1)
        {
            _display = _target;
            ReleaseMorphResources();
        }
        else if (progress == _lastDrawProgress)
        {
            // Repaint (brush/layout changes or duplicate render callbacks) can
            // reuse this frame's geometry without resampling its contours.
        }
        else if (_geometryAtProgress != null)
        {
            var shape = _progressGeometry!;
            shape.Children.Clear();
            shape.Children.Add(_geometryAtProgress(progress));
            _display = shape;
        }
        else
        {
            var shape = _morphGeometry!;
            Span<double> coords = stackalloc double[Samples * 2];
            for (int i = 0; i < shape.Figures.Count; i++)
            {
                ReadOnlySpan<double> source = i < _from.Length
                    ? MemoryMarshal.Cast<Point, double>(_from[i].AsSpan())
                    : ReadOnlySpan<double>.Empty;
                ReadOnlySpan<double> destination = i < _to.Length
                    ? MemoryMarshal.Cast<Point, double>(_to[i].AsSpan())
                    : ReadOnlySpan<double>.Empty;
                var center = _collapseCenters[i];
                var figure = shape.Figures[i];
                var points = _framePoints[i];

                ComputeInterpolatedPoints(source, destination, center, progress, coords);

                figure.StartPoint = new Point(coords[0], coords[1]);
                // Detach while writing so 95 point updates do not propagate
                // through the live geometry. Reattach once, without reallocating.
                var segment = (PolyLineSegment)figure.Segments[0];
                segment.Points = EmptyPoints;
                for (int point = 0; point < points.Count; point++)
                    points[point] = new Point(coords[point * 2 + 2], coords[point * 2 + 3]);
                segment.Points = points;
            }
            _display = shape;
        }
        _lastDrawProgress = progress;
        // RenderSize is authoritative even before the deferred SizeChanged callback.
        // Keep the normalized 56-unit geometry inside the current layout slot.
        if (!IsTextGeometry &&
            (Math.Abs(_renderTransform.Value.M11 - RenderSize.Width / 56) > 1e-6 ||
             Math.Abs(_renderTransform.Value.M22 - RenderSize.Height / 56) > 1e-6))
        {
            var transform = new ScaleTransform(RenderSize.Width / 56, RenderSize.Height / 56);
            transform.Freeze();
            _renderTransform = transform;
        }
        drawingContext.PushTransform(IsTextGeometry ? Transform.Identity : _renderTransform);
        drawingContext.DrawGeometry(Brush ?? VNotch.Services.UiPalette.PrimaryBrush, null, _display);
        drawingContext.Pop();
    }
}
