namespace VNotch.Services.Spotlight;

internal sealed record AiUsageSnapshot(
    long? Tokens = null,
    long? Remaining = null,
    long? Limit = null,
    string? Reset = null,
    DateTimeOffset? Updated = null);
