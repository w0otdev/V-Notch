using System.Reflection;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class AirplaneModeMenuTests
{
    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(null, false)]
    [InlineData(false, true)]
    public void MenuUsesSystemStateAndBlocksClicksWhileChanging(bool? enabled, bool changing) => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false);
        var window = fixture.Window;
        const BindingFlags flags = BindingFlags.Instance | BindingFlags.NonPublic;
        typeof(MainWindow).GetField("_airplaneModeChanging", flags)!.SetValue(window, changing);
        var snapshot = new NetworkNative.NetworkStatusSnapshotDto
        {
            AirplaneModeEnabled = enabled,
            Kind = NetworkNative.KindEthernet,
            HasEthernetHardware = true,
            HasWifiHardware = true,
            HasInternet = true,
            PrimaryTitle = "Ethernet",
            LinkSpeedLabel = "1.0 Gbps"
        };
        object?[] arguments = [snapshot, null];
        var (_, menu) = ((Popup, ItemsControl))typeof(MainWindow).GetMethod("BuildNetworkPopup", flags)!.Invoke(window, arguments)!;
        var row = Assert.IsType<MenuItem>(Assert.Single(menu.Items.OfType<MenuItem>(),
            item => Equals(item.Header, Loc.Get("network.airplaneMode"))));
        Assert.Equal("Airplane Mode", row.Header);
        Assert.Equal(enabled == true, row.IsChecked);
        Assert.Equal(!changing, row.IsEnabled);
        Assert.Equal(changing ? "..." : enabled.HasValue ? Loc.Get(enabled.Value ? "network.on" : "network.off") : "", row.InputGestureText);
        var icon = Assert.IsAssignableFrom<Geometry>(row.Icon);
        Assert.False(icon.Bounds.IsEmpty);
        // Menu templates scale a fixed 512px canvas down to 14px.
        Assert.InRange(icon.Bounds.Width, 400, 480);
        Assert.InRange(icon.Bounds.Height, 350, 480);
        Assert.True(new Rect(0, 0, 512, 512).Contains(icon.Bounds));
        Assert.InRange(icon.Bounds.Left + icon.Bounds.Width / 2, 248, 264);
        Assert.InRange(icon.Bounds.Top + icon.Bounds.Height / 2, 248, 264);
        Assert.Contains(menu.Items.OfType<MenuItem>(), item => Equals(item.Header, Loc.Get("network.settings") + "…"));

        if (enabled == false && !changing)
        {
            var host = new BackgroundWindow { Content = menu, SizeToContent = SizeToContent.WidthAndHeight };
            try
            {
                host.Show();
                await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
                menu.UpdateLayout();
                Assert.True(row.ActualHeight > 0);
                var bitmap = new RenderTargetBitmap((int)Math.Ceiling(menu.ActualWidth), (int)Math.Ceiling(menu.ActualHeight), 96, 96, PixelFormats.Pbgra32);
                bitmap.Render(menu);
                var encoder = new PngBitmapEncoder();
                encoder.Frames.Add(BitmapFrame.Create(bitmap));
                using var output = File.Create(Path.Combine(AppContext.BaseDirectory, "airplane-mode-menu.png"));
                encoder.Save(output);
            }
            finally { host.Close(); }
        }
    });
}
