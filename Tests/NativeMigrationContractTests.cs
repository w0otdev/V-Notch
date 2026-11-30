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

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct DeviceState { public int IdOffset, IdLength, NameOffset, NameLength; public byte IsDefault; }

    [LibraryImport("VNotch.Native.dll", StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_audio_enumerate_devices_batch(
        int flow,
        Span<DeviceState> entries,
        int capacity,
        Span<char> text,
        int textCapacity,
        out int count,
        out int textLength,
        out int hresult);

    [Fact]
    public void DeviceBatchReportsRequiredCapacityAndMatchesTheSameSnapshot()
    {
        int status = vn_audio_enumerate_devices_batch(0, default, 0, default, 0, out int expectedCount, out int chars, out _);
        Assert.Equal(expectedCount == 0 ? 0 : -2, status);
        var entries = new DeviceState[Math.Max(1, expectedCount + 4)];
        var text = new char[Math.Max(1, chars + 256)];
        Assert.Equal(0, vn_audio_enumerate_devices_batch(0, entries, entries.Length, text, text.Length, out int count, out int writtenChars, out _));
        for (int i = 0; i < count; i++)
        {
            Assert.InRange(entries[i].IdOffset, 0, writtenChars);
            Assert.InRange(entries[i].IdOffset + entries[i].IdLength, entries[i].IdOffset, writtenChars);
            Assert.InRange(entries[i].NameOffset, 0, writtenChars);
            Assert.InRange(entries[i].NameOffset + entries[i].NameLength, entries[i].NameOffset, writtenChars);
            Assert.True(entries[i].IdLength > 0);
            Assert.InRange(entries[i].IsDefault, (byte)0, (byte)1);
        }
        Assert.Equal(-1, vn_audio_enumerate_devices_batch(99, default, 0, default, 0, out _, out _, out _));
    }
}
