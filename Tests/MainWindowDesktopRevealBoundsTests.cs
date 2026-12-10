using System.Windows;
using Xunit;

namespace VNotch.Tests;

public sealed partial class MainWindowDesktopRevealTests
{
    [Fact]
    public void DesktopProbeBeforeLayoutHasNoBounds() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = CreateFixture();
        Assert.True(fixture.Window.GetDesktopRevealBounds().IsEmpty);
    });

    [Theory]
    [InlineData(0)]
    [InlineData(8)]
    public void DesktopProbePreservesWindowOffsetsAfterTemplateAttachment(double islandOffset) => SharedStaTestRunner.Run(() =>
    {
        using var fixture = CreateFixture();
        var window = fixture.Window;
        ((FrameworkElement)window.Content).Margin = new Thickness(17, 23, 11, 7);
        window.NotchWrapper.Margin = new Thickness(0, islandOffset, 0, 0);
        window.Show();
        window.Measure(new Size(800, 600));
        window.Arrange(new Rect(0, 0, 800, 600));
        window.UpdateLayout();
        Assert.True(window.IsAncestorOf(window.NotchBorder));

        Rect expected = window.NotchBorder.TransformToAncestor(window)
            .TransformBounds(new Rect(window.NotchBorder.RenderSize));
        Assert.True(expected.Width > 0 && expected.Height > 0);
        Assert.True(expected.Top >= 23 + islandOffset);
        Assert.Equal(expected, window.GetDesktopRevealBounds());

        foreach (var (desktopSlide, visibilitySlide) in new[] { (-50d, -30d), (12d, 3d), (0d, 0d) })
        {
            window.DesktopRevealTranslate.Y = desktopSlide;
            window.NotchContainerTranslate.Y = visibilitySlide;
            Assert.Equal(expected, window.GetDesktopRevealBounds());
        }
    });
}
