using System.Globalization;
using System.Diagnostics;
using System.Windows;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using VNotch.Services;

namespace VNotch;

public partial class TranslationWindow
{
    private const double CharacterFadeMilliseconds = 100;
    private static readonly DependencyProperty ResultRevealTimeProperty = DependencyProperty.Register(
        "ResultRevealTime", typeof(double), typeof(TranslationWindow),
        new PropertyMetadata(0d, (owner, e) => ((TranslationWindow)owner).UpdateCharacterFades((double)e.NewValue)));
    private DispatcherOperation? _resultRevealStart;
    private int _resultRevealVersion;
    private Dictionary<int, CharacterReveal>? _resultRevealCharacters;
    private List<CharacterReveal>? _activeRevealChunks;
    private readonly Stopwatch _resultRevealClock = new();
    private bool _buildingReveal;
    // Instance-scoped so deterministic tests do not alter other windows' clocks.
    internal Func<DoubleAnimation, AnimationClock>? ResultRevealClockFactory { get; set; }
    private sealed record CharacterReveal(SolidColorBrush Brush, double Start);

    private void QueueResultReveal(int visiblePrefixLength = 0, bool preserveProgress = false)
    {
        if (!IsVisible || _dismissing || ResultText.Text.Length == 0 ||
            AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation)
        {
            StopResultReveal();
            return;
        }

        FrameworkElement target = MarkdownResult.Visibility == Visibility.Visible ? MarkdownResult : ResultText;
        bool append = preserveProgress || (visiblePrefixLength > 0 && target == ResultText);
        if (!append)
        {
            StopResultReveal();
            target.Opacity = 0;
            _resultRevealClock.Restart();
        }
        else if (!_resultRevealClock.IsRunning) _resultRevealClock.Start();
        // Coalesce token bursts and let normal layout finish before querying glyphs.
        // Keep the old brushes/clock alive: an append must not finish or restart a fade.
        _resultRevealStart?.Abort();
        int version = ++_resultRevealVersion;
        _resultRevealStart = Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(StartReveal));

