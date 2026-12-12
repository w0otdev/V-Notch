using System;
using System.Collections.Generic;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Presenters;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotifyCanvasControllerTests
{
    private static NotchSettings OptedInSettings() => new()
    {
        EnableSpotifyCanvas = true,
        AllowOnlineCanvas = true,
        SpotifyCanvasConsentVersion = SpotifyCanvasConsent.CurrentNoticeVersion
    };

    private sealed class FakeSpotifyCanvasPresenter : ISpotifyCanvasPresenter
    {
        public List<(Uri? uri, long version, bool autoPlay)> SetSourceCalls { get; } = new();
        public List<(bool clearSource, bool restoreFallback)> HideCalls { get; } = new();
        public List<bool> SetPlaybackStateCalls { get; } = new();
        public List<SpotifyCanvasPresentationOptions> ApplyPresentationCalls { get; } = new();
        public int ReleaseCount { get; private set; }
        public int FadeInBackgroundIfReadyCount { get; private set; }
        public int UpdateCropCount { get; private set; }
        public int HideBlurFallbackCount { get; private set; }
        public int RestoreBlurFallbackCount { get; private set; }
        public int DisposeCount { get; private set; }

        public bool IsMediaOpen { get; set; }
        public bool IsCanvasVisiblyShowing { get; set; }
        public Uri? CurrentSource { get; set; }
        public long CurrentSourceVersion { get; set; }

        public event EventHandler? MediaOpened { add { /* no-op */ } remove { /* no-op */ } }
        public event EventHandler? MediaEnded { add { /* no-op */ } remove { /* no-op */ } }
        public event EventHandler<string?>? MediaFailed { add { /* no-op */ } remove { /* no-op */ } }
        public event EventHandler? Unloaded { add { /* no-op */ } remove { /* no-op */ } }

        public void SetPlaybackState(bool isPlaying) => SetPlaybackStateCalls.Add(isPlaying);

        public void SetSource(Uri? uri, long sourceVersion, bool autoPlay)
        {
            CurrentSource = uri;
            CurrentSourceVersion = sourceVersion;
            IsMediaOpen = uri != null;
            SetSourceCalls.Add((uri, sourceVersion, autoPlay));
        }

        public void ApplyPresentation(SpotifyCanvasPresentationOptions options) =>
            ApplyPresentationCalls.Add(options);

        public void Hide(bool clearSource, bool restoreFallback = true)
        {
            IsMediaOpen = false;
            HideCalls.Add((clearSource, restoreFallback));
            if (clearSource)
            {
                Release();
            }
        }

        public void Release()
        {
            CurrentSource = null;
            IsMediaOpen = false;
            ReleaseCount++;
        }

        public void FadeInBackgroundIfReady() => FadeInBackgroundIfReadyCount++;
        public void UpdateCrop() => UpdateCropCount++;
        public void HideBlurFallback() => HideBlurFallbackCount++;
        public void RestoreBlurFallback() => RestoreBlurFallbackCount++;
        public void Dispose() => DisposeCount++;
    }

    private static SpotifyCanvasService CreateTestService(NotchSettings? privacySettings = null)
    {
        var privacy = new NetworkPrivacy();
        privacy.Apply(privacySettings ?? OptedInSettings());
        return new SpotifyCanvasService(
            Path.Combine(Path.GetTempPath(), "vnotch-canvas-ctrl-" + Guid.NewGuid().ToString("N")),
            privacy);
    }

    [Fact]
    public void UpdateTrack_WhenOptedInWithoutSpotifyCookie_StartsLookup()
    {
        var settings = OptedInSettings();
        using var service = CreateTestService(settings);
        using var controller = new SpotifyCanvasController(service, new FakeSpotifyCanvasPresenter(), action => action());
        controller.UpdateSettings(settings);
        controller.SetSurfaceVisibility(true);

        controller.UpdateTrack("Track", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);

        Assert.True(controller.HasPendingFetch);
        controller.UpdateSettings(new NotchSettings { EnableSpotifyCanvas = false, AllowOnlineCanvas = false });
        Assert.False(controller.HasPendingFetch);
        Assert.Null(controller.CurrentUri);
    }

    [Fact]
    public void UpdateTrack_WhenNotSpotify_HidesBackgroundAndResetsState()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());

        controller.UpdateTrack("Title", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.YouTube, isPlaying: true);

        Assert.Equal(string.Empty, controller.CurrentTrackKey);
        Assert.Null(controller.CurrentUri);
        Assert.Contains(presenter.HideCalls, c => c.clearSource);
    }

    [Fact]
    public void UpdateTrack_WhenSurfaceNotVisible_DefersFetchUntilVisible()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());

        controller.UpdateSettings(OptedInSettings());
        controller.SetSurfaceVisibility(false);
        controller.UpdateTrack("Track A", "Artist A", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);

        Assert.Equal("Track A|Artist A", controller.CurrentTrackKey);
        Assert.False(controller.HasPendingFetch);
        Assert.False(controller.IsLookupCompleted);

        // When surface becomes visible later, fetch is kicked off
        controller.SetSurfaceVisibility(true);
        Assert.True(controller.HasPendingFetch);
    }

    [Fact]
    public void UpdatePlaybackState_UpdatesPlaybackOnPresenter()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());

        controller.UpdateTrack("Track", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: false);
        controller.UpdatePlaybackState(true);

        Assert.Contains(true, presenter.SetPlaybackStateCalls);
    }

    [Fact]
    public void SetSurfaceVisibility_WhenHidden_HidesPresenterAndCancelsFetch()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());

        controller.UpdateSettings(OptedInSettings());
        controller.SetSurfaceVisibility(true);
        controller.UpdateTrack("Track", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);
        Assert.True(controller.HasPendingFetch);

        controller.SetSurfaceVisibility(false);

        Assert.False(controller.HasPendingFetch);
        Assert.Contains(presenter.HideCalls, c => c.clearSource && !c.restoreFallback);
    }

    [Fact]
    public void UpdateSettings_WhenDisabled_CancelsLookupAndHidesVideo()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());
        controller.UpdateSettings(OptedInSettings());

        controller.SetSurfaceVisibility(true);
        controller.UpdateTrack("Track", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);

        controller.UpdateSettings(new NotchSettings { EnableSpotifyCanvas = false, AllowOnlineCanvas = false, SpotifyCanvasBrightness = 0.8 });

        Assert.Null(controller.CurrentUri);
        Assert.False(controller.HasPendingFetch);
        Assert.Contains(presenter.HideCalls, c => c.clearSource);
    }

    [Fact]
    public void UpdateTrack_SequentialRequests_IncrementsRequestId()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());
        controller.UpdateSettings(OptedInSettings());

        controller.SetSurfaceVisibility(true);
        controller.UpdateTrack("Track A", "Artist A", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);
        long firstRequestId = controller.CurrentRequestId;

        controller.UpdateTrack("Track B", "Artist B", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);
        long secondRequestId = controller.CurrentRequestId;

        controller.UpdateTrack("Track A", "Artist A", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);
        long thirdRequestId = controller.CurrentRequestId;

        Assert.True(firstRequestId < secondRequestId);
        Assert.True(secondRequestId < thirdRequestId);
    }

    [Fact]
    public void Dispose_WhenMultipleTasksInFlight_DisposesSafelyWithoutException()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        var controller = new SpotifyCanvasController(service, presenter, action => action());
        controller.UpdateSettings(OptedInSettings());

        controller.SetSurfaceVisibility(true);
        controller.UpdateTrack("Track 1", "Artist 1", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);
        controller.UpdateTrack("Track 2", "Artist 2", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);
        controller.UpdateTrack("Track 3", "Artist 3", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, isPlaying: true);

        var exception = Record.Exception(() => controller.Dispose());
        Assert.Null(exception);
    }

    [Theory]
    [InlineData(0, true, false)]
    [InlineData(2, true, false)]
    [InlineData(1, false, false)]
    [InlineData(1, true, true)]
    public void UnacceptedOrRevokedSettings_NeverStartTransport(int noticeVersion, bool allowNetwork, bool offline)
    {
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, new FakeSpotifyCanvasPresenter(), action => action());
        var settings = OptedInSettings();
        settings.SpotifyCanvasConsentVersion = noticeVersion;
        settings.AllowOnlineCanvas = allowNetwork;
        settings.EnableLocalOnlyMode = offline;
        controller.UpdateSettings(settings);
        controller.SetSurfaceVisibility(true);
        controller.UpdateTrack("Track", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, true);
        controller.RefreshForCurrentTrack();
        Assert.False(controller.HasPendingFetch);
        Assert.Equal(0, controller.CurrentRequestId);
    }

    [Fact]
    public void Revocation_CancelsPendingLookupAndClearsVideo()
    {
        var presenter = new FakeSpotifyCanvasPresenter();
        using var service = CreateTestService();
        using var controller = new SpotifyCanvasController(service, presenter, action => action());
        var settings = OptedInSettings();
        controller.UpdateSettings(settings);
        controller.SetSurfaceVisibility(true);
        controller.UpdateTrack("Track", "Artist", TimeSpan.FromMinutes(3), MediaPlatform.Spotify, true);
        Assert.True(controller.HasPendingFetch);
        SpotifyCanvasConsent.Revoke(settings);
        controller.UpdateSettings(settings);
        Assert.False(controller.HasPendingFetch);
        Assert.Null(presenter.CurrentSource);
        Assert.Empty(presenter.SetSourceCalls);
    }

    [Fact]
    public async Task FetchCanvasAsync_WhenCanvasPrivacyDisallowed_ReturnsNullWithoutNetwork()
    {
        var denied = OptedInSettings();
        denied.EnableLocalOnlyMode = true;
        using var service = CreateTestService(denied);

        Uri? result = await service.FetchCanvasAsync("Track", "Artist", TimeSpan.FromMinutes(3));
        Assert.Null(result);
    }
}
