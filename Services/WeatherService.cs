using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public sealed class WeatherService : IWeatherService, IDisposable
{
    private const string LogCategory = "WEATHER";

    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web)
    {
        PropertyNameCaseInsensitive = true
    };

    private readonly object _gate = new();
    private readonly Func<bool> _isWeatherNetworkAllowed;
    private WeatherEngineHandle? _handle;
    private string? _appliedCity;
    private bool _appliedAllowOnline;
    private bool _settingsInitialized;
    private bool _disposed;

    public WeatherService()
        : this(() => NetworkPrivacy.Current.IsAllowed(NetworkFeature.Weather))
    {
    }

    internal WeatherService(Func<bool> isWeatherNetworkAllowed)
    {
        _isWeatherNetworkAllowed = isWeatherNetworkAllowed ?? throw new ArgumentNullException(nameof(isWeatherNetworkAllowed));
    }

    public void Dispose()
    {
        WeatherEngineHandle? handle;
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            handle = _handle;
            _handle = null;
        }

        handle?.Dispose();
    }

    public async Task<WeatherInfo?> GetCurrentWeatherAsync(
        string? manualCity = null,
        CancellationToken cancellationToken = default)
    {
        if (cancellationToken.IsCancellationRequested || !_isWeatherNetworkAllowed())
        {
            return null;
        }

        string citySetting = CleanCity(manualCity) ?? string.Empty;
        try
        {
            return await Task.Run(() => FetchFromRust(citySetting), cancellationToken).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            return null;
        }
        catch (Exception ex) when (ex is InvalidOperationException or JsonException or ObjectDisposedException)
        {
            RuntimeLog.Log(LogCategory, $"Weather refresh failed: {ex.Message}");
            return null;
        }
    }

    internal static string? CleanCity(string? city) =>
        string.IsNullOrWhiteSpace(city) ? null : M05Native.CleanWeatherCity(city) ?? string.Empty;

    public static string DescribeWeatherCode(int code) =>
        M05Native.FormatWeatherCode(code, M05Native.WeatherFormatDescription);

    private WeatherInfo? FetchFromRust(string citySetting)
    {
        bool allowOnline = _isWeatherNetworkAllowed();
        lock (_gate)
        {
            if (_disposed)
            {
                return null;
            }

            if (!allowOnline)
            {
                if (_handle != null && _appliedAllowOnline)
                {
                    string disabledJson = JsonSerializer.Serialize(
                        new WeatherSettingsDto(false, true, false, citySetting, 0, 0, true),
                        JsonOptions);
                    _handle.ApplySettingsJson(disabledJson);
                    _appliedCity = citySetting;
                    _appliedAllowOnline = false;
                    _settingsInitialized = true;
                }
                return null;
            }

            WeatherEngineHandle handle = _handle ??= WeatherEngineHandle.Create(session: 0);
            if (!_settingsInitialized
                || !_appliedAllowOnline
                || !string.Equals(_appliedCity, citySetting, StringComparison.Ordinal))
            {
                string settingsJson = JsonSerializer.Serialize(
                    new WeatherSettingsDto(true, false, true, citySetting, 0, 0, true),
                    JsonOptions);
                handle.ApplySettingsJson(settingsJson);
                _appliedCity = citySetting;
                _appliedAllowOnline = true;
                _settingsInitialized = true;
            }

            handle.Refresh(citySetting);
            string snapshotJson = handle.SnapshotJson();
            if (string.IsNullOrEmpty(snapshotJson) || snapshotJson == "null")
            {
                return null;
            }

            WeatherForecastDto? dto = JsonSerializer.Deserialize<WeatherForecastDto>(snapshotJson, JsonOptions);
            return dto is null
                ? null
                : new WeatherInfo
                {
                    City = dto.City ?? string.Empty,
                    Temperature = dto.Temperature,
                    High = dto.High,
                    Low = dto.Low,
                    WeatherCode = dto.WeatherCode,
                    Condition = dto.Condition ?? string.Empty,
                    IsDay = dto.IsDay,
                };
        }
    }

    private sealed record WeatherSettingsDto(
        bool EnableWeather,
        bool LocalOnly,
        bool AllowOnline,
        string City,
        long LastRefreshMs,
        long NowMs,
        bool DisableBackgroundActor);

    private sealed record WeatherForecastDto(
        string? City,
        int Temperature,
        int High,
        int Low,
        int WeatherCode,
        string? Condition,
        bool IsDay);
}
