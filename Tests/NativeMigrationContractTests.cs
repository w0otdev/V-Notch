using System.Buffers.Binary;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using VNotch.Services;
using VNotch.Services.Clipboard;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

public sealed partial class NativeMigrationContractTests(ITestOutputHelper output)
{
    [Fact]
    [Trait("Category", "Performance")]
    public void RecorderPollingDoesNotAllocateOnTheManagedHeap()
    {
        using var monitor = VNotch.Interop.PrivacyMonitorHandle.Create(0, 1000);
        for (int i = 0; i < 5; i++) monitor.SetEnabled(false);
        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 10; i++) monitor.SetEnabled(false);
        long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        output.WriteLine($"native privacy control: {allocated} managed bytes / 10 calls");
        Assert.Equal(0, allocated);
    }

    [Fact]
    public void DeviceEnumerationPostcardRoundTripsAndRejectsInvalidFlow()
    {
        using var mixer = VNotch.Interop.AudioMixerHandle.Create(0);
        if (mixer.TryEnumerateDevices(VNotch.Interop.M07Native.FlowRender, out var devices, out _))
        {
            foreach (AudioDeviceInfo dev in devices)
            {
                Assert.False(string.IsNullOrEmpty(dev.Id));
            }
        }

        Assert.False(mixer.TryEnumerateDevices(99, out _, out _));
    }
}
