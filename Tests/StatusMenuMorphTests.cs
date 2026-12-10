using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Controls;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class StatusMenuMorphTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Theory]
    [InlineData(false, true, true)]
    [InlineData(true, true, true)]
    [InlineData(false, false, true)]
    [InlineData(false, true, false)]
    public void MenusShareOneLiveWindowAndRetargetWithoutResettingTheirMotion(bool reducedMotion, bool blurEnabled, bool clientAnimation) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
            settings => settings.EnableBlurEffects = blurEnabled);
        var window = fixture.Window;
        window.SetDebugViewLock(true);
        window.ShowActivated = false;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() => Field<bool>(window, "_isStartupLayoutReady"), "notch startup", ct);
        window.SetDebugViewState("MediaExpanded");
        await WpfFrameWaiter.UntilAsync(() => window.BatterySection.IsVisible && !Field<bool>(window, "_isAnimating"),
            "menu anchors visible", ct);
        bool? previousOverride = AnimationConfig.ClientAreaAnimationOverride;
        bool previousReduced = AnimationConfig.ReduceMotion;
        AnimationConfig.ClientAreaAnimationOverride = clientAnimation;
        AnimationConfig.SetReduceMotion(reducedMotion);
        bool motionEnabled = !reducedMotion && clientAnimation;
        ItemsControl Menu(string text, double width) => new()
        {
            Style = (Style)window.FindResource("StatusBarMenuHostStyle"), Width = width,
            Items =
            {
                new TextBlock { Text = text, Height = 60, Foreground = Brushes.White },
                new TextBlock { Text = "Details", Height = 60, Foreground = Brushes.White }
            }
        };
        Popup Prepare(ItemsControl menu, FrameworkElement anchor) => (Popup)Invoke(window, "PrepareStatusMenuMotion",
            new Popup { Child = menu, HorizontalOffset = -68, VerticalOffset = 6 }, menu, anchor, true)!;
        try
        {
            var first = Menu("Devices", 294);
            var popup = Prepare(first, window.BatterySection);
            Set(window, "_batteryPopup", popup);
            Invoke(window, "ShowStatusMenu", first);
            popup.Child!.UpdateLayout();
            Assert.False(Field<ChangelogBlurWave>(window, "_statusMenuWave").IsVisible);
            var shell = Field<Border>(window, "_statusMenuShell");
            var destination = Field<Rect>(window, "_statusMenuTarget");
            Assert.Equal(destination.Width, shell.Width);
            Assert.Equal(destination.Height, shell.Height);
            Assert.Equal(motionEnabled, Field<bool>(window, "_statusMenuMoving"));
            if (motionEnabled)
            {
                // Popup creation/layout can pump a rendering frame; sample a fresh entrance synchronously.
                Invoke(window, "BeginStatusMenuEntrance");
                double initialScale = shell.RenderTransform.Value.M11;
                Assert.InRange(initialScale, .8, .99);
                Assert.Equal(0, shell.Opacity);
                await WpfFrameWaiter.UntilAsync(() => shell.Opacity > .2 && shell.RenderTransform.Value.M11 > initialScale,
                    "menu grows and fades in together", ct);
                Assert.Equal(destination.Width, shell.Width);
                Assert.Equal(destination.Height, shell.Height);
                var pose = shell.RenderTransform.Value;
                var velocity = Field<MenuSurfaceSpring.State>(window, "_statusMenuPositionState");
                Invoke(window, "MoveStatusMenu", false);
                Assert.Equal(pose, shell.RenderTransform.Value);
                Assert.Equal(velocity.ScaleXVelocity, Field<MenuSurfaceSpring.State>(window, "_statusMenuPositionState").ScaleXVelocity);
            }
            else
            {
                Assert.Equal(1, shell.RenderTransform.Value.M11);
                Assert.Equal(1, shell.RenderTransform.Value.M22);
                Assert.Equal(1, shell.Opacity);
            }
            await WpfFrameWaiter.UntilAsync(() => popup.IsOpen && popup.Child?.RenderSize.Width > 0, "shared menu is visible", ct);
            var host = popup.Child;
            nint handle = ((HwndSource)PresentationSource.FromVisual(host)).Handle;
            int opened = 0, closed = 0;
            popup.Opened += (_, _) => opened++;
            popup.Closed += (_, _) => closed++;
            Invoke(window, "BeginStatusMenuSwitch");
            Invoke(window, "CloseBatteryMenu");
            Assert.True(popup.IsOpen);
            var second = Menu("Display", 340);
            second.Items.Add(new TextBlock { Text = "Additional display controls", Height = 120, Foreground = Brushes.White });
            var same = Prepare(second, window.DisplayStatusButton);
            Set(window, "_displayConfigPopup", same);
            Invoke(window, "ShowStatusMenu", second);
            Assert.Same(popup, same);
            Assert.Same(host, same.Child);
            Assert.Same(shell, Field<Border>(window, "_statusMenuShell"));
            Assert.Equal(handle, ((HwndSource)PresentationSource.FromVisual(host)).Handle);
            Assert.True(second.LayoutTransform.Value.IsIdentity);
            var wave = Field<ChangelogBlurWave>(window, "_statusMenuWave");
            host!.UpdateLayout();
            Assert.Equal(motionEnabled && blurEnabled, wave.IsVisible);
            if (motionEnabled && blurEnabled)
            {
                Assert.True(wave.RenderSize.Width >= second.RenderSize.Width - shell.BorderThickness.Left - shell.BorderThickness.Right,
                    "The wave must cover the wider destination's content.");
                Assert.True(wave.RenderSize.Height >= second.RenderSize.Height - shell.BorderThickness.Top - shell.BorderThickness.Bottom,
                    "New rows beyond the old menu's height must remain behind the wave.");
                var clock = (System.Windows.Media.Animation.AnimationClock)typeof(ChangelogBlurWave)
                    .GetField("_clock", Private)!.GetValue(wave)!;
                clock.Controller!.SeekAlignedToLastTick(TimeSpan.FromMilliseconds(175),
                    System.Windows.Media.Animation.TimeSeekOrigin.BeginTime);
                host.UpdateLayout();
                Assert.True(wave.IsVisible, "Popup layout must not cancel the content wave before its next frame.");
                Assert.InRange(wave.Progress, .22, .80);
                int width = (int)Math.Ceiling(wave.RenderSize.Width);
                int height = (int)Math.Ceiling(wave.RenderSize.Height);
                var bitmap = new RenderTargetBitmap(width, height, 96, 96, PixelFormats.Pbgra32);
                bitmap.Render(wave);
                var pixels = new byte[width * height * 4];
                bitmap.CopyPixels(pixels, width * 4, 0);
                int topAlpha = pixels[(width * 2 + width / 2) * 4 + 3];
                int bottomAlpha = pixels[(width * (height - 3) + width / 2) * 4 + 3];
                Assert.True(topAlpha < bottomAlpha,
                    "The rendered content wave must reveal its leading edge while still covering the trailing rows.");
            }
            var firstRow = Assert.IsAssignableFrom<FrameworkElement>(second.ItemContainerGenerator.ContainerFromIndex(0));
            var lastRow = Assert.IsAssignableFrom<FrameworkElement>(second.ItemContainerGenerator.ContainerFromIndex(1));
            Assert.False(second.HasAnimatedProperties);
            Assert.All(new[] { firstRow, lastRow }, item =>
            {
                Assert.False(item.HasAnimatedProperties);
                Assert.Equal(1, item.Opacity);
                Assert.True(item.RenderTransform.Value.IsIdentity);
            });
            if (motionEnabled)
            {
                await WpfFrameWaiter.UntilAsync(() => Math.Abs(Field<MenuSurfaceSpring.State>(window, "_statusMenuPositionState").XVelocity) > .1,
                    "shared shell has velocity", ct);
                var velocity = Field<MenuSurfaceSpring.State>(window, "_statusMenuPositionState");
                var position = shell.RenderTransform.Value;
                Invoke(window, "BeginStatusMenuSwitch");
                Invoke(window, "CloseDisplayConfigMenu", true);
                var third = Menu("Network", 310);
                Assert.Same(popup, Prepare(third, window.NetworkStatusButton));
                Set(window, "_networkConfigPopup", popup);
                Invoke(window, "ShowStatusMenu", third);
                popup.Child!.UpdateLayout();
                Assert.Equal(blurEnabled, wave.IsVisible);
                Assert.Equal(velocity.XVelocity, Field<MenuSurfaceSpring.State>(window, "_statusMenuPositionState").XVelocity);
                Assert.Equal(position.OffsetX, shell.RenderTransform.Value.OffsetX, 6);
                var row = (TextBlock)third.Items[0];
                row.Text = "Live adapter update";
                Assert.Same(third, Field<ItemsControl>(window, "_statusMenuContent"));
                await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_statusMenuMoving") &&
                    !wave.IsVisible,
                    "retargeted menu settles", ct);
                Assert.Equal(1, shell.RenderTransform.Value.M11);
                Assert.Equal(1, shell.RenderTransform.Value.M22);
                Assert.Equal(1, shell.Opacity);
                Assert.True(third.LayoutTransform.Value.IsIdentity);
                Assert.Single(Field<Canvas>(window, "_statusMenuRows").Children.Cast<UIElement>());
            }
            Assert.Equal(0, opened);
            Assert.Equal(0, closed);
            Invoke(window, "CloseStatusMenuPopup", popup, false);
            await WpfFrameWaiter.UntilAsync(() => !popup.IsOpen, "shared menu closes", ct);
            Assert.False(Field<bool>(window, "_statusMenuMoving"));
            Assert.False(wave.IsVisible);
            Assert.All(new[] { firstRow, lastRow }, row =>
            {
                Assert.False(row.HasAnimatedProperties);
                Assert.True(row.RenderTransform.Value.IsIdentity);
            });
            var reopened = Menu("Reopened network", 310);
            Assert.Same(popup, Prepare(reopened, window.NetworkStatusButton));
            Set(window, "_networkConfigPopup", popup);
            Invoke(window, "ShowStatusMenu", reopened);
            popup.Child!.UpdateLayout();
            Assert.False(wave.IsVisible);
            Assert.Equal(PopupAnimation.None, popup.PopupAnimation);
            if (motionEnabled)
            {
                Assert.True(Field<bool>(window, "_statusMenuMoving"));
                AnimationConfig.SetReduceMotion(true);
                await WpfFrameWaiter.UntilAsync(() => !Field<bool>(window, "_statusMenuMoving"),
                    "reduced motion settles an active entrance", ct);
                Assert.Equal(1, shell.RenderTransform.Value.M11);
                Assert.Equal(1, shell.RenderTransform.Value.M22);
                Assert.Equal(1, shell.Opacity);
            }
            Invoke(window, "CloseStatusMenuPopup", popup, false);
        }
        finally
        {
            Invoke(window, "StopStatusMenuMotion");
            if (Field<Popup?>(window, "_statusMenuPopup") is { } popup) popup.IsOpen = false;
            AnimationConfig.ClientAreaAnimationOverride = previousOverride;
            AnimationConfig.SetReduceMotion(previousReduced);
        }
    });

    private static object? Invoke(MainWindow window, string name, params object?[] args) => typeof(MainWindow).GetMethod(name, Private)!.Invoke(window, args);
    private static T Field<T>(MainWindow window, string name) => (T)(typeof(MainWindow).GetField(name, Private)?.GetValue(window)
        ?? typeof(MainWindow).GetProperty(name, Private)!.GetValue(window))!;
    private static void Set(MainWindow window, string name, object value) => typeof(MainWindow).GetField(name, Private)!.SetValue(window, value);
}
