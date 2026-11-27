using System.IO;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Navigation;
using VNotch.Services;
using VNotch.Services.Translation;
using WpfBlock = System.Windows.Documents.Block;
using WpfInline = System.Windows.Documents.Inline;
using WpfTable = System.Windows.Documents.Table;
using WpfTableCell = System.Windows.Documents.TableCell;
using WpfTableRow = System.Windows.Documents.TableRow;

namespace VNotch.Controls;

internal enum MarkdownLinkMode
{
    SafeHyperlink = 0,
    LabelWithUrlSuffix = 1,
}

internal sealed class MarkdownFlowOptions
{
    private static readonly FontFamily DefaultBodyFont = AppFonts.Get();
    private static readonly FontFamily DefaultCodeFont = new("Cascadia Mono, Cascadia Code, Consolas, monospace");
    private static readonly SolidColorBrush DefaultBodyForeground = Freeze(Color.FromRgb(218, 222, 228));
    private static readonly SolidColorBrush DefaultCodeForeground = Freeze(Color.FromRgb(226, 232, 240));
    private static readonly SolidColorBrush DefaultCodeBackground = Freeze(Color.FromArgb(200, 20, 20, 26));
    private static readonly SolidColorBrush DefaultCodeBorder = Freeze(Color.FromArgb(40, 255, 255, 255));
    private static readonly SolidColorBrush DefaultTableCellBorder = Freeze(Color.FromArgb(50, 255, 255, 255));
    private static readonly SolidColorBrush DefaultInlineCodeForeground = Freeze(Color.FromRgb(225, 225, 225));
    private static readonly SolidColorBrush DefaultInlineCodeBackground = Freeze(Color.FromArgb(36, 255, 255, 255));
    private static readonly SolidColorBrush DefaultQuoteBorder = Freeze(Color.FromRgb(85, 85, 85));
    private static readonly SolidColorBrush DefaultQuoteForeground = Freeze(Color.FromArgb(215, 255, 255, 255));
    private static readonly SolidColorBrush DefaultLinkForeground = Freeze(Color.FromRgb(96, 165, 250));

    public static MarkdownFlowOptions Default { get; } = new();

    public FontFamily BodyFont { get; init; } = DefaultBodyFont;
    public FontFamily CodeFont { get; init; } = DefaultCodeFont;
    public FontWeight CodeFontWeight { get; init; } = FontWeights.Normal;
    public double BodyFontSize { get; init; } = 13.5;
    public double BodyLineHeight { get; init; } = 22;
    public FontWeight BodyFontWeight { get; init; } = FontWeights.Normal;
    public Brush BodyForeground { get; init; } = DefaultBodyForeground;
    public Brush CodeForeground { get; init; } = DefaultCodeForeground;
    public Brush CodeBackground { get; init; } = DefaultCodeBackground;
    public Brush CodeBorder { get; init; } = DefaultCodeBorder;
    public Brush TableCellBorder { get; init; } = DefaultTableCellBorder;
    public Brush InlineCodeForeground { get; init; } = DefaultInlineCodeForeground;
    public Brush InlineCodeBackground { get; init; } = DefaultInlineCodeBackground;
    public Brush QuoteBorder { get; init; } = DefaultQuoteBorder;
    public Brush QuoteForeground { get; init; } = DefaultQuoteForeground;
    public Brush LinkForeground { get; init; } = DefaultLinkForeground;
    public MarkdownLinkMode LinkMode { get; init; } = MarkdownLinkMode.SafeHyperlink;
    public bool HttpsOnlyLinks { get; init; }
    public bool SoftBreakAsSpace { get; init; }

    private static SolidColorBrush Freeze(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }
}

internal sealed class MarkdownPanelOptions
{
    private static readonly FontFamily DefaultCodeFont = new("Consolas, SF Mono, Menlo, monospace");
    private static readonly SolidColorBrush DefaultBodyBrush = Freeze(Color.FromRgb(204, 204, 204));
    private static readonly SolidColorBrush DefaultHeadingBrush = Freeze(UiPalette.PrimaryColor);
    private static readonly SolidColorBrush DefaultBulletBrush = Freeze(Color.FromRgb(0, 102, 255));
    private static readonly SolidColorBrush DefaultMutedBrush = Freeze(Color.FromRgb(136, 136, 136));
    private static readonly SolidColorBrush DefaultCheckedBrush = Freeze(Color.FromRgb(0, 204, 102));
    private static readonly SolidColorBrush DefaultQuoteBorderBrush = Freeze(Color.FromRgb(64, 64, 64));
    private static readonly SolidColorBrush DefaultQuoteTextBrush = Freeze(Color.FromRgb(170, 170, 170));
    private static readonly SolidColorBrush DefaultRuleBrush = Freeze(Color.FromRgb(42, 42, 42));
    private static readonly SolidColorBrush DefaultCodeBgBrush = Freeze(Color.FromArgb(200, 20, 20, 26));
    private static readonly SolidColorBrush DefaultCodeBorderBrush = Freeze(Color.FromArgb(40, 255, 255, 255));
    private static readonly SolidColorBrush DefaultCodeTextBrush = Freeze(Color.FromRgb(226, 232, 240));
    private static readonly SolidColorBrush DefaultInlineCodeBgBrush = Freeze(Color.FromArgb(28, 255, 255, 255));
    private static readonly SolidColorBrush DefaultInlineCodeTextBrush = Freeze(Color.FromRgb(230, 230, 230));
    private static readonly SolidColorBrush DefaultTableHeaderBgBrush = Freeze(Color.FromArgb(18, 255, 255, 255));
    private static readonly SolidColorBrush DefaultTableBorderBrush = Freeze(Color.FromArgb(40, 255, 255, 255));

    public static MarkdownPanelOptions Default { get; } = new();

    public FontFamily? BodyFont { get; init; }
    public FontFamily CodeBlockFont { get; init; } = DefaultCodeFont;
    public FontWeight CodeBlockFontWeight { get; init; } = FontWeights.Normal;
    public FontFamily InlineCodeFont { get; init; } = DefaultCodeFont;
    public double BodyFontSize { get; init; } = 13;
    public double BodyLineHeight { get; init; } = 20;
    public FontWeight BodyFontWeight { get; init; } = FontWeights.Normal;
    public Thickness ParagraphMargin { get; init; } = new(0, 4, 0, 4);
    public bool SoftBreakAsSpace { get; init; }
    public bool LinkImages { get; init; }

