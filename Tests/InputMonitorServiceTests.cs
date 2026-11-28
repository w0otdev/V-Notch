using System.Buffers.Binary;
using System.Runtime.InteropServices;
using System.Windows.Interop;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed partial class InputMonitorServiceTests
{
    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_input_monitor_is_left_button_down(
        ReadOnlySpan<byte> packetPtr,
        int packetLen,
        int ptrSize,
        out byte outIsDown);

    [LibraryImport(NativeAbi.LibraryName)]
    private static partial int vn_input_monitor_decode_message_position(
        uint packed,
        out int outX,
        out int outY);

    private static bool IsLeftButtonDown(ReadOnlySpan<byte> packet) =>
        vn_input_monitor_is_left_button_down(packet, packet.Length, IntPtr.Size, out byte isDown) == 0 && isDown != 0;

    private static (int X, int Y) DecodeMessagePosition(uint packed)
    {
        _ = vn_input_monitor_decode_message_position(packed, out int x, out int y);
        return (x, y);
    }
    [Fact]
    public void WindowSubscriptionsAndTheNotchKeepIndependentLifetimes() => SharedStaTestRunner.Run(() =>
    {
        using var notch = new HwndSource(new HwndSourceParameters("VNotch primary input test")
        { Width = 1, Height = 1, WindowStyle = 0 });
        using var popup = new HwndSource(new HwndSourceParameters("VNotch popup input test")
        { Width = 1, Height = 1, WindowStyle = 0 });
        IDisposable? listener = null;
        int clicks = 0;
        try
        {
            InputMonitorService.Start(notch.Handle);
            uint openingClick = unchecked((uint)Environment.TickCount);
            listener = InputMonitorService.Subscribe(popup.Handle, (_, _) => clicks++);
            InputMonitorService.DispatchClick(default, openingClick);
            Assert.Equal(0, clicks);
            InputMonitorService.Stop();
            Assert.True(InputMonitorService.IsStarted);
            InputMonitorService.DispatchClick(default, unchecked((uint)Environment.TickCount + 1));
            Assert.Equal(1, clicks);
            listener.Dispose();
            Assert.False(InputMonitorService.IsStarted);

            listener = InputMonitorService.Subscribe(popup.Handle, (_, _) => clicks++);
            InputMonitorService.Start(notch.Handle);
            listener.Dispose();
            Assert.True(InputMonitorService.IsStarted);
            InputMonitorService.DispatchClick(default, unchecked((uint)Environment.TickCount + 1));
            Assert.Equal(1, clicks);
            InputMonitorService.Stop();
            Assert.False(InputMonitorService.IsStarted);
        }
        finally { listener?.Dispose(); InputMonitorService.Stop(); }
    });

    [Fact]
    public void DisposingAWindowAlsoReleasesItsInputSubscription() => SharedStaTestRunner.Run(() =>
    {
        using var source = new HwndSource(new HwndSourceParameters("VNotch disposed input test")
        { Width = 1, Height = 1, WindowStyle = 0 });
        using var listener = InputMonitorService.Subscribe(source.Handle, (_, _) => Assert.Fail("Disposed subscriber received input."));
        Assert.True(InputMonitorService.IsStarted);
        source.Dispose();
        Assert.False(InputMonitorService.IsStarted);
        InputMonitorService.DispatchClick(default, unchecked((uint)Environment.TickCount + 1));
    });

    [Fact]
    public void RegistrationCanStopAndRestartWithoutShowingAWindow() => SharedStaTestRunner.Run(() =>
    {
        using var source = new HwndSource(new HwndSourceParameters("VNotch raw input test")
        { Width = 1, Height = 1, WindowStyle = 0 });
        try
        {
            InputMonitorService.Start(source.Handle);
            Assert.True(InputMonitorService.IsStarted);
            Assert.True(source.Dispatcher.CheckAccess());
            Assert.True(InputMonitorService.SetExcludedWindow(source.Handle));
            InputMonitorService.Start(source.Handle);
            InputMonitorService.Stop();
            Assert.False(InputMonitorService.IsStarted);
            InputMonitorService.Stop();
            InputMonitorService.Start(source.Handle);
            Assert.True(InputMonitorService.IsStarted);
        }
        finally { InputMonitorService.Stop(); }
    });

    [Theory]
    [InlineData(0, false)] // movement
    [InlineData(1, true)]
    [InlineData(2, false)] // release
    [InlineData(4, false)] // right button
    [InlineData(0x400, false)] // wheel
    [InlineData(0x401, true)]
    public void OnlyLeftButtonPressPacketsTriggerAnAction(ushort flags, bool expected)
    {
        var packet = MousePacket(flags);
        Assert.Equal(expected, IsLeftButtonDown(packet));
        BinaryPrimitives.WriteUInt32LittleEndian(packet, 1); // keyboard header
        Assert.False(IsLeftButtonDown(packet));
    }

    [Fact]
    public void TruncatedOrInvalidPacketsAreIgnored()
    {
        var packet = MousePacket(1);
        for (int length = 0; length < packet.Length; length++)
            Assert.False(IsLeftButtonDown(packet.AsSpan(0, length)));
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(4), uint.MaxValue);
        Assert.False(IsLeftButtonDown(packet));
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(4), 8);
        Assert.False(IsLeftButtonDown(packet));
    }

    [Theory]
    [InlineData(-1920, -1080)]
    [InlineData(2560, 1440)]
    [InlineData(-32768, 32767)]
    public void QueuedMessagePositionPreservesNegativeMonitorCoordinates(int x, int y)
    {
        uint packed = (uint)(ushort)x | ((uint)(ushort)y << 16);
        var point = DecodeMessagePosition(packed);
        Assert.Equal(x, point.X);
        Assert.Equal(y, point.Y);
    }

    private static byte[] MousePacket(ushort flags)
    {
        int headerSize = 8 + 2 * IntPtr.Size;
        var packet = new byte[headerSize + 24];
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(4), (uint)packet.Length);
        BinaryPrimitives.WriteUInt16LittleEndian(packet.AsSpan(headerSize + 4), flags);
        return packet;
    }
}
