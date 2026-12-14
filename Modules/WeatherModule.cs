using System;
using System.Threading;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch.Modules;

public class WeatherUpdateEventArgs : EventArgs
{
    public WeatherInfo? Weather { get; init; }
    public bool IsManualCity { get; init; }
}

public class WeatherModule : NotchModuleBase
{
    private const byte FlagEnableWeather = 1 << 0;
    private const byte FlagLocalOnly = 1 << 1;
    private const byte FlagAllowOnline = 1 << 2;

    private const int ActionDisable = 1;
    private const int ActionStart = 2;
    private const int ActionRefresh = 3;

    private static byte PackFlags(NotchSettings settings) =>
        (byte)((settings.EnableWeather ? FlagEnableWeather : 0) |
               (settings.EnableLocalOnlyMode ? FlagLocalOnly : 0) |
               (settings.AllowOnlineWeather ? FlagAllowOnline : 0));

    private readonly IWeatherService _weatherService;
    private readonly ISettingsService _settingsService;
    private NotchSettings? _settings;
    private bool _isFetching;
    private CancellationTokenSource? _cts;
    private int _requestVersion;
    private WeatherInfo? _lastWeather;
    private readonly Func<double> _random;
    private bool _startImmediately;
    protected override TimeSpan? InitialTickDelay
    {
        get
        {
            double sample = Math.Clamp(_random(), 0, 1);
            return _startImmediately || sample == 0 ? null : TimeSpan.FromMilliseconds(sample * 1500);
        }
    }


    public WeatherModule(IWeatherService weatherService, ISettingsService settingsService, VNotch.Contracts.IModuleScheduler? scheduler = null, Func<double>? random = null) : base(scheduler)
    {
        _random = random ?? Random.Shared.NextDouble;
        _weatherService = weatherService ?? throw new ArgumentNullException(nameof(weatherService));
        _settingsService = settingsService ?? throw new ArgumentNullException(nameof(settingsService));
    }

    private NotchSettings EnsureSettings() => _settings ??= _settingsService.Load().Clone();

    public override string ModuleName => "Weather";

    public override TimeSpan? TickInterval => TimeSpan.FromMinutes(15 + Math.Clamp(_random(), 0, 1) * 3);

    public event EventHandler<WeatherUpdateEventArgs>? WeatherUpdated;

    public void RetryNow() => _ = RefreshAsync();

    public bool IsManualCity => NormalizeCity(EnsureSettings().ManualCity).Length > 0;

    public void RefreshLocalization()
    {
        WeatherUpdated?.Invoke(this, new WeatherUpdateEventArgs { Weather = _lastWeather, IsManualCity = IsManualCity });
    }

    public void OnSettingsChanged(NotchSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);

        var previous = EnsureSettings();
        string previousCity = previous.ManualCity ?? string.Empty;
        string newCity = settings.ManualCity ?? string.Empty;
        _settings = settings.Clone();

        var decision = M05Native.EvaluateWeatherModule(
            previousCity,
            newCity,
            PackFlags(previous),
            PackFlags(_settings),
            IsRunning,
            _isFetching);

        switch (decision.Action)
        {
            case ActionDisable:
                Stop();
                CancelPendingRequest();
                if (decision.ShouldClear != 0)
                {
                    ClearWeatherData();
                }

                break;
            case ActionStart:
                // Start() performs an immediate tick before starting the timer.
                _startImmediately = true;
                try { Start(); } finally { _startImmediately = false; }
                break;
            case ActionRefresh:
                // Weather was just enabled or the city changed: drop the stale request and refresh explicitly.
                CancelPendingRequest();
                _ = RefreshAsync();
                break;
        }
    }
    private static string NormalizeCity(string? city) => WeatherService.CleanCity(city) ?? string.Empty;

    private void CancelPendingRequest()
    {
        _requestVersion++;
        var cts = _cts;
        _cts = null;
        _isFetching = false;

        try
        {
            cts?.Cancel();
        }
        catch (ObjectDisposedException)
        {
            // Intentionally ignored.
        }
        finally
        {
            try { cts?.Dispose(); } catch (ObjectDisposedException) { /* Intentionally ignored. */ }
        }
    }

    protected override void OnStop()
    {
        CancelPendingRequest();
        base.OnStop();
    }

    private void ClearWeatherData()
    {
        PublishWeather(null);
    }

    private void PublishWeather(WeatherInfo? weather)
    {
        _lastWeather = weather;
        WeatherUpdated?.Invoke(this, new WeatherUpdateEventArgs { Weather = weather, IsManualCity = IsManualCity });
    }

    protected override void OnTick()
    {
        _ = RefreshAsync();
    }

    private async System.Threading.Tasks.Task RefreshAsync()
    {
        var settings = EnsureSettings();
        byte flags = PackFlags(settings);
        var decision = M05Native.EvaluateWeatherModule(null, null, flags, flags, IsRunning, _isFetching);
        if (decision.CanRefresh == 0)
        {
            return;
        }

        _isFetching = true;
        int requestVersion = ++_requestVersion;
        var requestCts = new CancellationTokenSource();
        _cts = requestCts;

        try
        {
            string manualCity = NormalizeCity(settings.ManualCity);
            var weather = await _weatherService
                .GetCurrentWeatherAsync(manualCity.Length == 0 ? null : manualCity, requestCts.Token)
                .ConfigureAwait(true);

            if (requestVersion == _requestVersion)
            {
                // A null update tells the UI that the provider could not return data.
                PublishWeather(weather);
            }
        }
        catch (OperationCanceledException)
        {
            // Expected when weather is disabled or its location changes.
        }
        catch (Exception ex)
        {
            if (requestVersion == _requestVersion)
            {
                RuntimeLog.Log("MODULE-Weather", $"Refresh failed: {ex.Message}");
                PublishWeather(null);
            }
        }
        finally
        {
            if (ReferenceEquals(_cts, requestCts))
            {
                _cts = null;
            }
            if (requestVersion == _requestVersion)
            {
                _isFetching = false;
            }
            try { requestCts.Dispose(); } catch (ObjectDisposedException) { /* Intentionally ignored. */ }
        }
    }

    protected override void OnDispose()
    {
        CancelPendingRequest();
        base.OnDispose();
    }
}
