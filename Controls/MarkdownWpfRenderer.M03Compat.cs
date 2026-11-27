using System.Globalization;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Documents;
using System.Windows.Media;
using Markdig;
using Markdig.Extensions.Tables;
using Markdig.Extensions.TaskLists;
using Markdig.Parsers.Inlines;
using Markdig.Syntax;
using Markdig.Syntax.Inlines;
using VNotch.Services.Translation;
using MdTable = Markdig.Extensions.Tables.Table;
using MdTableCell = Markdig.Extensions.Tables.TableCell;
using MdTableRow = Markdig.Extensions.Tables.TableRow;
using WpfInline = System.Windows.Documents.Inline;

namespace VNotch.Controls;

/// <summary>
/// Deferred M03 Markdig compatibility surface retained solely for <c>ChangelogView</c>
/// (<c>LinkImages = true</c>) and <c>ReleaseFeedIntegrationTests.Parse</c> until M03 migrates.
/// </summary>
internal static partial class MarkdownWpfRenderer
{
    internal static readonly MarkdownPipeline Pipeline = CreatePipeline(bracketedLinks: true);
    private static readonly MarkdownPipeline PipelineWithoutBracketedLinks = CreatePipeline(bracketedLinks: false);

    private static MarkdownPipeline CreatePipeline(bool bracketedLinks)
    {
        var builder = new MarkdownPipelineBuilder().UsePipeTables().UseEmphasisExtras();
        if (bracketedLinks)
            builder.UseTaskLists();
        else
            builder.InlineParsers.TryRemove<LinkInlineParser>();

        return builder.UseAutoLinks().Build();
    }

    internal static MarkdownDocument Parse(string markdown)
    {
        markdown ??= string.Empty;
        var pipeline = markdown.Contains('[') && !markdown.Contains(']') ? PipelineWithoutBracketedLinks : Pipeline;
        return Markdown.Parse(markdown, pipeline);
    }

    private static void AppendMarkdigPanel(Panel targetPanel, string markdown, MarkdownPanelOptions opt)
    {
        var document = Parse(markdown);
        foreach (var block in document)
        {
            AppendMarkdigBlockToPanel(targetPanel, block, opt, 0);
        }
    }

    private static void PopulateMarkdigInlines(InlineCollection target, string text, MarkdownPanelOptions opt)
    {
        var doc = Parse(text);
        AppendMarkdigDocumentInlines(target, doc, opt);
    }

    private static void AppendMarkdigDocumentInlines(InlineCollection target, ContainerBlock container, MarkdownPanelOptions opt)
    {
        bool firstBlock = true;
        foreach (var block in container)
        {
            if (!firstBlock && target.Count > 0)
                target.Add(opt.SoftBreakAsSpace ? CreatePanelRun(" ", opt) : new LineBreak());

            if (block is LeafBlock leaf && leaf.Inline != null)
            {
                AddMarkdigPanelInlines(target, leaf.Inline, opt, skipLeadingTaskList: false);
                firstBlock = false;
            }
            else if (block is ContainerBlock nested)
            {
                AppendMarkdigDocumentInlines(target, nested, opt);
                firstBlock = false;
            }
        }
    }

