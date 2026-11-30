using VNotch.Interop;

namespace VNotch.Services.Spotlight;

/// <summary>Presentation only: the configured model ID sent to the API is never changed.</summary>
internal static class SpotlightAiModelName
{
    internal static string Format(string model, string provider) =>
        M09Native.FormatModelName(model, provider);
}
