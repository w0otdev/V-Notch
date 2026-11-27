namespace VNotch.Controls;

/// <summary>Decoded flat Markdown IR opcode emitted by Rust <c>vn_markdown_parse_ir_utf8</c>.</summary>
internal readonly record struct MarkdownIrOp(
    MarkdownIrOpKind Kind,
    byte Param = 0,
    ulong Start = 0,
    string? Text = null,
    string? SecondaryText = null,
    byte[]? Alignments = null);
