namespace VNotch.Models;

public enum MediaPlatform
{
    Unknown,
    Spotify,
    YouTube,
    SoundCloud,
    AppleMusic,
    Browser,
    Instagram = 8, // Preserve existing platform IDs; 6 and 7 are retired.
    Twitter,
    Twitch,
    Discord,
    Netflix,
    Tidal,
    Deezer,
    Bandcamp,
    Bilibili,
    Vimeo
}

public static class MediaPlatformExtensions
{
    public static string ToDisplayString(this MediaPlatform platform) => platform switch
    {
        MediaPlatform.Spotify => "Spotify",
        MediaPlatform.YouTube => "YouTube",
        MediaPlatform.SoundCloud => "SoundCloud",
        MediaPlatform.AppleMusic => "Apple Music",
        MediaPlatform.Browser => "Browser",
        MediaPlatform.Instagram => "Instagram",
        MediaPlatform.Twitter => "Twitter",
        MediaPlatform.Twitch => "Twitch",
        MediaPlatform.Discord => "Discord",
        MediaPlatform.Netflix => "Netflix",
        MediaPlatform.Tidal => "TIDAL",
        MediaPlatform.Deezer => "Deezer",
        MediaPlatform.Bandcamp => "Bandcamp",
        MediaPlatform.Bilibili => "Bilibili",
        MediaPlatform.Vimeo => "Vimeo",
        _ => string.Empty,
    };

    public static MediaPlatform ParsePlatform(string? value)
    {
        if (string.IsNullOrEmpty(value))
        {
            return MediaPlatform.Unknown;
        }

        if (value.Equals("Spotify", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Spotify;
        if (value.Equals("YouTube", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.YouTube;
        if (value.Equals("SoundCloud", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.SoundCloud;
        if (value.Equals("Apple Music", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.AppleMusic;
        if (value.Equals("Browser", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Browser;
        if (value.Equals("Instagram", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Instagram;
        if (value.Equals("Twitter", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Twitter;
        if (value.Equals("Twitch", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Twitch;
        if (value.Equals("Discord", StringComparison.OrdinalIgnoreCase) ||
            value.Equals("Vesktop", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Discord;
        if (value.Equals("Netflix", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Netflix;
        if (value.Equals("TIDAL", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Tidal;
        if (value.Equals("Deezer", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Deezer;
        if (value.Equals("Bandcamp", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Bandcamp;
        if (value.Equals("Bilibili", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Bilibili;
        if (value.Equals("Vimeo", StringComparison.OrdinalIgnoreCase)) return MediaPlatform.Vimeo;
        return MediaPlatform.Unknown;
    }
}
