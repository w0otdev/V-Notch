using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Presenters;

internal sealed partial class KaraokeLyricsPresenter
{
    private sealed class WordVisual(Run run, Color sung, Color pending)
    {
        internal Run Run { get; } = run;
        internal GradientStop Head { get; } = new(sung, -0.28);
        internal GradientStop Tail { get; } = new(pending, 0);
        internal LinearGradientBrush Brush { get; } = new();

        internal void Stop()
        {
            // Preserve the rendered frame when this line becomes the outgoing layer.
            double head = Head.Offset, tail = Tail.Offset;
            Head.BeginAnimation(GradientStop.OffsetProperty, null);
            Tail.BeginAnimation(GradientStop.OffsetProperty, null);
            Head.Offset = head;
            Tail.Offset = tail;
        }
    }

    [System.Runtime.InteropServices.StructLayout(System.Runtime.InteropServices.LayoutKind.Sequential)]
    private unsafe struct VnKaraokeProgressRequest
    {
        public double Pos;
        public double* Starts;
        public double* Ends;
        public int Count;
        public int Pad0;
    }

    [System.Runtime.InteropServices.LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_foundation_karaoke_progress(
        in VnKaraokeProgressRequest req,
        double* outProgress);

    private unsafe void ComputeKaraokeProgress(double positionTicks)
    {
        fixed (double* pStarts = _starts, pEnds = _ends, pProgress = _progress)
        {
            var req = new VnKaraokeProgressRequest
            {
                Pos = positionTicks,
                Starts = pStarts,
                Ends = pEnds,
                Count = _progress.Length
            };
            _ = vn_foundation_karaoke_progress(in req, pProgress);
        }
    }

    private double[] _starts = [], _ends = [], _progress = [];
    private LyricWord[]? _words;
    private WordVisual[]? _visuals;
    private TextBlock? _block;
    private bool _boundsDirty;
    private double _lastBoundsWidth = -1;
    private double _lastBoundsHeight = -1;
    private Brush _sung = Brushes.White, _pending = Brushes.Gray;
    private TimeSpan _lastPosition;
    private TimeSpan _scheduledPosition;
    private long _scheduledTick;
    private bool _playing, _scheduled, _reduceMotion;

    internal void SetLine(TextBlock block, LyricLine line)
    {
        Clear();
        block.Text = line.Text;
        if (line.Words is not { Length: > 0 } words) return;
        int nextOffset = 0;
        foreach (var word in words)
        {
            if (word.Start < TimeSpan.Zero || word.End < word.Start || word.Offset < nextOffset ||
                word.Length < 0 || word.Offset > line.Text.Length - word.Length) return;
            nextOffset = word.Offset + word.Length;
        }
        _words = words;
        _starts = new double[words.Length];
        _ends = new double[words.Length];
        _progress = new double[words.Length];
        _visuals = new WordVisual[words.Length];
        Color sung = (block.Foreground as SolidColorBrush)?.Color ?? Colors.White;
        sung.A = 255;
        Color pending = sung;
        pending.A = 100;
        _sung = new SolidColorBrush(sung);
        _sung.Freeze();
        _pending = new SolidColorBrush(pending);
        _pending.Freeze();
        block.Inlines.Clear();
        int offset = 0;
        for (int i = 0; i < words.Length; i++)
        {
            var word = words[i];
            _starts[i] = word.Start.Ticks;
            _ends[i] = word.End.Ticks;
            if (word.Offset > offset) block.Inlines.Add(new Run(line.Text[offset..word.Offset]) { Foreground = _pending });
            var run = new Run(line.Text.Substring(word.Offset, word.Length)) { Foreground = _pending };
            var visual = new WordVisual(run, sung, pending);
            visual.Brush.StartPoint = new Point(0, 0);
            visual.Brush.EndPoint = new Point(1, 0);
            visual.Brush.GradientStops.Add(visual.Head);
            visual.Brush.GradientStops.Add(visual.Tail);
            _visuals[i] = visual;
            block.Inlines.Add(run);
            offset = word.Offset + word.Length;
        }
        if (offset < line.Text.Length) block.Inlines.Add(new Run(line.Text[offset..]) { Foreground = _pending });
        _block = block;
        _boundsDirty = true;
        _lastBoundsWidth = -1;
        _lastBoundsHeight = -1;
        _block.LayoutUpdated += OnBlockLayoutUpdated;
        TrySyncWordBounds();
    }

    private void OnBlockLayoutUpdated(object? sender, EventArgs e)
    {
        if (_block == null || _visuals == null) return;
        if (!_boundsDirty &&
            Math.Abs(_block.ActualWidth - _lastBoundsWidth) < 0.5 &&
            Math.Abs(_block.ActualHeight - _lastBoundsHeight) < 0.5)
        {
            return;
        }
        TrySyncWordBounds();
    }

    private void TrySyncWordBounds()
    {
        if (_block == null || _visuals == null || !_block.IsArrangeValid || _block.ActualWidth <= 0)
            return;

        bool mappedAny = false;
        for (int i = 0; i < _visuals.Length; i++)
        {
            var visual = _visuals[i];
            Rect startRect = visual.Run.ContentStart.GetCharacterRect(LogicalDirection.Forward);
            Rect endRect = visual.Run.ContentEnd.GetCharacterRect(LogicalDirection.Backward);

            if (!startRect.IsEmpty && !endRect.IsEmpty)
            {
                double lineTolerance = Math.Max(4.0, Math.Max(startRect.Height, endRect.Height) * 0.5);
                if (Math.Abs(startRect.Top - endRect.Top) <= lineTolerance)
                {
                    bool isRtl = startRect.Left > endRect.Left;
                    double startX = isRtl ? startRect.Right : startRect.Left;
                    double endX = isRtl ? endRect.Left : endRect.Right;
                    if (Math.Abs(endX - startX) >= 1.0)
                    {
                        visual.Brush.MappingMode = BrushMappingMode.Absolute;
                        visual.Brush.StartPoint = new Point(startX, 0);
                        visual.Brush.EndPoint = new Point(endX, 0);
                        mappedAny = true;
                        continue;
                    }
                }
            }

            visual.Brush.MappingMode = BrushMappingMode.RelativeToBoundingBox;
            visual.Brush.StartPoint = new Point(0, 0);
            visual.Brush.EndPoint = new Point(1, 0);
        }

        if (mappedAny)
        {
            _boundsDirty = false;
            _lastBoundsWidth = _block.ActualWidth;
            _lastBoundsHeight = _block.ActualHeight;
        }
    }

    internal void Update(TimeSpan position, bool playing)
    {
        if (_words == null || _visuals == null) return;
        long tick = System.Diagnostics.Stopwatch.GetTimestamp();
        bool reduceMotion = AnimationConfig.ReduceMotion;
        double elapsed = _scheduledTick == 0 ? 0 : (tick - _scheduledTick) / (double)System.Diagnostics.Stopwatch.Frequency;
        bool resync = !_scheduled || playing != _playing || reduceMotion != _reduceMotion ||
            ((!playing || reduceMotion) && position != _lastPosition) ||
            Math.Abs((position - _scheduledPosition).TotalSeconds - (_playing ? elapsed : 0)) > 0.1;
        _lastPosition = position;
        _playing = playing;
        _reduceMotion = reduceMotion;
        if (!resync) return;
        _scheduled = true;
        _scheduledTick = tick;
        _scheduledPosition = position;
        ComputeKaraokeProgress(position.Ticks);
        for (int i = 0; i < _visuals.Length; i++)
        {
            var visual = _visuals[i];
            var word = _words[i];
            visual.Stop();
            if (_progress[i] == -2) { visual.Run.Foreground = _sung; continue; }
            if (_progress[i] == -1 && (!playing || reduceMotion)) { visual.Run.Foreground = _pending; continue; }
            double progress = Math.Max(0, _progress[i]);
            visual.Run.Foreground = visual.Brush;
            visual.Head.Offset = -0.28 + 1.28 * progress;
            visual.Tail.Offset = 1.28 * progress;
            if (!playing || reduceMotion) continue;
            TimeSpan delay = word.Start > position ? word.Start - position : TimeSpan.Zero;
            TimeSpan remaining = word.End > position ? word.End - (word.Start > position ? word.Start : position) : TimeSpan.Zero;
            // Schedule the whole line once; short syllables must not wait for the 100 ms UI timer.
            Animate(visual.Head, 1, remaining, delay);
            Animate(visual.Tail, 1.28, remaining, delay);
        }
    }

    private static void Animate(GradientStop stop, double end, TimeSpan remaining, TimeSpan delay)
    {
        var animation = new DoubleAnimation(stop.Offset, end, remaining) { BeginTime = delay };
        Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
        stop.BeginAnimation(GradientStop.OffsetProperty, animation);
    }

    internal void Clear()
    {
        Suspend();
        if (_block != null)
        {
            _block.LayoutUpdated -= OnBlockLayoutUpdated;
            _block = null;
        }
        _boundsDirty = false;
        _lastBoundsWidth = -1;
        _lastBoundsHeight = -1;
        _words = null;
        _starts = _ends = _progress = [];
        _visuals = null;
        _scheduledTick = 0;
    }

    internal void Suspend()
    {
        if (_scheduled && _visuals != null)
            foreach (var visual in _visuals) visual.Stop();
        _scheduled = false;
    }
}
