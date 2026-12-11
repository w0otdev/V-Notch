using System;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Models;
using VNotch.Services;
using VNotch.Windows;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public class SettingsWindowDecouplingTests
{
    private static void EnsureApplicationResources()
    {
        BackgroundTestWindows.EnsureApplicationResources();
    }

    [Fact]
    public void NotchSettings_ValueEquals_IdenticalOrCloned_ReturnsTrue()
    {
        var s1 = new NotchSettings { Width = 300, Language = "en", Opacity = 0.85 };
        var s2 = s1.Clone();

        Assert.True(s1.ValueEquals(s2));
        Assert.True(s2.ValueEquals(s1));
    }

    [Theory]
    [InlineData(1)] // Int difference
    [InlineData(2)] // Double difference
    [InlineData(3)] // String difference
    [InlineData(4)] // Bool difference
    [InlineData(5)] // LiquidGlass difference
    public void NotchSettings_ValueEquals_DifferentValues_ReturnsFalse(int diffType)
    {
        var s1 = new NotchSettings();
        var s2 = s1.Clone();

        switch (diffType)
        {
            case 1:
                s2.Width += 50;
                break;
            case 2:
                s2.Opacity = 0.5;
                break;
            case 3:
                s2.Language = "vi";
                break;
            case 4:
                s2.EnableBlurEffects = !s1.EnableBlurEffects;
                break;
            case 5:
                s2.LiquidGlass.BlurAmount += 0.5;
                break;
        }

        Assert.False(s1.ValueEquals(s2));
    }

    [Fact]
    public void SettingsWindow_ReadSettingsFromUi_ProducesSnapshotWithoutSideEffects()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var fakeService = new FakeSettingsAppService();
            var initialSettings = new NotchSettings { Width = 230, Height = 34 };
            var window = new SettingsWindow(initialSettings, fakeService);
            try
            {
                bool settingsChangedFired = false;
                window.SettingsChanged += (_, _) => settingsChangedFired = true;

                // Change UI sliders
                window.WidthSlider.Value = 350;
                window.HeightSlider.Value = 48;

                // Reading settings from UI should create snapshot without side effects
                var snapshot = window.ReadSettingsFromUi();

                Assert.Equal(350, snapshot.Width);
                Assert.Equal(48, snapshot.Height);
                Assert.False(settingsChangedFired, "ReadSettingsFromUi must not fire SettingsChanged.");
                Assert.Equal(0, fakeService.ExportCount);
                Assert.Equal(0, fakeService.ApplyCount);
            }
            finally { window.Close(); }
            if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        });
    }

    [Fact]
    public void InteractionSoundToggleLoadsAndParticipatesInPreviewAndCancel()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var initial = new NotchSettings { EnableInteractionSounds = false, InteractionSoundVolume = .35 };
            var window = new SettingsWindow(initial, new FakeSettingsAppService());
            try
            {
                Assert.False(window.InteractionSoundsCheck.IsChecked);
                Assert.Equal(35, window.InteractionSoundVolumeSlider.Value);
                Assert.False(window.InteractionSoundVolumeSlider.IsEnabled);
                window.InteractionSoundsCheck.IsChecked = true;
                Assert.True(window.InteractionSoundVolumeSlider.IsEnabled);
                window.InteractionSoundVolumeSlider.Value = 70;
                var snapshot = window.ReadSettingsFromUi();
                Assert.True(snapshot.EnableInteractionSounds);
                Assert.Equal(.7, snapshot.InteractionSoundVolume);
                Assert.False(initial.EnableInteractionSounds);
                NotchSettings? received = null;
                window.SettingsChanged += (_, settings) => received = settings;
                window.ApplyPreview(snapshot);
                Assert.True(received!.EnableInteractionSounds);
                window.RevertLivePreviewIfNeeded();
                Assert.False(received.EnableInteractionSounds);
                Assert.Equal(.35, received.InteractionSoundVolume);
            }
            finally { window.Close(); }
            if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        });
    }

    [Fact]
    public void SettingsWindow_ApplyPreview_WhenValuesUnchanged_DoesNotFireSettingsChanged()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var fakeService = new FakeSettingsAppService();
            var initialSettings = new NotchSettings { Width = 230, Height = 34 };
            var window = new SettingsWindow(initialSettings, fakeService);
            try
            {
                // Snapshot of unchanged controls
                var snapshot = window.ReadSettingsFromUi();

                bool settingsChangedFired = false;
                window.SettingsChanged += (_, _) => settingsChangedFired = true;

                bool applied = window.ApplyPreview(snapshot);

                Assert.False(applied);
                Assert.False(settingsChangedFired, "ApplyPreview must not fire SettingsChanged when there are no changes.");
            }
            finally { window.Close(); }
            if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        });
    }

    [Fact]
    public void SettingsWindow_ApplyPreview_WhenValuesChanged_AppliesAndFiresSettingsChanged()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var fakeService = new FakeSettingsAppService();
            var initialSettings = new NotchSettings { Width = 230, Height = 34 };
            var window = new SettingsWindow(initialSettings, fakeService);
            try
            {
                window.WidthSlider.Value = 320;
                var snapshot = window.ReadSettingsFromUi();

                NotchSettings? emittedSettings = null;
                window.SettingsChanged += (_, s) => emittedSettings = s;

                bool applied = window.ApplyPreview(snapshot);

                Assert.True(applied);
                Assert.NotNull(emittedSettings);
                Assert.Equal(320, emittedSettings.Width);
            }
            finally { window.Close(); }
            if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        });
    }

    [Fact]
    public Task SettingsWindow_SaveAsync_PersistsThroughAppService()
    {
        SharedStaTestRunner.RunAsync(async () =>
        {
            EnsureApplicationResources();
            var fakeService = new FakeSettingsAppService();
            var initialSettings = new NotchSettings { Width = 230 };
            var window = new SettingsWindow(initialSettings, fakeService);
            try
            {
                window.WidthSlider.Value = 380;
                var snapshot = window.ReadSettingsFromUi();

                await window.SaveAsync(snapshot);

                Assert.Equal(1, fakeService.ApplyCount);
                Assert.NotNull(fakeService.AppliedSettings);
                Assert.Equal(380, fakeService.AppliedSettings.Width);
            }
            finally { window.Close(); }
            if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        });
        return Task.CompletedTask;
    }

    [Fact]
    public void UpdateActionIconsHaveTransparentSurfacesAndFollowTheButtonForeground()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var window = new SettingsWindow(new NotchSettings(), new FakeSettingsAppService());
            try
            {
                BackgroundTestWindows.ProtectInput(window);
                window.Show();
                window.NavigateToSection("Updates");
                window.UpdateLayout();
                var hoverKey = (DependencyPropertyKey)typeof(UIElement).GetField("IsMouseOverPropertyKey",
                    System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic)!.GetValue(null)!;
                foreach (var button in new[] { window.ReportBugButton, window.RequestFeatureButton, window.DiscussionButton, window.ClearCacheButton })
                {
                    button.ApplyTemplate();
                    button.Measure(new Size(40, 40));
                    button.Arrange(new Rect(0, 0, 40, 40));
                    var surface = Assert.IsType<System.Windows.Controls.Border>(VisualTreeHelper.GetChild(button, 0));
                    Assert.Equal(Colors.Transparent, Assert.IsType<SolidColorBrush>(surface.Background).Color);
                    Assert.Equal(0d, surface.BorderThickness.Left);
                    var icon = Assert.IsType<System.Windows.Shapes.Path>(Assert.IsType<System.Windows.Controls.Viewbox>(button.Content).Child);
                    var normal = button.Foreground;
                    button.SetValue(hoverKey, true);
                    icon.GetBindingExpression(System.Windows.Shapes.Shape.FillProperty)!.UpdateTarget();
                    Assert.Same(window.FindResource("AccentBrushStrong"), button.Foreground);
                    Assert.Same(button.Foreground, icon.Fill);
                    Assert.Equal(1.15, VNotch.Controls.TrayMotion.GetScale(surface));
                    Assert.Equal(Colors.Transparent, Assert.IsType<SolidColorBrush>(surface.Background).Color);
                    button.SetValue(hoverKey, false);
                    Assert.Same(normal, button.Foreground);
                }
            }
            finally { window.Close(); }
        });
    }

    [Fact]
    public void CanvasTogglePersistsWhenSettingsCloseWithoutSavingOtherEdits()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var service = new FakeSettingsAppService();
            var window = new SettingsWindow(new NotchSettings
            {
                Width = 230,
                EnableSpotifyCanvas = false,
                AllowOnlineCanvas = false,
                SpotifyCanvasConsentVersion = 0
            }, service);
            try
            {
                window.WidthSlider.Value = 380;
                Assert.True(window.SetSpotifyCanvasOptIn(true, () => true));

                Assert.True(service.AppliedSettings!.EnableSpotifyCanvas);
                Assert.True(service.AppliedSettings.AllowOnlineCanvas);
                Assert.Equal(230, service.AppliedSettings.Width);
                Assert.Equal(380, window.ReadSettingsFromUi().Width);

                window.RevertLivePreviewIfNeeded();
                var reverted = window.ReadSettingsFromUi();
                Assert.True(reverted.EnableSpotifyCanvas);
                Assert.True(SpotifyCanvasConsent.HasAccepted(reverted));

                var reopened = new SettingsWindow(service.AppliedSettings, service);
                try
                {
                    Assert.True(reopened.EnableSpotifyCanvasCheck.IsChecked);
                    Assert.False(reopened.SetSpotifyCanvasOptIn(false, () => throw new Exception("Disabling must not prompt")));
                    Assert.False(service.AppliedSettings!.EnableSpotifyCanvas);
                    Assert.False(service.AppliedSettings.AllowOnlineCanvas);
                    Assert.Equal(0, service.AppliedSettings.SpotifyCanvasConsentVersion);
                }
                finally { reopened.Close(); }
            }
            finally { window.Close(); }
        });
    }

    [Theory]
    [InlineData(false, false, 0, false)]
    [InlineData(false, true, 1, false)]
    [InlineData(true, false, 1, false)]
    [InlineData(true, true, 0, false)]
    [InlineData(true, true, 1, true)]
    public void CanvasSearchShowsOneControlAndLoadsBothSwitchesConsistently(
        bool enabled, bool allowed, int consentVersion, bool expected)
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var settings = new NotchSettings
            {
                EnableSpotifyCanvas = enabled,
                AllowOnlineCanvas = allowed,
                SpotifyCanvasConsentVersion = consentVersion
            };
            var window = new SettingsWindow(settings, new FakeSettingsAppService());
            try
            {
                var privacyRow = window.PrivacyNetworkSection.Children.OfType<Border>().Single(row =>
                    row.Child is StackPanel panel && panel.Children.OfType<CheckBox>().Any(check =>
                        Equals(check.Content, Loc.Get("settings.privacy.canvas"))));
                var privacyCheck = ((StackPanel)privacyRow.Child).Children.OfType<CheckBox>().Single();
                Assert.Equal(expected, window.EnableSpotifyCanvasCheck.IsChecked);
                Assert.Equal(expected, privacyCheck.IsChecked);
                Assert.Equal(expected, window.ReadSettingsFromUi().EnableSpotifyCanvas);
                Assert.Equal(expected, window.ReadSettingsFromUi().AllowOnlineCanvas);

                foreach (string query in new[] { "spotify", "canvas", "spotify canvas" })
                {
                    window.ExecuteSearch(query);
                    Assert.True(window.SearchResultsStack.IsAncestorOf(window.EnableSpotifyCanvasCheck));
                    Assert.False(window.SearchResultsStack.IsAncestorOf(privacyCheck));
                    Assert.Same(window.PrivacyNetworkSection, privacyRow.Parent);
                }

                Assert.True(window.SetSpotifyCanvasOptIn(true, () => true));
                Assert.True(window.EnableSpotifyCanvasCheck.IsChecked);
                Assert.True(privacyCheck.IsChecked);
                Assert.False(window.SetSpotifyCanvasOptIn(false, () => throw new Exception("Disabling must not prompt")));
                Assert.False(window.EnableSpotifyCanvasCheck.IsChecked);
                Assert.False(privacyCheck.IsChecked);
                window.ExitSearchMode();
                Assert.True(window.PanelAdvanced.IsAncestorOf(window.EnableSpotifyCanvasCheck));
                Assert.Same(window.PrivacyNetworkSection, privacyRow.Parent);
            }
            finally { window.Close(); }
        });
    }

    [Fact]
    public void CanvasOptIn_DeclineAcceptAndRevokeUpdateBothSettingsControls()
    {
        SharedStaTestRunner.Run(() =>
        {
            EnsureApplicationResources();
            var window = new SettingsWindow(new NotchSettings
            {
                EnableSpotifyCanvas = false,
                AllowOnlineCanvas = false,
                SpotifyCanvasConsentVersion = 0
            }, new FakeSettingsAppService());
            try
            {
                var policy = new NetworkPrivacy();
                policy.Apply(window.ReadSettingsFromUi());
                window.SettingsChanged += (_, settings) => policy.Apply(settings);
                int prompts = 0;
                Assert.False(window.SetSpotifyCanvasOptIn(true, () => { prompts++; return false; }));
                Assert.False(window.EnableSpotifyCanvasCheck.IsChecked);
                Assert.False(NetworkPrivacy.Allows(window.ReadSettingsFromUi(), NetworkFeature.Canvas));
                Assert.True(window.SetSpotifyCanvasOptIn(true, () => { prompts++; return true; }));
                var enabled = window.ReadSettingsFromUi();
                Assert.True(enabled.EnableSpotifyCanvas);
                Assert.True(enabled.AllowOnlineCanvas);
                Assert.True(NetworkPrivacy.Allows(enabled, NetworkFeature.Canvas));
                Assert.True(policy.IsAllowed(NetworkFeature.Canvas));
                var permission = policy.Acquire(NetworkFeature.Canvas);
                Assert.True(window.SetSpotifyCanvasOptIn(true, () => throw new Exception("Already accepted")));
                Assert.False(window.SetSpotifyCanvasOptIn(false, () => throw new Exception("Revocation must not prompt")));
                var revoked = window.ReadSettingsFromUi();
                Assert.False(revoked.EnableSpotifyCanvas);
                Assert.False(revoked.AllowOnlineCanvas);
                Assert.Equal(0, revoked.SpotifyCanvasConsentVersion);
                Assert.True(permission.IsCancellationRequested);
                Assert.False(policy.IsAllowed(NetworkFeature.Canvas));
                Assert.False(window.SetSpotifyCanvasOptIn(true, () => { prompts++; return false; }));
                Assert.Equal(3, prompts);
            }
            finally { window.Close(); }
            if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        });
    }

    [Fact]
    public void SavingKeepsTheWindowOpenUntilPersistenceCompletesAndCoalescesRepeatedClicks() => SharedStaTestRunner.RunAsync(async ct =>
    {
        EnsureApplicationResources();
        var complete = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var service = new FakeSettingsAppService { CompleteApply = () => complete.Task };
        var window = new SettingsWindow(new NotchSettings(), service) { Left = 0, Top = 0 };
        try
        {
            var pending = window.ApplyAndCloseAsync(ex => throw new Xunit.Sdk.XunitException(ex.ToString()));
            Assert.False(pending.IsCompleted);
            Assert.False(window.IsClosing);
            Assert.False(await window.ApplyAndCloseAsync());
            Assert.Equal(1, service.ApplyCount);
            complete.SetResult();
            Assert.True(await pending);
            Assert.True(window.IsClosing);
        }
        finally { complete.TrySetResult(); window.Close(); }
        if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        ct.ThrowIfCancellationRequested();
    });

    [Fact]
    public void FeatureSwitchesDimAndDisableTheirChildrenWithoutChangingValues() => SharedStaTestRunner.RunAsync(async ct =>
    {
        EnsureApplicationResources();
        var window = new SettingsWindow(new NotchSettings { EnableLiveTranslation = false, EnableSpotlight = false }, new FakeSettingsAppService());
        try
        {
            BackgroundTestWindows.ProtectInput(window);
            window.Show();
            await WpfFrameWaiter.UntilAsync(() => window.TranslationOptions.Opacity == 0.45,
                "disabled feature group loaded", ct);
            Assert.False(window.TranslationOptions.IsEnabled);
            Assert.Equal(0.45, window.TranslationOptions.Opacity);
            Assert.Equal(1, window.CurrencyOptions.Opacity); // The parent supplies dimming once.
            Assert.False(window.TranslationSourceCombo.IsEnabled);
            Assert.False(window.TranslationTargetCombo.IsEnabled);
            Assert.False(window.SpotlightOptions.IsEnabled);
            Assert.Equal(0.45, window.SpotlightOptions.Opacity);
            Assert.False(window.SpotlightAiProviderCombo.IsEnabled);
            Assert.True(window.EnableTranslationCheck.IsEnabled);
            Assert.True(window.EnableSpotlightCheck.IsEnabled);
            var language = window.TranslationTargetCombo.SelectedValue;
            window.EnableTranslationCheck.IsChecked = true;
            window.EnableSpotlightCheck.IsChecked = true;
            await WpfFrameWaiter.NextAsync(ct);
            Assert.True(window.TranslationOptions.IsEnabled);
            Assert.Equal(1, window.TranslationOptions.Opacity);
            Assert.True(window.TranslationTargetCombo.IsEnabled);
            Assert.True(window.SpotlightAiProviderCombo.IsEnabled);
            Assert.Equal(language, window.TranslationTargetCombo.SelectedValue);
            window.CurrencyConversionCheck.IsChecked = false;
            await WpfFrameWaiter.NextAsync(ct);
            Assert.False(window.TranslationCurrencyCombo.IsEnabled);
            Assert.Equal(0.45, window.CurrencyOptions.Opacity);
            window.CurrencyConversionCheck.IsChecked = true;
            await WpfFrameWaiter.NextAsync(ct);
            Assert.True(window.TranslationCurrencyCombo.IsEnabled);
            Assert.Equal(1, window.CurrencyOptions.Opacity);
            window.TrayTextCheck.IsChecked = window.TrayImagesCheck.IsChecked = window.TrayFilesCheck.IsChecked = false;
            Assert.False(window.TrayDelaySlider.IsEnabled);
            Assert.Equal(0.4, window.TrayDelayRow.Opacity);
            window.TrayFilesCheck.IsChecked = true;
            Assert.True(window.TrayDelaySlider.IsEnabled);
            Assert.Equal(1, window.TrayDelayRow.Opacity);
        }
        finally { window.Close(); }
        if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
    });

    [Fact]
    public void ApplyButtonSavesWithoutClosingAndCancelKeepsTheAppliedBaseline() => SharedStaTestRunner.RunAsync(async ct =>
    {
        EnsureApplicationResources();
        var complete = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var service = new FakeSettingsAppService { CompleteApply = () => complete.Task };
        var window = new SettingsWindow(new NotchSettings(), service) { Left = 0, Top = 0 };
        try
        {
            window.WidthSlider.Value = 320;
            window.ApplyButton.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.Equal(1, service.ApplyCount);
            window.ApplyButton.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.Equal(1, service.ApplyCount);
            complete.SetResult();
            await WpfFrameWaiter.UntilAsync(() => !window.IsSaving,
                "Apply finishes saving", ct);
            Assert.Equal(320, service.AppliedSettings!.Width);
            Assert.False(window.IsClosing);
            window.WidthSlider.Value = 400;
            window.ApplyPreview(window.ReadSettingsFromUi());
            NotchSettings? reverted = null;
            window.SettingsChanged += (_, settings) => reverted = settings;
            window.RevertLivePreviewIfNeeded();
            Assert.Equal(320, reverted!.Width);
        }
        finally { complete.TrySetResult(); window.Close(); }
        if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
    });

    [Fact]
    public void SaveButtonStillSavesAndCloses() => SharedStaTestRunner.Run(() =>
    {
        EnsureApplicationResources();
        var service = new FakeSettingsAppService();
        var window = new SettingsWindow(new NotchSettings(), service) { Left = 0, Top = 0 };
        try
        {
            window.WidthSlider.Value = 360;
            window.SaveButton.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
            Assert.Equal(360, service.AppliedSettings!.Width);
            Assert.True(window.IsClosing);
        }
        finally { window.Close(); }
        if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
    });

    [Fact]
    public void FailedSaveKeepsTheWindowOpenAndAllowsRetry() => SharedStaTestRunner.RunAsync(async ct =>
    {
        EnsureApplicationResources();
        bool fail = true;
        var failure = new System.IO.IOException("Fixture disk full");
        var service = new FakeSettingsAppService { CompleteApply = () => fail ? Task.FromException(failure) : Task.CompletedTask };
        var window = new SettingsWindow(new NotchSettings(), service) { Left = 0, Top = 0 };
        try
        {
            Exception? reported = null;
            Assert.False(await window.ApplyAndCloseAsync(ex => reported = ex));
            Assert.Same(failure, reported);
            Assert.False(window.IsClosing);
            Assert.Null(service.AppliedSettings);
            fail = false;
            Assert.True(await window.ApplyAndCloseAsync(ex => throw new Xunit.Sdk.XunitException(ex.ToString())));
            Assert.Equal(2, service.ApplyCount);
        }
        finally { window.Close(); }
        if (Application.Current != null) Assert.DoesNotContain(window, Application.Current.Windows.OfType<SettingsWindow>());
        ct.ThrowIfCancellationRequested();
    });

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void ClosingDuringSaveDoesNotRevertPreviewOrDisposeTheEditSession(bool useApplyButton) => SharedStaTestRunner.RunAsync(async ct =>
    {
        EnsureApplicationResources();
        var complete = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var service = new FakeSettingsAppService { CompleteApply = () => complete.Task };
        var window = new SettingsWindow(new NotchSettings(), service) { Left = 0, Top = 0 };
        bool closed = false;
        window.Closed += (_, _) => closed = true;
        Task<bool>? pending = null;
        try
        {
            NotchSettings? preview = null;
            window.SettingsChanged += (_, settings) => preview = settings;
            window.WidthSlider.Value = 360;
            async Task<bool> SaveDirectlyAsync()
            {
                var snapshot = window.ReadSettingsFromUi();
                window.ApplyPreview(snapshot);
                await window.SaveAsync(snapshot, ct);
                return true;
            }
            pending = useApplyButton
                ? window.ApplyWithoutClosingAsync(ex => throw new Xunit.Sdk.XunitException(ex.ToString()))
                : SaveDirectlyAsync();
            window.Cancel_Click(window, new RoutedEventArgs());
            window.Close();
            Assert.False(closed);
            Assert.False(window.IsClosing);
            Assert.Equal(360, preview!.Width);
            complete.SetResult();
            Assert.True(await pending);
            window.RevertLivePreviewIfNeeded();
            Assert.Equal(360, preview!.Width);
            Assert.Equal(360, service.AppliedSettings!.Width);
        }
        finally
        {
            complete.TrySetResult();
            if (pending != null) await pending;
            window.Close();
        }
        Assert.True(closed);
        ct.ThrowIfCancellationRequested();
    });

    private sealed class FakeSettingsAppService : ISettingsApplicationService
    {
        public NotchSettings? ExportedSettings { get; private set; }
        public NotchSettings? AppliedSettings { get; private set; }
        public int ExportCount { get; private set; }
        public int ApplyCount { get; private set; }
        public Func<Task>? CompleteApply { get; init; }

        public NotchSettings Load() => new();

        public async Task ApplyAsync(NotchSettings settings, CancellationToken ct = default)
        {
            ApplyCount++;
            if (CompleteApply != null) await CompleteApply();
            AppliedSettings = settings;
        }

        public Task<(NotchSettings Settings, bool RequiresRestart)> ImportAsync(string filePath, NotchSettings? currentSettings = null, CancellationToken ct = default)
            => Task.FromResult((new NotchSettings(), false));

        public void Export(string filePath, NotchSettings settings)
        {
            ExportCount++;
            ExportedSettings = settings;
        }

        public bool IsAutoStartEnabled() => false;
    }
}
