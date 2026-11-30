namespace VNotch.Services;

public sealed class YouTubeLookupResult
{
    public string? Id { get; init; }
    public string? Author { get; init; }
    public string? Title { get; init; }
    public TimeSpan Duration { get; init; }
    public string? ThumbnailUrl { get; init; }
    public YouTubeLookupSource Source { get; init; } = YouTubeLookupSource.Unknown;
}
