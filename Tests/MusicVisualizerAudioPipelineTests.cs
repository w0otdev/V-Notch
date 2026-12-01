using VNotch.Controls;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MusicVisualizerAudioPipelineTests
{
    [Fact]
    public void SpectrumMotionWithoutActiveCaptureUsesIdleLevelsAndUnloadedControlsDiscardCopiedFeedback() => SharedStaTestRunner.Run(() =>
    {
        var visualizer = new MusicVisualizer { TrackId = "Fixture track" };
        float[] levels = visualizer.GetLatestDisplayLevels(out bool hasFreshAudio, out double beatAccent);
        Assert.False(hasFreshAudio);
        Assert.Equal(0.0, beatAccent);
        Assert.All(levels, value => Assert.Equal(0f, value));

        visualizer.State = VisualizerState.Playing;
        for (int i = 0; i < 120; i++)
        {
            visualizer.UpdateAnimation(.016, i * .016);
        }

        double[] heights = visualizer.CurrentHeights.ToArray();
        Assert.All(heights, value => Assert.True(double.IsFinite(value) && value >= .08 && value <= 1));
        Assert.True(heights.Max() > .08);

        visualizer.SetCopiedFeedback(true);
        Assert.False(visualizer.IsCopiedFeedbackActive);
        visualizer.SetCopiedFeedback(false);
        Assert.False(visualizer.IsCopiedFeedbackActive);
    });

    [Fact]
    public void LoadedPausedVisualizerMorphsToCopiedFeedbackAndReleasesItWhenUnloaded() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var visualizer = new MusicVisualizer { TrackId = "Fixture paused track", Width = 80, Height = 40 };
        var host = new BackgroundWindow { Width = 100, Height = 60, Content = visualizer };
        try
        {
            host.Show();
            await WpfFrameWaiter.UntilAsync(() => visualizer.IsLoaded, "visualizer host loaded", ct);
            visualizer.SetCopiedFeedback(true);
            await WpfFrameWaiter.UntilAsync(() => Math.Abs(visualizer.CheckMix - 1) < 1e-6, "copied visualizer morph", ct);
            Assert.True(visualizer.IsCopiedFeedbackActive);
            await WpfFrameWaiter.UntilAsync(() => !visualizer.IsRenderingActive, "settled copied feedback releases rendering", ct);
            visualizer.SetCopiedFeedback(false);
            await WpfFrameWaiter.UntilAsync(() => visualizer.IconMix == 0, "return to paused bars", ct);
        }
        finally
        {
            host.Close();
        }

        await WpfFrameWaiter.NextAsync(ct);
        Assert.False(visualizer.IsRenderingActive);
        Assert.False(visualizer.HoldsCaptureLease);
    });

    [Fact]
    public void HiddenLoadedVisualizerReleasesItsLeaseAndCannotAcquireFromPlaybackChanges() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var visualizer = new MusicVisualizer { TrackId = "Fixture paused track", Width = 80, Height = 40 };
        var host = new BackgroundWindow { Width = 100, Height = 60, Content = visualizer };
        try
        {
            host.Show();
            await WpfFrameWaiter.UntilAsync(() => visualizer.IsLoaded, "visualizer host loaded", ct);
            // A lease alone does not start the driver, so this exercises the
            // lifecycle without opening an audio device in the regression test.
            visualizer.AcquireCaptureLease();
            Assert.True(visualizer.HoldsCaptureLease);
            visualizer.Visibility = System.Windows.Visibility.Collapsed;
            Assert.True(visualizer.IsLoaded);
            Assert.False(visualizer.HoldsCaptureLease);
            Assert.False(visualizer.IsRenderingActive);
            visualizer.IsPlaying = true;
            visualizer.IsBuffering = true;
            Assert.False(visualizer.HoldsCaptureLease);
            visualizer.IsBuffering = false;
            visualizer.IsPlaying = false;
        }
        finally
        {
            host.Close();
        }
    });
}