    public Brush BodyForeground { get; init; } = DefaultBodyBrush;
    public Brush HeadingForeground { get; init; } = DefaultHeadingBrush;
    public Func<int, (double Size, FontWeight Weight, Thickness Margin)>? ResolveHeadingStyle { get; init; }

    public Brush ListTextForeground { get; init; } = DefaultBodyBrush;
    public Brush BulletForeground { get; init; } = DefaultBulletBrush;
    public Brush OrderedMarkerForeground { get; init; } = DefaultMutedBrush;
    public Brush CheckedTaskForeground { get; init; } = DefaultCheckedBrush;
    public Brush UncheckedTaskForeground { get; init; } = DefaultMutedBrush;
    public Thickness ListItemMargin { get; init; } = new(0, 4, 0, 4);
    public double BulletColumnWidth { get; init; }
    public double MarkerColumnWidth { get; init; }

    public Brush QuoteBorderBrush { get; init; } = DefaultQuoteBorderBrush;
    public Brush QuoteForeground { get; init; } = DefaultQuoteTextBrush;
    public Thickness QuotePadding { get; init; } = new(10, 2, 0, 2);
    public Thickness QuoteMargin { get; init; } = new(0, 4, 0, 4);

    public Brush ThematicBreakBrush { get; init; } = DefaultRuleBrush;
    public Thickness ThematicBreakMargin { get; init; } = new(0, 8, 0, 8);

    public Brush CodeBlockBackground { get; init; } = DefaultCodeBgBrush;
    public Brush CodeBlockBorderBrush { get; init; } = DefaultCodeBorderBrush;
    public Brush CodeBlockForeground { get; init; } = DefaultCodeTextBrush;
    public Brush InlineCodeForeground { get; init; } = DefaultInlineCodeTextBrush;
    public Brush? InlineCodeBackground { get; init; } = DefaultInlineCodeBgBrush;

    public Brush TableHeaderForeground { get; init; } = DefaultHeadingBrush;
    public Brush TableCellForeground { get; init; } = DefaultBodyBrush;
    public Brush TableBorderBrush { get; init; } = DefaultTableBorderBrush;
    public Brush? TableHeaderBackground { get; init; } = DefaultTableHeaderBgBrush;

    public Brush? BoldForeground { get; init; }
    public Brush? ItalicForeground { get; init; }
    public Brush LinkForeground { get; init; } = DefaultBulletBrush;
    public bool UnderlineLinks { get; init; }
    public bool HttpsOnlyLinks { get; init; }

    private static SolidColorBrush Freeze(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }
}

internal static partial class MarkdownWpfRenderer
{
    internal const int MaxIrNestingDepth = 128;

    private static void EnsureIrDepth(int depth)
    {
        if (depth > MaxIrNestingDepth)
        {
            throw new InvalidDataException($"Markdown IR nesting depth exceeded {MaxIrNestingDepth}.");
        }
    }

    internal static FlowDocument RenderFlowDocument(string markdown, MarkdownFlowOptions? options = null)
    {
        var opt = options ?? MarkdownFlowOptions.Default;
        var doc = new FlowDocument
        {
            PagePadding = new Thickness(0),
            FontSize = opt.BodyFontSize,
            FontWeight = opt.BodyFontWeight,
            FontFamily = opt.BodyFont,
            LineHeight = opt.BodyLineHeight,
            Foreground = opt.BodyForeground,
            Background = Brushes.Transparent
        };
        TextRenderingPolicy.ApplyDocumentDefaults(doc);

        if (string.IsNullOrEmpty(markdown))
        {
            return doc;
        }

        List<MarkdownIrOp> ops = AiMarkdown.ParseIr(markdown, opt.HttpsOnlyLinks, opt.SoftBreakAsSpace);
        int index = 0;
        while (index < ops.Count)
        {
            if (TryReadFlowBlock(ops, ref index, opt, out var block))
            {
                doc.Blocks.Add(block);
            }
        }

        return doc;
    }

    internal static List<WpfBlock> RenderFlowBlocksFromIr(IReadOnlyList<MarkdownIrOp> ops, MarkdownFlowOptions opt)
    {
        var blocks = new List<WpfBlock>();
        int index = 0;
        while (index < ops.Count)
        {
            if (TryReadFlowBlock(ops, ref index, opt, out var block))
            {
                blocks.Add(block);
            }
        }

        return blocks;
    }

    internal static void RenderToPanel(Panel targetPanel, string markdown, MarkdownPanelOptions? options = null)
    {
        targetPanel.Children.Clear();
        if (string.IsNullOrWhiteSpace(markdown))
        {
            return;
        }

        AppendToPanel(targetPanel, markdown, options);
    }

    internal static void AppendToPanel(Panel targetPanel, string markdown, MarkdownPanelOptions? options = null)
    {
        if (string.IsNullOrWhiteSpace(markdown))
        {
            return;
        }

        var opt = options ?? MarkdownPanelOptions.Default;
        try
        {
            if (opt.LinkImages)
            {
                AppendMarkdigPanel(targetPanel, markdown, opt);
                return;
            }

            List<MarkdownIrOp> ops = AiMarkdown.ParseIr(markdown, opt.HttpsOnlyLinks, opt.SoftBreakAsSpace);
            AppendIrBlocksToPanel(targetPanel, ops, opt);
        }
        catch (Exception ex) when (ex is not InvalidDataException)
        {
            var fallback = CreatePanelTextBlock(opt, opt.BodyForeground, opt.ParagraphMargin);
            fallback.Text = markdown;
            targetPanel.Children.Add(fallback);
        }
    }

    internal static void AppendIrBlocksToPanel(
        Panel targetPanel,
        IReadOnlyList<MarkdownIrOp> ops,
        MarkdownPanelOptions? options = null)
    {
        var opt = options ?? MarkdownPanelOptions.Default;
        int index = 0;
        while (index < ops.Count)
        {
            AppendIrBlockToPanel(targetPanel, ops, ref index, opt, listDepth: 0, irDepth: 0);
        }
    }

