namespace VNotch.Services;

internal readonly record struct LyricLine(TimeSpan Time, string Text, LyricWord[]? Words = null);
