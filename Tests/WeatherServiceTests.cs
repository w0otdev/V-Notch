using System.Threading;
using System.Threading.Tasks;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class WeatherServiceTests
{
    [Fact]
    public async Task CancelledBeforeRequest_ReturnsNull()
    {
        using var service = new WeatherService();

        var result = await service.GetCurrentWeatherAsync("Hanoi", new CancellationToken(canceled: true));

        Assert.Null(result);
    }

    [Fact]
    public async Task DisposedService_ReturnsNullAndDisposeIsIdempotent()
    {
        var service = new WeatherService();
        service.Dispose();
        service.Dispose();

        Assert.Null(await service.GetCurrentWeatherAsync("Hanoi"));
    }

    [Fact]
    public void RustWeatherEngineHandle_SupportsSettingsSnapshotAndRepeatedLifecycle()
    {
        using var handle = WeatherEngineHandle.Create(M05SessionChannel.Shared.SessionId);
        handle.ApplySettingsJson("""{"enableWeather":false,"localOnly":true,"allowOnline":false,"city":"Hanoi","lastRefreshMs":0,"nowMs":0}""");
        Assert.Equal("null", handle.SnapshotJson());
    }

    [Theory]
    [InlineData(0, "Clear")]
    [InlineData(1, "Mainly clear")]
    [InlineData(2, "Partly cloudy")]
    [InlineData(3, "Cloudy")]
    [InlineData(45, "Fog")]
    [InlineData(61, "Rain")]
    [InlineData(71, "Snow")]
    [InlineData(95, "Thunderstorm")]
    [InlineData(999, "—")]
    public void DescribeWeatherCode_MapsStandardCodes(int code, string expected)
    {
        Assert.Equal(expected, WeatherService.DescribeWeatherCode(code));
    }
}
