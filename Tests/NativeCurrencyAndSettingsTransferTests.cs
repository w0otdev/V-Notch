using System.IO;
using System.Net;
using System.Net.Http;
using System.Text;
using VNotch.Interop;
using VNotch.Services;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

public sealed class NativeCurrencyAndSettingsTransferTests
{
    [Theory]
    [InlineData("1.005", "1.01")]
    [InlineData("1.0050000000000000000000000001", "1.01")]
    [InlineData("1e-2", "0.01")]
    public async Task ExactProviderDecimalsRoundInRust(string rate, string expected)
    {
        using var folder = new TempFolder();
        var privacy = new NetworkPrivacy();
        privacy.Apply(new());
        using var client = new HttpClient(new RateHandler(rate));
        var service = new CurrencyRateService(client, privacy, folder.Path, () => new(2026, 12, 9, 12, 0, 0, TimeSpan.Zero));
        var result = await service.ConvertAsync(new SelectedPrice(1m, "USD"), "EUR", default);
        Assert.Equal(decimal.Parse(expected, System.Globalization.CultureInfo.InvariantCulture), result.Amount);
    }

    private sealed class RateHandler(string rate) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct) =>
            Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(
                $$"""{"base":"USD","quote":"EUR","rate":{{rate}},"date":"2026-12-09"}""") });
    }

    [Fact]
    public void NativeImportSupportsUtf16AndRejectsOversizedFiles()
    {
        using var folder = new TempFolder();
        using var service = new SettingsService(Path.Combine(folder.Path, "settings.json"));
        string path = Path.Combine(folder.Path, "import.vns");
        File.WriteAllText(path, "{\"Language\":\"vi\",\"Width\":321}", Encoding.Unicode);
        Assert.Equal("vi", service.ImportSettingsFromFile(path).Settings.Language);
        File.WriteAllBytes(path, new byte[2 * 1024 * 1024 + 1]);
        Assert.Throws<InvalidOperationException>(() => service.ImportSettingsFromFile(path));
        Assert.Throws<FileNotFoundException>(() => service.ImportSettingsFromFile(Path.Combine(folder.Path, "missing")));
    }
}
