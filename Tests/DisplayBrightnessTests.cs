using System.Reflection;
using System.Windows.Controls;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class DisplayBrightnessTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void UnconfirmedBrightnessWriteKeepsRequestedValueAndLeavesReplacementMenuAlone(bool replacedMenu) => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false);
        var window = fixture.Window;
        var menu = new ItemsControl();
        var currentMenu = replacedMenu ? new ItemsControl() : menu;
        var slider = new ElasticSlider
        {
            Style = (System.Windows.Style)window.FindResource("DisplayBrightnessSliderStyle"),
            Minimum = 0,
            Maximum = 100,
            IsSnapToTickEnabled = false
        };
        // An invalid monitor fails native validation without touching display hardware.
        var target = new DisplayNative.BrightnessTarget { Monitor = 0, Percent = 40 };
        Set(window, "_displayConfigMenu", currentMenu);
        Set(window, "_displayBrightnessSlider", slider);
        Set(window, "_displayBrightnessTarget", target);

        for (int version = 1; version <= 2; version++)
        {
            int requested = 40 + version * 20;
            slider.Value = requested;
            slider.ToolTip = null;
            Set(window, "_displayBrightnessVersion", version);
            await (Task)typeof(MainWindow).GetMethod("SetDisplayBrightnessAsync", Private)!
                .Invoke(window, [target, requested, version, menu])!;

            Assert.True(slider.IsEnabled);
            Assert.Equal(1d, slider.Opacity);
            Assert.Equal((double)requested, slider.Value);
            Assert.Equal(replacedMenu ? null : Loc.Get("display.brightnessUnavailable"), slider.ToolTip);
            Assert.Same(currentMenu, typeof(MainWindow).GetField("_displayConfigMenu", Private)!.GetValue(window));
            Assert.Same(target, typeof(MainWindow).GetField("_displayBrightnessTarget", Private)!.GetValue(window));
            Assert.Equal(40, target.Percent);
        }
    });

    private static void Set(MainWindow window, string name, object value) =>
        typeof(MainWindow).GetField(name, Private)!.SetValue(window, value);
}