    internal static void PopulateInlines(
        InlineCollection target,
        string text,
        MarkdownPanelOptions? options = null,
        bool clearFirst = false)
    {
        if (clearFirst)
        {
            target.Clear();
        }

        if (string.IsNullOrEmpty(text))
        {
            return;
        }

        var opt = options ?? MarkdownPanelOptions.Default;
        int initialCount = target.Count;
        try
        {
            if (opt.LinkImages)
            {
                PopulateMarkdigInlines(target, text, opt);
            }
            else
            {
                List<MarkdownIrOp> ops = AiMarkdown.ParseIr(text, opt.HttpsOnlyLinks, opt.SoftBreakAsSpace);
                AppendIrDocumentInlines(target, ops, opt);
            }

            if (target.Count == initialCount)
            {
                target.Add(CreatePanelRun(text, opt));
            }
        }
        catch (Exception ex) when (ex is not InvalidDataException)
        {
            if (clearFirst)
            {
                target.Clear();
            }

            target.Add(CreatePanelRun(text, opt));
        }
    }

    internal static void AddFlowInlineOp(
        InlineCollection target,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        int irDepth = 0)
    {
        EnsureIrDepth(irDepth);
        MarkdownIrOp op = ops[index++];
        switch (op.Kind)
        {
            case MarkdownIrOpKind.Text:
                target.Add(new Run(op.Text ?? string.Empty));
                break;

            case MarkdownIrOpKind.CodeInline:
                target.Add(new Run(op.Text ?? string.Empty)
                {
                    FontFamily = opt.CodeFont,
                    FontSize = 12,
                    Foreground = opt.InlineCodeForeground,
                    Background = opt.InlineCodeBackground
                });
                break;

            case MarkdownIrOpKind.SoftBreak:
                target.Add(opt.SoftBreakAsSpace ? new Run(" ") : new LineBreak());
                break;

            case MarkdownIrOpKind.HardBreak:
                target.Add(new LineBreak());
                break;

            case MarkdownIrOpKind.TaskCheck:
                target.Add(new Run(op.Param != 0 ? "☑ " : "☐ "));
                break;

            case MarkdownIrOpKind.StartEmphasis:
                var italic = new Italic { FontStyle = FontStyles.Italic };
                ReadFlowInlinesUntil(italic.Inlines, ops, ref index, MarkdownIrOpKind.EndEmphasis, opt, irDepth + 1);
                target.Add(italic);
                break;

            case MarkdownIrOpKind.StartStrong:
                var bold = new Bold { FontWeight = FontWeights.Bold };
                ReadFlowInlinesUntil(bold.Inlines, ops, ref index, MarkdownIrOpKind.EndStrong, opt, irDepth + 1);
                target.Add(bold);
                break;

            case MarkdownIrOpKind.StartStrikethrough:
                var strike = new Span { TextDecorations = TextDecorations.Strikethrough };
                ReadFlowInlinesUntil(strike.Inlines, ops, ref index, MarkdownIrOpKind.EndStrikethrough, opt, irDepth + 1);
                target.Add(strike);
                break;

            case MarkdownIrOpKind.StartLink:
                target.Add(RenderFlowIrLink(op.Text, ops, ref index, opt, irDepth + 1));
                break;
        }
    }

