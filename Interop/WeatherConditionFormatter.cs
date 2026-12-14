using VNotch.Interop;

namespace VNotch.Services;

public static class WeatherConditionFormatter
{
    public static string Format(int weatherCode) => Loc.Get(GetLocalizationKey(weatherCode));

    internal static string Icon(int weatherCode, bool isDay) =>
        M05Native.FormatWeatherCode(weatherCode, isDay ? M05Native.WeatherFormatDayIcon : M05Native.WeatherFormatNightIcon);

    internal static string GetLocalizationKey(int weatherCode) =>
        M05Native.FormatWeatherCode(weatherCode, M05Native.WeatherFormatLocalizationKey);
}
