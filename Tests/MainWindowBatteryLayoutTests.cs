using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowBatteryLayoutTests
{
    [Fact]
    public void BatteryPercentageTracksTheGlyphBeforeTheFirstFrame() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        window.BatteryGlyph.Opacity = .45;
        Assert.Equal(window.BatteryGlyph.Opacity, window.BatteryPercent.Opacity, 8);
    });

    [Fact]
    public void BatteryPercentageAndGlyphUseTheSameRenderedBrightness() => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        var glyphInk = Assert.IsType<SolidColorBrush>(window.BatteryFill.Background);
        var numberInk = Assert.IsType<SolidColorBrush>(window.BatteryPercent.Foreground);
        Assert.Equal(glyphInk.Color, numberInk.Color);
        foreach (double opacity in new[] { 0.45, 0.72, 1.0 })
        {
            window.BatteryGlyph.Opacity = opacity;
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.DataBind);
            Assert.Equal(window.BatteryGlyph.Opacity, window.BatteryPercent.Opacity, 8);
        }
    });

    [Theory]
    [InlineData("1%")]
    [InlineData("99%")]
    [InlineData("100%")]
    [InlineData("—")]
    public void PercentageKeepsTheExistingBatteryRowGapFromTheGlyph(string text) => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => { settings.EnableLocalOnlyMode = true; settings.ShowBatteryPercentage = true; },
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        window.BatteryPercent.Text = text;
        window.BatterySection.Measure(new Size(double.PositiveInfinity, 26));
        window.BatterySection.Arrange(new Rect(new Point(), window.BatterySection.DesiredSize));
        var number = window.BatteryPercent.TransformToAncestor(window.BatterySection)
            .TransformBounds(new Rect(window.BatteryPercent.RenderSize));
        var glyph = window.BatteryIcon.TransformToAncestor(window.BatterySection)
            .TransformBounds(new Rect(window.BatteryIcon.RenderSize));
        Assert.True(number.Width > 0);
        Assert.True(glyph.Left - number.Right >= window.LinkedDeviceBatteryIconView.Margin.Right,
            $"The {text} label touches the battery glyph: gap = {glyph.Left - number.Right:F2} DIPs.");
    });

    [Fact]
    public void BatteryPercentageMatchesHeaderNumbersAndKeepsLowBatteryWarning() => SharedStaTestRunner.RunAsync(async () =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        var subtitle = new TextBlock { Style = (Style)window.FindResource("SubtitleText") };
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.DataBind);
        try
        {
            Assert.Equal(subtitle.FontFamily, window.BatteryPercent.FontFamily);
            Assert.Equal(window.VolumeIndicatorPercentText.FontSize, window.BatteryPercent.FontSize);
            Assert.Equal(subtitle.FontWeight, window.BatteryPercent.FontWeight);
            Assert.Equal(FontNumeralAlignment.Tabular, window.BatteryPercent.Typography.NumeralAlignment);
            Assert.Equal(FontNumeralStyle.Lining, window.BatteryPercent.Typography.NumeralStyle);
            var update = typeof(MainWindow).GetMethod("HandleBatteryUpdate", BindingFlags.Instance | BindingFlags.NonPublic)!;
            foreach (int percentage in new[] { 87, 15, 87 })
            {
                update.Invoke(window, [new BatteryInfo { Percentage = percentage, IsBatterySaver = true }]);
                var ink = Assert.IsType<SolidColorBrush>(window.BatteryPercent.Foreground);
                if (percentage <= 20) Assert.NotEqual(UiPalette.PrimaryColor, ink.Color);
                else Assert.Equal(UiPalette.PrimaryColor, ink.Color);
            }
        }
        finally { AnimationConfig.SetReduceMotion(previousMotion); }
    });

    [Fact]
    public void BothFillsFollowIconSizeAndBorderChanges() => SharedStaTestRunner.RunAsync(async () =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", false,
            settings => settings.EnableLocalOnlyMode = true,
            services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        AssertFillTracksLayout(window.BatteryIcon, window.BatteryFill);
        AssertFillTracksLayout(Assert.IsType<Border>(window.ChargingBatteryFill.Parent), window.ChargingBatteryFill);
    });

    private static void AssertFillTracksLayout(Border icon, Border fill)
    {
        Arrange(icon);
        double before = fill.ActualWidth;
        Assert.True(before > 0);

        icon.Width += 12;
        var border = icon.BorderThickness;
        icon.BorderThickness = new Thickness(border.Left + 1, border.Top + 1, border.Right + 1, border.Bottom + 1);
        Arrange(icon);

        // WPF layout rounding can shift either edge by a device pixel.
        double tolerance = 2 / VisualTreeHelper.GetDpi(icon).DpiScaleX;
        Assert.InRange(fill.ActualWidth - before, 10 - tolerance, 10 + tolerance);
    }

    private static void Arrange(Border icon)
    {
        icon.Measure(new Size(100, 100));
        icon.Arrange(new Rect(0, 0, icon.Width, icon.Height));
    }
}
