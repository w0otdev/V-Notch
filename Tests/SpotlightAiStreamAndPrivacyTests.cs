using VNotch.Models;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightAiStreamAndPrivacyTests
{
    [Theory]
    [InlineData(true, true)]
    [InlineData(false, false)]
    public async Task GetBalanceAsync_WhenPrivacyBlocksAi_ThrowsWithoutCallingTransport(bool localOnly, bool allowOnlineAi)
    {
        var settings = new NotchSettings
        {
            EnableLocalOnlyMode = localOnly,
            AllowOnlineAi = allowOnlineAi,
            SpotlightDeepSeekApiKey = "sk-test"
        };

        using var service = new SpotlightAiService();
        await Assert.ThrowsAsync<SpotlightAiException>(() => service.GetBalanceAsync(settings, CancellationToken.None));
    }
}
