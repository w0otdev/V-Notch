using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class TooltipPresentationTests
{
    [Theory]
    [InlineData(0, 40)]
    [InlineData(370, 40)]
    [InlineData(0, 180)]
    [InlineData(370, 180)]
    public void TooltipStaysBesideHoveredControlRegardlessOfShellSizeOrPosition(double left, double height) => SharedStaTestRunner.Run(() =>
    {
        TooltipHelper.Initialize();
        var anchor = new Border { Width = 26, Height = 26 };
        Canvas.SetLeft(anchor, left);
        Canvas.SetTop(anchor, 8);
        var shell = new Canvas { Width = 400, Height = height };
        shell.Children.Add(anchor);
        shell.Measure(new Size(400, height));
        shell.Arrange(new Rect(0, 0, 400, height));
        var tooltip = new ToolTip { PlacementTarget = anchor, Placement = PlacementMode.Bottom };
        tooltip.RaiseEvent(new RoutedEventArgs(ToolTip.OpenedEvent));
        try
        {
            var popupSize = new Size(200, 46);
            var placements = tooltip.CustomPopupPlacementCallback!(popupSize, anchor.RenderSize, new Point());
            Assert.Equal(2, placements.Length);
            var preferred = anchor.TransformToVisual(shell).Transform(placements[0].Point);
            Assert.Equal(left + anchor.ActualWidth / 2, preferred.X + popupSize.Width / 2, 6);
            Assert.Equal(Canvas.GetTop(anchor) + anchor.ActualHeight, preferred.Y, 6);
            var above = anchor.TransformToVisual(shell).Transform(placements[1].Point);
            Assert.Equal(Canvas.GetTop(anchor), above.Y + popupSize.Height, 6);
        }
        finally { tooltip.RaiseEvent(new RoutedEventArgs(ToolTip.ClosedEvent)); }
    });

    [Fact]
    public void WindowRemainsSuspendedUntilItsLastTooltipClosesOrUnloads() => SharedStaTestRunner.Run(() =>
    {
        TooltipHelper.Initialize();
        var anchor = new Border();
        var window = new BackgroundWindow { Content = anchor };
        var first = new ToolTip { PlacementTarget = anchor };
        var second = new ToolTip { PlacementTarget = anchor };
        try
        {
            Assert.False(TooltipHelper.IsOpenFor(window));
            first.RaiseEvent(new RoutedEventArgs(ToolTip.OpenedEvent));
            second.RaiseEvent(new RoutedEventArgs(ToolTip.OpenedEvent));
            Assert.True(TooltipHelper.IsOpenFor(window));
            first.RaiseEvent(new RoutedEventArgs(ToolTip.ClosedEvent));
            Assert.True(TooltipHelper.IsOpenFor(window));
            second.RaiseEvent(new RoutedEventArgs(FrameworkElement.UnloadedEvent));
            Assert.False(TooltipHelper.IsOpenFor(window));
        }
        finally
        {
            first.RaiseEvent(new RoutedEventArgs(ToolTip.ClosedEvent));
            second.RaiseEvent(new RoutedEventArgs(ToolTip.ClosedEvent));
            window.Close();
        }
    });
}
