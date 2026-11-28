using VNotch.Interop;

namespace VNotch.Services;

public static class SensitiveDataScrubber
{
    public static string Scrub(string? input) => SecurityNative.ScrubSensitiveText(input);
}
