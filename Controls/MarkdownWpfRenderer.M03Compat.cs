using Markdig;
using Markdig.Parsers.Inlines;
using Markdig.Syntax;

namespace VNotch.Controls;

/// <summary>
/// Deferred M03 Markdig <c>Parse</c> surface retained solely for <c>Tests/ReleaseFeedIntegrationTests.cs</c>
/// and <c>M01_FoundationBaselineTests.MarkdigBaseline_*</c> until Gate C removes Markdig.
/// </summary>
internal static partial class MarkdownWpfRenderer
{
    internal static readonly MarkdownPipeline Pipeline = CreatePipeline(bracketedLinks: true);
    private static readonly MarkdownPipeline PipelineWithoutBracketedLinks = CreatePipeline(bracketedLinks: false);

    private static MarkdownPipeline CreatePipeline(bool bracketedLinks)
    {
        var builder = new MarkdownPipelineBuilder().UsePipeTables().UseEmphasisExtras();
        if (bracketedLinks)
        {
            builder.UseTaskLists();
        }
        else
        {
            builder.InlineParsers.TryRemove<LinkInlineParser>();
        }

        return builder.UseAutoLinks().Build();
    }

    internal static MarkdownDocument Parse(string markdown)
    {
        markdown ??= string.Empty;
        MarkdownPipeline pipeline = markdown.Contains('[') && !markdown.Contains(']')
            ? PipelineWithoutBracketedLinks
            : Pipeline;
        return Markdown.Parse(markdown, pipeline);
    }
}
