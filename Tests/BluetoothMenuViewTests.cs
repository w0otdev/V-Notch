using System.IO;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;
namespace VNotch.Tests;

[Collection("Localization")]
public sealed class BluetoothMenuViewTests
{
    [Fact]
    public void PresentsAllWirelessDevicesAndHonorsRadioAvailability() => SharedStaTestRunner.RunAsync(async () =>
    {
        var view = new BluetoothMenuView();
        view.SetRadio(new BluetoothRadioNative.Snapshot(true, true, true));
        view.SetDevices([
            new("Fenda F380X", BluetoothDeviceType.Headphones, 82, null, false, false, null),
            new("Wireless keyboard", BluetoothDeviceType.Keyboard, 56, null, false, true, null),
            new("Living room TV", BluetoothDeviceType.Unknown, null, null, false, false, null)
        ]);
        view.SetLoading(false);
        Assert.Equal(3, view.DevicesList.Items.Count);
        Assert.True(view.RadioToggle.IsChecked);
        Assert.True(view.RadioToggle.IsEnabled);
        Assert.Equal(Visibility.Collapsed, view.StatusText.Visibility);
        var surface = new System.Windows.Controls.Border { Background = new SolidColorBrush(Color.FromRgb(24,24,24)),
            CornerRadius = new CornerRadius(10), Padding = new Thickness(8), Child = view };
        var host = new BackgroundWindow { Content = surface, SizeToContent = SizeToContent.WidthAndHeight };
        try
        {
            host.Show();
            await Dispatcher.Yield(DispatcherPriority.ApplicationIdle);
            surface.UpdateLayout();
            Assert.True(surface.ActualHeight > 150);
            var bitmap = new RenderTargetBitmap((int)surface.ActualWidth * 2, (int)surface.ActualHeight * 2, 192, 192, PixelFormats.Pbgra32);
            bitmap.Render(surface);
            var png = new PngBitmapEncoder(); png.Frames.Add(BitmapFrame.Create(bitmap));
            using var file = File.Create(Path.Combine(AppContext.BaseDirectory, "bluetooth-menu.png")); png.Save(file);
        }
        finally { host.Close(); }
        view.SetRadio(new BluetoothRadioNative.Snapshot(false, false, false));
        Assert.False(view.RadioToggle.IsEnabled);
        Assert.False(view.RadioToggle.IsChecked);
        view.SetDevices([]);
        Assert.Equal(Visibility.Visible, view.StatusText.Visibility);
        Assert.Empty(view.DevicesList.Items);
    });
}
