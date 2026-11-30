using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class PrivacyIndicatorLifetimeTests
{
    [Fact]
    public void DisposalClearsStateIsIdempotentAndResetsCurrentState()
    {
        var service = new PrivacyIndicatorService();
        service.Start();
        PrivacyIndicatorState snapshot = service.PollSnapshot();
        Assert.NotNull(snapshot);

        service.Dispose();
        Assert.True(service.CleanupCompletion.IsCompleted);
        Assert.Equal(PrivacyIndicatorState.Empty, service.PollSnapshot());

        // Second Dispose and post-dispose Start/Stop calls must be safe no-ops.
        service.Dispose();
        service.Start();
        service.Stop();
        Assert.Equal(PrivacyIndicatorState.Empty, service.CurrentState);
    }

    [Fact]
    public async Task RapidRestartAndDisposeCyclesRemainSafe()
    {
        for (int i = 0; i < 10; i++)
        {
            var service = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(250));
            service.Start();
            await Task.Delay(5);
            service.Stop();
            service.Start();
            await Task.Delay(5);
            service.Dispose();
            await service.CleanupCompletion.WaitAsync(TimeSpan.FromSeconds(5));
            service.Dispose();
            service.Start();
            Assert.Equal(PrivacyIndicatorState.Empty, service.PollSnapshot());
        }
    }
}