        void StartReveal()
        {
            if (version != _resultRevealVersion) return;
            _resultRevealStart = null;
            if (!IsVisible || _dismissing || AnimationConfig.ReduceMotion || !AnimationConfig.ClientAreaAnimation)
            {
                StopResultReveal();
                return;
            }
            // A cold result can arrive before the text viewport has been
            // arranged. Query caret rectangles only once layout is usable.
            if (!append || !target.IsMeasureValid || !target.IsArrangeValid ||
                !ResultScroll.IsArrangeValid || ResultScroll.ViewportHeight <= 0)
            {
                _buildingReveal = true;
                try { target.UpdateLayout(); }
                finally { _buildingReveal = false; }
                if (version != _resultRevealVersion) return;
            }
            // Measure once after layout. The complete selectable text stays in place;
            // only the alpha of characters in the visible viewport changes per frame.
            var drawing = new DrawingGroup();
            var characters = new Dictionary<int, CharacterReveal>();
            var activeChunks = new List<CharacterReveal>();
            var previous = append ? _resultRevealCharacters : null;
            double elapsed = _resultRevealClock.Elapsed.TotalMilliseconds;
            int added = 0;
            double viewportHeight = ResultScroll.ViewportHeight;
            int first = 0;
            double opaqueHeight = 0;
            if (target == ResultText && append && target.Opacity > 0 && visiblePrefixLength > 0)
            {
                int activeOffset = visiblePrefixLength;
                if (previous != null)
                    foreach (var (offset, character) in previous)
                        if (character.Brush.Opacity < 1) activeOffset = Math.Min(activeOffset, offset);
                // Wrapping and bidi can reposition the current line. Rebuild it and
                // everything below it, painting completed lines as one opaque band.
                int line = ResultText.GetLineIndexFromCharacterIndex(Math.Max(0, Math.Min(activeOffset, ResultText.Text.Length) - 1));
                if (line > 0)
                {
                    first = Math.Max(0, ResultText.GetCharacterIndexFromLineIndex(line));
                    var bounds = ResultText.GetRectFromCharacterIndex(first);
                    if (bounds.IsEmpty) first = 0;
                    else opaqueHeight = Math.Clamp(bounds.Top, 0, target.ActualHeight);
                }
            }
            (int Offset, Rect Bounds)[] rects;
            _buildingReveal = true;
            try
            {
                rects = ResultChunkRects(first, viewportHeight).ToArray();
            }
            finally { _buildingReveal = false; }
            if (version != _resultRevealVersion) return;
            int freshCount = rects.Count(chunk => (previous == null || !previous.ContainsKey(chunk.Offset)) &&
                (!append || chunk.Offset >= visiblePrefixLength || target.Opacity == 0));
            double interval = Math.Min(24, 200d / Math.Max(1, freshCount));
            using (var context = drawing.Open())
            {
                context.DrawRectangle(Brushes.Transparent, null, new Rect(target.RenderSize));
                if (opaqueHeight > 0)
                    context.DrawRectangle(Brushes.Black, null, new Rect(0, 0, target.ActualWidth, opaqueHeight));
                foreach (var (offset, bounds) in rects)
                {
                    // Caret queries can finish a pending layout and trigger cancellation.
                    if (version != _resultRevealVersion) return;
                    if (bounds.IsEmpty || bounds.Width <= 0 || bounds.Height <= 0) continue;
                    if (bounds.Top >= viewportHeight) break;
                    SolidColorBrush brush = Brushes.Black;
                    if (previous != null && previous.TryGetValue(offset, out var existing))
                    {
                        characters[offset] = existing;
                        brush = existing.Brush;
                        if (brush.Opacity < 1) activeChunks.Add(existing);
                    }
                    else if (!append || offset >= visiblePrefixLength || target.Opacity == 0)
                    {
                        brush = new SolidColorBrush(Colors.Black) { Opacity = 0 };
                        var revealChunk = new CharacterReveal(brush, elapsed + added++ * interval);
                        characters[offset] = revealChunk;
                        activeChunks.Add(revealChunk);
                    }
                    context.DrawRectangle(brush, null, bounds);
                }
            }
            if (characters.Count == 0) { StopResultReveal(); return; }
            _resultRevealCharacters = characters;
            _activeRevealChunks = activeChunks;
            target.OpacityMask = new DrawingBrush(drawing)
            {
                ViewboxUnits = BrushMappingMode.Absolute,
                Viewbox = new Rect(target.RenderSize),
                ViewportUnits = BrushMappingMode.Absolute,
                Viewport = new Rect(target.RenderSize),
                Stretch = Stretch.None
            };
            target.Opacity = 1;
            double end = characters.Values.Max(character => character.Start) + CharacterFadeMilliseconds;
            if (end <= elapsed) { StopResultReveal(); return; }
            var reveal = new DoubleAnimation(elapsed, end, TimeSpan.FromMilliseconds(end - elapsed)) { FillBehavior = FillBehavior.HoldEnd };
            Timeline.SetDesiredFrameRate(reveal, Math.Min(60, AnimationConfig.TargetFps));
            reveal.Completed += (_, _) => { if (version == _resultRevealVersion) StopResultReveal(); };
            if (ResultRevealClockFactory is { } createClock)
                ApplyAnimationClock(ResultRevealTimeProperty, createClock(reveal));
            else BeginAnimation(ResultRevealTimeProperty, reveal);
        }
    }

    private IEnumerable<(int Offset, Rect Bounds)> ResultChunkRects(int first, double viewportHeight)
    {
        if (MarkdownResult.Visibility == Visibility.Visible)
        {
            int runOffset = 0;
            var cursor = MarkdownResult.Document.ContentStart;
            while (cursor != null && cursor.CompareTo(MarkdownResult.Document.ContentEnd) < 0)
            {
                if (cursor.GetPointerContext(LogicalDirection.Forward) == TextPointerContext.Text)
                {
                    string text = cursor.GetTextInRun(LogicalDirection.Forward);
                    int i = 0;
                    while (i < text.Length)
                    {
                        while (i < text.Length && char.IsWhiteSpace(text, i))
                            i += StringInfo.GetNextTextElementLength(text.AsSpan(i));
                        if (i >= text.Length) break;

                        int chunkStart = i;
                        int graphemes = 0;
                        while (i < text.Length && !char.IsWhiteSpace(text, i) && graphemes < 6)
                        {
                            i += StringInfo.GetNextTextElementLength(text.AsSpan(i));
                            graphemes++;
                        }

                        var leading = cursor.GetPositionAtOffset(chunkStart)!.GetCharacterRect(LogicalDirection.Forward);
                        var trailing = cursor.GetPositionAtOffset(i)!.GetCharacterRect(LogicalDirection.Backward);
                        if (leading.IsEmpty || trailing.IsEmpty) continue;
                        if (leading.Top >= viewportHeight) yield break;
                        // Same-line span: emit one combined band rectangle; wrapped word falls back cleanly.
                        if (Math.Abs(leading.Top - trailing.Top) <= 2)
                        {
                            double left = Math.Min(leading.Left, trailing.Left);
                            double right = Math.Max(leading.Right, trailing.Right);
                            if (right > left)
                                yield return (runOffset + chunkStart, new Rect(left, leading.Top, right - left, Math.Max(leading.Height, trailing.Height)));
                        }
                        else
                        {
                            for (int c = chunkStart, next; c < i; c = next)
                            {
                                next = c + StringInfo.GetNextTextElementLength(text.AsSpan(c));
                                var cLead = cursor.GetPositionAtOffset(c)!.GetCharacterRect(LogicalDirection.Forward);
                                var cTrail = cursor.GetPositionAtOffset(next)!.GetCharacterRect(LogicalDirection.Backward);
                                if (cLead.IsEmpty || cTrail.IsEmpty) continue;
                                if (cLead.Top >= viewportHeight) yield break;
                                double left = Math.Min(cLead.Left, cTrail.Left);
                                double right = Math.Max(cLead.Left, cTrail.Left);
                                if (right > left)
                                    yield return (runOffset + c, new Rect(left, cLead.Top, right - left, cLead.Height));
                            }
                        }
                    }
                    runOffset += text.Length;
                }
                cursor = cursor.GetNextContextPosition(LogicalDirection.Forward);
            }
            yield break;
        }

        string plain = ResultText.Text;
        int pos = first;
        while (pos < plain.Length)
        {
            while (pos < plain.Length && char.IsWhiteSpace(plain, pos))
                pos += StringInfo.GetNextTextElementLength(plain.AsSpan(pos));
            if (pos >= plain.Length) break;

            int chunkStart = pos;
            int graphemes = 0;
            while (pos < plain.Length && !char.IsWhiteSpace(plain, pos) && graphemes < 6)
            {
                pos += StringInfo.GetNextTextElementLength(plain.AsSpan(pos));
                graphemes++;
            }

            var leading = ResultText.GetRectFromCharacterIndex(chunkStart);
            var trailing = ResultText.GetRectFromCharacterIndex(pos - 1, trailingEdge: true);
            if (leading.IsEmpty || trailing.IsEmpty) continue;
            if (leading.Top >= viewportHeight) yield break;
            if (Math.Abs(leading.Top - trailing.Top) <= 2)
            {
                double left = Math.Min(leading.Left, trailing.Left);
                double right = Math.Max(leading.Right, trailing.Right);
                if (right > left)
                    yield return (chunkStart, new Rect(left, leading.Top, right - left, Math.Max(leading.Height, trailing.Height)));
            }
            else
            {
                for (int c = chunkStart, next; c < pos; c = next)
                {
                    next = c + StringInfo.GetNextTextElementLength(plain.AsSpan(c));
                    var cLead = ResultText.GetRectFromCharacterIndex(c);
                    var cTrail = ResultText.GetRectFromCharacterIndex(next - 1, trailingEdge: true);
                    if (cLead.IsEmpty || cTrail.IsEmpty) continue;
                    if (cLead.Top >= viewportHeight) yield break;
                    double left = Math.Min(cLead.Left, cTrail.Left);
                    double right = Math.Max(cLead.Left, cTrail.Left);
                    if (right > left)
                        yield return (c, new Rect(left, cLead.Top, right - left, cLead.Height));
                }
            }
        }
    }

    private void UpdateCharacterFades(double elapsed)
    {
        if (_activeRevealChunks == null || _activeRevealChunks.Count == 0) return;
        for (int i = _activeRevealChunks.Count - 1; i >= 0; i--)
        {
            var chunk = _activeRevealChunks[i];
            double progress = Math.Clamp((elapsed - chunk.Start) / CharacterFadeMilliseconds, 0, 1);
            // Never dim an existing glyph when a new animation clock is attached.
            if (progress > chunk.Brush.Opacity) chunk.Brush.Opacity = progress;
            if (progress >= 1)
            {
                int last = _activeRevealChunks.Count - 1;
                _activeRevealChunks[i] = _activeRevealChunks[last];
                _activeRevealChunks.RemoveAt(last);
            }
        }
    }

    private void ResultRevealLayoutChanged()
    {
        if (!_buildingReveal && _resultRevealCharacters != null && _resultRevealStart == null)
            QueueResultReveal(ResultText.Text.Length, preserveProgress: true);
    }

    private void StopResultReveal(bool revealImmediately = true)
    {
        ++_resultRevealVersion;
        _resultRevealStart?.Abort();
        _resultRevealStart = null;
        _resultRevealCharacters = null;
        _activeRevealChunks = null;
        _resultRevealClock.Reset();
        BeginAnimation(ResultRevealTimeProperty, null);
        SetValue(ResultRevealTimeProperty, 0d);
        ClearRevealTarget(ResultText, revealImmediately);
        ClearRevealTarget(MarkdownResult, revealImmediately);
    }

    private static void ClearRevealTarget(FrameworkElement target, bool revealImmediately)
    {
        double opacity = revealImmediately ? 1 : target.Opacity;
        target.BeginAnimation(OpacityProperty, null);
        target.Opacity = opacity;
        target.OpacityMask = null;
        target.Clip = null;
    }

    private void ResultRevealMotionChanged()
    {
        if (AnimationConfig.ReduceMotion) StopResultReveal();
    }
}
