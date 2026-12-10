using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Controls;
using VNotch.Services;
using VNotch.Tests.Fakes;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MediaPlaybackViewTests
{
    [Fact]
    public void OverflowFadeStaysAtViewportEdgeWhenTextExtendsBeyondIt() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var view = new MediaPlaybackView();
        view.TrackTitle.Text = new string('W', 120);
        view.TrackArtist.Text = new string('W', 120);
        var host = new BackgroundWindow { Content = view, Width = 400, Height = 200 };
        try
        {
            host.Show();
            await WpfFrameWaiter.UntilAsync(() => view.IsLoaded && view.ActualWidth > 0, "media view laid out", ct);
            foreach (int width in new[] { 340, 220 })
            {
                view.Width = width;
                view.UpdateLayout();
                view.RefreshMediaMarquee();
                foreach (Canvas row in new[] { view.TitleScrollContainer, view.ArtistScrollContainer })
                {
                    Assert.NotNull(row.OpacityMask);
                    // Probe the fade with solid ink extending beyond the clip, like a long title.
                    var ink = new Border { Width = 2000, Height = 1, Background = Brushes.White };
                    row.Children.Add(ink);
                    try
                    {
                        row.UpdateLayout();
                        Assert.Equal((double)width, row.ActualWidth);
                        // An absolute VisualBrush viewbox includes the row's offset in its parent.
                        var viewport = new Rect(row.RenderSize);
                        var visual = new DrawingVisual();
                        using (var context = visual.RenderOpen())
                        {
                            context.DrawRectangle(new VisualBrush(row)
                            {
                                Viewbox = Rect.Offset(viewport, VisualTreeHelper.GetOffset(row)),
                                ViewboxUnits = BrushMappingMode.Absolute,
                                Stretch = Stretch.Fill
                            }, null, viewport);
                        }
                        var bitmap = new RenderTargetBitmap(width, (int)row.ActualHeight, 96, 96, PixelFormats.Pbgra32);
                        bitmap.Render(visual);
                        var pixels = new byte[width * 4];
                        bitmap.CopyPixels(new Int32Rect(0, 0, width, 1), pixels, width * 4, 0);
                        Assert.True(pixels[(width - 25) * 4 + 3] > 240, "Ink before the fade stays opaque.");
                        Assert.InRange(pixels[(width - 10) * 4 + 3], (byte)90, (byte)160);
                        Assert.True(pixels[(width - 1) * 4 + 3] < 32, "The viewport edge fades out even with overflowing content.");
                    }
                    finally { row.Children.Remove(ink); }
                }
            }
        }
        finally { host.Close(); }
    });

    [Fact]
    public void HidingCancelsRewindAndItsAnimationClock() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var view = new MediaPlaybackView();
        var host = new Window { Content = view, Width = 400, Height = 200, ShowInTaskbar = false };
        try
        {
            host.Show();
            await WpfFrameWaiter.UntilAsync(() => view.IsLoaded && view.ActualWidth > 0, "media view loaded and laid out", ct);
            view.CurrentTimeText.Text = "1:00";
            view.AnimateTrackChangeRewindToZero(0.5, TimeSpan.FromMinutes(2));
            Assert.True(view.ProgressBarScale.HasAnimatedProperties);
            view.Visibility = Visibility.Collapsed;
            Assert.False(view.ProgressBarScale.HasAnimatedProperties);
            Assert.Equal(0, view.DisplayRatio);
            view.Visibility = Visibility.Visible;
            // A cancelled rewind must not resume once the view is visible again. Observe several
            // rendered frames across the original rewind window (the 500 ms rewind clock would have
            // re-attached by then) instead of sleeping blindly.
            var observed = System.Diagnostics.Stopwatch.StartNew();
            await WpfFrameWaiter.UntilAsync(() =>
            {
                Assert.False(view.ProgressBarScale.HasAnimatedProperties);
                return observed.ElapsedMilliseconds >= 500;
            }, "rewind window passes without the animation resuming", ct);
            Assert.False(view.ProgressBarScale.HasAnimatedProperties);
        }
        finally { host.Close(); }
    });

    [Fact]
    public void TransportWorksWithoutMainWindowOrTheApplicationServiceLocator() => SharedStaTestRunner.RunAsync(async ct =>
    {
        Loc.SetLanguage("en");
        var media = new FakeMediaDetectionService();
        var viewModel = new MediaViewModel(media);
        using var view = new MediaPlaybackView();
        view.Attach(viewModel, media);
        view.PlayPauseButton.InvokeAction();
        await TestWait.UntilAsync(() => media.PlayPauseCount == 1, "play/pause command", ct);
        Assert.Equal(Loc.Get("media.play"), AutomationProperties.GetName(view.PlayPauseButton));
        // MediaViewModel throttles transport commands for 200 ms; expire it rather than sleeping.
        TestWait.ExpireMediaThrottle(viewModel);
        view.NextButton.InvokeAction();
        await TestWait.UntilAsync(() => media.NextTrackCount == 1, "next track command", ct);
        TestWait.ExpireMediaThrottle(viewModel);
        view.PrevButton.InvokeAction();
        await TestWait.UntilAsync(() => media.PreviousTrackCount == 1, "previous track command", ct);
        view.Dispose();
        // With the throttle expired, only the disposed guard can reject this click.
        TestWait.ExpireMediaThrottle(viewModel);
        view.PlayPauseButton.InvokeAction();
        await TestWait.DrainDispatcherAsync();
        Assert.Equal(1, media.PlayPauseCount);
    });

    [Fact]
    public void MediaPlaybackView_InputHandlers_AvoidAsyncVoid()
    {
        foreach (string name in new[] { "PlayPauseButton_Click", "NextButton_Click", "PrevButton_Click", "ProgressBar_MouseUp" })
        {
            var method = typeof(MediaPlaybackView).GetMethod(
                name,
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
            Assert.Null(System.Reflection.CustomAttributeExtensions.GetCustomAttribute<System.Runtime.CompilerServices.AsyncStateMachineAttribute>(method));
        }
    }

    [Fact]
    public void SpotifyZeroDurationPending_DisplaysDashesInsteadOfLive() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var view = new MediaPlaybackView();
        var host = new Window { Content = view, Width = 400, Height = 200, ShowInTaskbar = false };
        try
        {
            host.Show();
            await WpfFrameWaiter.UntilAsync(() => view.IsLoaded && view.ActualWidth > 0, "media view loaded", ct);
            var info = new VNotch.Models.MediaInfo
            {
                SessionInstanceKey = "Spotify.exe|1",
                SourceAppId = "Spotify.exe",
                MediaSource = "Spotify",
                CurrentTrack = "Suit & Tie",
                CurrentArtist = "RPT MCK",
                IsPlaying = true,
                IsIndeterminate = true,
                IsTimelinePending = true,
                Duration = TimeSpan.Zero,
                Position = TimeSpan.Zero,
                LastUpdated = DateTimeOffset.UtcNow,
            };
            view.UpdateProgressTracking(info);
            view.RenderProgressBar();
            Assert.Equal("--:--", view.RemainingTimeText.Text);
        }
        finally { host.Close(); }
    });

    [Fact]
    public void LargeBackwardJumpWhilePlaying_ConfirmsAndRecoversInsteadOfDeadlocking() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var view = new MediaPlaybackView();
        var host = new Window { Content = view, Width = 400, Height = 200, ShowInTaskbar = false };
        try
        {
            host.Show();
            await WpfFrameWaiter.UntilAsync(() => view.IsLoaded && view.ActualWidth > 0, "media view loaded", ct);
            var initial = new VNotch.Models.MediaInfo
            {
                SessionInstanceKey = "chrome.exe|1",
                SourceAppId = "chrome.exe",
                MediaSource = "YouTube",
                CurrentTrack = "Test Track",
                CurrentArtist = "Creator",
                IsPlaying = true,
                Duration = TimeSpan.FromSeconds(200),
                Position = TimeSpan.FromSeconds(100),
                LastUpdated = DateTimeOffset.UtcNow,
            };
            view.UpdateProgressTracking(initial);
            Assert.InRange(view.DisplayRatio, 0.45, 0.55);

            var sw = System.Diagnostics.Stopwatch.StartNew();
            await WpfFrameWaiter.UntilAsync(() =>
            {
                view.RenderProgressBar();
                return sw.ElapsedMilliseconds >= 2150;
            }, "initial track change seek suppression window expires", ct);

            var jumpedBack = new VNotch.Models.MediaInfo
            {
                SessionInstanceKey = "chrome.exe|1",
                SourceAppId = "chrome.exe",
                MediaSource = "YouTube",
                CurrentTrack = "Test Track",
                CurrentArtist = "Creator",
                IsPlaying = true,
                Duration = TimeSpan.FromSeconds(200),
                Position = TimeSpan.FromSeconds(10),
                LastUpdated = DateTimeOffset.UtcNow,
            };
            view.UpdateProgressTracking(jumpedBack);
            Assert.InRange(view.DisplayRatio, 0.45, 0.60);

            await WpfFrameWaiter.UntilAsync(() =>
            {
                view.RenderProgressBar();
                return view.DisplayRatio < 0.25;
            }, "sustained large backward jump settles near new position", ct);
            Assert.InRange(view.DisplayRatio, 0.0, 0.25);
        }
        finally { host.Close(); }
    });
}
