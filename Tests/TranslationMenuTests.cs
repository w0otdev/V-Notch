using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using VNotch.Controls;
using VNotch.Services;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class TranslationMenuTests
{
    [Fact]
    public void ReversingAnExitKeepsTheRenderedPositionAndTheOldExitCannotHideThePopup() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        var window = new TranslationWindow("en", "vi") { Opacity = 0, ShowActivated = false };
        BackgroundTestWindows.ProtectInput(window);
        try
        {
            var bounds = new Rect(200, 200, 100, 20);
            window.ShowSelection(new(1, "first", bounds, IntPtr.Zero, false), true);
            await window.WaitForEntranceAsync(ct);
            if (SystemParameters.ClientAreaAnimation)
            {
                // Seed a partially revealed frame, then dismiss/reopen in one
                // dispatcher turn. Sampling the real 140 ms exit's midpoint can
                // miss every intermediate frame on a loaded test runner.
                var midpoint = (AnimationClock)new DoubleAnimation(1, 0, TimeSpan.FromSeconds(1)).CreateClock(true);
                var slide = (AnimationClock)new DoubleAnimation(-24, 0, TimeSpan.FromSeconds(1)).CreateClock(true);
                window.PopupSurface.ApplyAnimationClock(UIElement.OpacityProperty, midpoint);
                window.PopupOffset.ApplyAnimationClock(TranslateTransform.XProperty, slide);
                midpoint.Controller!.Begin();
                slide.Controller!.Begin();
                midpoint.Controller.SeekAlignedToLastTick(TimeSpan.FromMilliseconds(500), TimeSeekOrigin.BeginTime);
                slide.Controller.SeekAlignedToLastTick(TimeSpan.FromMilliseconds(500), TimeSeekOrigin.BeginTime);
                Assert.Equal(.5, window.PopupSurface.Opacity, 3);
                Assert.Equal(-12, window.PopupOffset.X, 3);
            }
            double opacity = window.PopupSurface.Opacity, x = window.PopupOffset.X;
            // Keep the real exit clock and its completion handler in this path.
            window.Dismiss();
            if (SystemParameters.ClientAreaAnimation)
            {
                Assert.Equal(opacity, window.PopupSurface.Opacity, 3);
                Assert.Equal(x, window.PopupOffset.X, 3);
            }
            window.ShowSelection(new(2, "second", bounds, IntPtr.Zero, false), true);
            if (SystemParameters.ClientAreaAnimation)
            {
                Assert.Equal(opacity, window.PopupSurface.Opacity, 3);
                Assert.Equal(x, window.PopupOffset.X, 3);
            }
            await WpfFrameWaiter.UntilAsync(() => !window.IsPresentationAnimating, "reversed entrance settles", ct);
            // Also pass the original exit's deadline before checking visibility.
            await Task.Delay(200, ct);
            Assert.True(window.IsVisible);
            Assert.Equal("second", window.OriginalText.Text);
            Assert.Equal(1, window.PopupSurface.Opacity, 3);
            Assert.Equal(0, window.PopupOffset.X, 3);
        }
        finally { window.Close(); AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void NewSelectionAtTheSamePositionStillAnimatesAndAnImmediateResultKeepsTheEntrance() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        var window = new TranslationWindow("en", "vi") { Opacity = 0, ShowActivated = false };
        BackgroundTestWindows.ProtectInput(window);
        try
        {
            var bounds = new Rect(200, 200, 100, 20);
            window.ShowSelection(new(1, "first", bounds, IntPtr.Zero, false), true);
            await WpfFrameWaiter.UntilAsync(() => !window.IsPresentationAnimating && window.PopupSurface.Opacity >= .99, "first entrance settles", ct);
            window.ShowSelection(new(2, "second", bounds, IntPtr.Zero, false), true);
            if (SystemParameters.ClientAreaAnimation)
            {
                Assert.Equal(0, window.PopupSurface.Opacity);
                Assert.Equal(-24, window.PopupOffset.X);
            }
            // A cache hit can deliver the result before the next layout/render pass.
            window.ShowResult(new("Thứ hai", "en", "vi", true));
            await WpfFrameWaiter.UntilAsync(() => !window.IsPresentationAnimating && window.PopupSurface.Opacity >= .99 && Math.Abs(window.PopupOffset.X) < .01, "immediate result preserves entrance", ct);
            Assert.Equal("Thứ hai", window.ResultText.Text);
            Assert.False(window.LoadingIndicator.IsAnimating);
            Assert.True(window.IsVisible);
        }
        finally { window.Close(); AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void DismissPreservesLayoutAndReopeningBeforeTheFirstFrameUsesTheNewestSelection() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        var window = new TranslationWindow("en", "vi") { Opacity = 0, ShowActivated = false };
        BackgroundTestWindows.ProtectInput(window);
        try
        {
            window.ShowSelection(new(1, "first", new Rect(100, 100, 100, 20), IntPtr.Zero, false), true);
            window.Dismiss();
            if (SystemParameters.ClientAreaAnimation)
                Assert.Equal(Visibility.Visible, window.LoadingIndicator.Visibility);
            window.ShowSelection(new(2, "second", new Rect(400, 300, 100, 20), IntPtr.Zero, false), true);
            await WpfFrameWaiter.UntilAsync(() => !window.IsPresentationAnimating && window.PopupSurface.Opacity >= .99 && Math.Abs(window.PopupOffset.X) < .01, "newest queued entrance settles", ct);
            Assert.True(window.IsVisible);
            Assert.Equal("second", window.OriginalText.Text);
            Assert.True(window.PopupSurface.IsHitTestVisible);
            Assert.Equal(Visibility.Visible, window.LoadingIndicator.Visibility);
            double height = window.ActualHeight;
            window.Dismiss();
            Assert.False(window.LoadingIndicator.IsAnimating);
            if (SystemParameters.ClientAreaAnimation)
                Assert.Equal(height, window.ActualHeight);
            await WpfFrameWaiter.UntilAsync(() => !window.IsVisible, "exit finishes before content is cleared", ct);
            Assert.Empty(window.OriginalText.Text);
            Assert.Null(window.PopupSurface.CacheMode);
        }
        finally { window.Close(); AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ColdOpenAndReopenSlideHorizontallyWithoutAVisibleFinalFrame(bool reduced) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reduced);
        var window = new TranslationWindow("auto", "vi") { Opacity = 0, ShowActivated = false };
        BackgroundTestWindows.ProtectInput(window);
        bool animated = !reduced && SystemParameters.ClientAreaAnimation;
        int shows = 0;
        window.IsVisibleChanged += (_, _) =>
        {
            if (!window.IsVisible) return;
            shows++;
            Assert.Equal(animated ? 0 : 1, window.PopupSurface.Opacity);
            Assert.Equal(animated ? -24 : 0, window.PopupOffset.X);
            Assert.Equal(0, window.PopupOffset.Y);
            Assert.Equal(Visibility.Visible, window.CancelButton.Visibility);
        };
        try
        {
            foreach (var bounds in new[] { new Rect(80, 80, 100, 20), new Rect(400, 300, 100, 20) })
            {
                window.ShowSelection(new(shows + 1, "selected", bounds, IntPtr.Zero, false), true);
                Assert.IsType<TranslateTransform>(window.PopupSurface.RenderTransform);
                Assert.Equal(1, window.PopupSurface.RenderTransform.Value.M11);
                Assert.Equal(1, window.PopupSurface.RenderTransform.Value.M22);
                Assert.Equal(0, window.PopupOffset.Y);
                await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.PopupOffset.X) < .01 && window.PopupSurface.Opacity >= .99, "horizontal entrance settles", ct);
                window.Dismiss();
                Assert.Equal(0, window.PopupOffset.Y);
                await WpfFrameWaiter.UntilAsync(() => !window.IsVisible, "horizontal exit settles", ct);
            }
            Assert.Equal(2, shows);
        }
        finally { window.Close(); AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void LanguageMenuReopensScrollsAndEscapeClosesOnlyTheDropdown(bool reduced) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reduced);
        var window = new TranslationWindow("auto", "vi") { Opacity = 0, ShowActivated = false };
        BackgroundTestWindows.ProtectInput(window);
        try
        {
            window.ShowSelection(new(1, "Hello world", new Rect(80, 80, 100, 20), IntPtr.Zero, false), true);
            var combo = window.SourceLanguageCombo;
            combo.ApplyTemplate();
            combo.IsDropDownOpen = true;
            combo.IsDropDownOpen = false;
            combo.IsDropDownOpen = true;
            Assert.IsType<Popup>(combo.Template.FindName("PART_Popup", combo));
            var surface = Assert.IsType<Border>(combo.Template.FindName("DropdownBorder", combo));
            await WpfFrameWaiter.UntilAsync(() => surface.IsVisible && surface.Opacity >= .99 && Math.Abs(surface.RenderTransform.Value.M11 - 1) < .001, "language menu settles after reopen", ct);
            var scroll = Assert.IsType<ScrollViewer>(surface.Child);
            scroll.ApplyTemplate();
            var bar = Assert.IsType<ScrollBar>(scroll.Template.FindName("PART_VerticalScrollBar", scroll));
            Assert.Equal(8, bar.Width);
            Assert.Equal(FontWeights.Bold, combo.FontWeight);
            Assert.Contains("SF Pro Display", combo.FontFamily.Source);
            Assert.Same(combo.FindResource("ComboOpenBackground"), surface.Background);
            Assert.Same(combo.BorderBrush, surface.BorderBrush);
            Assert.Equal(combo.BorderThickness, surface.BorderThickness);
            var radius = (CornerRadius)combo.FindResource("SettingsInputCornerRadius");
            Assert.Equal(new CornerRadius(0, 0, radius.BottomRight, radius.BottomLeft), surface.CornerRadius);
            Assert.Equal(new Thickness(0), surface.Margin);
            var root = Assert.IsType<Grid>(VisualTreeHelper.GetChild(combo, 0));
            var toggle = Assert.IsType<ToggleButton>(root.Children[0]);
            var header = Assert.IsType<Border>(toggle.Template.FindName("ComboBorder", toggle));
            var hover = Assert.IsType<Border>(toggle.Template.FindName("ComboHoverOverlay", toggle));
            Assert.Equal(new CornerRadius(radius.TopLeft, radius.TopRight, 0, 0), header.CornerRadius);
            Assert.Equal(header.CornerRadius, hover.CornerRadius);
            combo.IsDropDownOpen = false;
            Assert.Equal(radius, header.CornerRadius);
            Assert.Equal(radius, hover.CornerRadius);
            combo.IsDropDownOpen = true;
            Assert.Equal(255, Assert.IsType<SolidColorBrush>(surface.Background).Color.A);
            Assert.True(scroll.ScrollableHeight > 0);
            Assert.InRange(surface.ActualHeight, 100, 320);

            window.OriginalExpander.IsExpanded = true;
            window.OriginalExpander.IsExpanded = false;
            window.OriginalExpander.IsExpanded = true;
            var originalToggle = Assert.IsType<ToggleButton>(window.OriginalExpander.Template.FindName("OriginalToggle", window.OriginalExpander));
            var chevron = Assert.IsType<System.Windows.Shapes.Path>(originalToggle.Template.FindName("OriginalChevron", originalToggle));
            var rotation = Assert.IsType<RotateTransform>(chevron.RenderTransform);
            await WpfFrameWaiter.UntilAsync(() => Math.Abs(rotation.Angle) < .01, "original chevron settles after rapid toggles", ct);

            if (!reduced && Environment.GetEnvironmentVariable("TRANSLATION_MENU_CAPTURE") is string capture)
            {
                Capture(surface, capture + "-dropdown.png");
                Capture(window.PopupSurface, capture + "-panel.png");
                combo.IsDropDownOpen = false;
                window.ShowActivity(TranslationStage.LoadingModel, 4);
                window.UpdateLayout();
                Capture(Assert.IsType<Grid>(window.Content), capture + "-shadow.png");
                combo.IsDropDownOpen = true;
            }
            scroll.ScrollToEnd();
            await WpfFrameWaiter.UntilAsync(() => scroll.VerticalOffset > 0, "custom scroll thumb scrolls language list", ct);
            combo.SelectedValue = "zh";
            Assert.Equal("zh", window.SourceLanguage);
            var escape = new KeyEventArgs(Keyboard.PrimaryDevice, PresentationSource.FromVisual(window), 0, Key.Escape) { RoutedEvent = Keyboard.PreviewKeyDownEvent };
            typeof(TranslationWindow).GetMethod("Window_KeyDown", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(window, [window, escape]);
            Assert.False(combo.IsDropDownOpen);
            Assert.True(window.IsVisible);
            combo.IsDropDownOpen = true;
            window.Dismiss();
            Assert.False(combo.IsDropDownOpen);
            await WpfFrameWaiter.UntilAsync(() => !window.IsVisible, "dismiss closes translation and its dropdown", ct);
        }
        finally { window.Close(); AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false, true)]
    [InlineData(true, true)]
    [InlineData(false, false)]
    public void DropdownHighlightRetargetsWithoutJumpingAndResetsOnReopen(bool reduced, bool clientAnimation) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        bool? previousClientAnimation = AnimationConfig.ClientAreaAnimationOverride;
        AnimationConfig.SetReduceMotion(reduced);
        AnimationConfig.ClientAreaAnimationOverride = clientAnimation;
        var window = new TranslationWindow("auto", "vi") { Opacity = 0, ShowActivated = false };
        BackgroundTestWindows.ProtectInput(window);
        try
        {
            window.ShowSelection(new(1, "Hello world", new Rect(80, 80, 100, 20), IntPtr.Zero, false), true);
            var combo = window.SourceLanguageCombo;
            combo.SelectedIndex = 0;
            combo.ApplyTemplate();
            combo.IsDropDownOpen = true;
            var surface = Assert.IsType<SettingsComboBoxSurface>(combo.Template.FindName("DropdownItemsSurface", combo));
            var frame = Assert.IsType<Border>(combo.Template.FindName("DropdownBorder", combo));
            var viewport = Assert.IsType<ScrollViewer>(frame.Child);
            await WpfFrameWaiter.UntilAsync(() => surface.IsVisible && surface.ActiveRow != null && viewport.Opacity >= .99,
                "dropdown opens with the selected row highlighted", ct);

            ComboBoxItem Item(int index) => Assert.IsType<ComboBoxItem>(combo.ItemContainerGenerator.ContainerFromIndex(index));
            Border Row(int index) => Assert.IsType<Border>(Item(index).Template.FindName("ItemBorder", Item(index)));
            void Highlight(int index, bool value) => typeof(ComboBoxItem).GetProperty(nameof(ComboBoxItem.IsHighlighted))!.SetValue(Item(index), value);
            Rect Bounds() => surface.Highlight.TransformToAncestor(surface).TransformBounds(new Rect(surface.Highlight.RenderSize));

            Highlight(0, true);
            await WpfFrameWaiter.UntilAsync(() => !surface.SelectionMotion.IsMoving, "initial selection settles", ct);
            window.UpdateLayout();
            Rect before = Bounds();
            Highlight(0, false);
            Highlight(2, true);
            Assert.Same(Row(2), surface.ActiveRow);
            Assert.True(frame.RenderTransform.Value.IsIdentity);
            Assert.Equal(1, surface.Highlight.Opacity);
            if (!reduced && clientAnimation)
            {
                Assert.True(surface.SelectionMotion.IsMoving);
                Assert.Equal(before, Bounds());
                surface.SelectionMotion.Advance(.03);
                Assert.InRange(surface.Highlight.RenderTransform.Value.M11, .99, 1.01);
                Assert.InRange(surface.Highlight.RenderTransform.Value.M22, .98, 1.05);
                var velocity = surface.SelectionMotion.Velocity;
                Assert.True(velocity.TopVelocity > 0);
                Rect moving = Bounds();
                Highlight(2, false);
                Highlight(1, true);
                Assert.Equal(velocity, surface.SelectionMotion.Velocity);
                Assert.Equal(moving, Bounds());
                Highlight(1, false);
                Highlight(combo.Items.Count - 1, true);
                for (int step = 0; step < 120; step++)
                {
                    surface.SelectionMotion.Advance(1d / 120);
                    Assert.InRange(surface.Highlight.RenderTransform.Value.M11, .99, 1.01);
                    Assert.InRange(surface.Highlight.RenderTransform.Value.M22, .98, 1.05);
                }
            }
            else
            {
                Assert.False(surface.SelectionMotion.IsMoving);
                Assert.Equal(Row(2).TranslatePoint(new Point(), surface).Y, Bounds().Top, 5);
                Assert.True(viewport.RenderTransform.Value.IsIdentity);
            }

            combo.IsDropDownOpen = false;
            await WpfFrameWaiter.UntilAsync(() => !surface.IsVisible, "dropdown closes and releases its motion", ct);
            Assert.False(surface.SelectionMotion.IsMoving);
            Assert.Null(surface.ActiveRow);
            Assert.Equal(0, surface.Highlight.Opacity);
            combo.SelectedIndex = 1;
            combo.IsDropDownOpen = true;
            await WpfFrameWaiter.UntilAsync(() => surface.IsVisible && ReferenceEquals(Row(1), surface.ActiveRow) && !surface.SelectionMotion.IsMoving,
                "reopened dropdown starts at the current selection", ct);
            Assert.Equal(Row(1).TranslatePoint(new Point(), surface).Y, Bounds().Top, 5);
            Assert.True(frame.RenderTransform.Value.IsIdentity);
        }
        finally
        {
            window.Close();
            AnimationConfig.ClientAreaAnimationOverride = previousClientAnimation;
            AnimationConfig.SetReduceMotion(previous);
        }
    });

    private static void Capture(FrameworkElement visual, string path)
    {
        var bitmap = new RenderTargetBitmap((int)Math.Ceiling(visual.ActualWidth * 2), (int)Math.Ceiling(visual.ActualHeight * 2), 192, 192, PixelFormats.Pbgra32);
        var drawing = new DrawingVisual();
        using (var context = drawing.RenderOpen())
            context.DrawRectangle(new VisualBrush(visual), null, new Rect(0, 0, visual.ActualWidth, visual.ActualHeight));
        bitmap.Render(drawing);
        var encoder = new PngBitmapEncoder(); encoder.Frames.Add(BitmapFrame.Create(bitmap));
        using var file = File.Create(path); encoder.Save(file);
    }
}