    private static void AppendMarkdigBlockToPanel(Panel targetPanel, Markdig.Syntax.Block block, MarkdownPanelOptions opt, int listDepth)
    {
        switch (block)
        {
            case HeadingBlock heading:
                AppendMarkdigHeading(targetPanel, heading, opt, listDepth);
                return;
            case ThematicBreakBlock:
                targetPanel.Children.Add(new Border
                {
                    Height = 1,
                    Background = opt.ThematicBreakBrush,
                    Margin = IndentMargin(opt.ThematicBreakMargin, listDepth)
                });
                return;
            case CodeBlock code:
                AppendCodeBlockTextToPanel(targetPanel, code.Lines.ToString().TrimEnd('\r', '\n'), opt, listDepth);
                return;
            case ListBlock list:
                AppendMarkdigList(targetPanel, list, opt, listDepth);
                return;
            case QuoteBlock quote:
                AppendMarkdigQuote(targetPanel, quote, opt, listDepth);
                return;
            case MdTable table:
                if (CreateMarkdigPanelTable(table, opt, listDepth) is { } tableEl)
                    targetPanel.Children.Add(tableEl);
                return;
            case ParagraphBlock paragraph:
                var tb = CreatePanelTextBlock(opt, opt.BodyForeground, IndentMargin(opt.ParagraphMargin, listDepth));
                if (paragraph.Inline != null) AddMarkdigPanelInlines(tb.Inlines, paragraph.Inline, opt, skipLeadingTaskList: false);
                if (tb.Inlines.Count > 0) targetPanel.Children.Add(tb);
                return;
            case ContainerBlock container:
                foreach (var child in container) AppendMarkdigBlockToPanel(targetPanel, child, opt, listDepth);
                return;
            case LeafBlock leaf:
                string raw = leaf.Lines.ToString().TrimEnd('\r', '\n');
                if (string.IsNullOrWhiteSpace(raw) && leaf.Inline == null) return;
                var leafTb = CreatePanelTextBlock(opt, opt.BodyForeground, IndentMargin(opt.ParagraphMargin, listDepth));
                if (leaf.Inline != null) AddMarkdigPanelInlines(leafTb.Inlines, leaf.Inline, opt, skipLeadingTaskList: false);
                else leafTb.Inlines.Add(CreatePanelRun(raw, opt));
                targetPanel.Children.Add(leafTb);
                return;
        }
    }

    private static void AppendMarkdigHeading(Panel targetPanel, HeadingBlock heading, MarkdownPanelOptions opt, int listDepth)
    {
        var tb = CreatePanelHeadingTextBlock(heading.Level, opt, listDepth);
        if (heading.Inline != null) AddMarkdigPanelInlines(tb.Inlines, heading.Inline, opt, skipLeadingTaskList: false);
        targetPanel.Children.Add(tb);
    }

    private static void AppendMarkdigQuote(Panel targetPanel, QuoteBlock quote, MarkdownPanelOptions opt, int listDepth)
    {
        UIElement child;
        if (quote.Count == 1 && quote[0] is ParagraphBlock singlePara)
        {
            var tb = CreatePanelTextBlock(opt, opt.QuoteForeground, new Thickness(0));
            if (singlePara.Inline != null) AddMarkdigPanelInlines(tb.Inlines, singlePara.Inline, opt, skipLeadingTaskList: false);
            child = tb;
        }
        else
        {
            var stack = new StackPanel();
            foreach (var c in quote) AppendMarkdigBlockToPanel(stack, c, opt, 0);
            child = stack;
        }
        targetPanel.Children.Add(WrapPanelQuoteBorder(child, opt, listDepth));
    }

    private static void AppendMarkdigList(Panel targetPanel, ListBlock list, MarkdownPanelOptions opt, int depth)
    {
        int currentNumber = 1;
        if (list.IsOrdered && !string.IsNullOrEmpty(list.OrderedStart) &&
            int.TryParse(list.OrderedStart, NumberStyles.Integer, CultureInfo.InvariantCulture, out int parsedStart) &&
            parsedStart > 0)
            currentNumber = parsedStart;
        char orderedDelim = list.OrderedDelimiter != '\0' ? list.OrderedDelimiter : '.';

        for (int i = 0; i < list.Count; i++)
        {
            if (list[i] is not ListItemBlock item) continue;
            ParagraphBlock? firstPara = item.Count > 0 ? item[0] as ParagraphBlock : null;
            TaskList? taskInline = firstPara?.Inline?.FirstChild as TaskList;
            var (markerText, markerBrush, colWidth, isBullet) = ResolveListMarker(
                taskInline != null, taskInline?.Checked ?? false, list.IsOrdered, currentNumber, orderedDelim, opt);
            var rowGrid = CreateListRowGrid(markerText, markerBrush, colWidth, isBullet, opt, depth);

            if (firstPara != null)
            {
                var itemText = CreatePanelTextBlock(opt, opt.ListTextForeground, new Thickness(0));
                if (firstPara.Inline != null)
                    AddMarkdigPanelInlines(itemText.Inlines, firstPara.Inline, opt, skipLeadingTaskList: taskInline != null);
                Grid.SetColumn(itemText, 1);
                rowGrid.Children.Add(itemText);
                targetPanel.Children.Add(rowGrid);
                for (int c = 1; c < item.Count; c++) AppendMarkdigBlockToPanel(targetPanel, item[c], opt, depth + 1);
            }
            else
            {
                var itemStack = new StackPanel();
                foreach (var child in item) AppendMarkdigBlockToPanel(itemStack, child, opt, 0);
                Grid.SetColumn(itemStack, 1);
                rowGrid.Children.Add(itemStack);
                targetPanel.Children.Add(rowGrid);
            }
            currentNumber++;
        }
    }

