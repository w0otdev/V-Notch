using System.Buffers;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

internal static partial class AiMarkdown
{
    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMarkdownStreamStepRequest
    {
        internal byte* TailMd;
        internal uint TailLen;
        internal uint RevealWords;
        internal uint Flags;
        internal uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnMarkdownStreamStepOut
    {
        internal uint RevealedBytes;
        internal uint CommitBytes;
        internal VnOwnedBytes PostcardIr;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMarkdownCloseSpansRequest
    {
        public char* Md;
        public int Len;
        public VnMarkdownBoundarySummaryV2 Summary;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnMarkdownCloseSpansOut
    {
        public int InsertPos;
        public int WrittenLen;
    }

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_markdown_reveal_prefix(ReadOnlySpan<char> text, int length, int words, out int end);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_ai_markdown_close_stream_spans_v2(
        in VnMarkdownCloseSpansRequest req,
        char* outCloser,
        int cap,
        out VnMarkdownCloseSpansOut outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_markdown_stream_step_utf8(
        in VnMarkdownStreamStepRequest req,
        out VnMarkdownStreamStepOut outStep);

    internal static int RevealPrefixLength(ReadOnlySpan<char> text, int words)
    {
        if (text.IsEmpty || words >= text.Length) return text.Length;
        NativeResult.RequireSuccess(vn_markdown_reveal_prefix(text, text.Length, Math.Max(1, words), out int end),
            nameof(vn_markdown_reveal_prefix));
        return end;
    }

    internal static unsafe string CloseSpans(string markdown)
    {
        if (string.IsNullOrEmpty(markdown)) return markdown;

        var summary = ScanSpanBoundariesV2(markdown);
        Span<char> closer = stackalloc char[264];
        fixed (char* pMd = markdown)
        fixed (char* pCloser = closer)
        {
            var req = new VnMarkdownCloseSpansRequest
            {
                Md = pMd,
                Len = markdown.Length,
                Summary = summary
            };
            if (vn_ai_markdown_close_stream_spans_v2(in req, pCloser, closer.Length, out var res) != 0 ||
                res.WrittenLen <= 0)
            {
                return markdown;
            }

            return res.InsertPos == markdown.Length
                ? string.Concat(markdown, closer[..res.WrittenLen])
                : string.Concat(markdown.AsSpan(0, res.InsertPos), closer[..res.WrittenLen], markdown.AsSpan(res.InsertPos));
        }
    }

    private sealed record StreamInlineNode(
        MarkdownIrOpKind Kind,
        string Text,
        List<StreamInlineNode>? Children);

    internal sealed class StreamRenderer(bool uniformBold = false, FontFamily? font = null)
    {
        private readonly FontFamily? _font = font;
        private readonly MarkdownFlowOptions _flowOptions = ResolveFlowOptions(font, normalBody: false, uniformBold);
        internal FlowDocument Document { get; } = Render(string.Empty, font, uniformBold: uniformBold);

        private int _revealedChars;
        private int _committedBytes;
        private int _stableBlocks;
        private Paragraph? _paragraph;
        private readonly List<(StreamInlineNode Source, Span View)> _inlines = [];

        internal void FinalizeInPlace(string markdown)
        {
            if (_revealedChars < markdown.Length)
                Advance(markdown, int.MaxValue, fadeMilliseconds: 0);
            CoalesceParagraphRuns();
        }

        internal unsafe bool Advance(string markdown, int words, double fadeMilliseconds)
        {
            int previous = _revealedChars;
            _revealedChars += RevealPrefixLength(markdown.AsSpan(previous), words);
            if (_revealedChars == previous) return _revealedChars == markdown.Length;

            ReadOnlySpan<char> revealedSpan = markdown.AsSpan(0, _revealedChars);
            int maxBytes = Encoding.UTF8.GetMaxByteCount(revealedSpan.Length);
            byte[]? rented = maxBytes > 2048 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
            Span<byte> utf8 = rented is null ? stackalloc byte[2048] : rented;

            try
            {
                int totalBytes = Encoding.UTF8.GetBytes(revealedSpan, utf8);
                int tailStart = Math.Clamp(_committedBytes, 0, totalBytes);
                ReadOnlySpan<byte> tailUtf8 = utf8.Slice(tailStart, totalBytes - tailStart);

                VnMarkdownStreamStepOut step = default;
                List<MarkdownIrOp> ops;
                fixed (byte* pTail = tailUtf8)
                {
                    var req = new VnMarkdownStreamStepRequest
                    {
                        TailMd = pTail,
                        TailLen = (uint)tailUtf8.Length,
                        RevealWords = uint.MaxValue,
                        Flags = StreamCloseSpansFlag
                    };
                    try
                    {
                        NativeResult.RequireSuccess(
                            vn_markdown_stream_step_utf8(in req, out step),
                            nameof(vn_markdown_stream_step_utf8));
                        ops = MarkdownIrReader.Decode(step.PostcardIr.AsSpan());
                    }
                    finally
                    {
                        step.PostcardIr.Free();
                    }
                }

                int topBlocks = CountTopLevelBlocks(ops);
                if (topBlocks == 1 && TryExtractSimpleParagraph(ops, out var nodes) && UpdateParagraph(nodes, fadeMilliseconds))
                {
                    return _revealedChars == markdown.Length;
                }

                ApplyBlockRender(ops, topBlocks, (int)step.CommitBytes, fadeMilliseconds);
                return _revealedChars == markdown.Length;
            }
            finally
            {
                if (rented is not null) ArrayPool<byte>.Shared.Return(rented);
            }
        }

        private void ApplyBlockRender(
            List<MarkdownIrOp> ops,
            int topBlocks,
            int commitBytes,
            double fadeMilliseconds)
        {
            _paragraph = null;
            _inlines.Clear();

            List<System.Windows.Documents.Block> rendered = MarkdownWpfRenderer.RenderFlowBlocksFromIr(ops, _flowOptions);
            if (rendered.Count > 0)
            {
                System.Windows.Documents.Block last = rendered[^1];
                FadeLastWord(last.ContentStart, last.ContentEnd, fadeMilliseconds);
            }

            while (Document.Blocks.Count > _stableBlocks)
            {
                Document.Blocks.Remove(Document.Blocks.LastBlock);
            }
            foreach (System.Windows.Documents.Block block in rendered)
            {
                Document.Blocks.Add(block);
            }

            if (commitBytes > 0 && topBlocks > 1)
            {
                _stableBlocks += topBlocks - 1;
                _committedBytes += commitBytes;
            }
        }

        private bool UpdateParagraph(List<StreamInlineNode> nodes, double fade)
        {
            if (_paragraph == null)
            {
                while (Document.Blocks.Count > _stableBlocks)
                {
                    Document.Blocks.Remove(Document.Blocks.LastBlock);
                }
                _paragraph = new Paragraph { Margin = new Thickness(0, 0, 0, 8) };
                Document.Blocks.Add(_paragraph);
            }

            int index = 0;
            foreach (StreamInlineNode node in nodes)
            {
                if (index < _inlines.Count && SameInline(_inlines[index].Source, node))
                {
                    _inlines[index] = (node, _inlines[index].View);
                    index++;
                    continue;
                }

                if (index == _inlines.Count - 1 &&
                    node.Kind == MarkdownIrOpKind.Text &&
                    _inlines[index].Source.Kind == MarkdownIrOpKind.Text &&
                    node.Text.StartsWith(_inlines[index].Source.Text, StringComparison.Ordinal))
                {
                    Span view = _inlines[index].View;
                    string delta = node.Text[_inlines[index].Source.Text.Length..];
                    AppendTextDelta(view, delta, fade);
                    _inlines[index++] = (node, view);
                }
                else
                {
                    RemoveSuffix(index);
                    var view = new Span();
                    AppendStreamInlineNode(view.Inlines, node, _flowOptions);
                    if (fade > 0) FadeTextElement(view, fade);
                    _paragraph.Inlines.Add(view);
                    _inlines.Add((node, view));
                    index++;
                }
            }

            RemoveSuffix(index);
            return true;
        }

        private void AppendTextDelta(Span view, string delta, double fade)
        {
            if (string.IsNullOrEmpty(delta)) return;
            CoalesceSpanRuns(view);
            if (fade <= 0)
            {
                if (view.Inlines.LastInline is Run tail && tail.Tag == null)
                {
                    tail.Text += delta;
                    return;
                }
                view.Inlines.Add(new Run(delta));
                return;
            }

            var run = new Run(delta) { Tag = "fading" };
            var ink = ((view.Foreground as SolidColorBrush) ?? SpotlightChatPalette.Primary).Clone();
            run.Foreground = ink;
            var anim = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(fade))
            {
                FillBehavior = FillBehavior.Stop
            };
            Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
            anim.Completed += (_, _) =>
            {
                run.Tag = null;
                run.ClearValue(TextElement.ForegroundProperty);
                CoalesceSpanRuns(view);
            };
            view.Inlines.Add(run);
            ink.BeginAnimation(Brush.OpacityProperty, anim);
        }

        private void FadeTextElement(TextElement element, double fade)
        {
            if (fade <= 0) return;
            var ink = ((element.Foreground as SolidColorBrush) ?? SpotlightChatPalette.Primary).Clone();
            element.Foreground = ink;
            var anim = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(fade))
            {
                FillBehavior = FillBehavior.Stop
            };
            Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
            anim.Completed += (_, _) => element.ClearValue(TextElement.ForegroundProperty);
            ink.BeginAnimation(Brush.OpacityProperty, anim);
        }

        private void CoalesceParagraphRuns()
        {
            foreach (var (source, view) in _inlines)
            {
                if (source.Kind == MarkdownIrOpKind.Text)
                {
                    for (Inline? inline = view.Inlines.FirstInline; inline != null; inline = inline.NextInline)
                    {
                        if (inline is Run r)
                        {
                            r.Tag = null;
                            r.ClearValue(TextElement.ForegroundProperty);
                        }
                    }
                    CoalesceSpanRuns(view);
                }
            }
        }

        private static void CoalesceSpanRuns(Span view)
        {
            if (view.Inlines.Count <= 1) return;
            Run? lead = null;
            StringBuilder? merged = null;
            List<(Run Lead, string Text)>? toUpdate = null;
            var toRemove = new List<Inline>();
            foreach (Inline inline in view.Inlines)
            {
                if (inline is not Run run || run.Tag != null)
                {
                    if (lead != null && merged != null)
                    {
                        (toUpdate ??= []).Add((lead, merged.ToString()));
                        merged = null;
                    }
                    lead = null;
                    continue;
                }

                if (lead == null)
                {
                    lead = run;
                }
                else
                {
                    merged ??= new StringBuilder(lead.Text);
                    merged.Append(run.Text);
                    toRemove.Add(run);
                }
            }

            if (lead != null && merged != null) (toUpdate ??= []).Add((lead, merged.ToString()));
            if (toUpdate != null)
            {
                for (int i = 0; i < toUpdate.Count; i++) toUpdate[i].Lead.Text = toUpdate[i].Text;
            }
            for (int i = 0; i < toRemove.Count; i++) view.Inlines.Remove(toRemove[i]);
        }

        private static void AppendStreamInlineNode(InlineCollection target, StreamInlineNode node, MarkdownFlowOptions options)
        {
            if (node.Kind == MarkdownIrOpKind.Text)
            {
                target.Add(new Run(node.Text));
                return;
            }
            if (node.Kind == MarkdownIrOpKind.CodeInline)
            {
                target.Add(new Run(node.Text)
                {
                    FontFamily = options.CodeFont,
                    FontWeight = options.CodeFontWeight,
                    FontSize = 12,
                    Foreground = options.InlineCodeForeground,
                    Background = options.InlineCodeBackground
                });
                return;
            }
            if (node.Kind == MarkdownIrOpKind.SoftBreak)
            {
                target.Add(options.SoftBreakAsSpace ? new Run(" ") : new LineBreak());
                return;
            }
            if (node.Kind == MarkdownIrOpKind.HardBreak)
            {
                target.Add(new LineBreak());
                return;
            }

            Span span = node.Kind switch
            {
                MarkdownIrOpKind.StartStrong => new Bold { FontWeight = FontWeights.Bold },
                MarkdownIrOpKind.StartEmphasis => new Italic { FontStyle = FontStyles.Italic },
                _ => new Span { TextDecorations = TextDecorations.Strikethrough }
            };
            if (node.Children != null)
            {
                foreach (StreamInlineNode child in node.Children)
                {
                    AppendStreamInlineNode(span.Inlines, child, options);
                }
            }
            target.Add(span);
        }

        private void RemoveSuffix(int keep)
        {
            for (int i = _inlines.Count - 1; i >= keep; i--)
            {
                _paragraph!.Inlines.Remove(_inlines[i].View);
                _inlines.RemoveAt(i);
            }
        }

        private static bool SameInline(StreamInlineNode previous, StreamInlineNode next)
        {
            if (previous.Kind != next.Kind) return false;
            if (previous.Kind is MarkdownIrOpKind.Text or MarkdownIrOpKind.CodeInline
                or MarkdownIrOpKind.SoftBreak or MarkdownIrOpKind.HardBreak)
            {
                return string.Equals(previous.Text, next.Text, StringComparison.Ordinal);
            }

            if (previous.Children == null || next.Children == null || previous.Children.Count != next.Children.Count)
            {
                return false;
            }

            for (int i = 0; i < previous.Children.Count; i++)
            {
                if (!SameInline(previous.Children[i], next.Children[i])) return false;
            }
            return true;
        }

        private static int CountTopLevelBlocks(List<MarkdownIrOp> ops)
        {
            int depth = 0;
            int topBlocks = 0;
            foreach (MarkdownIrOp op in ops)
            {
                if (IsBlockStart(op.Kind))
                {
                    depth++;
                }
                else if (IsBlockEnd(op.Kind))
                {
                    if (depth > 0) depth--;
                    if (depth == 0) topBlocks++;
                }
                else if (op.Kind == MarkdownIrOpKind.Rule && depth == 0)
                {
                    topBlocks++;
                }
            }
            return topBlocks;
        }

        private static bool TryExtractSimpleParagraph(List<MarkdownIrOp> ops, out List<StreamInlineNode> nodes)
        {
            nodes = [];
            if (ops.Count < 2 || ops[0].Kind != MarkdownIrOpKind.StartParagraph || ops[^1].Kind != MarkdownIrOpKind.EndParagraph)
            {
                return false;
            }

            int index = 1;
            int end = ops.Count - 1;
            while (index < end)
            {
                if (!TryReadSimpleInline(ops, ref index, end, allowWrapper: true, out var node))
                {
                    return false;
                }
                nodes.Add(node);
            }
            return true;
        }

        private static bool TryReadSimpleInline(
            List<MarkdownIrOp> ops,
            ref int index,
            int end,
            bool allowWrapper,
            out StreamInlineNode node)
        {
            MarkdownIrOp op = ops[index++];
            if (op.Kind == MarkdownIrOpKind.Text)
            {
                node = new StreamInlineNode(MarkdownIrOpKind.Text, op.Text ?? string.Empty, null);
                return true;
            }
            if (op.Kind == MarkdownIrOpKind.CodeInline)
            {
                node = new StreamInlineNode(MarkdownIrOpKind.CodeInline, op.Text ?? string.Empty, null);
                return true;
            }
            if (op.Kind is MarkdownIrOpKind.SoftBreak or MarkdownIrOpKind.HardBreak)
            {
                node = new StreamInlineNode(op.Kind, string.Empty, null);
                return true;
            }

            if (!allowWrapper || op.Kind is not (MarkdownIrOpKind.StartStrong or MarkdownIrOpKind.StartEmphasis or MarkdownIrOpKind.StartStrikethrough))
            {
                node = null!;
                return false;
            }

            MarkdownIrOpKind endKind = op.Kind switch
            {
                MarkdownIrOpKind.StartStrong => MarkdownIrOpKind.EndStrong,
                MarkdownIrOpKind.StartEmphasis => MarkdownIrOpKind.EndEmphasis,
                _ => MarkdownIrOpKind.EndStrikethrough
            };

            var children = new List<StreamInlineNode>();
            while (index < end && ops[index].Kind != endKind)
            {
                if (!TryReadSimpleInline(ops, ref index, end, allowWrapper: false, out var child))
                {
                    node = null!;
                    return false;
                }
                children.Add(child);
            }

            if (index >= end || ops[index].Kind != endKind)
            {
                node = null!;
                return false;
            }
            index++;
            node = new StreamInlineNode(op.Kind, string.Empty, children);
            return true;
        }

        private static bool IsBlockStart(MarkdownIrOpKind kind) => kind is
            MarkdownIrOpKind.StartParagraph or MarkdownIrOpKind.StartHeading or
            MarkdownIrOpKind.StartBlockQuote or MarkdownIrOpKind.StartCodeBlock or
            MarkdownIrOpKind.StartList or MarkdownIrOpKind.StartItem or
            MarkdownIrOpKind.StartTable or MarkdownIrOpKind.StartTableHead or
            MarkdownIrOpKind.StartTableRow or MarkdownIrOpKind.StartTableCell;

        private static bool IsBlockEnd(MarkdownIrOpKind kind) => kind is
            MarkdownIrOpKind.EndParagraph or MarkdownIrOpKind.EndHeading or
            MarkdownIrOpKind.EndBlockQuote or MarkdownIrOpKind.EndCodeBlock or
            MarkdownIrOpKind.EndList or MarkdownIrOpKind.EndItem or
            MarkdownIrOpKind.EndTable or MarkdownIrOpKind.EndTableHead or
            MarkdownIrOpKind.EndTableRow or MarkdownIrOpKind.EndTableCell;

        private static void FadeLastWord(TextPointer start, TextPointer end, double milliseconds)
        {
            if (milliseconds <= 0) return;
            for (var p = end; p != null && p.CompareTo(start) > 0; p = p.GetNextContextPosition(LogicalDirection.Backward))
            {
                if (p.GetPointerContext(LogicalDirection.Backward) != TextPointerContext.Text) continue;
                string text = p.GetTextInRun(LogicalDirection.Backward);
                int last = text.Length;
                while (last > 0 && char.IsWhiteSpace(text[last - 1])) last--;
                if (last == 0) continue;
                int first = last - 1;
                while (first > 0 && !char.IsWhiteSpace(text[first - 1])) first--;
                var ink = ((p.Parent as TextElement)?.Foreground as SolidColorBrush ?? SpotlightChatPalette.Primary).Clone();
                _ = new Span(p.GetPositionAtOffset(first - text.Length), p.GetPositionAtOffset(last - text.Length)) { Foreground = ink };
                var anim = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(milliseconds))
                { FillBehavior = FillBehavior.Stop };
                Timeline.SetDesiredFrameRate(anim, AnimationConfig.TargetFps);
                ink.BeginAnimation(Brush.OpacityProperty, anim);
                return;
            }
        }
    }
}
