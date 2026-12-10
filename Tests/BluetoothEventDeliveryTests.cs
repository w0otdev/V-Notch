using System.Windows.Threading;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class BluetoothEventDeliveryTests
{
    [Fact]
    public void RapidChangesAcrossDevicesAreDeliveredInOrderOnTheDispatcher() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var service = new BluetoothMonitorService();
        var dispatcher = Dispatcher.CurrentDispatcher;
        var received = new List<string>();
        service.DeviceConnected += (_, info) => { Assert.True(dispatcher.CheckAccess()); received.Add("+" + info.Id); };
        service.DeviceDisconnected += (_, info) => { Assert.True(dispatcher.CheckAccess()); received.Add("-" + info.Id); };
        service.StartSyntheticForTest();
        service.AddDevice(new() { Id = "A", Name = "Headphones" });
        service.CompleteEnumerationForTest();
        await Task.Run(() =>
        {
            service.RemoveDevice("A");
            service.AddDevice(new() { Id = "B", Name = "Speaker" });
            service.AddDevice(new() { Id = "B", Name = "Duplicate" });
            service.RemoveDevice("B");
            service.RemoveDevice("B");
        });
        await dispatcher.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle);
        Assert.Equal(new[] { "-A", "+B", "-B" }, received);
    });

    [Fact]
    public void DisposalSuppressesNotificationsAlreadyQueuedByAWorker() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var service = new BluetoothMonitorService();
        service.StartSyntheticForTest();
        service.CompleteEnumerationForTest();
        int received = 0;
        service.DeviceConnected += (_, _) => received++;
        Task.Run(() => service.AddDevice(new() { Id = "A", Name = "Headphones" })).GetAwaiter().GetResult();
        service.Dispose();
        await Dispatcher.CurrentDispatcher.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle);
        Assert.Equal(0, received);
    });

    [Fact]
    public void StoppingSuppressesNotificationsAlreadyQueuedByAWorker() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var service = new BluetoothMonitorService();
        service.StartSyntheticForTest();
        service.CompleteEnumerationForTest();
        int received = 0;
        service.DeviceConnected += (_, _) => received++;
        Task.Run(() => service.AddDevice(new() { Id = "A", Name = "Headphones" })).GetAwaiter().GetResult();
        service.Stop();
        await Dispatcher.CurrentDispatcher.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle);
        Assert.Equal(0, received);
    });

    [Fact]
    public void StaleEnumerationCompletionCannotReactivateAStoppedMonitor() => SharedStaTestRunner.Run(() =>
    {
        using var service = new BluetoothMonitorService();
        service.StartSyntheticForTest();
        service.CompleteEnumerationForTest();
        Assert.True(service.IsInitialEnumerationCompleteForTest);
        service.Stop();
        service.CompleteEnumerationForTest();
        Assert.False(service.IsInitialEnumerationCompleteForTest);
    });

    [Fact]
    public void UnexpectedStopsBackOffExponentiallyAndStopAtCap() => SharedStaTestRunner.Run(() =>
    {
        using var service = new BluetoothMonitorService();
        service.StartSyntheticForTest();
        var recordedDelays = new List<TimeSpan>();

        for (int i = 0; i < BluetoothMonitorService.MaxConsecutiveRestarts; i++)
        {
            Assert.True(service.TryNextRestartDelayForTest(out TimeSpan delay));
            recordedDelays.Add(delay);
        }

        Assert.False(service.TryNextRestartDelayForTest(out _));
        Assert.Equal(
            [TimeSpan.FromMilliseconds(500), TimeSpan.FromMilliseconds(1000), TimeSpan.FromMilliseconds(2000), TimeSpan.FromMilliseconds(4000), TimeSpan.FromMilliseconds(8000)],
            recordedDelays);
        Assert.Equal(TimeSpan.FromMilliseconds(30_000), BluetoothMonitorService.ComputeRestartDelay(10));
    });

    [Fact]
    public void StopResetsRestartBackoffAndDisposeBlocksFurtherRestarts() => SharedStaTestRunner.Run(() =>
    {
        using var service = new BluetoothMonitorService();
        service.StartSyntheticForTest();
        for (int i = 0; i < BluetoothMonitorService.MaxConsecutiveRestarts; i++)
        {
            Assert.True(service.TryNextRestartDelayForTest(out _));
        }

        Assert.False(service.TryNextRestartDelayForTest(out _));
        service.Stop();
        service.StartSyntheticForTest();
        Assert.True(service.TryNextRestartDelayForTest(out TimeSpan resetDelay));
        Assert.Equal(TimeSpan.FromMilliseconds(500), resetDelay);

        service.Dispose();
        Assert.False(service.TryNextRestartDelayForTest(out _));
    });
}
