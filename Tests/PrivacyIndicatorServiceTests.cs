using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class PrivacyIndicatorServiceTests
{
    [Fact]
    public void DotColor_AllActivityCombinationsFollowPriority()
    {
        for (int flags = 0; flags < 16; flags++)
        {
            var state = new PrivacyIndicatorState(
                (flags & 1) != 0, (flags & 2) != 0, (flags & 4) != 0,
                Array.Empty<string>(), Array.Empty<string>())
            {
                LocationInUse = (flags & 8) != 0
            };
            string expected = "#00FFFFFF";
            if (state.ScreenRecordingActive) expected = "#FFFF3B30";
            else if (state.MicrophoneInUse) expected = "#FFFF9500";
            else if (state.CameraInUse) expected = "#FF30D158";
            else if (state.LocationInUse) expected = "#FF00AEEF";
            Assert.Equal(expected, MainWindow.GetPrivacyDotColor(state).ToString());
            Assert.Equal(flags != 0, state.AnyInUse);
        }
    }

    [Fact]
    public void LocationChangesParticipateInStateEquality()
    {
        var active = PrivacyIndicatorState.Empty with
        {
            LocationInUse = true,
            LocationConsumers = new[] { "Maps.exe" }
        };
        Assert.NotEqual(PrivacyIndicatorState.Empty, active);
        Assert.NotEqual(active, active with { LocationInUse = false });
        Assert.NotEqual(active, active with { LocationConsumers = new[] { "Weather.exe" } });
        var equivalent = active with { LocationConsumers = new[] { "MAPS.EXE" } };
        Assert.Equal(active, equivalent);
        Assert.Equal(active.GetHashCode(), equivalent.GetHashCode());
    }

    [Fact]
    public void Service_StartAndStop_TransitionsCleanly()
    {
        using var service = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(500));
        Assert.NotNull(service.CurrentState);

        service.Start();
        service.Start();
        service.Stop();
        service.Stop();
        service.Start();
        service.Stop();
    }

    [Fact]
    public void Service_Dispose_CleansUpProperly()
    {
        var service = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(500));
        service.Start();
        service.Dispose();

        Assert.Null(Record.Exception(service.Dispose));
        Assert.Null(Record.Exception(service.Start));
    }

    [Fact]
    public void LatePublishAfterStop_DoesNotOverwriteStoppedEmptyState()
    {
        using var service = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(500));
        int events = 0;
        service.StateChanged += (_, _) => events++;

        service.Start();
        service.Stop();
        int countAfterStop = events;

        var staleActive = new PrivacyIndicatorState(
            MicrophoneInUse: true,
            CameraInUse: false,
            ScreenRecordingActive: false,
            MicrophoneConsumers: new[] { "Recorder.exe" },
            CameraConsumers: Array.Empty<string>());

        service.PublishTestState(staleActive);
        Assert.Equal(PrivacyIndicatorState.Empty, service.CurrentState);
        Assert.Equal(countAfterStop, events);

        service.PublishTestState(PrivacyIndicatorState.Empty with { LocationInUse = true });
        Assert.Equal(PrivacyIndicatorState.Empty, service.CurrentState);
        Assert.Equal(countAfterStop, events);
    }
}
