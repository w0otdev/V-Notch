using System;

namespace VNotch.Services.Clipboard;

public sealed record ClipboardLabel(string Id, string Name)
{
    public bool IsCustom => IsCustomId(Id);

    public static bool IsCustomId(string? id)
        => !string.IsNullOrEmpty(id) && id.StartsWith("label:", StringComparison.Ordinal) && id.Length == 38
            && Guid.TryParseExact(id.AsSpan(6), "N", out _);
}