    private static UIElement? CreateMarkdigPanelTable(MdTable table, MarkdownPanelOptions opt, int listDepth)
    {
        int colCount = 0;
        for (int r = 0; r < table.Count; r++)
            if (table[r] is MdTableRow row && row.Count > colCount) colCount = row.Count;
        if (colCount == 0) return null;

        var grid = CreatePanelTableGrid(colCount);
        int rowIdx = 0;
        for (int r = 0; r < table.Count; r++)
        {
            if (table[r] is not MdTableRow row) continue;
            grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            for (int c = 0; c < colCount; c++)
            {
                var cell = c < row.Count ? row[c] as MdTableCell : null;
                var align = c >= 0 && c < table.ColumnDefinitions.Count
                    ? table.ColumnDefinitions[c].Alignment switch
                    {
                        TableColumnAlign.Center => TextAlignment.Center,
                        TableColumnAlign.Right => TextAlignment.Right,
                        _ => TextAlignment.Left
                    }
                    : TextAlignment.Left;
                var cellText = CreatePanelTableCellTextBlock(row.IsHeader, align, opt);
                if (cell != null) AppendMarkdigDocumentInlines(cellText.Inlines, cell, opt);
                AddPanelTableCellBorder(grid, cellText, row.IsHeader, rowIdx, c, colCount, opt);
            }
            rowIdx++;
        }
        return rowIdx == 0 ? null : WrapPanelTableBorder(grid, opt, listDepth);
    }

