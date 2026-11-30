using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MediaDetectionServiceLifecycleTests
{
    [Fact]
    public async Task Lifecycle_StartStopAndDispose_AreIdempotentAndSafe()
    {
        using var service = new MediaDetectionService(new MediaArtworkService());
        Assert.True(service.AcceptsMediaUpdate(new MediaInfo()));

        service.KeepPinnedOnTrackChange = true;
        Assert.True(service.KeepPinnedOnTrackChange);

        service.Start();
        service.Start();

        Assert.True(service.TryGetProgressTick(DateTime.UtcNow, out _));
        service.NotifySeek(TimeSpan.FromSeconds(12), DateTime.UtcNow);

        var session = new MediaInfo { SessionInstanceKey = "app-session-1" };
        Assert.True(service.ToggleSessionPin(session));
        Assert.True(service.IsSessionPinned("app-session-1"));
        Assert.False(service.ToggleSessionPin(session));
        Assert.False(service.IsSessionPinned("app-session-1"));

        await service.StopAsync();
        Assert.False(service.TryGetProgressTick(DateTime.UtcNow, out _));

        await service.DisposeAsync();
        service.Dispose();
        Assert.False(service.AcceptsMediaUpdate(new MediaInfo()));
    }

    [Fact]
    public void NullGuards_ThrowExpectedExceptions()
    {
        Assert.Throws<ArgumentNullException>(() => new MediaDetectionService(null!));

        using var service = new MediaDetectionService(new MediaArtworkService());
        Assert.Throws<ArgumentNullException>(() => service.ToggleSessionPin(null!));
        Assert.False(service.IsSessionPinned(null));
        Assert.False(service.IsSessionPinned(string.Empty));
    }
}