    private static bool TryReadFlowBlock(
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        out WpfBlock block,
        int irDepth = 0)
    {
        EnsureIrDepth(irDepth);
        MarkdownIrOp op = ops[index++];
        switch (op.Kind)
        {
            case MarkdownIrOpKind.StartCodeBlock:
                block = CreateFlowCodeParagraph(ReadCodeBlockText(ops, ref index), opt);
                return true;

            case MarkdownIrOpKind.StartList:
                block = ReadFlowList(op.Param != 0, op.Start, ops, ref index, opt, irDepth + 1);
                return true;

            case MarkdownIrOpKind.StartTable:
                block = ReadFlowTable(op.Alignments ?? [], ops, ref index, opt, irDepth + 1);
                return true;

            case MarkdownIrOpKind.Rule:
                block = new Paragraph
                {
                    BorderBrush = opt.CodeBorder,
                    BorderThickness = new Thickness(0, 0, 0, 1),
                    Margin = new Thickness(0, 8, 0, 8)
                };
                return true;

            case MarkdownIrOpKind.StartBlockQuote:
                var section = new Section
                {
                    FontFamily = opt.BodyFont,
                    FontWeight = opt.BodyFontWeight,
                    BorderBrush = opt.QuoteBorder,
                    BorderThickness = new Thickness(3, 0, 0, 0),
                    Padding = new Thickness(12, 4, 4, 4),
                    Foreground = opt.QuoteForeground
                };
                while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndBlockQuote)
                {
                    if (TryReadFlowBlock(ops, ref index, opt, out var child, irDepth + 1))
                    {
                        section.Blocks.Add(child);
                    }
                }
                if (index < ops.Count) index++;
                block = section;
                return true;

            case MarkdownIrOpKind.StartHeading:
                var heading = new Paragraph
                {
                    FontSize = Math.Max(14, 20 - (Math.Max((byte)1, op.Param) - 1) * 2),
                    FontWeight = FontWeights.Bold,
                    Foreground = opt.BodyForeground,
                    FontFamily = opt.BodyFont,
                    Margin = new Thickness(0, 10, 0, 4)
                };
                ReadFlowInlinesUntil(heading.Inlines, ops, ref index, MarkdownIrOpKind.EndHeading, opt, irDepth + 1);
                block = heading;
                return true;

            case MarkdownIrOpKind.StartParagraph:
                var para = new Paragraph
                {
                    Margin = new Thickness(0, 0, 0, 8),
                    FontFamily = opt.BodyFont,
                    FontWeight = opt.BodyFontWeight
                };
                ReadFlowInlinesUntil(para.Inlines, ops, ref index, MarkdownIrOpKind.EndParagraph, opt, irDepth + 1);
                block = para;
                return true;

            default:
                block = null!;
                return false;
        }
    }

    private static Paragraph CreateFlowCodeParagraph(string text, MarkdownFlowOptions opt) =>
        new(new Run(text))
        {
            FontFamily = opt.CodeFont,
            FontSize = 12.5,
            FontWeight = opt.CodeFontWeight,
            Foreground = opt.CodeForeground,
            Background = opt.CodeBackground,
            BorderBrush = opt.CodeBorder,
            BorderThickness = new Thickness(1),
            Padding = new Thickness(12, 10, 12, 10),
            Margin = new Thickness(0, 6, 0, 10)
        };

    private static System.Windows.Documents.List ReadFlowList(
        bool ordered,
        ulong start,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        var result = new System.Windows.Documents.List
        {
            FontFamily = opt.BodyFont,
            FontWeight = opt.BodyFontWeight,
            MarkerStyle = ordered ? TextMarkerStyle.Decimal : TextMarkerStyle.Disc,
            Margin = new Thickness(0, 4, 0, 8),
            Padding = new Thickness(22, 0, 0, 0)
        };
        if (ordered && start > 0)
        {
            result.StartIndex = (int)Math.Min(start, int.MaxValue);
        }

        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndList)
        {
            if (ops[index].Kind != MarkdownIrOpKind.StartItem)
            {
                index++;
                continue;
            }
            index++;
            result.ListItems.Add(ReadFlowListItem(ops, ref index, opt, irDepth + 1));
        }

        if (index < ops.Count) index++;
        return result;
    }

    private static ListItem ReadFlowListItem(
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        var li = new ListItem { FontFamily = opt.BodyFont, FontWeight = opt.BodyFontWeight };
        Paragraph? looseInlines = null;

        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndItem)
        {
            if (IsInlineOp(ops[index].Kind))
            {
                looseInlines ??= new Paragraph
                {
                    Margin = new Thickness(0, 0, 0, 8),
                    FontFamily = opt.BodyFont,
                    FontWeight = opt.BodyFontWeight
                };
                AddFlowInlineOp(looseInlines.Inlines, ops, ref index, opt, irDepth + 1);
                continue;
            }

            if (looseInlines != null)
            {
                li.Blocks.Add(looseInlines);
                looseInlines = null;
            }

            if (TryReadFlowBlock(ops, ref index, opt, out var child, irDepth + 1))
            {
                li.Blocks.Add(child);
            }
        }

        if (looseInlines != null) li.Blocks.Add(looseInlines);
        if (index < ops.Count) index++;
        return li;
    }

    private static WpfTable ReadFlowTable(
        byte[] alignments,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        var table = new WpfTable
        {
            FontFamily = opt.BodyFont,
            FontWeight = opt.BodyFontWeight,
            CellSpacing = 0,
            Margin = new Thickness(0, 6, 0, 10)
        };
        var rows = new TableRowGroup();
        table.RowGroups.Add(rows);

        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndTable)
        {
            MarkdownIrOpKind rowKind = ops[index].Kind;
            if (rowKind is not (MarkdownIrOpKind.StartTableHead or MarkdownIrOpKind.StartTableRow))
            {
                index++;
                continue;
            }

            bool isHeader = rowKind == MarkdownIrOpKind.StartTableHead;
            MarkdownIrOpKind endRow = isHeader ? MarkdownIrOpKind.EndTableHead : MarkdownIrOpKind.EndTableRow;
            index++;
            rows.Rows.Add(ReadFlowTableRow(alignments, isHeader, endRow, ops, ref index, opt, irDepth + 1));
        }

        if (index < ops.Count) index++;
        return table;
    }

    private static WpfTableRow ReadFlowTableRow(
        byte[] alignments,
        bool isHeader,
        MarkdownIrOpKind endRow,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        var row = new WpfTableRow();
        int col = 0;
        while (index < ops.Count && ops[index].Kind != endRow)
        {
            if (ops[index].Kind != MarkdownIrOpKind.StartTableCell)
            {
                index++;
                continue;
            }

            index++;
            var cell = new WpfTableCell
            {
                FontFamily = opt.BodyFont,
                Padding = new Thickness(6),
                BorderBrush = opt.TableCellBorder,
                BorderThickness = new Thickness(0.5),
                FontWeight = isHeader ? FontWeights.Bold : opt.BodyFontWeight,
                TextAlignment = ResolveColumnAlignment(alignments, col++)
            };
            var para = new Paragraph { Margin = new Thickness(0), FontFamily = opt.BodyFont, FontWeight = cell.FontWeight };
            ReadFlowInlinesUntil(para.Inlines, ops, ref index, MarkdownIrOpKind.EndTableCell, opt, irDepth + 1);
            cell.Blocks.Add(para);
            row.Cells.Add(cell);
        }

        if (index < ops.Count) index++;
        return row;
    }

    private static void ReadFlowInlinesUntil(
        InlineCollection target,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownIrOpKind endKind,
        MarkdownFlowOptions opt,
        int irDepth)
    {
        while (index < ops.Count && ops[index].Kind != endKind)
        {
            AddFlowInlineOp(target, ops, ref index, opt, irDepth);
        }
        if (index < ops.Count) index++;
    }

    private static WpfInline RenderFlowIrLink(
        string? url,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownFlowOptions opt,
        int irDepth)
    {
        if (opt.LinkMode == MarkdownLinkMode.LabelWithUrlSuffix)
        {
            var label = new Span { Foreground = opt.BodyForeground };
            int start = index;
            ReadFlowInlinesUntil(label.Inlines, ops, ref index, MarkdownIrOpKind.EndLink, opt, irDepth);
            string plainText = CollectPlainText(ops, start, index - 1);
            if (!string.IsNullOrEmpty(url) && !TranslationStructuredText.IsSocialIcon(url, plainText))
            {
                label.Inlines.Add(new Run(" (" + url + ")"));
            }
            return label;
        }

        if (TryResolveSafeUri(url, opt.HttpsOnlyLinks, out var safeUri))
        {
            var hyperlink = CreateSafeHyperlink(inlineChild: null, safeUri, opt.LinkForeground, underline: true);
            ReadFlowInlinesUntil(hyperlink.Inlines, ops, ref index, MarkdownIrOpKind.EndLink, opt, irDepth);
            if (hyperlink.Inlines.Count == 0)
            {
                hyperlink.Inlines.Add(new Run(safeUri.AbsoluteUri));
            }
            return hyperlink;
        }

        var plain = new Span { Foreground = opt.BodyForeground };
        ReadFlowInlinesUntil(plain.Inlines, ops, ref index, MarkdownIrOpKind.EndLink, opt, irDepth);
        return plain;
    }

    private static void AppendIrDocumentInlines(
        InlineCollection target,
        IReadOnlyList<MarkdownIrOp> ops,
        MarkdownPanelOptions opt)
    {
        bool firstBlock = true;
        int index = 0;
        while (index < ops.Count)
        {
            MarkdownIrOp op = ops[index];
            if (op.Kind is MarkdownIrOpKind.StartParagraph or MarkdownIrOpKind.StartHeading)
            {
                if (!firstBlock && target.Count > 0)
                {
                    target.Add(opt.SoftBreakAsSpace ? CreatePanelRun(" ", opt) : new LineBreak());
                }
                MarkdownIrOpKind endKind = op.Kind == MarkdownIrOpKind.StartHeading
                    ? MarkdownIrOpKind.EndHeading
                    : MarkdownIrOpKind.EndParagraph;
                index++;
                ReadPanelInlinesUntil(target, ops, ref index, endKind, opt, irDepth: 1);
                firstBlock = false;
                continue;
            }

            if (IsInlineOp(op.Kind))
            {
                AddPanelInlineOp(target, ops, ref index, opt, irDepth: 0);
                firstBlock = false;
                continue;
            }

            index++;
        }
    }

    private static void AppendIrBlockToPanel(
        Panel targetPanel,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownPanelOptions opt,
        int listDepth,
        int irDepth = 0)
    {
        EnsureIrDepth(irDepth);
        MarkdownIrOp op = ops[index++];
        switch (op.Kind)
        {
            case MarkdownIrOpKind.StartHeading:
                var headingTb = CreatePanelHeadingTextBlock(Math.Max(1, (int)op.Param), opt, listDepth);
                ReadPanelInlinesUntil(headingTb.Inlines, ops, ref index, MarkdownIrOpKind.EndHeading, opt, irDepth + 1);
                targetPanel.Children.Add(headingTb);
                return;

            case MarkdownIrOpKind.Rule:
                targetPanel.Children.Add(new Border
                {
                    Height = 1,
                    Background = opt.ThematicBreakBrush,
                    Margin = IndentMargin(opt.ThematicBreakMargin, listDepth)
                });
                return;

            case MarkdownIrOpKind.StartCodeBlock:
                AppendCodeBlockTextToPanel(targetPanel, ReadCodeBlockText(ops, ref index), opt, listDepth);
                return;

            case MarkdownIrOpKind.StartList:
                AppendIrListToPanel(targetPanel, op.Param != 0, op.Start, ops, ref index, opt, listDepth, irDepth + 1);
                return;

            case MarkdownIrOpKind.StartBlockQuote:
                AppendIrQuoteToPanel(targetPanel, ops, ref index, opt, listDepth, irDepth + 1);
                return;

            case MarkdownIrOpKind.StartTable:
                if (CreateIrPanelTable(op.Alignments ?? [], ops, ref index, opt, listDepth, irDepth + 1) is { } tableEl)
                {
                    targetPanel.Children.Add(tableEl);
                }
                return;

            case MarkdownIrOpKind.StartParagraph:
                var tb = CreatePanelTextBlock(opt, opt.BodyForeground, IndentMargin(opt.ParagraphMargin, listDepth));
                ReadPanelInlinesUntil(tb.Inlines, ops, ref index, MarkdownIrOpKind.EndParagraph, opt, irDepth + 1);
                if (tb.Inlines.Count > 0) targetPanel.Children.Add(tb);
                return;
        }
    }

    private static void AppendIrQuoteToPanel(
        Panel targetPanel,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownPanelOptions opt,
        int listDepth,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        var quoteStack = new StackPanel();
        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndBlockQuote)
        {
            AppendIrBlockToPanel(quoteStack, ops, ref index, opt, 0, irDepth + 1);
        }
        if (index < ops.Count) index++;

        UIElement child = quoteStack;
        if (quoteStack.Children.Count == 1 && quoteStack.Children[0] is TextBlock singleTb)
        {
            quoteStack.Children.Clear();
            singleTb.Foreground = opt.QuoteForeground;
            singleTb.Margin = new Thickness(0);
            child = singleTb;
        }
        targetPanel.Children.Add(WrapPanelQuoteBorder(child, opt, listDepth));
    }

    private static void AppendIrListToPanel(
        Panel targetPanel,
        bool ordered,
        ulong start,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownPanelOptions opt,
        int depth,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        int currentNumber = ordered && start > 0 ? (int)Math.Min(start, int.MaxValue) : 1;
        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndList)
        {
            if (ops[index].Kind != MarkdownIrOpKind.StartItem)
            {
                index++;
                continue;
            }
            index++;
            AppendIrListItemToPanel(targetPanel, ordered, currentNumber++, ops, ref index, opt, depth, irDepth + 1);
        }
        if (index < ops.Count) index++;
    }

    private static void AppendIrListItemToPanel(
        Panel targetPanel,
        bool ordered,
        int currentNumber,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownPanelOptions opt,
        int depth,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        bool hasLeadingTask = TryPeekLeadingTaskCheck(ops, index, out bool taskChecked);
        var (markerText, markerBrush, colWidth, isBullet) = ResolveListMarker(
            hasLeadingTask, taskChecked, ordered, currentNumber, '.', opt);
        var rowGrid = CreateListRowGrid(markerText, markerBrush, colWidth, isBullet, opt, depth);

        if (index < ops.Count && (ops[index].Kind == MarkdownIrOpKind.StartParagraph || IsInlineOp(ops[index].Kind)))
        {
            var itemText = CreatePanelTextBlock(opt, opt.ListTextForeground, new Thickness(0));
            bool skippedTask = false;
            if (ops[index].Kind == MarkdownIrOpKind.StartParagraph)
            {
                index++;
                ReadPanelItemInlinesUntil(itemText.Inlines, ops, ref index, MarkdownIrOpKind.EndParagraph, opt, hasLeadingTask, ref skippedTask, irDepth + 1);
            }
            else
            {
                while (index < ops.Count && IsInlineOp(ops[index].Kind))
                {
                    if (hasLeadingTask && !skippedTask && ops[index].Kind == MarkdownIrOpKind.TaskCheck)
                    {
                        skippedTask = true;
                        index++;
                        continue;
                    }
                    AddPanelInlineOp(itemText.Inlines, ops, ref index, opt, irDepth + 1);
                }
            }
            Grid.SetColumn(itemText, 1);
            rowGrid.Children.Add(itemText);
            targetPanel.Children.Add(rowGrid);

            while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndItem)
            {
                AppendIrBlockToPanel(targetPanel, ops, ref index, opt, depth + 1, irDepth + 1);
            }
        }
        else
        {
            var itemStack = new StackPanel();
            while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndItem)
            {
                AppendIrBlockToPanel(itemStack, ops, ref index, opt, 0, irDepth + 1);
            }
            Grid.SetColumn(itemStack, 1);
            rowGrid.Children.Add(itemStack);
            targetPanel.Children.Add(rowGrid);
        }

        if (index < ops.Count) index++;
    }

    private static bool TryPeekLeadingTaskCheck(IReadOnlyList<MarkdownIrOp> ops, int index, out bool isChecked)
    {
        int probe = index;
        if (probe < ops.Count && ops[probe].Kind == MarkdownIrOpKind.StartParagraph)
        {
            probe++;
        }
        if (probe < ops.Count && ops[probe].Kind == MarkdownIrOpKind.TaskCheck)
        {
            isChecked = ops[probe].Param != 0;
            return true;
        }
        isChecked = false;
        return false;
    }

    private static UIElement? CreateIrPanelTable(
        byte[] alignments,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownPanelOptions opt,
        int listDepth,
        int irDepth)
    {
        EnsureIrDepth(irDepth);
        var parsedRows = new List<(bool IsHeader, List<(int Start, int End)> Cells)>();
        int colCount = alignments.Length;
        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndTable)
        {
            MarkdownIrOpKind rowKind = ops[index].Kind;
            if (rowKind is not (MarkdownIrOpKind.StartTableHead or MarkdownIrOpKind.StartTableRow))
            {
                index++;
                continue;
            }
            bool isHeader = rowKind == MarkdownIrOpKind.StartTableHead;
            MarkdownIrOpKind endRow = isHeader ? MarkdownIrOpKind.EndTableHead : MarkdownIrOpKind.EndTableRow;
            index++;
            var cells = ReadIrTableCells(endRow, ops, ref index);
            colCount = Math.Max(colCount, cells.Count);
            parsedRows.Add((isHeader, cells));
        }
        if (index < ops.Count) index++;
        if (colCount == 0 || parsedRows.Count == 0) return null;

        var grid = CreatePanelTableGrid(colCount);
        for (int r = 0; r < parsedRows.Count; r++)
        {
            var (isHeader, cells) = parsedRows[r];
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            for (int c = 0; c < colCount; c++)
            {
                var cellText = CreatePanelTableCellTextBlock(isHeader, ResolveColumnAlignment(alignments, c), opt);
                if (c < cells.Count)
                {
                    int ci = cells[c].Start;
                    while (ci < cells[c].End) AddPanelInlineOp(cellText.Inlines, ops, ref ci, opt, irDepth + 1);
                }
                AddPanelTableCellBorder(grid, cellText, isHeader, r, c, colCount, opt);
            }
        }
        return WrapPanelTableBorder(grid, opt, listDepth);
    }

    private static List<(int Start, int End)> ReadIrTableCells(
        MarkdownIrOpKind endRow,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index)
    {
        var cells = new List<(int, int)>();
        while (index < ops.Count && ops[index].Kind != endRow)
        {
            if (ops[index].Kind != MarkdownIrOpKind.StartTableCell)
            {
                index++;
                continue;
            }
            int cellStart = ++index;
            while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndTableCell) index++;
            cells.Add((cellStart, index));
            if (index < ops.Count) index++;
        }
        if (index < ops.Count) index++;
        return cells;
    }

    private static void ReadPanelInlinesUntil(
        InlineCollection target,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownIrOpKind endKind,
        MarkdownPanelOptions opt,
        int irDepth)
    {
        bool ignored = true;
        ReadPanelItemInlinesUntil(target, ops, ref index, endKind, opt, skipLeadingTask: false, ref ignored, irDepth);
    }

    private static void ReadPanelItemInlinesUntil(
        InlineCollection target,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownIrOpKind endKind,
        MarkdownPanelOptions opt,
        bool skipLeadingTask,
        ref bool skippedTask,
        int irDepth)
    {
        while (index < ops.Count && ops[index].Kind != endKind)
        {
            if (skipLeadingTask && !skippedTask && ops[index].Kind == MarkdownIrOpKind.TaskCheck)
            {
                skippedTask = true;
                index++;
                continue;
            }
            AddPanelInlineOp(target, ops, ref index, opt, irDepth);
        }
        if (index < ops.Count) index++;
    }

    private static void AddPanelInlineOp(
        InlineCollection target,
        IReadOnlyList<MarkdownIrOp> ops,
        ref int index,
        MarkdownPanelOptions opt,
        int irDepth = 0)
    {
        EnsureIrDepth(irDepth);
        MarkdownIrOp op = ops[index++];
        switch (op.Kind)
        {
            case MarkdownIrOpKind.Text:
                target.Add(CreatePanelRun(op.Text ?? string.Empty, opt));
                break;

            case MarkdownIrOpKind.CodeInline:
                target.Add(CreatePanelInlineCodeRun(op.Text ?? string.Empty, opt));
                break;

            case MarkdownIrOpKind.SoftBreak:
                target.Add(opt.SoftBreakAsSpace ? CreatePanelRun(" ", opt) : new LineBreak());
                break;

            case MarkdownIrOpKind.HardBreak:
                target.Add(new LineBreak());
                break;

            case MarkdownIrOpKind.TaskCheck:
                target.Add(CreatePanelTaskRun(op.Param != 0, opt));
                break;

            case MarkdownIrOpKind.StartEmphasis:
                var italic = new Italic { FontStyle = FontStyles.Italic };
                if (opt.ItalicForeground != null) italic.Foreground = opt.ItalicForeground;
                ReadPanelInlinesUntil(italic.Inlines, ops, ref index, MarkdownIrOpKind.EndEmphasis, opt, irDepth + 1);
                target.Add(italic);
                break;

            case MarkdownIrOpKind.StartStrong:
                var bold = new Bold { FontWeight = FontWeights.Bold };
                if (opt.BoldForeground != null) bold.Foreground = opt.BoldForeground;
                ReadPanelInlinesUntil(bold.Inlines, ops, ref index, MarkdownIrOpKind.EndStrong, opt, irDepth + 1);
                target.Add(bold);
                break;

            case MarkdownIrOpKind.StartStrikethrough:
                var strike = new Span { TextDecorations = TextDecorations.Strikethrough };
                ReadPanelInlinesUntil(strike.Inlines, ops, ref index, MarkdownIrOpKind.EndStrikethrough, opt, irDepth + 1);
                target.Add(strike);
                break;

            case MarkdownIrOpKind.StartLink:
                if (TryResolveSafeUri(op.Text, opt.HttpsOnlyLinks, out var safeUri))
                {
                    var hl = CreateSafeHyperlink(inlineChild: null, safeUri, opt.LinkForeground, opt.UnderlineLinks);
                    ReadPanelInlinesUntil(hl.Inlines, ops, ref index, MarkdownIrOpKind.EndLink, opt, irDepth + 1);
                    if (hl.Inlines.Count == 0) hl.Inlines.Add(CreatePanelRun(safeUri.AbsoluteUri, opt));
                    target.Add(hl);
                }
                else
                {
                    var plain = new Span();
                    ReadPanelInlinesUntil(plain.Inlines, ops, ref index, MarkdownIrOpKind.EndLink, opt, irDepth + 1);
                    target.Add(plain);
                }
                break;
        }
    }

    private static string ReadCodeBlockText(IReadOnlyList<MarkdownIrOp> ops, ref int index)
    {
        var sb = new StringBuilder();
        while (index < ops.Count && ops[index].Kind != MarkdownIrOpKind.EndCodeBlock)
        {
            MarkdownIrOp op = ops[index++];
            if (op.Kind == MarkdownIrOpKind.Text && op.Text != null) sb.Append(op.Text);
            else if (op.Kind is MarkdownIrOpKind.SoftBreak or MarkdownIrOpKind.HardBreak) sb.Append('\n');
        }
        if (index < ops.Count) index++;
        return sb.ToString().TrimEnd('\r', '\n');
    }

    private static string CollectPlainText(IReadOnlyList<MarkdownIrOp> ops, int start, int endExclusive)
    {
        var sb = new StringBuilder();
        for (int i = start; i < endExclusive && i < ops.Count; i++)
        {
            if (ops[i].Kind == MarkdownIrOpKind.Text && ops[i].Text != null) sb.Append(ops[i].Text);
        }
        return sb.ToString();
    }

    private static bool IsInlineOp(MarkdownIrOpKind kind) => kind is
        MarkdownIrOpKind.Text or MarkdownIrOpKind.CodeInline or
        MarkdownIrOpKind.SoftBreak or MarkdownIrOpKind.HardBreak or MarkdownIrOpKind.TaskCheck or
        MarkdownIrOpKind.StartEmphasis or MarkdownIrOpKind.EndEmphasis or
        MarkdownIrOpKind.StartStrong or MarkdownIrOpKind.EndStrong or
        MarkdownIrOpKind.StartStrikethrough or MarkdownIrOpKind.EndStrikethrough or
        MarkdownIrOpKind.StartLink or MarkdownIrOpKind.EndLink;

    private static TextBlock CreatePanelHeadingTextBlock(int level, MarkdownPanelOptions opt, int listDepth)
    {
        var (size, weight, margin) = opt.ResolveHeadingStyle != null
            ? opt.ResolveHeadingStyle(level)
            : DefaultHeadingStyle(level);
        var tb = new TextBlock
        {
            FontSize = size,
            FontWeight = weight,
            Foreground = opt.HeadingForeground,
            TextWrapping = TextWrapping.Wrap,
            Margin = IndentMargin(margin, listDepth)
        };
        if (opt.BodyFont != null) tb.FontFamily = opt.BodyFont;
        return tb;
    }

    private static void AppendCodeBlockTextToPanel(Panel targetPanel, string text, MarkdownPanelOptions opt, int listDepth)
    {
        var codeText = new TextBlock
        {
            Text = text,
            FontFamily = opt.CodeBlockFont,
            FontSize = 12.5,
            FontWeight = opt.CodeBlockFontWeight,
            Foreground = opt.CodeBlockForeground,
            TextWrapping = TextWrapping.Wrap
        };
        targetPanel.Children.Add(new Border
        {
            Background = opt.CodeBlockBackground,
            BorderBrush = opt.CodeBlockBorderBrush,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(6),
            Padding = new Thickness(12, 10, 12, 10),
            Margin = IndentMargin(new Thickness(0, 4, 0, 10), listDepth),
            Child = codeText
        });
    }

    private static Border WrapPanelQuoteBorder(UIElement child, MarkdownPanelOptions opt, int listDepth) =>
        new()
        {
            BorderBrush = opt.QuoteBorderBrush,
            BorderThickness = new Thickness(3, 0, 0, 0),
            Padding = opt.QuotePadding,
            Margin = IndentMargin(opt.QuoteMargin, listDepth),
            Child = child
        };

    private static (string Marker, Brush Brush, double ColWidth, bool IsBullet) ResolveListMarker(
        bool isTask, bool taskChecked, bool isOrdered, int currentNumber, char orderedDelim, MarkdownPanelOptions opt)
    {
        if (isTask)
            return (taskChecked ? "☑" : "☐", taskChecked ? opt.CheckedTaskForeground : opt.UncheckedTaskForeground, opt.MarkerColumnWidth, false);
        if (isOrdered)
            return ($"{currentNumber}{orderedDelim}", opt.OrderedMarkerForeground, opt.MarkerColumnWidth, false);
        return ("•", opt.BulletForeground, opt.BulletColumnWidth, true);
    }

    private static Grid CreateListRowGrid(
        string markerText, Brush markerBrush, double colWidth, bool isBullet, MarkdownPanelOptions opt, int depth)
    {
        var rowGrid = new Grid { Margin = IndentMargin(opt.ListItemMargin, depth) };
        rowGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = colWidth > 0 ? new GridLength(colWidth) : GridLength.Auto });
        rowGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });

        var markerBlock = new TextBlock
        {
            Text = markerText,
            FontSize = isBullet && opt.BulletColumnWidth > 0 ? 14 : opt.BodyFontSize,
            FontWeight = opt.BodyFontWeight,
            Foreground = markerBrush,
            VerticalAlignment = VerticalAlignment.Top,
            Margin = colWidth > 0
                ? (isBullet ? new Thickness(0, -1, 0, 0) : new Thickness(0))
                : new Thickness(0, 0, 8, 0)
        };
        if (opt.BodyFont != null) markerBlock.FontFamily = opt.BodyFont;
        Grid.SetColumn(markerBlock, 0);
        rowGrid.Children.Add(markerBlock);
        return rowGrid;
    }

    private static Grid CreatePanelTableGrid(int colCount)
    {
        var grid = new Grid();
        for (int c = 0; c < colCount; c++)
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        return grid;
    }

    private static TextBlock CreatePanelTableCellTextBlock(bool isHeader, TextAlignment alignment, MarkdownPanelOptions opt)
    {
        var cellText = new TextBlock
        {
            FontSize = 12.5,
            FontWeight = isHeader ? FontWeights.Bold : opt.BodyFontWeight,
            LineHeight = Math.Max(18, opt.BodyLineHeight - 2),
            Foreground = isHeader ? opt.TableHeaderForeground : opt.TableCellForeground,
            TextAlignment = alignment,
            TextWrapping = TextWrapping.Wrap
        };
        if (opt.BodyFont != null) cellText.FontFamily = opt.BodyFont;
        return cellText;
    }

    private static void AddPanelTableCellBorder(
        Grid grid, TextBlock cellText, bool isHeader, int rowIndex, int colIndex, int colCount, MarkdownPanelOptions opt)
    {
        var border = new Border
        {
            Background = isHeader ? opt.TableHeaderBackground : Brushes.Transparent,
            BorderBrush = opt.TableBorderBrush,
            BorderThickness = new Thickness(0, rowIndex == 0 ? 0 : 1, colIndex == colCount - 1 ? 0 : 1, 0),
            Padding = new Thickness(8, 6, 8, 6),
            Child = cellText
        };
        Grid.SetRow(border, rowIndex);
        Grid.SetColumn(border, colIndex);
        grid.Children.Add(border);
    }

    private static Border WrapPanelTableBorder(Grid grid, MarkdownPanelOptions opt, int listDepth) =>
        new()
        {
            BorderBrush = opt.TableBorderBrush,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(6),
            Margin = IndentMargin(new Thickness(0, 4, 0, 10), listDepth),
            Child = grid
        };

    private static Run CreatePanelTaskRun(bool isChecked, MarkdownPanelOptions opt) =>
        new(isChecked ? "☑ " : "☐ ")
        {
            FontWeight = opt.BodyFontWeight,
            Foreground = isChecked ? opt.CheckedTaskForeground : opt.UncheckedTaskForeground
        };

    private static Run CreatePanelInlineCodeRun(string code, MarkdownPanelOptions opt)
    {
        var run = new Run(code)
        {
            FontFamily = opt.InlineCodeFont,
            FontWeight = opt.BodyFontWeight,
            Foreground = opt.InlineCodeForeground
        };
        if (opt.InlineCodeBackground != null) run.Background = opt.InlineCodeBackground;
        return run;
    }

    private static TextBlock CreatePanelTextBlock(MarkdownPanelOptions opt, Brush foreground, Thickness margin)
    {
        var tb = new TextBlock
        {
            FontSize = opt.BodyFontSize,
            FontWeight = opt.BodyFontWeight,
            LineHeight = opt.BodyLineHeight,
            Foreground = foreground,
            TextWrapping = TextWrapping.Wrap,
            Margin = margin
        };
        if (opt.BodyFont != null) tb.FontFamily = opt.BodyFont;
        return tb;
    }

    private static Run CreatePanelRun(string text, MarkdownPanelOptions opt) =>
        opt.BodyFontWeight != FontWeights.Normal
            ? new Run(text) { FontWeight = opt.BodyFontWeight }
            : new Run(text);

    private static Thickness IndentMargin(Thickness baseMargin, int depth) =>
        depth <= 0
            ? baseMargin
            : new Thickness(baseMargin.Left + depth * 18, baseMargin.Top, baseMargin.Right, baseMargin.Bottom);

    private static (double Size, FontWeight Weight, Thickness Margin) DefaultHeadingStyle(int level) =>
        level switch
        {
            1 => (20.0, FontWeights.Bold, new Thickness(0, 12, 0, 8)),
            2 => (18.0, FontWeights.Bold, new Thickness(0, 12, 0, 8)),
            3 => (16.0, FontWeights.SemiBold, new Thickness(0, 12, 0, 8)),
            _ => (14.5, FontWeights.SemiBold, new Thickness(0, 12, 0, 8))
        };

    private static TextAlignment ResolveColumnAlignment(byte[] alignments, int columnIndex)
    {
        if (columnIndex < 0 || columnIndex >= alignments.Length)
        {
            return TextAlignment.Left;
        }

        return alignments[columnIndex] switch
        {
            2 => TextAlignment.Center,
            3 => TextAlignment.Right,
            _ => TextAlignment.Left
        };
    }

    private static bool TryResolveSafeUri(string? rawUrl, bool httpsOnly, out Uri safeUri)
    {
        if (!string.IsNullOrWhiteSpace(rawUrl) &&
            SafeLauncher.IsSafeUrl(rawUrl, out var parsed) &&
            parsed != null &&
            (!httpsOnly || parsed.Scheme == Uri.UriSchemeHttps))
        {
            safeUri = parsed;
            return true;
        }

        safeUri = null!;
        return false;
    }

    private static Hyperlink CreateSafeHyperlink(
        WpfInline? inlineChild,
        Uri safeUri,
        Brush foreground,
        bool underline)
    {
        var link = inlineChild != null ? new Hyperlink(inlineChild) : new Hyperlink();
        link.NavigateUri = safeUri;
        link.Foreground = foreground;
        link.ToolTip = safeUri.AbsoluteUri;
        if (!underline) link.TextDecorations = null;
        link.RequestNavigate += OnSafeHyperlinkNavigate;
        return link;
    }

    private static void OnSafeHyperlinkNavigate(object sender, RequestNavigateEventArgs e)
    {
        if (e.Uri != null) SafeLauncher.TryOpenUrl(e.Uri);
        e.Handled = true;
    }
}