    private static void AddMarkdigPanelInlines(
        InlineCollection target, ContainerInline container, MarkdownPanelOptions opt, bool skipLeadingTaskList)
    {
        bool trimNextSpace = false;
        for (var inline = container.FirstChild; inline != null; inline = inline.NextSibling)
        {
            if (inline is TaskList task)
            {
                if (!skipLeadingTaskList) target.Add(CreatePanelTaskRun(task.Checked, opt));
                skipLeadingTaskList = false;
                trimNextSpace = true;
                continue;
            }
            if (trimNextSpace && inline is LiteralInline trimmed)
            {
                trimNextSpace = false;
                string s = trimmed.Content.Text != null && trimmed.Content.Length > 0 && trimmed.Content.Text[trimmed.Content.Start] == ' '
                    ? (trimmed.Content.Length == 1 ? string.Empty : trimmed.Content.Text.Substring(trimmed.Content.Start + 1, trimmed.Content.Length - 1))
                    : trimmed.Content.ToString();
                if (s.Length > 0) target.Add(CreatePanelRun(s, opt));
                continue;
            }
            trimNextSpace = false;

            switch (inline)
            {
                case LiteralInline literal:
                    target.Add(CreatePanelRun(ReadAdjacentLiteralText(literal, out var last), opt));
                    inline = last;
                    break;
                case HtmlEntityInline entity:
                    target.Add(CreatePanelRun(entity.Transcoded.ToString(), opt));
                    break;
                case HtmlInline html:
                    target.Add(CreatePanelRun(html.Tag, opt));
                    break;
                case AutolinkInline autolink:
                    if (!autolink.IsEmail && TryResolveSafeUri(autolink.Url, opt.HttpsOnlyLinks, out var autoUri))
                        target.Add(CreateSafeHyperlink(CreatePanelRun(autolink.Url, opt), autoUri, opt.LinkForeground, opt.UnderlineLinks));
                    else
                        target.Add(CreatePanelRun(autolink.Url, opt));
                    break;
                case CodeInline code:
                    target.Add(CreatePanelInlineCodeRun(code.Content, opt));
                    break;
                case LineBreakInline lb:
                    target.Add(!lb.IsHard && opt.SoftBreakAsSpace ? CreatePanelRun(" ", opt) : new LineBreak());
                    break;
                case EmphasisInline em:
                    var span = CreateMarkdigEmphasisSpan(em, out var leaf);
                    ApplyMarkdigEmphasisStyle(span, em, opt.BoldForeground, opt.ItalicForeground);
                    AddMarkdigPanelInlines(leaf.Inlines, em, opt, skipLeadingTaskList: false);
                    target.Add(span);
                    break;
                case LinkInline link:
                    bool linkImage = opt.LinkImages && link.Parent?.ContainsParentOfType<LinkInline>() != true;
                    if ((!link.IsImage || linkImage) && TryResolveSafeUri(link.Url, opt.HttpsOnlyLinks, out var safeUri))
                    {
                        var hl = CreateSafeHyperlink(inlineChild: null, safeUri, opt.LinkForeground, opt.UnderlineLinks);
                        AddMarkdigPanelInlines(hl.Inlines, link, opt, skipLeadingTaskList: false);
                        if (hl.Inlines.Count == 0) hl.Inlines.Add(CreatePanelRun(safeUri.AbsoluteUri, opt));
                        target.Add(hl);
                    }
                    else
                    {
                        var plain = new Span();
                        AddMarkdigPanelInlines(plain.Inlines, link, opt, skipLeadingTaskList: false);
                        target.Add(plain);
                    }
                    break;
                case ContainerInline nested:
                    AddMarkdigPanelInlines(target, nested, opt, skipLeadingTaskList: false);
                    break;
            }
        }
    }

    private static string ReadAdjacentLiteralText(LiteralInline first, out LiteralInline last)
    {
        last = first;
        if (first.NextSibling is not LiteralInline) return first.Content.ToString();
        var text = new StringBuilder(first.Content.ToString());
        while (last.NextSibling is LiteralInline next)
        {
            text.Append(next.Content.Text, next.Content.Start, next.Content.Length);
            last = next;
        }
        return text.ToString();
    }

    private static Span CreateMarkdigEmphasisSpan(EmphasisInline emphasis, out Span leaf)
    {
        if (emphasis.DelimiterChar is not ('*' or '_')) { leaf = new Span(); return leaf; }
        if (emphasis.DelimiterCount == 1) { leaf = new Italic(); return leaf; }
        var bold = new Bold();
        leaf = bold;
        if (emphasis.DelimiterCount >= 3) { leaf = new Italic(); bold.Inlines.Add(leaf); }
        return bold;
    }

    private static void ApplyMarkdigEmphasisStyle(Span span, EmphasisInline emphasis, Brush? boldFg, Brush? italicFg)
    {
        if (emphasis.DelimiterChar == '~') { span.TextDecorations = TextDecorations.Strikethrough; return; }
        if (emphasis.DelimiterCount >= 2) { span.FontWeight = FontWeights.Bold; if (boldFg != null) span.Foreground = boldFg; }
        if (emphasis.DelimiterCount is 1 or 3) { span.FontStyle = FontStyles.Italic; if (emphasis.DelimiterCount == 1 && italicFg != null) span.Foreground = italicFg; }
    }
}
