using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Media;
using VNotch.Controls;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.AiUsage;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SettingsWindowControlTests
{
    [Fact]
    public void RestartNoticeDoesNotMoveOrResizeSettingsViewport() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Show();
        window.UpdateLayout();
        var viewport = window.SettingsScrollViewer;
        Point before = viewport.TranslatePoint(new Point(), window.SettingsPane);
        Size beforeSize = viewport.RenderSize;
        double beforeOffset = viewport.VerticalOffset;
        Assert.True(beforeSize.Width > 0 && beforeSize.Height > 0);

        window.ShowRestartBanner();
        window.UpdateLayout();

        Assert.Equal(Visibility.Visible, window.RestartPromptBanner.Visibility);
        Assert.Equal(before, viewport.TranslatePoint(new Point(), window.SettingsPane));
        Assert.Equal(beforeSize, viewport.RenderSize);
        Assert.Equal(beforeOffset, viewport.VerticalOffset);
        Assert.Equal(VerticalAlignment.Bottom, window.RestartPromptBanner.VerticalAlignment);
        Assert.Same(window.SettingsPane, VisualTreeHelper.GetParent(window.RestartPromptBanner));
        Assert.True(Panel.GetZIndex(window.RestartPromptBanner) > Panel.GetZIndex(viewport));
    });

    [Fact]
    public void ControlCenterOwnsBatterySettingsAndCapturesIconVisibility() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var panel = window.NavigationPanels["ControlCenter"];
        foreach (string name in new[] { "ShowBatteryCheck", "BatteryDeviceCombo", "ShowNetworkCheck", "ShowDisplayCheck", "ShowSettingsButtonCheck" })
            Assert.True(Assert.IsAssignableFrom<FrameworkElement>(window.FindName(name)).IsDescendantOf(panel), name);
        window.ShowBatteryCheck.IsChecked = false;
        window.ShowNetworkCheck.IsChecked = false;
        window.ShowDisplayCheck.IsChecked = false;
        window.ShowSettingsButtonCheck.IsChecked = false;
        Assert.False(window.BatteryDeviceCombo.IsEnabled);
        var snapshot = window.ReadSettingsFromUi();
        Assert.False(snapshot.ShowBatteryIndicator);
        Assert.False(snapshot.ShowNetworkIndicator);
        Assert.False(snapshot.ShowDisplayIndicator);
        Assert.False(snapshot.ShowSettingsButton);
        window.ShowBatteryCheck.IsChecked = true;
        Assert.True(window.BatteryDeviceCombo.IsEnabled);
    });

    [Fact]
    public void ControlCenterReorderSurvivesSearchAndKeepsBatteryPercentagePreference() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.MoveControlCenterIcon("settings", 0);
        window.MoveControlCenterIcon("display", 1);
        window.ShowBatteryPercentageCheck.IsChecked = false;
        Assert.Equal("settings,display,bluetooth,battery,network", window.ReadSettingsFromUi().ControlCenterOrder);
        Assert.False(window.ReadSettingsFromUi().ShowBatteryPercentage);
        window.ExecuteSearch("battery");
        window.ExitSearchMode();
        Assert.Equal(new[] { "settings", "display", "bluetooth", "battery", "network" },
            window.ControlCenterItems.Children.OfType<Border>().Select(row => (string)row.Tag));
        window.ShowBatteryCheck.IsChecked = false;
        Assert.False(window.ShowBatteryPercentageCheck.IsEnabled);
        window.ShowBatteryCheck.IsChecked = true;
        Assert.True(window.ShowBatteryPercentageCheck.IsEnabled);
        Assert.False(window.ShowBatteryPercentageCheck.IsChecked);
    });

    [Fact]
    public void ControlCenterRowsSettleIntoSeparateSlotsAndClearOffsetsWhenHidden() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        bool? previousClientAnimation = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            AnimationConfig.ClientAreaAnimationOverride = true;
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            window.NavigateToSection("ControlCenter");
            await WpfFrameWaiter.UntilAsync(() => window.ControlCenterItems.IsVisible, "control center rows visible", ct);
            window.UpdateLayout();
            AnimationConfig.SetReduceMotion(false);
            var rows = window.ControlCenterItems.Children.OfType<Border>().ToArray();
            foreach (string key in new[] { "settings", "display", "network", "battery" })
            {
                var before = rows.ToDictionary(row => row, row => row.TranslatePoint(new Point(), window.ControlCenterItems).Y);
                window.MoveControlCenterIcon(key, 0);
                foreach (var row in rows)
                    Assert.InRange(Math.Abs(before[row] - row.TranslatePoint(new Point(), window.ControlCenterItems).Y), 0, 0.25);
            }
            await WpfFrameWaiter.UntilAsync(() => rows.All(row => Math.Abs(row.RenderTransform.Value.OffsetY) < 0.01), "row reorder settles", ct);
            var ordered = window.ControlCenterItems.Children.OfType<Border>().ToArray();
            for (int i = 1; i < ordered.Length; i++)
            {
                var previous = ordered[i - 1];
                double previousBottom = previous.TranslatePoint(new Point(0, previous.ActualHeight), window.ControlCenterItems).Y;
                Assert.True(ordered[i].TranslatePoint(new Point(), window.ControlCenterItems).Y >= previousBottom);
            }
            window.MoveControlCenterIcon("settings", 0);
            window.Hide();
            Assert.All(rows, row => Assert.Equal(0, row.RenderTransform.Value.OffsetY));
        }
        finally
        {
            AnimationConfig.SetReduceMotion(previousMotion);
            AnimationConfig.ClientAreaAnimationOverride = previousClientAnimation;
        }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PerformancePresetFocusAndHoverKeepTextBoundsStable(bool reducedMotion) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        using var fixture = new Fixture();
        var text = new TextBlock
        {
            Text = "Low-End & Battery Saver\nFor older PCs or 4 to 8 GB RAM. Caps 60 FPS and turns off blur and shadow.",
            TextWrapping = TextWrapping.Wrap,
            FontSize = 13.5
        };
        var button = new Button
        {
            Style = (Style)fixture.Window.FindResource("PerformancePresetRowButtonStyle"),
            Uid = "Idle",
            Content = text
        };
        var host = new BackgroundWindow { Content = button, Width = 520, Height = 160 };
        try
        {
            host.Show();
            await System.Windows.Threading.Dispatcher.Yield(System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            var before = text.TransformToAncestor(button).TransformBounds(new Rect(text.RenderSize));
            Assert.Null(button.Template.FindName("RowFocusRing", button));
            var hover = (Border)button.Template.FindName("RowHoverFeedback", button);
            Assert.Equal(new Thickness(0), hover.BorderThickness);
            Assert.Null(hover.BorderBrush);
            foreach (var property in new[] { UIElement.IsKeyboardFocusedProperty, UIElement.IsMouseOverProperty })
            {
                var trigger = Assert.Single(button.Template.Triggers.OfType<Trigger>(), t => t.Property == property && Equals(t.Value, true));
                var setter = Assert.IsType<Setter>(Assert.Single(trigger.Setters));
                Assert.Equal("RowHoverFeedback", setter.TargetName);
                Assert.Equal(TrayMotion.OpacityProperty, setter.Property);
                Assert.Empty(trigger.EnterActions);
                Assert.Empty(trigger.ExitActions);
                hover.SetCurrentValue(setter.Property, setter.Value);
                await WpfFrameWaiter.UntilAsync(() =>
                {
                    button.UpdateLayout();
                    Assert.Equal(before, text.TransformToAncestor(button).TransformBounds(new Rect(text.RenderSize)));
                    Assert.Equal(1, text.Opacity);
                    Assert.Equal(1, button.Opacity);
                    return hover.Opacity == 1;
                }, "preset feedback settles without moving or fading its text", ct);
            }
        }
        finally
        {
            host.Close();
            AnimationConfig.SetReduceMotion(previousMotion);
        }
    });

    [Fact]
    public void PerformancePresetSelectionIndicatorTracksWrappedRowAfterBackupInsertion() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(true);
        using var fixture = new Fixture();
        var window = fixture.Window;
        try
        {
            window.Width = 760;
            window.Show();
            window.NavigateToSection("Performance");
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            Assert.True(await window.SelectPerformancePresetItemAsync(PerformancePresetCatalog.PresetEco, ct));
            window.Width = 680;
            window.UpdateLayout();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);

            Button ecoButton = window.PerformancePresetListPanel.Children
                .OfType<Button>()
                .Single(b => b.Tag is int id && id == PerformancePresetCatalog.PresetEco);

            Assert.True(SettingsWindow.TryResolveSettingsRowSlot(
                ecoButton,
                window.PerformancePresetListPanel,
                out double expectedY,
                out double expectedHeight));
            Assert.Equal(expectedY, window.PerformancePresetSelectionTranslate.Y, 1);
            Assert.Equal(expectedHeight, window.PerformancePresetSelectionIndicator.Height, 1);
        }
        finally
        {
            AnimationConfig.SetReduceMotion(previousMotion);
        }
    });

    [Fact]
    public void NestedSettingsTreesSurviveSearchAndKeepIndependentFeatureSwitches() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Show();
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
        string[] names =
        [
            "DynamicIslandWidthSlider", "InteractionSoundVolumeSlider", "HoverDelaySlider", "IdleAutoHideDelaySlider",
            "AutoDismissNotifyCheck", "NotificationDurationSlider", "SubjectBlurRow",
            "ManualCityTextBox", "SpotlightDefaultModeCombo", "TranslationModelCombo",
            "TranslationCurrencyCombo", "LyricsProviderPanel", "SpotifyCanvasBrightnessSlider",
            "IgnoreYouTubeAutoSubtitlesCheck", "SubtitlePriorityRow", "YouTubeApiKeyRow", "AnimationFpsSlider"
        ];
        var controls = names.Select(name => Assert.IsAssignableFrom<FrameworkElement>(window.FindName(name))).ToArray();
        var parents = controls.Select(control => control.Parent).ToArray();
        foreach (var control in controls) Assert.True(TreeDepth(control) > 0, control.Name);
        Assert.Equal(2, TreeDepth(window.NotificationDurationSlider));
        Assert.Equal(2, TreeDepth(window.SpotifyCanvasBrightnessSlider));

        window.EnableYouTubeSubtitlesCheck.IsChecked = true;
        window.EnableSpotifyLyricsCheck.IsChecked = false;
        Assert.True(window.EnableYouTubeSubtitlesCheck.IsEnabled);
        Assert.True(window.IgnoreYouTubeAutoSubtitlesCheck.IsEnabled);
        foreach (string query in new[] { "notification", "Spotify", "subtitles", "volume", "currency" })
        {
            window.ExecuteSearch(query);
            window.ExitSearchMode();
            for (int i = 0; i < controls.Length; i++) Assert.Same(parents[i], controls[i].Parent);
        }

        string? directory = Environment.GetEnvironmentVariable("VNOTCH_SETTINGS_TREE_FRAMES");
        if (!string.IsNullOrWhiteSpace(directory))
        {
            System.IO.Directory.CreateDirectory(directory);
            foreach (string section in new[] { "Appearance", "Behavior", "Advanced", "Spotlight", "Translation", "Skins" })
            {
                window.NavigateToSection(section);
                await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                window.ResetProgressiveBlurElements(isMenuList: false);
                var card = Assert.IsType<Border>(window.FindName(section == "Skins" ? "SkinCard" : section + "Card"));
                card.BeginAnimation(UIElement.OpacityProperty, null);
                card.Opacity = 1;
                card.RenderTransform = Transform.Identity;
                card.Measure(new Size(600, double.PositiveInfinity));
                card.Arrange(new Rect(0, 0, 600, card.DesiredSize.Height));
                card.UpdateLayout();
                await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
                var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(1200,
                    Math.Max(1, (int)Math.Ceiling(card.ActualHeight * 2)), 192, 192, PixelFormats.Pbgra32);
                bitmap.Render(card);
                var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
                encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
                using var file = System.IO.File.Create(System.IO.Path.Combine(directory, section + ".png"));
                encoder.Save(file);
            }
        }

        static int TreeDepth(FrameworkElement control)
        {
            int depth = 0;
            for (DependencyObject? node = control; node != null; node = VisualTreeHelper.GetParent(node))
                if (node is VNotch.Controls.SettingsTreePanel) depth++;
            return depth;
        }
    });

    [Fact]
    public void AiSubscriptionsCustomizationControlsSaveAllOfTheirSelectedValues() => SharedStaTestRunner.RunAsync(async () =>
    {
        var appearance = AiUsageAppearance.Current;
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            foreach (string name in new[] { "AiUsageShowCodexCheck", "AiUsageWeeklyCheck", "AiUsageResetsCheck", "AiUsagePlanCheck", "AiUsageLogosCheck" })
                Assert.IsType<CheckBox>(window.FindName(name)).IsChecked = false;
            foreach (string name in new[] { "AiUsageClaudeFirstChoice", "AiUsageCompactChoice", "AiUsageUsedChoice", "AiUsageCustomColorsChoice" })
                Assert.IsType<RadioButton>(window.FindName(name)).IsChecked = true;
            Assert.IsType<VNotch.Controls.ElasticSlider>(window.FindName("AiUsageBarHeightSlider")).Value = 9;
            Assert.IsType<VNotch.Controls.ElasticSlider>(window.FindName("AiUsageMotionSlider")).Value = 0;
            foreach (var (name, color) in new[] { ("AiUsageCodexColorInput", "#ABCDEF"), ("AiUsageClaudeColorInput", "#326BFF") })
            {
                var input = Assert.IsType<TextBox>(window.FindName(name));
                input.Text = color;
                window.AiUsageColor_Blur(input,
                    new KeyboardFocusChangedEventArgs(Keyboard.PrimaryDevice, 0, input, window));
            }
            window.AiUsageCustomize_Changed(window, new RoutedEventArgs());
            await window.ApplyWithoutClosingAsync();
            var saved = fixture.Service.Applied!;
            Assert.Equal(AiUsageAppearance.From(window.ReadSettingsFromUi()), AiUsageAppearance.From(saved));
            Assert.False(saved.AiUsageShowCodex);
            Assert.True(saved.AiUsageShowClaude);
            Assert.True(saved.AiUsageClaudeFirst);
            Assert.True(saved.AiUsageCompact);
            Assert.True(saved.AiUsageShowUsedPercent);
            Assert.False(saved.AiUsageStatusColors);
            Assert.Equal("#ABCDEF", saved.AiUsageCodexColor);
            Assert.Equal("#326BFF", saved.AiUsageClaudeColor);
            Assert.Equal(9, saved.AiUsageBarHeight);
            Assert.Equal(0, saved.AiUsageMotionIntensity);
            window.LoadAiUsageCustomization(saved);
            Assert.Equal("#ABCDEF", window.AiUsageCodexColorInput.Text);
            Assert.Equal("#326BFF", window.AiUsageClaudeColorInput.Text);
        }
        finally { AiUsageAppearance.Apply(appearance); }
    });

    [Fact]
    public void AiSubscriptionsCancelRestoresAnImmediatePreviewBeforeTheDebounceRuns() => SharedStaTestRunner.Run(() =>
    {
        var appearance = AiUsageAppearance.Current;
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            var baseline = window.ReadSettingsFromUi();
            Assert.IsType<CheckBox>(window.FindName("AiUsageShowCodexCheck")).IsChecked = false;
            Assert.False(AiUsageAppearance.Current.ShowCodex);
            Assert.True(window.HasUncommittedLivePreview());
            window.RevertLivePreviewIfNeeded();
            Assert.Equal(AiUsageAppearance.From(baseline), AiUsageAppearance.Current);
            Assert.False(window.HasUncommittedLivePreview());
        }
        finally { AiUsageAppearance.Apply(appearance); }
    });

    [Fact]
    public void AiSubscriptionsInlineChoicesUseTheBundledBoldFaceWithoutDropDowns() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Show();
        window.NavigateToAiUsage();
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
        var card = Assert.IsType<Border>(window.FindName("AiUsageCard"));
        AssertSfProBold(card);
        Assert.DoesNotContain(AiSettingsVisuals(card), node => node is ComboBox or Expander);
        var choices = AiSettingsVisuals(card).OfType<RadioButton>().ToArray();
        Assert.Equal(8, choices.Length);
        window.AiUsageRemainingChoice.IsChecked = true;
        window.AiUsageRemainingChoice.ApplyTemplate();
        window.AiUsageRemainingChoice.Focus();
        var choiceSurface = Assert.IsType<Border>(window.AiUsageRemainingChoice.Template.FindName("ChoiceSurface", window.AiUsageRemainingChoice));
        Assert.Equal(new Thickness(0), choiceSurface.BorderThickness);
        Assert.Null(choiceSurface.BorderBrush);
        Assert.Equal(Colors.Transparent, Assert.IsType<SolidColorBrush>(choiceSurface.Background).Color);
        var face = new Typeface(AppFonts.Get(), FontStyles.Normal, FontWeights.Bold, FontStretches.Normal);
        Assert.True(face.TryGetGlyphTypeface(out var glyph));
        Assert.Equal(FontWeights.Bold, glyph.Weight);
        Assert.Contains("Bold", glyph.FontUri.ToString(), StringComparison.OrdinalIgnoreCase);
        ct.ThrowIfCancellationRequested();
    });

    [Fact]
    public void AiUsageTypographyApplyDoesNotMutateSealedStyleOnLiveSubtree() => SharedStaTestRunner.Run(() =>
    {
        var outer = new Border();
        outer.Resources[typeof(TextBlock)] = new Style(typeof(TextBlock));
        var label = new TextBlock { Text = "Claude" };
        var card = new Border { Child = label };
        outer.Child = card;
        outer.Measure(new Size(200, 60));

        VNotch.Controls.AiUsageTypography.Apply(card, new Thickness(0, 1, 0, 2));

        Assert.Equal(FontWeights.Bold, label.FontWeight);
        Assert.False(label.UseLayoutRounding);
        Assert.False(label.SnapsToDevicePixels);
        Assert.Equal(new Thickness(0, 1, 0, 2), label.Padding);
    });

    private static IEnumerable<DependencyObject> AiSettingsVisuals(DependencyObject root)
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            yield return child;
            foreach (var nested in AiSettingsVisuals(child)) yield return nested;
        }
    }

    private static void AssertSfProBold(DependencyObject root)
    {
        if (root is TextBlock text && (text.Text.Length > 0 || text.Inlines.Count > 0))
        {
            Assert.True(text.FontWeight == FontWeights.Bold, $"{text.Name} '{text.Text}' uses {text.FontWeight} ({text.FontFamily.Source})");
            Assert.Contains("SF Pro Display", text.FontFamily.Source, StringComparison.OrdinalIgnoreCase);
        }
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++) AssertSfProBold(VisualTreeHelper.GetChild(root, i));
    }

    [Fact]
    public void AiSubscriptionsTreeChoicesStayExclusiveAndSurviveLocalizationAndSearch() => SharedStaTestRunner.Run(() =>
    {
        var appearance = AiUsageAppearance.Current;
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.NavigateToAiUsage();
            Assert.IsType<VNotch.Controls.SettingsTreePanel>(window.FindName("AiUsageCustomizationTree"));
            Assert.Equal(Visibility.Visible, window.AiUsageAppearancePanel.Visibility);
            Assert.Equal(Visibility.Visible, window.AiUsageConnectionsPanel.Visibility);
            window.AiUsageClaudeFirstChoice.IsChecked = true;
            window.AiUsageCompactChoice.IsChecked = true;
            window.AiUsageUsedChoice.IsChecked = true;
            Assert.False(window.AiUsageCodexFirstChoice.IsChecked);
            Assert.False(window.AiUsageComfortableChoice.IsChecked);
            Assert.False(window.AiUsageRemainingChoice.IsChecked);
            Assert.False(window.AiUsageCustomColorsPanel.IsEnabled);
            Assert.Equal(Visibility.Visible, window.AiUsageCustomColorsPanel.Visibility);
            window.AiUsageCustomColorsChoice.IsChecked = true;
            Assert.False(window.AiUsageStatusColorsChoice.IsChecked);
            Assert.True(window.AiUsageCustomColorsPanel.IsEnabled);
            window.AiUsageWeeklyCheck.IsChecked = false;
            window.AiUsageMotionSlider.Value = 35;
            Loc.SetLanguage("vi");
            window.ApplyLocalization();
            Assert.Equal(Loc.Get("aiUsage.compact"), window.AiUsageCompactChoice.Content);
            window.ExecuteSearch("Codex");
            window.ExitSearchMode();
            var snapshot = window.ReadSettingsFromUi();
            Assert.False(snapshot.AiUsageShowWeekly);
            Assert.True(snapshot.AiUsageClaudeFirst);
            Assert.True(snapshot.AiUsageCompact);
            Assert.True(snapshot.AiUsageShowUsedPercent);
            Assert.False(snapshot.AiUsageStatusColors);
            Assert.Equal(35, snapshot.AiUsageMotionIntensity);
            Assert.False(snapshot.EnableAiUsageMonitoring);
        }
        finally { AiUsageAppearance.Apply(appearance); }
    });

    [Fact]
    public void AiSubscriptionsAppearanceResetKeepsAccountSetupAndRendersTheSettingsTree() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var appearance = AiUsageAppearance.Current;
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.EnableAiUsageCheck.IsChecked = true;
            window.EditedSettings.CodexUsageExecutable = @"C:\Trusted\codex.exe";
            window.AiUsageWeeklyCheck.IsChecked = false;
            window.AiUsageMotionSlider.Value = 25;
            window.AiUsageResetAppearance_Click(window, new RoutedEventArgs());
            var reset = window.ReadSettingsFromUi();
            Assert.True(reset.EnableAiUsageMonitoring);
            Assert.Equal(@"C:\Trusted\codex.exe", reset.CodexUsageExecutable);
            Assert.True(reset.AiUsageShowWeekly);
            Assert.Equal(75, reset.AiUsageMotionIntensity);
            window.Show();
            window.NavigateToAiUsage();
            window.AiUsageCustomColorsChoice.IsChecked = true;
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            window.ResetProgressiveBlurElements(isMenuList: false);
            var card = window.AiUsageCard;
            card.BeginAnimation(UIElement.OpacityProperty, null);
            card.Opacity = 1;
            card.RenderTransform = Transform.Identity;
            card.Measure(new Size(620, double.PositiveInfinity));
            card.Arrange(new Rect(0, 0, 620, card.DesiredSize.Height));
            card.UpdateLayout();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(1240,
                Math.Max(1, (int)Math.Ceiling(card.ActualHeight * 2)), 192, 192, PixelFormats.Pbgra32);
            bitmap.Render(card);
            var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
            encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
            string directory = Environment.GetEnvironmentVariable("VNOTCH_AI_DESIGN_FRAMES")
                ?? System.IO.Path.Combine(AppContext.BaseDirectory, "artifacts", "ai-subscriptions");
            System.IO.Directory.CreateDirectory(directory);
            using var file = System.IO.File.Create(System.IO.Path.Combine(directory, "settings-tree.png"));
            encoder.Save(file);
            ct.ThrowIfCancellationRequested();
        }
        finally { AiUsageAppearance.Apply(appearance); }
    });

    [Fact]
    public void AiUsageSetupGroupsAccountsAndKeepsAdvancedToolsVisibleInTheTree() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.NavigateToAiUsage();
        Assert.IsType<CheckBox>(window.FindName("EnableAiUsageCheck")).IsChecked = true;
        window.PresentAiUsageConnections(new("Codex", AiUsageState.Ready, DateTimeOffset.UtcNow,
            Plan: "plus", AccountLabel: "user@example.test"), new("Claude", AiUsageState.Waiting), new(true, true, true, true), true);
        Assert.Equal(Visibility.Visible, window.AiUsageConnectionsPanel.Visibility);
        string codex = Assert.IsType<TextBlock>(window.FindName("AiUsageCodexStatus")).Text;
        Assert.Contains("user@example.test", codex);
        Assert.Contains("plus", codex);
        Assert.Equal(Loc.Get("aiUsage.claudeCustomEndpoint"), Assert.IsType<TextBlock>(window.FindName("AiUsageClaudeStatus")).Text);
        var connect = Assert.IsType<Button>(window.FindName("AiUsageClaudeConnectButton"));
        Assert.False(connect.IsEnabled);
        Assert.Equal(Loc.Get("aiUsage.statusConnected"), connect.Content);
        Assert.True(Assert.IsType<Button>(window.FindName("AiUsageClaudeRemoveButton")).IsEnabled);
    });

    [Fact]
    public void AiUsageSetupOffersConnectionAndDisablesRefreshUntilMonitoringIsEnabled() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        Assert.IsType<CheckBox>(window.FindName("EnableAiUsageCheck")).IsChecked = false;
        window.PresentAiUsageConnections(new("Codex", AiUsageState.Disabled), new("Claude", AiUsageState.Disabled), default, true);
        Assert.True(Assert.IsType<Button>(window.FindName("AiUsageClaudeConnectButton")).IsEnabled);
        Assert.False(Assert.IsType<Button>(window.FindName("AiUsageClaudeRemoveButton")).IsEnabled);
        Assert.False(Assert.IsType<Button>(window.FindName("AiUsageRefreshButton")).IsEnabled);
        Assert.Equal(Loc.Get("aiUsage.state.Disabled"), Assert.IsType<TextBlock>(window.FindName("AiUsageClaudeStatus")).Text);
    });

    [Fact]
    public void AiAccountLimitsAreSelectableAndKeepTheirSettingsAcrossLocalization() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var combo = Assert.IsType<ComboBox>(window.FindName("WidgetCombo"));
        Assert.Contains(combo.Items.Cast<ComboBoxItem>(), item => item.Tag as string == "aiusage");
        window.NavigateToAiUsage();
        Assert.Equal(Visibility.Visible, Assert.IsType<StackPanel>(window.FindName("PanelAiUsage")).Visibility);
        Assert.Equal(Visibility.Collapsed, Assert.IsType<StackPanel>(window.FindName("PanelAppearance")).Visibility);
        Assert.IsType<CheckBox>(window.FindName("EnableAiUsageCheck")).IsChecked = true;
        Assert.IsType<CheckBox>(window.FindName("TrackCodexUsageCheck")).IsChecked = false;
        Assert.IsType<CheckBox>(window.FindName("TrackClaudeUsageCheck")).IsChecked = true;
        var settings = window.ReadSettingsFromUi();
        Assert.NotEqual("aiusage", settings.ExpandedWidget);
        Assert.True(settings.EnableAiUsageMonitoring);
        Assert.False(settings.TrackCodexUsage);
        Assert.True(settings.TrackClaudeUsage);
        Loc.SetLanguage("vi");
        window.ApplyLocalization();
        Assert.Equal(Loc.Get("nav.aiUsage"), Assert.IsType<TextBlock>(window.FindName("NavAiUsageText")).Text);
        Assert.Equal(Loc.Get("aiUsage.customize"), window.AiUsageCustomizeTitle.Text);
        Assert.True(window.ReadSettingsFromUi().EnableAiUsageMonitoring);
        window.EditedSettings.CodexUsageExecutable = @"C:\Previous\codex.exe";
        window.AiUsageCodexAuto_Click(window, new RoutedEventArgs());
        Assert.Empty(window.ReadSettingsFromUi().CodexUsageExecutable);
    });

    [Fact]
    public void BatterySourceIsEditableAndSurvivesLocalizationAndApply() => SharedStaTestRunner.RunAsync(async _ =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var combo = Assert.IsType<ComboBox>(window.FindName("BatteryDeviceCombo"));
        combo.SelectedValue = NotchSettings.AutoBluetoothBatteryDeviceId;
        Assert.Equal(NotchSettings.AutoBluetoothBatteryDeviceId, window.ReadSettingsFromUi().BatteryDeviceId);
        Loc.SetLanguage("vi");
        window.ApplyLocalization();
        Assert.Equal(NotchSettings.AutoBluetoothBatteryDeviceId, combo.SelectedValue);
        await window.ApplyWithoutClosingAsync();
        Assert.Equal(NotchSettings.AutoBluetoothBatteryDeviceId, fixture.Service.Applied!.BatteryDeviceId);
        combo.SelectedValue = NotchSettings.SystemBatteryDeviceId;
        Assert.Equal(NotchSettings.SystemBatteryDeviceId, window.ReadSettingsFromUi().BatteryDeviceId);
    });

    [Fact]
    public void LegacyGlassCapturePreferenceIsRetiredInFavorOfGhostMode() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.NavigateToSection("Skins");
        window.SkinCombo.SelectedIndex = 1;
        Assert.Null(window.FindName("GlassHideCaptureCheck"));
        window.GpuRefractionCheck.IsChecked = true;
        Assert.False(window.ReadSettingsFromUi().InvisibleMode);
        window.GpuRefractionCheck.IsChecked = false;
        Assert.False(window.ReadSettingsFromUi().InvisibleMode);
        window.GlassPresetCombo.SelectedIndex = 1;
        Assert.False(window.ReadSettingsFromUi().InvisibleMode);
    });

    [Fact]
    public void MissingBatteryChoiceIsRetainedWhenDevicesRefresh() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.PopulateBatterySources([new("headset", "Headphones", 42, true)]);
        window.BatteryDeviceCombo.SelectedValue = "headset";
        window.PopulateBatterySources([new("headset", "Headphones", 42, false)]);
        Assert.Equal(Loc.Get("settings.batteryDevice.unavailable", "Headphones"), ((ComboBoxItem)window.BatteryDeviceCombo.SelectedItem).Content);
        window.PopulateBatterySources(Array.Empty<BatteryDevice>());
        Assert.Equal("headset", window.ReadSettingsFromUi().BatteryDeviceId);
        Assert.Equal("headset", window.BatteryDeviceCombo.SelectedValue);
    });

    [Fact]
    public void LyricsProvidersReorderPersistAndStopAtTheListEdges() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.EnableSpotifyLyricsCheck.IsChecked = true;
        Assert.Equal(LyricsProviderOrder.Default, window.ReadSettingsFromUi().LyricsProviderPriority);
        window.LyricsProviderList.SelectedIndex = 0;
        window.LyricsProviderUp.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Assert.Equal(0, window.LyricsProviderList.SelectedIndex);
        window.LyricsProviderDown.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Assert.Equal(
            "BetterLyrics,BiniLyrics,BetterLyrics Portato,PaxSenix,PaxSenix: Spotify,PaxSenix: Musixmatch,LyricsPlus,SimpMusic,Unison,YouTube captions,YouTube Music,Megalobiz,KuGou,LRCLIB,Musixmatch,Genius,Qobuzify",
            window.ReadSettingsFromUi().LyricsProviderPriority);
        Assert.Equal(1, window.LyricsProviderList.SelectedIndex);
        Assert.Equal(1.0, window.LyricsProviderUp.Opacity, 2);
        Assert.Equal(1.0, window.LyricsProviderDown.Opacity, 2);
        int last = window.LyricsProviderList.Items.Count - 1;
        window.LyricsProviderList.SelectedIndex = last;
        Assert.Equal(0.38, window.LyricsProviderDown.Opacity, 2);
        window.LyricsProviderDown.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Assert.Equal(last, window.LyricsProviderList.SelectedIndex);
        Assert.False(string.IsNullOrWhiteSpace(window.LyricsProviderList.Tag as string));
        Assert.False(string.IsNullOrWhiteSpace(window.LyricsProviderLabel.Tag as string));
        Assert.False(string.IsNullOrWhiteSpace(window.LyricsProviderHeaderGrid.Tag as string));
        Assert.False(string.IsNullOrWhiteSpace(window.LyricsProviderTextPanel.Tag as string));
        Assert.False(string.IsNullOrWhiteSpace(window.LyricsProviderPanel.Tag as string));
        Assert.False(string.IsNullOrWhiteSpace(window.LyricsProviderHint.Tag as string));
        Assert.DoesNotContain("API key", window.LyricsProviderHint.Tag as string, StringComparison.OrdinalIgnoreCase);
    });

    [Fact]
    public void LyricsProviderRowsUseSettingsTypographyAndKeepSelectionBehindTheirContent() => SharedStaTestRunner.RunAsync(async () =>
    {
        bool previousMotion = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(true);
        using var fixture = new Fixture();
        var window = fixture.Window;
        try
        {
            window.Show();
            window.NavigateToSection(window.NavigationPanels.Single(pair => window.LyricsProviderList.IsDescendantOf(pair.Value)).Key);
            window.LyricsProviderList.BringIntoView();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            window.LyricsProviderList.SelectedIndex = 1;
            window.UpdateLayout();
            var row = Assert.IsType<ListBoxItem>(window.LyricsProviderList.ItemContainerGenerator.ContainerFromIndex(1));
            var title = Assert.IsType<TextBlock>(row.Template.FindName("ProviderTitle", row));
            var description = Assert.IsType<TextBlock>(row.Template.FindName("ProviderDescription", row));
            Assert.Same(window.FindResource("SettingTitleText"), title.Style);
            Assert.Same(window.FindResource("SettingHintText"), description.Style);
            Assert.Equal(Colors.Transparent, Assert.IsType<SolidColorBrush>(row.Background).Color);
            Assert.Equal(new Thickness(0), row.BorderThickness);
            Assert.Equal(new Thickness(0), window.LyricsProviderSelectionIndicator.BorderThickness);
            Assert.True(Panel.GetZIndex(window.LyricsProviderSelectionIndicator) < Panel.GetZIndex(window.LyricsProviderList));
            var hover = Assert.IsType<Border>(row.Template.FindName("HoverOverlay", row));
            var content = Assert.IsType<Border>(row.Template.FindName("RowBorder", row));
            var layers = Assert.IsType<Grid>(VisualTreeHelper.GetParent(content));
            Assert.True(layers.Children.IndexOf(hover) < layers.Children.IndexOf(content));
            Panel.SetZIndex(row, 100);
            Assert.Same(window.FindResource("SettingsInputBackground"), content.Background);
            Panel.SetZIndex(row, 0);
            Assert.Equal(Colors.Transparent, Assert.IsType<SolidColorBrush>(content.Background).Color);
            Assert.True(SettingsWindow.TryResolveSettingsRowSlot(row, window.LyricsProviderList, out double top, out double height));
            Assert.Equal(top, window.LyricsProviderSelectionTranslate.Y, 1);
            Assert.Equal(height, window.LyricsProviderSelectionIndicator.Height, 1);
            AccentTheme.Apply("purple");
            Assert.Same(window.FindResource("AccentBrushStrong"), title.Foreground);
            Assert.Same(window.FindResource("AccentSubtleBrush"), window.LyricsProviderSelectionIndicator.Background);
        }
        finally { AccentTheme.Apply("default"); AnimationConfig.SetReduceMotion(previousMotion); }
    });

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(-1)]
    public void LanguageDropdownOpensOnWholeRowsAfterRetainingAPartialScrollOffset(int selectedIndex) => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Show();
        var combo = window.LanguageCombo;
        window.NavigateToSection(window.NavigationPanels.Single(pair => combo.IsDescendantOf(pair.Value)).Key);
        combo.BringIntoView();
        window.UpdateLayout();
        combo.SelectedIndex = selectedIndex < 0 ? combo.Items.Count - 1 : selectedIndex;
        combo.IsDropDownOpen = true;
        var scroll = Assert.IsType<ScrollViewer>(combo.Template.FindName("DropdownScrollViewer", combo));
        await WpfFrameWaiter.UntilAsync(() => scroll.IsVisible && scroll.Opacity >= .99, "language dropdown finishes opening", ct);
        scroll.ScrollToVerticalOffset(14);
        scroll.UpdateLayout();
        Assert.True(scroll.VerticalOffset > 0);
        combo.IsDropDownOpen = false;
        combo.IsDropDownOpen = true;
        combo.IsDropDownOpen = false;
        combo.IsDropDownOpen = true;
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
        await WpfFrameWaiter.UntilAsync(() => scroll.IsVisible && scroll.Opacity >= .99, "reopened dropdown restores full rows", ct);
        var selected = Assert.IsType<ComboBoxItem>(combo.ItemContainerGenerator.ContainerFromIndex(combo.SelectedIndex));
        Rect selectedBounds = selected.TransformToAncestor(scroll).TransformBounds(new Rect(selected.RenderSize));
        Assert.True(selectedBounds.Top >= -.1);
        Assert.True(selectedBounds.Bottom <= scroll.ViewportHeight + .1);
        if (selectedIndex >= 0)
        {
            Assert.Equal(0, scroll.VerticalOffset);
            var first = Assert.IsType<ComboBoxItem>(combo.ItemContainerGenerator.ContainerFromIndex(0));
            Assert.True(first.TranslatePoint(new Point(), scroll).Y >= 0);
        }
        scroll.ScrollToEnd();
        scroll.UpdateLayout();
        Assert.Equal(scroll.ScrollableHeight, scroll.VerticalOffset);
        combo.IsDropDownOpen = false;
    });

    [Theory]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void LanguageDropdownOnlyBringsEdgeRowsIntoViewForKeyboardInput(bool keyboard, bool bottom) => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var inputDevice = typeof(InputManager).GetProperty(nameof(InputManager.MostRecentInputDevice))!;
        var previousInputDevice = InputManager.Current.MostRecentInputDevice;
        var combo = window.LanguageCombo;
        try
        {
            window.Show();
            window.NavigateToSection(window.NavigationPanels.Single(pair => combo.IsDescendantOf(pair.Value)).Key);
            combo.BringIntoView();
            window.UpdateLayout();
            combo.SelectedIndex = 0;
            combo.IsDropDownOpen = true;
            var scroll = Assert.IsType<ScrollViewer>(combo.Template.FindName("DropdownScrollViewer", combo));
            await WpfFrameWaiter.UntilAsync(() => scroll.IsVisible && scroll.Opacity >= .99, "language dropdown finishes opening", ct);
            var first = Assert.IsType<ComboBoxItem>(combo.ItemContainerGenerator.ContainerFromIndex(0));
            scroll.Height = first.ActualHeight * 4.5;
            scroll.ScrollToVerticalOffset(first.ActualHeight / 4);
            scroll.UpdateLayout();
            double offset = scroll.VerticalOffset;
            Assert.True(offset > 0);
            var target = Assert.IsType<ComboBoxItem>(combo.ItemContainerGenerator.ContainerFromIndex(bottom ? 4 : 0));
            Rect before = target.TransformToAncestor(scroll).TransformBounds(new Rect(target.RenderSize));
            Assert.True(bottom ? before.Bottom > scroll.ViewportHeight : before.Top < 0);

            inputDevice.SetValue(InputManager.Current, keyboard ? Keyboard.PrimaryDevice : Mouse.PrimaryDevice);
            target.BringIntoView();
            scroll.UpdateLayout();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            if (keyboard)
            {
                Assert.NotEqual(offset, scroll.VerticalOffset);
                Rect bounds = target.TransformToAncestor(scroll).TransformBounds(new Rect(target.RenderSize));
                Assert.True(bounds.Top >= -.1);
                Assert.True(bounds.Bottom <= scroll.ViewportHeight + .1);
            }
            else
                Assert.Equal(offset, scroll.VerticalOffset);

            double beforeScroll = scroll.VerticalOffset;
            scroll.LineDown();
            scroll.UpdateLayout();
            Assert.True(scroll.VerticalOffset > beforeScroll);
        }
        finally
        {
            combo.IsDropDownOpen = false;
            inputDevice.SetValue(InputManager.Current, previousInputDevice);
        }
    });

    [Fact]
    public void InvisibleShortcutPersistsOnlyItsOwnChange() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        double originalWidth = window.ReadSettingsFromUi().Width;
        window.WidthSlider.Value = originalWidth + 30;
        await window.ToggleInvisibleFromShortcutAsync();
        Assert.True(window.ReadSettingsFromUi().InvisibleMode);
        Assert.True(fixture.Service.Applied!.InvisibleMode);
        Assert.Equal(originalWidth, fixture.Service.Applied.Width);
        Assert.Equal(originalWidth + 30, window.ReadSettingsFromUi().Width);
        await window.ToggleInvisibleFromShortcutAsync();
        Assert.False(window.ReadSettingsFromUi().InvisibleMode);
        Assert.False(fixture.Service.Applied.InvisibleMode);
    });

    [Fact]
    public void TranslationModelsAreGroupedAndSelectionSurvivesHardwareRefresh() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        Assert.Equal(TranslationModelCatalog.All.Length, window.TranslationModelCombo.Items.Count);
        Assert.Equal(2, window.TranslationModelCombo.Items.Groups!.Count);
        foreach (var model in TranslationModelCatalog.All)
        {
            window.TranslationModelCombo.SelectedValue = model.Id;
            Assert.Equal(model.Id, window.ReadSettingsFromUi().TranslationModelId);
            Assert.Equal(model.Id, window.TranslationStore.Profile.Id);
            Assert.Contains(model.DisplayName, window.TranslationModelHint.Text);
        }
        window.TranslationHardwareSnapshot = new TranslationHardware(16, 8, 8, "GPU");
        window.RefreshTranslationModelDetails();
        Assert.Equal("gemma4-31b", window.ReadSettingsFromUi().TranslationModelId);
        Assert.Single(window.TranslationModelCombo.Items.Cast<object>().Where(x => x.ToString()!.Contains(Loc.Get("translation.recommended"))));
    });

    [Fact]
    public void AdvancedTranslationControlsClampPersistAndResetOnlyAdvancedValues() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.EnableTranslationCheck.IsChecked = true;
        var inputs = window.TranslationAdvancedInputs;
        Assert.Equal(13, inputs.Count);
        inputs["GpuLayers"].Input.Text = "-10";
        inputs["CacheEntries"].Input.Text = "300";
        inputs["TimeoutSeconds"].Input.Text = "invalid";
        var snapshot = window.ReadSettingsFromUi();
        Assert.Equal(0, snapshot.TranslationGpuLayers);
        Assert.Equal(300, snapshot.TranslationCacheEntries);
        Assert.Equal(90, snapshot.TranslationTimeoutSeconds);
        window.ApplyPreview(snapshot);
        Assert.Equal("300", inputs["CacheEntries"].Input.Text);
        window.TranslationAdvancedReset.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        snapshot = window.ReadSettingsFromUi();
        Assert.True(snapshot.EnableLiveTranslation);
        Assert.Equal(TranslationOptions.From(new NotchSettings()), TranslationOptions.From(snapshot));
    });


    [Fact]
    public void InstalledModelKeepsAVisibleConfirmationAndUpdatesUsageHint() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.PresentTranslationModelAvailability(true);
        Assert.Equal(Visibility.Visible, window.TranslationReadyCard.Visibility);
        Assert.Equal(Loc.Get("translation.installComplete"), window.TranslationReadyTitle.Text);
        Assert.Equal(Visibility.Collapsed, window.TranslationDownloadButton.Visibility);
        Assert.Equal(Visibility.Collapsed, window.TranslationModelStatus.Visibility);
        Assert.Equal(Loc.Get("translation.readyEnableHint"), window.TranslationReadyHint.Text);
        window.EnableTranslationCheck.IsChecked = true;
        Assert.True(window.ReadSettingsFromUi().EnableLiveTranslation);
        Assert.Equal(Loc.Get("translation.readyManualHint"), window.TranslationReadyHint.Text);
        window.AutoTranslationCheck.IsChecked = true;
        Assert.Equal(Loc.Get("translation.readyAutoHint"), window.TranslationReadyHint.Text);
        window.PresentTranslationModelAvailability(true); // refresh preserves confirmation
        Assert.Equal(Visibility.Visible, window.TranslationReadyCard.Visibility);
        window.PresentTranslationModelAvailability(false);
        Assert.Equal(Visibility.Collapsed, window.TranslationReadyCard.Visibility);
        Assert.Equal(Visibility.Visible, window.TranslationDownloadButton.Visibility);
    });

    [Fact]
    public void DownloadCaptionAndPercentageUseTheSameRoundingAndAppPalette() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.ShowTranslationDownloadProgress(new(TranslationDownloadStage.Downloading, 321_600_000, 2_500_000_000));
        Assert.Equal("12%", window.TranslationProgressPercent.Text);
        Assert.Equal(Loc.Get("translation.downloadingTitle"), window.TranslationProgressCaption.Text);
        Assert.Equal(Loc.Get("translation.downloading", 12), window.TranslationModelStatus.Text);
        Assert.Same(window.Resources["SurfaceBrush"], window.TranslationProgressCard.Background);
        Assert.Same(window.FindResource("AccentBrush"), window.TranslationModelProgress.Foreground);
        Assert.Same(window.Resources["TrackBg"], window.TranslationModelProgress.Background);
    });

    [Theory]
    [InlineData("http", "translation.downloadHttpError")]
    [InlineData("network", "translation.downloadConnectionError")]
    [InlineData("access", "translation.modelAccessDenied")]
    [InlineData("io", "translation.modelIoFailed")]
    [InlineData("unexpected", "translation.installUnexpected")]
    public void ModelInstallationErrorsExplainTheActualFailureCategory(string category, string key) => SharedStaTestRunner.RunAsync(async _ =>
    {
        using var fixture = new Fixture();
        fixture.Window.EnableTranslationCheck.IsChecked = true;
        Exception error = category switch
        {
            "http" => new System.Net.Http.HttpRequestException("message must not be shown", null, System.Net.HttpStatusCode.Forbidden),
            "network" => new System.Net.Http.HttpRequestException("message must not be shown"),
            "access" => new UnauthorizedAccessException("private path"),
            "io" => new System.IO.IOException("private path"),
            _ => new NullReferenceException("internal details")
        };
        await fixture.Window.RunTranslationModelActionAsync(_ => throw error);
        Assert.Equal(category == "http" ? Loc.Get(key, 403) : Loc.Get(key), fixture.Window.TranslationModelStatus.Text);
        Assert.Equal(Visibility.Collapsed, fixture.Window.TranslationProgressCard.Visibility);
        Assert.True(fixture.Window.TranslationImportButton.IsEnabled);
    });

    [Fact]
    public void ModelDownloadShowsFeedbackBeforeNetworkRepliesAndStopsAnimationOnCancel() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool reducedMotion = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        using var fixture = new Fixture();
        var window = fixture.Window;
        var card = window.TranslationProgressCard;
        window.EnableTranslationCheck.IsChecked = true;
        var parent = (Panel)card.Parent;
        int index = parent.Children.IndexOf(card);
        parent.Children.Remove(card);
        var host = new BackgroundWindow { Width = 480, Height = 150, Content = card };
        host.Show();
        Task? download = null;
        try
        {
            download = window.RunTranslationModelActionAsync(token => Task.Delay(Timeout.Infinite, token), "translation.connecting");
            Assert.Equal(Visibility.Visible, card.Visibility);
            Assert.Equal(Loc.Get("translation.connecting"), window.TranslationProgressCaption.Text);
            Assert.Equal(Loc.Get("translation.cancel"), window.TranslationDownloadButton.Content);
            Assert.False(window.TranslationImportButton.IsEnabled);
            await WpfFrameWaiter.UntilAsync(() => window.TranslationProgressPulse.IsVisible, "download connecting animation", ct);
            Assert.True(window.TranslationPulseOffset.HasAnimatedProperties);
            window.ShowTranslationDownloadProgress(new(TranslationDownloadStage.Downloading, 1_000_000_000, 2_500_000_000, 10_000_000));
            Assert.Equal("40%", window.TranslationProgressPercent.Text);
            Assert.Contains("1.00 GB / 2.50 GB", window.TranslationProgressDetail.Text);
            Assert.Contains("10.0 MB/s", window.TranslationProgressDetail.Text);
            Assert.Equal(Visibility.Collapsed, window.TranslationProgressPulse.Visibility);
            await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.TranslationModelProgress.Value - 40) < .01, "animated download percentage", ct);
            window.TranslationModelProgress.ApplyTemplate();
            window.TranslationModelProgress.UpdateLayout();
            var fill = (FrameworkElement)window.TranslationModelProgress.Template.FindName("PART_Indicator", window.TranslationModelProgress);
            Assert.InRange(fill.ActualWidth / window.TranslationModelProgress.ActualWidth, .39, .41);
            window.ShowTranslationDownloadProgress(new(TranslationDownloadStage.Verifying, 2_500_000_000, 2_500_000_000));
            Assert.Equal(Loc.Get("translation.verifying"), window.TranslationProgressCaption.Text);
            Assert.Equal(Visibility.Visible, window.TranslationProgressPulse.Visibility);
            AnimationConfig.SetReduceMotion(true);
            await WpfFrameWaiter.UntilAsync(() => !window.TranslationPulseOffset.HasAnimatedProperties, "reduced motion stops download sweep", ct);
            window.TranslationDownloadButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            await download;
            Assert.Equal(Visibility.Collapsed, card.Visibility);
            Assert.Equal(Loc.Get("translation.downloadCancelled"), window.TranslationModelStatus.Text);
            Assert.True(window.TranslationImportButton.IsEnabled);
            Assert.False(window.TranslationPulseOffset.HasAnimatedProperties);
            await window.RunTranslationModelActionAsync(_ =>
            {
                window.TranslationModelChanged();
                throw new TranslationException("translation.downloadTimeout");
            });
            await window.Dispatcher.InvokeAsync(() => { });
            Assert.Equal(Loc.Get("translation.downloadTimeout"), window.TranslationModelStatus.Text);
        }
        finally
        {
            if (download is { IsCompleted: false })
            {
                window.TranslationDownloadButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
                await download;
            }
            host.Content = null;
            host.Close();
            parent.Children.Insert(index, card);
            AnimationConfig.SetReduceMotion(reducedMotion);
        }
    });

    [Theory]
    [InlineData("EnableBlurEffectsCheck", nameof(NotchSettings.EnableBlurEffects))]
    [InlineData("MediaArtBackgroundCheck", nameof(NotchSettings.ShowMediaArtBackground))]
    [InlineData("EnableSubjectBlurCheck", nameof(NotchSettings.EnableSubjectBlur))]
    [InlineData("EnableSmartCropCheck", nameof(NotchSettings.EnableSmartCrop))]
    [InlineData("EnableSpotifyLyricsCheck", nameof(NotchSettings.EnableSpotifyLyrics))]
    [InlineData("BrightenDarkLyricsBackgroundCheck", nameof(NotchSettings.BrightenDarkLyricsBackground))]
    [InlineData("EnableYouTubeSubtitlesCheck", nameof(NotchSettings.EnableYouTubeSubtitles))]
    [InlineData("IgnoreYouTubeAutoSubtitlesCheck", nameof(NotchSettings.IgnoreYouTubeAutoSubtitles))]
    [InlineData("DynamicIslandModeCheck", nameof(NotchSettings.EnableDynamicIslandMode))]
    [InlineData("AutoAnimationFpsCheck", nameof(NotchSettings.AutoAnimationFps))]
    [InlineData("HoverExpandCheck", nameof(NotchSettings.EnableHoverExpand))]
    [InlineData("DisableMouseLeaveAutoCloseCheck", nameof(NotchSettings.DisableMouseLeaveAutoClose))]
    [InlineData("KeepMediaPinnedCheck", nameof(NotchSettings.KeepMediaPinnedOnTrackChange))]
    [InlineData("ReopenLastViewCheck", nameof(NotchSettings.ReopenLastViewOnExpand))]
    [InlineData("AllowNotchDraggingCheck", nameof(NotchSettings.AllowNotchDragging))]
    [InlineData("StayBehindWindowsCheck", nameof(NotchSettings.StayBehindWindows))]
    [InlineData("HelloGreetingCheck", nameof(NotchSettings.EnableHelloGreeting))]
    [InlineData("HideOnExclusiveFullscreenCheck", nameof(NotchSettings.HideOnExclusiveFullscreen))]
    [InlineData("HideOnWindowedFullscreenCheck", nameof(NotchSettings.HideOnWindowedFullscreen))]
    [InlineData("IdleAutoHideCheck", nameof(NotchSettings.EnableIdleAutoHide))]
    [InlineData("MusicNotifyCheck", nameof(NotchSettings.ShowMusicNotifications))]
    [InlineData("SystemNotifyCheck", nameof(NotchSettings.ShowSystemNotifications))]
    [InlineData("HideCameraCheck", nameof(NotchSettings.HideCamera))]
    [InlineData("TrayTextCheck", nameof(NotchSettings.ClipboardCaptureText))]
    [InlineData("TrayImagesCheck", nameof(NotchSettings.ClipboardCaptureImages))]
    [InlineData("TrayFilesCheck", nameof(NotchSettings.ClipboardCaptureFiles))]
    [InlineData("TraySensitiveCheck", nameof(NotchSettings.ClipboardAutoDeleteSensitive))]
    [InlineData("ShowBatteryCheck", nameof(NotchSettings.ShowBatteryIndicator))]
    [InlineData("EnableWeatherCheck", nameof(NotchSettings.EnableWeather))]
    [InlineData("AutoCheckUpdatesCheck", nameof(NotchSettings.AutoCheckUpdates))]
    [InlineData("EnableOnlineArtworkCheck", nameof(NotchSettings.EnableOnlineArtworkLookup))]
    [InlineData("EnableOnlineLyricsCheck", nameof(NotchSettings.EnableOnlineLyrics))]
    [InlineData("EnablePrivacyIndicatorsCheck", nameof(NotchSettings.EnablePrivacyIndicators))]
    [InlineData("EnableBrowserUrlInspectionCheck", nameof(NotchSettings.EnableBrowserUrlInspection))]
    [InlineData("EnableDiagnosticLoggingCheck", nameof(NotchSettings.EnableDiagnosticLogging))]
    [InlineData("EnableSpotlightHistoryCheck", nameof(NotchSettings.EnableSpotlightHistory))]
    [InlineData("EnableTranslationCheck", nameof(NotchSettings.EnableLiveTranslation))]
    [InlineData("AutoTranslationCheck", nameof(NotchSettings.AutoLiveTranslation))]
    public void ToggleValuesRoundTripThroughPreviewAndPersistence(string controlName, string settingName) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool Read(NotchSettings settings) => settingName switch
        {
            nameof(NotchSettings.EnableBlurEffects) => settings.EnableBlurEffects,
            nameof(NotchSettings.ShowMediaArtBackground) => settings.ShowMediaArtBackground,
            nameof(NotchSettings.EnableSubjectBlur) => settings.EnableSubjectBlur,
            nameof(NotchSettings.EnableSmartCrop) => settings.EnableSmartCrop,
            nameof(NotchSettings.EnableSpotifyLyrics) => settings.EnableSpotifyLyrics,
            nameof(NotchSettings.BrightenDarkLyricsBackground) => settings.BrightenDarkLyricsBackground,
            nameof(NotchSettings.EnableYouTubeSubtitles) => settings.EnableYouTubeSubtitles,
            nameof(NotchSettings.IgnoreYouTubeAutoSubtitles) => settings.IgnoreYouTubeAutoSubtitles,
            nameof(NotchSettings.EnableDynamicIslandMode) => settings.EnableDynamicIslandMode,
            nameof(NotchSettings.AutoAnimationFps) => settings.AutoAnimationFps,
            nameof(NotchSettings.EnableHoverExpand) => settings.EnableHoverExpand,
            nameof(NotchSettings.DisableMouseLeaveAutoClose) => settings.DisableMouseLeaveAutoClose,
            nameof(NotchSettings.KeepMediaPinnedOnTrackChange) => settings.KeepMediaPinnedOnTrackChange,
            nameof(NotchSettings.ReopenLastViewOnExpand) => settings.ReopenLastViewOnExpand,
            nameof(NotchSettings.AllowNotchDragging) => settings.AllowNotchDragging,
            nameof(NotchSettings.StayBehindWindows) => settings.StayBehindWindows,
            nameof(NotchSettings.EnableHelloGreeting) => settings.EnableHelloGreeting,
            nameof(NotchSettings.HideOnExclusiveFullscreen) => settings.HideOnExclusiveFullscreen,
            nameof(NotchSettings.HideOnWindowedFullscreen) => settings.HideOnWindowedFullscreen,
            nameof(NotchSettings.EnableIdleAutoHide) => settings.EnableIdleAutoHide,
            nameof(NotchSettings.ShowMusicNotifications) => settings.ShowMusicNotifications,
            nameof(NotchSettings.ShowSystemNotifications) => settings.ShowSystemNotifications,
            nameof(NotchSettings.HideCamera) => settings.HideCamera,
            nameof(NotchSettings.ClipboardCaptureText) => settings.ClipboardCaptureText,
            nameof(NotchSettings.ClipboardCaptureImages) => settings.ClipboardCaptureImages,
            nameof(NotchSettings.ClipboardCaptureFiles) => settings.ClipboardCaptureFiles,
            nameof(NotchSettings.ClipboardAutoDeleteSensitive) => settings.ClipboardAutoDeleteSensitive,
            nameof(NotchSettings.ShowBatteryIndicator) => settings.ShowBatteryIndicator,
            nameof(NotchSettings.EnableWeather) => settings.EnableWeather,
            nameof(NotchSettings.AutoCheckUpdates) => settings.AutoCheckUpdates,
            nameof(NotchSettings.EnableOnlineArtworkLookup) => settings.EnableOnlineArtworkLookup,
            nameof(NotchSettings.EnableOnlineLyrics) => settings.EnableOnlineLyrics,
            nameof(NotchSettings.EnablePrivacyIndicators) => settings.EnablePrivacyIndicators,
            nameof(NotchSettings.EnableBrowserUrlInspection) => settings.EnableBrowserUrlInspection,
            nameof(NotchSettings.EnableDiagnosticLogging) => settings.EnableDiagnosticLogging,
            nameof(NotchSettings.EnableSpotlightHistory) => settings.EnableSpotlightHistory,
            nameof(NotchSettings.EnableLiveTranslation) => settings.EnableLiveTranslation,
            nameof(NotchSettings.AutoLiveTranslation) => settings.AutoLiveTranslation,
            _ => throw new ArgumentOutOfRangeException(nameof(settingName))
        };
        using var fixture = new Fixture();
        var toggle = Assert.IsAssignableFrom<ToggleButton>(fixture.Window.FindName(controlName));
        foreach (bool enabled in new[] { false, true, false })
        {
            toggle.IsChecked = enabled;
            var snapshot = fixture.Window.ReadSettingsFromUi();
            Assert.Equal(enabled, Read(snapshot));
            fixture.Window.ApplyPreview(snapshot);
            await fixture.Window.SaveAsync(snapshot, ct);
            Assert.Equal(enabled, Read(fixture.Service.Applied!));
        }
    });

    [Theory]
    [InlineData("WidthSlider", nameof(NotchSettings.Width), 350, 350)]
    [InlineData("HeightSlider", nameof(NotchSettings.Height), 48, 48)]
    [InlineData("RadiusSlider", nameof(NotchSettings.CornerRadius), 18, 18)]
    [InlineData("DynamicIslandWidthSlider", nameof(NotchSettings.DynamicIslandWidth), 250, 250)]
    [InlineData("DynamicIslandHeightSlider", nameof(NotchSettings.DynamicIslandHeight), 48, 48)]
    [InlineData("OpacitySlider", nameof(NotchSettings.Opacity), 70, 0.7)]
    [InlineData("BlurBrightnessSlider", nameof(NotchSettings.MediaBlurBrightnessBoost), 150, 1.5)]
    [InlineData("BlurDarkOverlaySlider", nameof(NotchSettings.MediaBlurDarkOverlay), 35, 0.35)]
    [InlineData("SpotifyCanvasBrightnessSlider", nameof(NotchSettings.SpotifyCanvasBrightness), 60, 0.6)]
    [InlineData("AnimationFpsSlider", nameof(NotchSettings.AnimationFps), 60, 60)]
    [InlineData("HoverDelaySlider", nameof(NotchSettings.HoverExpandDelay), 500, 500)]
    [InlineData("IdleAutoHideDelaySlider", nameof(NotchSettings.IdleAutoHideDelay), 5, 5000)]
    [InlineData("IdleAutoHideDelaySlider", nameof(NotchSettings.IdleAutoHideDelay), 0.5, 500)]
    [InlineData("IdleAutoHideDelaySlider", nameof(NotchSettings.IdleAutoHideDelay), 0.3, 300)]
    [InlineData("IdleAutoHideDelaySlider", nameof(NotchSettings.IdleAutoHideDelay), 0.1, 100)]
    [InlineData("TrayDelaySlider", nameof(NotchSettings.ClipboardCaptureDelay), 700, 700)]
    public void SlidersConvertDisplayUnitsToSettings(string controlName, string settingName, double value, double expected) => SharedStaTestRunner.Run(() =>
    {
        double Read(NotchSettings settings) => settingName switch
        {
            nameof(NotchSettings.Width) => settings.Width,
            nameof(NotchSettings.Height) => settings.Height,
            nameof(NotchSettings.CornerRadius) => settings.CornerRadius,
            nameof(NotchSettings.DynamicIslandWidth) => settings.DynamicIslandWidth,
            nameof(NotchSettings.DynamicIslandHeight) => settings.DynamicIslandHeight,
            nameof(NotchSettings.Opacity) => settings.Opacity,
            nameof(NotchSettings.MediaBlurBrightnessBoost) => settings.MediaBlurBrightnessBoost,
            nameof(NotchSettings.MediaBlurDarkOverlay) => settings.MediaBlurDarkOverlay,
            nameof(NotchSettings.SpotifyCanvasBrightness) => settings.SpotifyCanvasBrightness,
            nameof(NotchSettings.AnimationFps) => settings.AnimationFps,
            nameof(NotchSettings.HoverExpandDelay) => settings.HoverExpandDelay,
            nameof(NotchSettings.IdleAutoHideDelay) => settings.IdleAutoHideDelay,
            nameof(NotchSettings.ClipboardCaptureDelay) => settings.ClipboardCaptureDelay,
            _ => throw new ArgumentOutOfRangeException(nameof(settingName))
        };
        using var fixture = new Fixture();
        Assert.IsAssignableFrom<RangeBase>(fixture.Window.FindName(controlName)).Value = value;
        var snapshot = fixture.Window.ReadSettingsFromUi();
        Assert.Equal(expected, Read(snapshot), 5);
        fixture.Window.ApplyPreview(snapshot);
        Assert.Equal(value, Assert.IsAssignableFrom<RangeBase>(fixture.Window.FindName(controlName)).Value);
    });

    [Theory]
    [InlineData("WidgetCombo", nameof(NotchSettings.ExpandedWidget))]
    [InlineData("IdleWidgetCombo", nameof(NotchSettings.IdleWidget))]
    [InlineData("ClockPageStyleCombo", nameof(NotchSettings.ClockPageStyle))]
    public void EveryWidgetOptionSurvivesPreviewAndLocalization(string controlName, string settingName) => SharedStaTestRunner.Run(() =>
    {
        string Read(NotchSettings settings) => settingName switch
        {
            nameof(NotchSettings.ExpandedWidget) => settings.ExpandedWidget,
            nameof(NotchSettings.IdleWidget) => settings.IdleWidget,
            nameof(NotchSettings.ClockPageStyle) => settings.ClockPageStyle,
            _ => throw new ArgumentOutOfRangeException(nameof(settingName))
        };
        using var fixture = new Fixture();
        var combo = Assert.IsAssignableFrom<ComboBox>(fixture.Window.FindName(controlName));
        var tags = combo.Items.Cast<ComboBoxItem>().Select(item => (string)item.Tag).ToArray();
        foreach (string tag in tags)
        {
            combo.SelectedItem = combo.Items.Cast<ComboBoxItem>().Single(item => (string)item.Tag == tag);
            var snapshot = fixture.Window.ReadSettingsFromUi();
            Assert.Equal(tag, Read(snapshot));
            fixture.Window.ApplyPreview(snapshot);
            if (controlName == "WidgetCombo") fixture.Window.RepopulateWidgetComboPreservingSelection();
            else if (controlName == "IdleWidgetCombo") fixture.Window.ApplyLocalization();
            else fixture.Window.RepopulateClockPageStyleComboPreservingSelection();
            Assert.Equal(tag, Assert.IsType<ComboBoxItem>(combo.SelectedItem).Tag);
        }
    });

    [Fact]
    public void FeatureTogglesUpdateDependentControls() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        foreach (bool enabled in new[] { false, true })
        {
            window.EnableSpotifyLyricsCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.BlurDarkOverlaySlider.IsEnabled);
            window.EnableYouTubeSubtitlesCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.IgnoreYouTubeAutoSubtitlesCheck.IsEnabled);
            window.EnableBlurEffectsCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.BlurBrightnessSlider.IsEnabled);
            window.HoverExpandCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.HoverDelaySlider.IsEnabled);
            window.IdleAutoHideCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.IdleAutoHideDelaySlider.IsEnabled);
            window.EnableWeatherCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.ManualCityTextBox.IsEnabled);
            window.DynamicIslandModeCheck.IsChecked = enabled;
            Assert.Equal(enabled, window.DynamicIslandWidthSlider.IsEnabled);
            Assert.Equal(enabled, window.DynamicIslandHeightSlider.IsEnabled);
        }
        window.AutoAnimationFpsCheck.IsChecked = true;
        Assert.False(window.AnimationFpsSlider.IsEnabled);
        window.AutoAnimationFpsCheck.IsChecked = false;
        Assert.True(window.AnimationFpsSlider.IsEnabled);
    });

    [Theory]
    [InlineData("Appearance", "DynamicIslandModeCheck", "DynamicIslandWidthSlider", .4, true)]
    [InlineData("Appearance", "DynamicIslandModeCheck", "DynamicIslandHeightSlider", .4, true)]
    [InlineData("Appearance", "EnableSpotifyLyricsCheck", "LyricsProviderPanel", .45, true)]
    [InlineData("Appearance", "EnableSpotifyLyricsCheck", "BlurDarkOverlaySlider", .45, true)]
    [InlineData("Appearance", "EnableSpotifyCanvasCheck", "SpotifyCanvasBrightnessSlider", .45, true)]
    [InlineData("Appearance", "EnableYouTubeSubtitlesCheck", "SubtitlePriorityRow", .45, true)]
    [InlineData("Appearance", "EnableBlurEffectsCheck", "SubjectBlurRow", .45, true)]
    [InlineData("Behavior", "HoverExpandCheck", "HoverDelaySlider", .4, true)]
    [InlineData("Behavior", "IdleAutoHideCheck", "IdleAutoHideDelaySlider", .4, true)]
    [InlineData("Behavior", "SystemNotifyCheck", "AutoDismissNotifyCheck", .4, true)]
    [InlineData("Behavior", "AutoDismissNotifyCheck", "NotificationDurationSlider", .4, true)]
    [InlineData("System", "EnableWeatherCheck", "ManualCityTextBox", .45, true)]
    [InlineData("Performance", "AutoAnimationFpsCheck", "AnimationFpsSlider", .4, false)]
    [InlineData("Privacy", "LocalOnlyModeCheck", "PrivacyNetworkSection", .35, false)]
    [InlineData("Skins", "EnableShadowCheck", "GlassShadowOpacitySlider", .4, true)]
    [InlineData("Skins", "EnableShadowCheck", "GlassShadowSpreadSlider", .4, true)]
    [InlineData("FileTray", "TrayTextCheck", "TrayDelayRow", .4, true)]
    public void DependentOptionsKeepTheirLatestStateWhenMotionIsInterrupted(
        string section, string toggleName, string optionName, double dimmedOpacity, bool checkedWhenEnabled) => SharedStaTestRunner.RunAsync(async () =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.EnableSpotifyLyricsCheck.IsChecked = true;
            window.SystemNotifyCheck.IsChecked = true;
            if (section == "Skins")
            {
                window.DynamicIslandModeCheck.IsChecked = true;
                window.SkinCombo.SelectedIndex = 1;
            }
            window.TrayImagesCheck.IsChecked = false;
            window.TrayFilesCheck.IsChecked = false;
            var toggle = Assert.IsType<CheckBox>(window.FindName(toggleName));
            var option = Assert.IsAssignableFrom<UIElement>(window.FindName(optionName));
            window.Show();
            window.NavigateToSection(section);
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            foreach (bool reducedMotion in new[] { false, true })
            {
                AnimationConfig.SetReduceMotion(reducedMotion);
                foreach (bool enabled in new[] { false, true, false, true })
                {
                    if (ReferenceEquals(toggle, window.EnableSpotifyCanvasCheck))
                        window.SetSpotifyCanvasOptIn(enabled, () => true);
                    else
                        toggle.IsChecked = enabled == checkedWhenEnabled;
                    // A reveal can replace the toggle's fade before it completes.
                    window.ApplyProgressiveBlurCascade([option], 80, -1, false, 60);
                    window.ResetProgressiveBlurElements(false);
                    Assert.Equal(enabled, option.IsEnabled);
                    Assert.Equal(enabled ? 1 : dimmedOpacity, option.Opacity);
                }
                window.NavigateToSection("Devices");
                window.NavigateToSection(section);
                window.ResetProgressiveBlurElements(false);
                Assert.Equal(1, option.Opacity);
            }
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void StyledFeatureGroupsKeepDimmingAcrossViewsAndSearch(bool reducedMotion) => SharedStaTestRunner.RunAsync(async () =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        var appearance = AiUsageAppearance.Current;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.EnableTranslationCheck.IsChecked = true;
            window.Show();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            foreach (var (section, group, setEnabled) in new (string, StackPanel, Action<bool>)[]
            {
                ("Spotlight", window.SpotlightOptions, enabled => window.EnableSpotlightCheck.IsChecked = enabled),
                ("Translation", window.CurrencyOptions, enabled => window.CurrencyConversionCheck.IsChecked = enabled),
                ("AiUsage", window.AiUsageCustomColorsPanel, enabled =>
                {
                    if (enabled) window.AiUsageCustomColorsChoice.IsChecked = true;
                    else window.AiUsageStatusColorsChoice.IsChecked = true;
                })
            })
            {
                window.NavigateToSection(section);
                foreach (bool enabled in new[] { false, true, false, true })
                {
                    setEnabled(enabled);
                    window.ApplyProgressiveBlurCascade([group], 80, -1, false, 60);
                    window.ResetProgressiveBlurElements(false);
                    Assert.Equal(enabled, group.IsEnabled);
                    Assert.Equal(enabled ? 1 : .45, group.Opacity);
                }
                window.ExecuteSearch("color");
                window.ExitSearchMode();
                window.NavigateToSection("Devices");
                window.NavigateToSection(section);
                window.ResetProgressiveBlurElements(false);
                Assert.Equal(1, group.Opacity);
                setEnabled(false);
                Assert.Equal(.45, group.Opacity);
            }
        }
        finally { AiUsageAppearance.Apply(appearance); AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void ReopenedSettingsRowsStayVisibleWhenTheirFadeIsReplaced() => SharedStaTestRunner.RunAsync(async () =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            window.NavigateToSection("Advanced");
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            window.AnimateCollapsibleRow(window.YouTubeApiKeyRow, false, false);
            window.YouTubeApiCheck.IsChecked = true;
            window.ApplyProgressiveBlurCascade([window.YouTubeApiKeyRow], 80, -1, false, 60);
            window.ResetProgressiveBlurElements(false);
            Assert.Equal(Visibility.Visible, window.YouTubeApiKeyRow.Visibility);
            Assert.Equal(1, window.YouTubeApiKeyRow.Opacity);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void SearchShowsMatchesAndEmptyStateThenRestoresTheSettingsRows() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.SettingsSearchBox.Text = "width";
        await WpfFrameWaiter.UntilAsync(() => window.SearchResultsStack.Children.Count > 0, "settings width search", ct);
        Assert.Equal(Visibility.Collapsed, window.SearchPlaceholder.Visibility);
        Assert.Equal(Visibility.Collapsed, window.SearchingEmptyState.Visibility);
        Assert.NotNull(window.WidthSlider.Parent);
        window.SettingsSearchBox.Text = "zzzzzz-no-setting-12345";
        await WpfFrameWaiter.UntilAsync(() => window.SearchingEmptyState.Visibility == Visibility.Visible, "empty settings search", ct);
        Assert.Empty(window.SearchResultsStack.Children);
        Assert.Contains("zzzzzz-no-setting-12345", window.SearchingEmptyQuery.Text);
        window.SettingsSearchBox.Clear();
        Assert.Empty(window.SearchResultsStack.Children);
        Assert.NotNull(window.WidthSlider.Parent);
        Assert.False(window.IsSearchMode);
        Assert.Equal(Visibility.Visible, window.SearchPlaceholder.Visibility);
        window.SettingsSearchBox.Text = "opacity";
        await WpfFrameWaiter.UntilAsync(() => window.SearchResultsStack.Children.Count > 0, "a second settings search", ct);
        window.SearchingClearButton_Click(window.SearchingClearButton, new RoutedEventArgs());
        Assert.Equal("", window.SettingsSearchBox.Text);
        Assert.False(window.IsSearchMode);
    });

    [Fact]
    public void LanguageChangeUpdatesLabelsWithoutLosingWidgetChoices() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        NotchSettings? previewed = null;
        window.SettingsChanged += (_, s) => previewed = s;
        window.WidgetCombo.SelectedIndex = 2;
        foreach (string language in new[] { "vi", "ja", "en" })
        {
            window.LanguageCombo.SelectedItem = window.LanguageCombo.Items.Cast<ComboBoxItem>().Single(item => (string)item.Tag == language);
            await WpfFrameWaiter.UntilAsync(() => window.WidthLabel.Text == Loc.Get("settings.width") && previewed?.Language == language, "localized width label", ct);
            Assert.Equal(language, window.ReadSettingsFromUi().Language);
            Assert.Equal("wordclock", window.ReadSettingsFromUi().ExpandedWidget);
            Assert.Equal(Loc.Get("settings.windowTitle"), window.Title);
            Assert.Equal(language, previewed!.Language);
            Assert.Null(fixture.Service.Applied);
        }
    });

    [Theory]
    [InlineData("", "")]
    [InlineData("short", "settings.youtubeApi.statusTooShort")]
    [InlineData("wrong", "settings.youtubeApi.statusMustStart")]
    [InlineData("valid", "settings.youtubeApi.statusValid")]
    [InlineData("long", "settings.youtubeApi.statusUnexpectedLength")]
    public void ApiKeyValidationAndVisibilityKeepTheTwoEditorsInSync(string shape, string statusKey) => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        string value = shape switch
        {
            "wrong" => new string('x', 39),
            "valid" => "AIza" + new string('x', 35),
            "long" => "AIza" + new string('x', 50),
            _ => shape
        };
        window.YouTubeApiKeyPasswordBox.Password = value;
        Assert.Equal(statusKey == "" ? "" : Loc.Get(statusKey), window.YouTubeApiKeyStatus.Text);
        window.ToggleKeyVisibility_Click(window, new RoutedEventArgs());
        Assert.Equal(Visibility.Visible, window.YouTubeApiKeyTextBox.Visibility);
        Assert.Equal(value, window.YouTubeApiKeyTextBox.Text);
        window.YouTubeApiKeyTextBox.Text = value + "x";
        Assert.Equal(value + "x", window.YouTubeApiKeyPasswordBox.Password);
        window.ToggleKeyVisibility_Click(window, new RoutedEventArgs());
        Assert.Equal(Visibility.Collapsed, window.YouTubeApiKeyTextBox.Visibility);
        Assert.Equal(value + "x", window.ReadSettingsFromUi().YouTubeApiKey);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void NavigationHoverPreservesSelectionAndReturnsToRestAfterRapidMoves(bool reducedMotion) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            await WpfFrameWaiter.UntilAsync(() => window.IsLoaded && window.NavPanel.Opacity >= .999,
                "settings window loads before pointer hover", ct);
            var row = (StackPanel)window.NavAppearance.Child;
            var pointer = new MouseEventArgs(Mouse.PrimaryDevice, Environment.TickCount);
            window.NavButton_MouseEnter(window.NavAppearance, pointer);
            await WpfFrameWaiter.UntilAsync(() => window.NavActiveHoverOverlay.Opacity >= .099,
                "selected settings pill lights up on hover", ct);
            Assert.Same(window.FindResource("AccentForegroundBrush"), window.NavAppearanceText.Foreground);
            Assert.Same(window.FindResource("AccentBrush"), window.NavActiveIndicator.Background);
            Assert.False(window.NavActiveHoverOverlay.IsHitTestVisible);
            bool motion = !reducedMotion && SystemParameters.ClientAreaAnimation;
            Assert.Equal(0, row.RenderTransform.Value.OffsetX);
            Assert.Equal(1, row.Children[0].RenderTransform.Value.M11, 3);

            window.NavButton_MouseEnter(window.NavSkins, pointer);
            await WpfFrameWaiter.UntilAsync(() => window.NavHoverIndicator.Opacity == 1,
                "unselected settings row reveals its hover surface", ct);
            Assert.Same(window.FindResource("AccentNavHoverBrush"), window.NavHoverIndicator.Background);
            Assert.Equal(new Thickness(0), window.NavHoverIndicator.BorderThickness);
            Assert.Null(window.NavHoverIndicator.BorderBrush);
            double displayedY = window.NavHoverIndicatorTranslate.Y;
            window.NavSkins.RaiseEvent(new MouseEventArgs(Mouse.PrimaryDevice, Environment.TickCount) { RoutedEvent = Mouse.MouseLeaveEvent });
            Assert.Equal("Skins", window.HoveredSection);
            Assert.True(window.NavHoverIndicator.Opacity > .99);
            window.NavButton_MouseEnter(window.NavPrivacy, pointer);
            if (motion) Assert.Equal(displayedY, window.NavHoverIndicatorTranslate.Y, 3);

            window.NavButton_MouseEnter(window.NavBehavior, pointer);
            window.NavigateToSection("Behavior");
            await WpfFrameWaiter.UntilAsync(() => window.NavActiveHoverOverlay.Opacity >= .099,
                "newly selected settings pill keeps its hover feedback", ct);
            Assert.Same(window.FindResource("AccentForegroundBrush"), window.NavBehaviorText.Foreground);
            window.NavItemsHost_MouseLeave(window.NavItemsHost, pointer);
            var nextRow = (StackPanel)window.NavBehavior.Child;
            await WpfFrameWaiter.UntilAsync(() => window.NavActiveHoverOverlay.Opacity == 0 && window.NavHoverIndicator.Opacity == 0 &&
                nextRow.RenderTransform.Value.OffsetX == 0 && nextRow.Children[0].RenderTransform.Value.M11 == 1,
                "settings hover fully clears after leaving the navigation", ct);
            Assert.Same(window.FindResource("AccentForegroundBrush"), window.NavBehaviorText.Foreground);
            Assert.Equal("Behavior", window.ActiveSection);
            Assert.False(window.NavHover.IsAnimating);

            window.NavButton_MouseEnter(window.NavPrivacy, pointer);
            window.Hide();
            Assert.Equal(0, window.NavHoverIndicator.Opacity);
            Assert.False(window.NavHover.IsAnimating);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void SidebarHoverRetainsItsMomentumAcrossGapsAndWhenReenteringDuringFadeOut() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            await WpfFrameWaiter.UntilAsync(() => window.IsLoaded && window.NavPanel.Opacity >= .999,
                "sidebar loads before testing continuous hover", ct);
            if (!SystemParameters.ClientAreaAnimation) return;
            var pointer = new MouseEventArgs(Mouse.PrimaryDevice, Environment.TickCount);
            window.NavButton_MouseEnter(window.NavSkins, pointer);
            window.NavHover.Advance(.1);
            window.NavButton_MouseEnter(window.NavSpotlight, pointer);
            window.NavHover.Advance(.016);
            var moving = window.NavHover.State;
            Assert.True(moving.YVelocity > 0);
            window.NavSpotlight.RaiseEvent(new MouseEventArgs(Mouse.PrimaryDevice, Environment.TickCount) { RoutedEvent = Mouse.MouseLeaveEvent });
            Assert.Equal("Spotlight", window.HoveredSection);
            Assert.Equal(moving, window.NavHover.State);
            window.NavButton_MouseEnter(window.NavBehavior, pointer);
            Assert.Equal(moving, window.NavHover.State);
            window.NavItemsHost_MouseLeave(window.NavItemsHost, pointer);
            window.NavHover.Advance(.1);
            window.NavHover.Advance(.1);
            Assert.InRange(window.NavHoverIndicator.Opacity, .001, .05);
            var fading = window.NavHover.State;
            window.NavButton_MouseEnter(window.NavDevices, pointer);
            Assert.Equal(fading, window.NavHover.State);
            for (int frame = 0; frame < 10; frame++) window.NavHover.Advance(.1);
            Assert.False(window.NavHover.IsAnimating);
            Assert.Equal(1, window.NavHoverIndicator.Opacity);

            string? framesDirectory = Environment.GetEnvironmentVariable("VNOTCH_NAV_HOVER_FRAMES");
            if (!string.IsNullOrEmpty(framesDirectory))
            {
                System.IO.Directory.CreateDirectory(framesDirectory);
                AccentTheme.Apply("pink");
                window.ResetProgressiveBlurElements(true);
                var destinations = new[] { window.NavSkins, window.NavSpotlight, window.NavBehavior, window.NavFileTray, window.NavPrivacy };
                for (int frame = 0; frame < 100; frame++)
                {
                    if (frame % 20 == 0) window.NavButton_MouseEnter(destinations[frame / 20], pointer);
                    await WpfFrameWaiter.NextAsync(ct);
                    var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
                        (int)Math.Ceiling(window.NavItemsHost.ActualWidth * 2),
                        (int)Math.Ceiling(window.NavItemsHost.ActualHeight * 2), 192, 192, PixelFormats.Pbgra32);
                    var visual = new DrawingVisual();
                    using (var drawing = visual.RenderOpen())
                    {
                        var bounds = new Rect(0, 0, window.NavItemsHost.ActualWidth, window.NavItemsHost.ActualHeight);
                        drawing.DrawRectangle(new SolidColorBrush(Color.FromRgb(15, 15, 18)), null, bounds);
                        drawing.DrawRectangle(new VisualBrush(window.NavItemsHost), null, bounds);
                    }
                    bitmap.Render(visual);
                    var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
                    encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
                    using var file = System.IO.File.Create(System.IO.Path.Combine(framesDirectory, $"frame-{frame:000}.png"));
                    encoder.Save(file);
                }
            }
            window.Hide();
            Assert.False(window.NavHover.IsAnimating);
            Assert.Equal(0, window.NavHoverIndicator.Opacity);
        }
        finally { AccentTheme.Apply("default"); AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void SectionNavigationShowsOnlyTheLatestRequestedPanelAndResetsItsScroll(bool reducedMotion) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            var panels = window.NavigationPanels;
            int sectionIdx = 0;
            foreach (string section in panels.Keys.Reverse())
            {
                AnimationConfig.SetReduceMotion(reducedMotion || sectionIdx++ > 1);
                window.NavigateToSection(section);
                if (!reducedMotion && sectionIdx == 1 && window.IsLoaded && SystemParameters.ClientAreaAnimation)
                {
                    Assert.True(window.SelectionMotion.IsMoving);
                }
                await WpfFrameWaiter.UntilAsync(() => panels[section].Visibility == Visibility.Visible && panels.Values.Count(panel => panel.Visibility == Visibility.Visible) == 1, "settings section navigation", ct);
                Assert.Equal(section, window.ActiveSection);
                Assert.Equal(0, window.SettingsScrollViewer.VerticalOffset);
                Assert.True(window.NavActiveIndicatorTranslate.Y >= 0);
            }
            string[] destinations = panels.Keys.Where(key => key != window.ActiveSection).Take(3).ToArray();
            AnimationConfig.SetReduceMotion(reducedMotion);
            foreach (string destination in destinations) window.NavigateToSection(destination);
            string latest = destinations[^1];
            await WpfFrameWaiter.UntilAsync(() => panels[latest].Visibility == Visibility.Visible && panels.Values.Count(panel => panel.Visibility == Visibility.Visible) == 1, "latest settings section wins", ct);
            await WpfFrameWaiter.UntilAsync(() => window.NavActiveIndicatorScale.ScaleX == 1 && window.NavActiveIndicatorScale.ScaleY == 1,
                "settings selection pill settles after rapid selection", ct);
            window.NavigateToSection(latest);
            Assert.Equal(latest, window.ActiveSection);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void DonationQrRevealsWithItsWhiteFrame(bool reducedMotion) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        var systemMotion = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.ClientAreaAnimationOverride = true;
            AnimationConfig.SetReduceMotion(reducedMotion);
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            window.NavigateToSection("Donating");
            window.UpdateLayout();

            var frame = window.DonationQrFrame;
            var qr = Assert.IsType<Image>(frame.Child);
            Assert.True(Assert.IsAssignableFrom<System.Windows.Media.Imaging.BitmapSource>(qr.Source).PixelWidth > 0);
            if (!reducedMotion)
            {
                await WpfFrameWaiter.UntilAsync(() => frame.Opacity is > 0 and < 1 || qr.Opacity is > 0 and < 1,
                    "donation QR mid-reveal", ct);
                Assert.Equal(frame.Opacity, frame.Opacity * qr.Opacity, 6);
                await WpfFrameWaiter.UntilAsync(() => !frame.HasAnimatedProperties && !qr.HasAnimatedProperties,
                    "donation QR reveal to settle", ct);
            }
            Assert.True(qr.IsVisible);
            Assert.Equal(1, frame.Opacity);
            Assert.Equal(1, qr.Opacity);
        }
        finally
        {
            AnimationConfig.SetReduceMotion(previous);
            AnimationConfig.ClientAreaAnimationOverride = systemMotion;
        }
    });

    [Fact]
    public void SettingsContentRevealsAcrossPagesAndExpandedGroups() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        var systemMotion = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.SetReduceMotion(false);
            AnimationConfig.ClientAreaAnimationOverride = true;
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            window.NavigateToSection("FileTray");
            Assert.True(window.SettingsPageWave.IsVisible);
            window.UpdateLayout();
            await WpfFrameWaiter.UntilAsync(() => window.TrayAdvancedTitle.Opacity is > .05 and < 1 &&
                window.TrayAdvancedHint.Opacity < window.TrayAdvancedTitle.Opacity &&
                window.TrayTextCheck.Opacity < window.TrayAdvancedTitle.Opacity, "individual components in one settings tree", ct);
            Assert.True(window.TrayTextCheck.HasAnimatedProperties);
            Assert.False(window.TrayTextRow.HasAnimatedProperties);

            window.NavigateToSection("Advanced");
            window.UpdateLayout();
            var bottom = window.EnableDebugModeCheck;
            Assert.True(bottom.TranslatePoint(new Point(), window.SettingsScrollViewer).Y > window.SettingsScrollViewer.ViewportHeight);
            Assert.False(bottom.HasAnimatedProperties);
            var wheel = new MouseWheelEventArgs(Mouse.PrimaryDevice, 0,
                -(int)Math.Ceiling(window.SettingsScrollViewer.ScrollableHeight))
                { RoutedEvent = Mouse.PreviewMouseWheelEvent };
            window.SettingsScrollViewer.RaiseEvent(wheel);
            Assert.True(wheel.Handled);
            await WpfFrameWaiter.UntilAsync(() => bottom.Opacity is > 0 and < 1, "a newly scrolled-in control to reveal", ct);
            await WpfFrameWaiter.UntilAsync(() => !window.IsScrollAnimating,
                "wheel scroll during reveal to settle", ct);
            await WpfFrameWaiter.UntilAsync(() => !bottom.HasAnimatedProperties && bottom.Opacity == 1, "the control to settle", ct);
            window.SettingsScrollViewer.ScrollToTop();
            window.UpdateLayout();
            bottom.BringIntoView();
            window.UpdateLayout();
            Assert.False(bottom.HasAnimatedProperties);

            window.NavigateToTranslation();
            window.TranslationAdvancedExpander.IsExpanded = true;
            window.UpdateLayout();
            window.TranslationCustomPromptLabel.BringIntoView();
            await WpfFrameWaiter.UntilAsync(() => window.TranslationCustomPromptLabel.Opacity is > 0 and < 1,
                "expanded options to reveal", ct);
            AnimationConfig.SetReduceMotion(true);
            Assert.Equal(1, window.TranslationCustomPromptLabel.Opacity);
            Assert.False(window.TranslationCustomPromptLabel.HasAnimatedProperties);
            window.NavigateToSection("FileTray");
            Assert.False(window.SettingsPageWave.IsVisible);
            Assert.Equal(1, window.TrayTextCheck.Opacity);
        }
        finally
        {
            AnimationConfig.ClientAreaAnimationOverride = systemMotion;
            AnimationConfig.SetReduceMotion(previous);
        }
    });

    [Fact]
    public void SidebarSelectionMovesAndStretchesBeforeSettlingAndCanReverseMidFlight() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            string? framesDirectory = Environment.GetEnvironmentVariable("VNOTCH_NAV_MOTION_FRAMES");
            if (!string.IsNullOrEmpty(framesDirectory))
            {
                window.Resources["AccentBrush"] = new SolidColorBrush(Color.FromRgb(0xEC, 0x82, 0xC4));
                window.Resources["AccentForegroundBrush"] = Brushes.Black;
            }
            window.Show();
            await WpfFrameWaiter.UntilAsync(() => window.IsLoaded && window.NavPanel.Opacity >= .999,
                "settings sidebar settles before testing its selection pill", ct);
            if (!SystemParameters.ClientAreaAnimation) return;
            double start = window.NavActiveIndicator.TranslatePoint(new Point(0, 0), window.NavItemsStack).Y;
            double target = window.NavPrivacy.TranslatePoint(new Point(0, 0), window.NavItemsStack).Y;
            window.NavigateToSection("Privacy");
            var pill = window.SelectionMotion;
            pill.Advance(.08);
            double between = window.NavActiveIndicator.TranslatePoint(new Point(0, 0), window.NavItemsStack).Y;
            double stretched = window.NavActiveIndicatorScale.ScaleY;
            var (topVelocity, bottomVelocity) = pill.Velocity;
            Assert.InRange(between, start + .1, target - .1);
            Assert.True(stretched > 1.05);
            Assert.True(window.NavActiveIndicatorScale.ScaleX < 1);

            window.NavigateToSection("Appearance");
            Assert.Equal(between, window.NavActiveIndicator.TranslatePoint(new Point(0, 0), window.NavItemsStack).Y, 3);
            Assert.Equal(stretched, window.NavActiveIndicatorScale.ScaleY, 3);
            Assert.Equal(topVelocity, pill.Velocity.TopVelocity);
            Assert.Equal(bottomVelocity, pill.Velocity.BottomVelocity);
            await WpfFrameWaiter.UntilAsync(() => !pill.IsMoving,
                "reversed sidebar selection settles and detaches its frame handler", ct);
            Assert.Equal(window.NavAppearance.TranslatePoint(new Point(0, 0), window.NavItemsStack).Y,
                window.NavActiveIndicatorTranslate.Y, 3);
            Assert.Equal(1, window.NavActiveIndicatorScale.ScaleX);
            Assert.Equal(1, window.NavActiveIndicatorScale.ScaleY);
            if (!string.IsNullOrEmpty(framesDirectory))
            {
                window.ResetProgressiveBlurElements(isMenuList: true);
                System.IO.Directory.CreateDirectory(framesDirectory);
                window.NavigateToSection("Skins");
                window.SyncNavIndicators(animate: false);
                int frame = 0;
                foreach (string section in new[] { "Devices", "Privacy", "Skins" })
                {
                    window.NavigateToSection(section);
                    foreach (var button in window.NavItemsStack.Children.OfType<Border>())
                    {
                        if (button.Child is not StackPanel row || row.Children.Count < 2) continue;
                        Brush brush = button.Tag as string == section ? Brushes.Black : Brushes.Silver;
                        SettingsWindow.ApplyNavIconBrush(row.Children[0], brush, false);
                        if (row.Children[1] is TextBlock text) text.Foreground = brush;
                    }
                    for (int step = 0; step < 36; step++, frame++)
                    {
                        pill.Advance(.016);
                        var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
                            (int)Math.Ceiling(window.NavItemsHost.ActualWidth * 2),
                            (int)Math.Ceiling(window.NavItemsHost.ActualHeight * 2), 192, 192, PixelFormats.Pbgra32);
                        bitmap.Render(window.NavItemsHost);
                        var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
                        encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
                        using var file = System.IO.File.Create(System.IO.Path.Combine(framesDirectory, $"frame-{frame:000}.png"));
                        encoder.Save(file);
                    }
                }
            }
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void SidebarReducedMotionClearsAnInFlightSelectionAndUsesTheExactRow() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            await WpfFrameWaiter.UntilAsync(() => window.IsLoaded && window.NavPanel.Opacity >= .999,
                "settings sidebar loads before reducing motion", ct);
            window.NavigateToSection("System");
            AnimationConfig.SetReduceMotion(true);
            window.SyncNavIndicators(animate: false);
            Assert.False(window.SelectionMotion.IsMoving);
            Assert.False(window.NavActiveIndicatorTranslate.HasAnimatedProperties);
            Assert.False(window.NavActiveIndicatorScale.HasAnimatedProperties);
            Assert.Equal(System.Windows.Controls.Primitives.LayoutInformation.GetLayoutSlot(window.NavSystem).Y + window.NavSystem.Margin.Top,
                window.NavActiveIndicatorTranslate.Y, 3);
            Assert.Equal(1, window.NavActiveIndicatorScale.ScaleX);
            Assert.Equal(1, window.NavActiveIndicatorScale.ScaleY);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void CascadeWithoutTailBlurPreservesOpacityAndReleasesEveryClock(bool menu) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        var previousSystemMotion = AnimationConfig.ClientAreaAnimationOverride;
        AnimationConfig.ClientAreaAnimationOverride = true;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            using var fixture = new Fixture();
            var items = Enumerable.Range(0, 8).Select(index => (UIElement)new Border
            {
                Opacity = index == 7 ? .4 : 1,
                IsEnabled = index != 7
            }).ToArray();
            fixture.Window.ApplyProgressiveBlurCascade(items, 0, menu ? -1 : 1, menu, 60);
            Assert.All(items, item => Assert.True(item.HasAnimatedProperties));
            Assert.All(items, item => Assert.Null(item.Effect));
            await WpfFrameWaiter.UntilAsync(() => items.All(item => !item.HasAnimatedProperties &&
                !item.RenderTransform.HasAnimatedProperties && item.Effect == null), "cascade releases motion clocks without blur", ct);
            Assert.All(items.Take(7), item => Assert.Equal(1, item.Opacity));
            Assert.Equal(.4, items[7].Opacity);
            fixture.Window.ResetProgressiveBlurElements(menu);
            Assert.All(items, item => Assert.Equal(0, ((TranslateTransform)item.RenderTransform).Y));
        }
        finally
        {
            AnimationConfig.ClientAreaAnimationOverride = previousSystemMotion;
            AnimationConfig.SetReduceMotion(previous);
        }
    });

    [Theory]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public void TranslationOptionsFollowSwitchAfterReveal(bool reducedMotion, bool interrupt) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(reducedMotion);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Show();
            window.NavigateToTranslation();
            await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            window.ResetProgressiveBlurElements(isMenuList: false);
            window.EnableTranslationCheck.IsChecked = false;
            window.CurrencyConversionCheck.IsChecked = false;
            Assert.Equal(.45, window.TranslationOptions.Opacity);

            window.ApplyProgressiveBlurCascade([window.TranslationOptions], 80, -1, false, 60);
            window.EnableTranslationCheck.IsChecked = true;
            if (interrupt) window.ResetProgressiveBlurElements(isMenuList: false);
            await WpfFrameWaiter.UntilAsync(() => !window.TranslationOptions.HasAnimatedProperties &&
                !window.TranslationOptions.RenderTransform.HasAnimatedProperties, "translation options finish revealing", ct);

            Assert.True(window.TranslationSourceCombo.IsEnabled);
            Assert.True(window.TranslationModelCombo.IsEnabled);
            Assert.Equal(1, window.TranslationOptions.Opacity);
            Assert.Equal(.45, window.CurrencyOptions.Opacity);
            window.CurrencyConversionCheck.IsChecked = true;
            Assert.Equal(1, window.CurrencyOptions.Opacity);

            foreach (bool enabled in new[] { false, true })
            {
                window.EnableTranslationCheck.IsChecked = enabled;
                Assert.Equal(enabled, window.TranslationSourceCombo.IsEnabled);
                Assert.Equal(enabled ? 1 : .45, window.TranslationOptions.Opacity);
            }

            window.NavigateToSection("Appearance");
            window.NavigateToTranslation();
            window.ResetProgressiveBlurElements(isMenuList: false);
            Assert.Equal(1, window.TranslationOptions.Opacity);
            window.EnableTranslationCheck.IsChecked = false;
            Assert.Equal(.45, window.TranslationOptions.Opacity);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void EntranceAnimationFinishesItsShellHeaderSocialIconsAndFooter() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Left = 80;
        window.Top = 60;
        window.PlayEntranceAnimation();
        Assert.True(window.ShellScale.ScaleX < 1);
        Assert.Equal(new Point(0.5, 0), window.MainShell.RenderTransformOrigin);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.ShellScale.ScaleX - 1) < 1e-6 && Math.Abs(window.ShellScale.ScaleY - 1) < 1e-6 && Math.Abs(window.FooterTranslate.Y) < 1e-6, "settings entrance shell and footer", ct);
        Assert.Equal(80, window.Left);
        Assert.Equal(60, window.Top);
        Assert.Equal(1, window.SettingsHeader.Opacity);
        Assert.Equal(1, window.SocialWebsite.Opacity);
        Assert.Equal(1, window.SocialGitHub.Opacity);
        Assert.Equal(1, window.SocialFacebook.Opacity);
        Assert.Equal(1, window.SocialDiscord.Opacity);
        foreach (var icon in new[] { window.SocialWebsite, window.SocialGitHub, window.SocialFacebook, window.SocialDiscord })
        {
            icon.ApplyTemplate();
            var surface = Assert.IsType<GlassButtonChrome>(icon.Template.FindName("ButtonBorder", icon));
            Assert.False(surface.IsGlassEnabled);
        }
        Assert.Equal(new CornerRadius(24), window.MainShell.CornerRadius);
        Assert.Null(window.MainShell.Effect);
        await WpfFrameWaiter.UntilAsync(() => window.MainShellShadow.Effect is System.Windows.Media.Effects.DropShadowEffect { Opacity: 0.42 }, "settings entrance shadow", ct);
        Assert.Null(window.MainShell.Effect);
    });

    [Fact]
    public void SmoothWheelScrollingReachesItsTargetAndOpenDropdownBlocksPageScrolling() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var content = new StackPanel();
        for (int i = 0; i < 20; i++) content.Children.Add(new Border { Height = 50 });
        window.SettingsScrollViewer.Content = content;
        var parent = Assert.IsAssignableFrom<Panel>(window.SettingsScrollViewer.Parent);
        int index = parent.Children.IndexOf(window.SettingsScrollViewer);
        parent.Children.Remove(window.SettingsScrollViewer);
        var host = new BackgroundWindow { Width = 300, Height = 200, Content = window.SettingsScrollViewer };
        try
        {
            host.Show();
            await WpfFrameWaiter.NextAsync(ct);
            Assert.True(window.SettingsScrollViewer.ScrollableHeight > 500);
            var wheel = new System.Windows.Input.MouseWheelEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, -120) { RoutedEvent = System.Windows.Input.Mouse.PreviewMouseWheelEvent };
            window.SettingsScrollViewer_PreviewMouseWheel(window.SettingsScrollViewer, wheel);
            Assert.True(wheel.Handled);
            Assert.True(window.IsScrollAnimating);
            double target = window.ScrollTarget;
            await WpfFrameWaiter.UntilAsync(() => !window.IsScrollAnimating, "smooth settings wheel scroll settles", ct);
            Assert.Equal(target, window.SettingsScrollViewer.VerticalOffset);
            var originalCombo = window.WidgetCombo;
            window.WidgetCombo = new OpenDropDownComboBox();
            try
            {
                var blocked = new System.Windows.Input.MouseWheelEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, -120) { RoutedEvent = System.Windows.Input.Mouse.PreviewMouseWheelEvent };
                window.SettingsScrollViewer_PreviewMouseWheel(window.SettingsScrollViewer, blocked);
                Assert.True(blocked.Handled);
                Assert.False(window.IsScrollAnimating);
                Assert.Equal(target, window.SettingsScrollViewer.VerticalOffset);
            }
            finally { window.WidgetCombo = originalCombo; }
            var reverse = new System.Windows.Input.MouseWheelEventArgs(System.Windows.Input.Mouse.PrimaryDevice, 0, 1200) { RoutedEvent = System.Windows.Input.Mouse.PreviewMouseWheelEvent };
            window.SettingsScrollViewer_PreviewMouseWheel(window.SettingsScrollViewer, reverse);
            await WpfFrameWaiter.UntilAsync(() => { window.SettingsScrollViewer.UpdateLayout(); return !window.IsScrollAnimating; }, "settings scroll clamps to top", ct);
            Assert.Equal(0, window.SettingsScrollViewer.VerticalOffset);
        }
        finally
        {
            host.Content = null;
            host.Close();
            parent.Children.Insert(index, window.SettingsScrollViewer);
        }
    });

    [Theory]
    [InlineData(null, "native,english,auto")]
    [InlineData("", "native,english,auto")]
    [InlineData("auto,english,native", "auto,english,native")]
    [InlineData("auto,invalid, english", "auto,english,native")]
    [InlineData("native,native,auto", "native,auto,english")]
    public void SubtitlePriorityRestoresAllSupportedModesExactlyOnce(string? input, string expected) => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        fixture.Window.EditedSettings.SubtitlePriority = input!;
        fixture.Window.LoadSubtitlePriority();
        Assert.Equal(expected, fixture.Window.GetSubtitlePriorityString());
        var items = fixture.Window.SubtitlePriorityItems.Items;
        Assert.Equal(3, items.Count);
        foreach (object item in items) Assert.False(string.IsNullOrWhiteSpace(item.ToString()));
    });


    // The settings window stays unshown. Supply the open state without creating
    // a native popup, while the scroll viewer renders in an input-safe host.
    private sealed class OpenDropDownComboBox : ComboBox
    {
        static OpenDropDownComboBox() => IsDropDownOpenProperty.OverrideMetadata(typeof(OpenDropDownComboBox),
            new FrameworkPropertyMetadata(true, null, (_, _) => true));
    }

    private sealed class Fixture : IDisposable
    {
        internal RecordingService Service { get; } = new();
        internal SettingsWindow Window { get; }
        internal Fixture(IUpdateService? updates = null)
        {
            Loc.SetLanguage("en");
            BackgroundTestWindows.EnsureApplicationResources();
            Window = new SettingsWindow(new NotchSettings { Language = "en", AutoCheckUpdates = false, EnableWeather = false }, Service, updateService: updates);
            BackgroundTestWindows.ProtectInput(Window);
        }
        public void Dispose() { Window.Close(); Loc.SetLanguage("en"); }
    }

    [Fact]
    public void PrereleasePreferencePersistsAndTranslationShowsVietnameseExperimentalBadge() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var updates = new PrereleasePreferenceUpdateService();
        using var fixture = new Fixture(updates);
        var window = fixture.Window;
        Assert.False(window.IncludePrereleaseUpdatesCheck.IsChecked);
        window.IncludePrereleaseUpdatesCheck.IsChecked = true;
        var snapshot = window.ReadSettingsFromUi();
        Assert.True(snapshot.IncludePrereleaseUpdates);
        await window.SaveAsync(snapshot, ct);
        Assert.True(fixture.Service.Applied!.IncludePrereleaseUpdates);
        Loc.SetLanguage("vi");
        window.ApplyLocalization();
        Assert.Equal("THỬ NGHIỆM", window.TranslationExperimentalBadge.Text);
        Assert.Contains("pre-release", window.IncludePrereleaseUpdatesCheck.Content.ToString());
        window.LocalOnlyModeCheck.IsChecked = true;
        Assert.False(window.IncludePrereleaseUpdatesCheck.IsEnabled);
    });

    [Fact]
    public void ChangelogOpensAndNavigatesWithinSettings() => SharedStaTestRunner.RunAsync(async () =>
    {
        var updates = new PrereleasePreferenceUpdateService
        {
            Releases = [new() { Version = "2.0.0", PublishedAt = new DateTime(2026, 1, 2), ReleaseNotes = "### Changes\n- Notes with *emphasis*, a [link](https://example.com) and `code`.\n\n```txt\nexample\n```" }]
        };
        using var fixture = new Fixture(updates);
        var window = fixture.Window;
        window.Show();
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
        window.NavigateToSection("Updates");

        void OpenChangelog() => window.ViewChangelogButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        OpenChangelog();
        window.UpdateLayout();
        Assert.Same(window, Window.GetWindow(window.Changelog));
        Assert.Empty(window.OwnedWindows);
        Assert.True(window.Changelog.ChangelogContent.IsVisible);
        Assert.True(window.Changelog.ContentScrollViewer.ViewportHeight > 0);
        AssertSfProBold(window.ChangelogPage);
        Assert.True(window.NavUpdates.IsVisible);
        Assert.False(window.SettingsScrollViewer.IsVisible);
        Assert.Equal(2, window.Changelog.VersionList.Items.Count);

        var list = window.Changelog.VersionList;
        var firstRow = (ListBoxItem)list.Items[0];
        firstRow.Focus();
        var down = new KeyEventArgs(Keyboard.PrimaryDevice, PresentationSource.FromVisual(list)!, 0, Key.Down)
            { RoutedEvent = Keyboard.PreviewKeyDownEvent };
        firstRow.RaiseEvent(down);
        Assert.True(down.Handled);
        Assert.Equal(1, list.SelectedIndex);
        Assert.Equal("1.0.0", ((ListBoxItem)list.SelectedItem).Tag);

        window.ChangelogBackButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Assert.True(window.ViewChangelogButton.IsVisible);
        OpenChangelog();
        Assert.Equal(2, window.Changelog.VersionList.Items.Count);
        window.NavigateToSection("Appearance");
        Assert.True(window.PanelAppearance.IsVisible);
        Assert.False(window.Changelog.IsVisible);
        window.NavigateToSection("Updates");
        Assert.True(window.ViewChangelogButton.IsVisible);
        OpenChangelog();
        window.ExecuteSearch("volume");
        Assert.True(window.PanelSearching.IsVisible);
        Assert.False(window.Changelog.IsVisible);
    });

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void ChangelogSkeletonTracksPendingHistoryInBothPanes(bool succeeds) => SharedStaTestRunner.RunAsync(async ct =>
    {
        var pending = new TaskCompletionSource<IReadOnlyList<UpdateInfo>>(TaskCreationOptions.RunContinuationsAsynchronously);
        using var fixture = new Fixture(new PrereleasePreferenceUpdateService { PendingHistory = pending.Task });
        var window = fixture.Window;
        window.Show();
        window.NavigateToSection("Updates");
        void OpenChangelog() => window.ViewChangelogButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        OpenChangelog();
        var view = window.Changelog;
        await WpfFrameWaiter.UntilAsync(() => view.VersionSkeleton.IsVisible && view.NotesSkeleton.IsVisible &&
            !window.SettingsPageWave.IsVisible, "both changelog loading placeholders to appear", ct);
        Assert.Empty(view.VersionList.Items);
        Assert.False(view.ChangelogContent.IsVisible);
        Assert.False(view.ErrorPanel.IsVisible);
        window.ChangelogBackButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        Assert.False(view.NotesSkeleton.IsVisible);
        OpenChangelog();
        Assert.True(view.VersionSkeleton.IsVisible);
        Assert.True(view.NotesSkeleton.IsVisible);

        if (succeeds) pending.SetResult([new() { Version = "1.0.0", ReleaseNotes = "Release notes" }]);
        else pending.SetException(new InvalidOperationException("History unavailable"));
        await WpfFrameWaiter.UntilAsync(() => !view.NotesSkeleton.IsVisible && !view.VersionSkeleton.IsVisible,
            "both changelog placeholders to give way to the result", ct);
        Assert.Equal(succeeds, view.ChangelogContent.IsVisible);
        Assert.Equal(!succeeds, view.ErrorPanel.IsVisible);
        Assert.Equal(succeeds ? 1 : 0, view.VersionList.Items.Count);
    });

    [Fact]
    public void ChangelogRowChromeRevealsWithItsLabels() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture(new PrereleasePreferenceUpdateService
        {
            Releases = Enumerable.Range(1, 12).Select(i => new UpdateInfo
            {
                Version = $"2.0.{i}",
                ReleaseNotes = string.Join("\n\n", Enumerable.Range(1, 36).Select(n => $"Change {n}"))
            }).ToArray()
        });
        bool previousMotion = AnimationConfig.ReduceMotion;
        var previousSystem = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.SetReduceMotion(false);
            AnimationConfig.ClientAreaAnimationOverride = true;
            var window = fixture.Window;
            window.Show();
            window.NavigateToSection("Updates");
            window.ViewChangelogButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            window.UpdateLayout();
            var view = window.Changelog;
            var track = VisualTreeHelper.GetParent(view.VersionList);
            var selected = (ListBoxItem)view.VersionList.SelectedItem;
            var labels = (FrameworkElement)selected.Content;
            var neighbor = (ListBoxItem)view.VersionList.Items[1];
            var hoverSurface = (Border)neighbor.Template.FindName("VersionRow", neighbor);

            double OpacityInTrack(UIElement element)
            {
                double opacity = 1;
                for (DependencyObject visual = element; visual != track; visual = VisualTreeHelper.GetParent(visual))
                    if (visual is UIElement layer) opacity *= layer.Opacity;
                return opacity;
            }

            await WpfFrameWaiter.UntilAsync(() => view.SelectionMark.IsVisible &&
                OpacityInTrack(labels) is > .01 and < .95, "the selected row mid-reveal", ct);
            var lowerRows = view.VersionList.Items.Cast<ListBoxItem>().Skip(8).ToArray();
            Assert.Equal(view.ReleaseNotes.Children[0].Opacity, selected.Opacity, precision: 3);
            var lowerNotes = view.ReleaseNotes.Children.Cast<UIElement>().Skip(8).ToArray();
            Assert.NotEmpty(lowerRows);
            Assert.NotEmpty(lowerNotes);
            Assert.All(lowerRows, row => Assert.Equal(0, row.Opacity));
            Assert.All(lowerNotes, note => Assert.Equal(0, note.Opacity));
            Assert.False(view.VersionList.IsKeyboardFocusWithin);
            Assert.Same(window.FindResource("AccentBrush"), view.SelectionMark.Background);
            Assert.Same(window.FindResource("AccentForegroundBrush"), selected.Foreground);
            Assert.Equal(OpacityInTrack(labels), OpacityInTrack(view.SelectionMark), precision: 3);
            Assert.Equal(OpacityInTrack((UIElement)neighbor.Content), OpacityInTrack(hoverSurface), precision: 3);
            double labelTop = labels.TranslatePoint(new Point(0, 1 - selected.Padding.Top), view.VersionList).Y;
            Assert.Equal(labelTop, view.SelectionMark.TranslatePoint(new Point(), view.VersionList).Y, precision: 3);

            view.VersionList.SelectedIndex = 1;
            await WpfFrameWaiter.UntilAsync(() => !view.ReleaseWave.IsVisible && view.MarkScale.ScaleY == 1 &&
                Math.Abs(view.MarkOffset.Y - neighbor.TranslatePoint(new Point(0, 1), view.VersionList).Y) < .01,
                "the indicator to settle on the interrupted row", ct);
            Assert.Equal(1, OpacityInTrack(view.SelectionMark));
            Assert.All(lowerRows, row => Assert.Equal(1, row.Opacity));
            await WpfFrameWaiter.UntilAsync(() => view.ReleaseNotes.Children.Cast<UIElement>()
                .All(note => !note.HasAnimatedProperties && note.Opacity == 1), "all release notes to finish revealing", ct);

            neighbor.Focus();
            neighbor.RaiseEvent(new KeyEventArgs(Keyboard.PrimaryDevice, PresentationSource.FromVisual(neighbor)!, 0, Key.End)
                { RoutedEvent = Keyboard.PreviewKeyDownEvent });
            var last = (ListBoxItem)view.VersionList.Items[^1];
            Assert.Same(last, view.VersionList.SelectedItem);
            window.UpdateLayout();
            Assert.True(view.VersionScrollViewer.VerticalOffset > 0);
            await WpfFrameWaiter.UntilAsync(() => view.MarkScale.ScaleY == 1 &&
                Math.Abs(last.TranslatePoint(new Point(0, 1), view.VersionScrollViewer).Y -
                    view.SelectionMark.TranslatePoint(new Point(), view.VersionScrollViewer).Y) < .01,
                "the selection to settle on the scrolled row", ct);
        }
        finally
        {
            AnimationConfig.SetReduceMotion(previousMotion);
            AnimationConfig.ClientAreaAnimationOverride = previousSystem;
        }
    });

    [Fact]
    public void ChangelogSelectionCanInterruptMotionAndHonorReducedMotion() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture(new PrereleasePreferenceUpdateService
        {
            Releases = [new() { Version = "2.0.0", ReleaseNotes = "Latest notes" }]
        });
        var window = fixture.Window;
        bool previousMotion = AnimationConfig.ReduceMotion;
        bool? previousSystemMotion = AnimationConfig.ClientAreaAnimationOverride;
        try
        {
            AnimationConfig.SetReduceMotion(false);
            AnimationConfig.ClientAreaAnimationOverride = true;
            window.Show();
            window.NavigateToSection("Updates");
            window.ViewChangelogButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            var view = window.Changelog;
            await WpfFrameWaiter.UntilAsync(() => view.SelectionMark.IsVisible && view.MarkOffset.Y > 0 &&
                !window.SettingsPageWave.IsVisible, "the opening wave to finish", ct);
            double first = view.MarkOffset.Y;
            view.VersionList.SelectedIndex = 1;
            double second = ((ListBoxItem)view.VersionList.SelectedItem).TranslatePoint(new Point(0, 1), view.VersionList).Y;
            Assert.True(second > first);
            Assert.True(view.ReleaseHeader.HasAnimatedProperties);
            await WpfFrameWaiter.UntilAsync(() => view.ReleaseWave.IsVisible && view.ReleaseWave.Progress is > 0 and < 1 &&
                view.MarkScale.ScaleY > 1.02 && view.MarkScale.ScaleX < 1,
                "the version pill to stretch during the blur wave", ct);
            view.VersionList.SelectedIndex = 0;
            await WpfFrameWaiter.UntilAsync(() => !view.ReleaseWave.IsVisible && view.MarkScale.ScaleY == 1 &&
                view.ReleaseHeader.Opacity >= .999,
                "the wave, retargeted selection and reveal to settle", ct);
            Assert.Equal(first, view.MarkOffset.Y, precision: 3);
            var paragraph = Assert.IsType<TextBlock>(view.ReleaseNotes.Children[0]);
            Assert.Equal("Latest notes", new TextRange(paragraph.ContentStart, paragraph.ContentEnd).Text);

            window.EnableBlurEffectsCheck.IsChecked = false;
            view.VersionList.SelectedIndex = 1;
            Assert.False(view.ReleaseWave.IsVisible);
            window.EnableBlurEffectsCheck.IsChecked = true;
            AnimationConfig.SetReduceMotion(true);
            view.VersionList.SelectedIndex = 0;
            Assert.Equal(first, view.MarkOffset.Y, precision: 3);
            Assert.False(view.ReleaseWave.IsVisible);
            Assert.Equal(1, view.ReleaseNotes.Opacity);
            window.ChangelogBackButton.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Assert.False(window.SettingsPageWave.IsVisible);
            Assert.True(window.ViewChangelogButton.IsVisible);
        }
        finally
        {
            AnimationConfig.ClientAreaAnimationOverride = previousSystemMotion;
            AnimationConfig.SetReduceMotion(previousMotion);
        }
    });

    private sealed class PrereleasePreferenceUpdateService : IUpdateService
    {
        public bool IncludePrereleases { get; private set; }
        public IReadOnlyList<UpdateInfo> Releases { get; init; } = [];
        public Task<IReadOnlyList<UpdateInfo>>? PendingHistory { get; init; }
        public string CurrentVersion => "1.0.0";
        public UpdateInfo? LatestUpdateInfo => null;
        public event EventHandler<UpdateInfo?>? UpdateCheckCompleted { add { /* no-op */ } remove { /* no-op */ } }
        public Task<UpdateInfo?> CheckForUpdatesAsync(bool includePrereleases = false, bool forceRefresh = false)
        {
            IncludePrereleases = includePrereleases;
            return Task.FromResult<UpdateInfo?>(null);
        }
        public Task<IReadOnlyList<UpdateInfo>> GetAllReleasesAsync() => PendingHistory ?? Task.FromResult(Releases);
        public Task<bool> DownloadAndInstallUpdateAsync(UpdateInfo updateInfo, IProgress<double>? progress = null, CancellationToken cancellationToken = default) => Task.FromResult(false);
    }

    [Theory]
    [InlineData("Appearance", false)]
    [InlineData("Behavior", true)]
    [InlineData("Devices", true)]
    [InlineData("System", true)]
    [InlineData("Privacy", true)]
    [InlineData("Spotlight", true)]
    [InlineData("Advanced", true)]
    [InlineData("Performance", true)]
    [InlineData("Donating", true)]
    [InlineData("Updates", true)]
    [InlineData("Searching", true)]
    [InlineData("Skins", true)]
    public void SettingsSaveClosesEverySectionOnceAndPersistsSnapshot(string section, bool fastClose) => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previousReducedMotion = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(fastClose);
        try
        {
            using var fixture = new Fixture();
            var window = fixture.Window;
            window.Top = 20;
            window.Left = 20;
            window.NavigateToSection(section);
            bool closed = false;
            window.Closed += (_, _) => closed = true;
            window.WidthSlider.Value = 400;
            window.Save_Click(window, new RoutedEventArgs());
            window.CloseWithAnimation();
            await WpfFrameWaiter.UntilAsync(() => closed && fixture.Service.Applied != null, "settings save and close", ct);
            Assert.Equal(400, fixture.Service.Applied!.Width);
            Assert.Equal(0, window.Opacity);
        }
        finally { AnimationConfig.SetReduceMotion(previousReducedMotion); }
    });

    [Fact]
    public void SettingsApplyClosesWindowEvenDuringEntranceTailAndPersistsSnapshot() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Top = 20;
        window.Left = 20;
        window.PlayEntranceAnimation();
        bool closed = false;
        window.Closed += (_, _) => closed = true;
        window.WidthSlider.Value = 380;
        window.Apply_Click(window, new RoutedEventArgs());
        window.CloseWithAnimation();
        await WpfFrameWaiter.UntilAsync(() => closed && fixture.Service.Applied != null, "settings apply and close", ct);
        Assert.Equal(380, fixture.Service.Applied!.Width);
        Assert.Equal(0, window.Opacity);
    });

    [Fact]
    public void SettingsCancelRevertsPreviewWithoutSaving() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Top = 20;
        window.Left = 20;
        int originalWidth = window.ReadSettingsFromUi().Width;
        NotchSettings? preview = null;
        bool closed = false;
        window.SettingsChanged += (_, settings) => preview = settings;
        window.Closed += (_, _) => closed = true;
        window.WidthSlider.Value = 400;
        window.ApplyPreview(window.ReadSettingsFromUi());
        window.Cancel_Click(window, new RoutedEventArgs());
        await WpfFrameWaiter.UntilAsync(() => closed, "settings cancel and close", ct);
        Assert.Equal(originalWidth, preview!.Width);
        Assert.Null(fixture.Service.Applied);
    });

    [Fact]
    public void CacheCleanupDeletesOnlyKnownCacheAndPreservesRecoveryFiles() => SharedStaTestRunner.Run(() =>
    {
        string directory = System.IO.Directory.CreateTempSubdirectory("vnotch-cache-cleanup-test-").FullName;
        try
        {
            string appData = System.IO.Path.Combine(directory, "app-data");
            string binary = System.IO.Path.Combine(directory, "binary");
            System.IO.Directory.CreateDirectory(appData);
            System.IO.Directory.CreateDirectory(binary);
            foreach (string name in new[] { "cache", "canvas_cache", "lyrics_cache", "thumbnails", "temp" })
            {
                string nested = System.IO.Path.Combine(appData, name, "nested");
                System.IO.Directory.CreateDirectory(nested);
                System.IO.File.WriteAllText(System.IO.Path.Combine(nested, "cached.bin"), "test");
            }
            foreach (string name in new[] { "source_cache.json", "settings.corrupt-test.json", "settings.json", "keep.txt" })
                System.IO.File.WriteAllText(System.IO.Path.Combine(appData, name), "test");
            System.IO.File.WriteAllText(System.IO.Path.Combine(binary, "vnotch-debug.log.old"), "test");
            Assert.Equal(5, SettingsWindow.DeleteCacheDirectories(appData));
            Assert.Equal(2, SettingsWindow.DeleteExplicitCacheFiles(appData, binary));
            Assert.True(System.IO.File.Exists(System.IO.Path.Combine(appData, "settings.corrupt-test.json")));
            Assert.True(System.IO.File.Exists(System.IO.Path.Combine(appData, "settings.json")));
            Assert.True(System.IO.File.Exists(System.IO.Path.Combine(appData, "keep.txt")));
            Assert.Equal(0, SettingsWindow.DeleteCacheDirectories(appData));
        }
        finally
        {
            string root = System.IO.Path.TrimEndingDirectorySeparator(System.IO.Path.GetFullPath(System.IO.Path.GetTempPath())) + System.IO.Path.DirectorySeparatorChar;
            if (!System.IO.Path.GetFullPath(directory).StartsWith(root, StringComparison.OrdinalIgnoreCase))
                throw new InvalidOperationException("Cleanup directory is outside the temporary root.");
            System.IO.Directory.Delete(directory, recursive: true);
        }
    });

    [Theory]
    [InlineData("frosted", 0.20)]
    [InlineData("dark", 0.25)]
    [InlineData("ultrathin", 0.10)]
    [InlineData("thin", 0.20)]
    [InlineData("regular", 0.20)]
    [InlineData("thick", 0.35)]
    [InlineData("ultrathick", 0.50)]
    [InlineData("clear", 0.05)]
    public void GlassPresetsSurviveLocalizationAndPreserveTheCustomSlot(string preset, double blur) => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        Assert.Equal(9, window.GlassPresetCombo.Items.Count);
        window.SkinCombo.SelectedIndex = 1;
        window.GlassBlurSlider.Value = 40;
        window.GlassRefractionSlider.Value = 70;
        window.GlassFpsSlider.Value = 120;
        window.UltimateGpuCheck.IsChecked = true;
        window.GpuRefractionCheck.IsChecked = false;
        window.GlassPresetCombo.SelectedItem = window.GlassPresetCombo.Items.Cast<ComboBoxItem>().Single(item => (string)item.Tag == preset);
        var snapshot = window.ReadSettingsFromUi();
        Assert.Equal("liquidglass", snapshot.NotchStyle);
        Assert.Equal(preset, snapshot.LiquidGlassPreset);
        Assert.Equal(blur, snapshot.LiquidGlass.BlurAmount, 5);
        Assert.Equal(120, snapshot.LiquidGlass.TargetFps);
        Assert.False(snapshot.LiquidGlass.UseGpuRefraction);
        Assert.True(snapshot.LiquidGlass.UseUltimateGpu);
        Assert.Equal(Visibility.Visible, window.UltimateGpuWarning.Visibility);
        foreach (string language in new[] { "vi", "ja", "en" })
        {
            Loc.SetLanguage(language);
            window.ApplyLiquidGlassLocalization();
            Assert.Equal(9, window.GlassPresetCombo.Items.Count);
            Assert.Equal(preset, ((ComboBoxItem)window.GlassPresetCombo.SelectedItem).Tag);
            Assert.Equal(blur, window.ReadSettingsFromUi().LiquidGlass.BlurAmount, 5);
        }
        window.GlassPresetCombo.SelectedItem = window.GlassPresetCombo.Items.Cast<ComboBoxItem>().Single(item => (string)item.Tag == "custom");
        Assert.Equal(40, window.GlassBlurSlider.Value);
        Assert.Equal(70, window.GlassRefractionSlider.Value);
        Assert.Equal(0.4, window.ReadSettingsFromUi().LiquidGlassCustom!.BlurAmount, 5);
        window.GlassBlurSlider.Value = 55;
        Assert.Equal("custom", ((ComboBoxItem)window.GlassPresetCombo.SelectedItem).Tag);
        window.SkinCombo.SelectedIndex = 0;
        Assert.Equal("default", window.ReadSettingsFromUi().NotchStyle);
    });

    [Theory]
    [InlineData("GlassBlurSlider", nameof(LiquidGlassConfig.BlurAmount), 40, 0.4)]
    [InlineData("GlassRefractionSlider", nameof(LiquidGlassConfig.Refraction), 70, 0.7)]
    [InlineData("GlassEdgeBendSlider", nameof(LiquidGlassConfig.EdgeBend), 40, 0.4)]
    [InlineData("GlassChromSlider", nameof(LiquidGlassConfig.ChromaticAberration), 50, 0.5)]
    [InlineData("GlassEdgeHighlightSlider", nameof(LiquidGlassConfig.EdgeHighlight), 50, 0.5)]
    [InlineData("GlassTouchLightSlider", nameof(LiquidGlassConfig.TouchLight), 50, 0.5)]
    [InlineData("GlassSpecularSlider", nameof(LiquidGlassConfig.Specular), 50, 0.5)]
    [InlineData("GlassFresnelSlider", nameof(LiquidGlassConfig.Fresnel), 50, 0.5)]
    [InlineData("GlassDistortionSlider", nameof(LiquidGlassConfig.Distortion), 30, 0.3)]
    [InlineData("GlassGrainSlider", nameof(LiquidGlassConfig.Noise), 20, 0.2)]
    [InlineData("GlassZRadiusSlider", nameof(LiquidGlassConfig.ZRadius), 40, 0.4)]
    [InlineData("GlassOpacitySlider", nameof(LiquidGlassConfig.Opacity), 60, 0.6)]
    [InlineData("GlassSaturationSlider", nameof(LiquidGlassConfig.Saturation), 30, 0.3)]
    [InlineData("GlassBrightnessSlider", nameof(LiquidGlassConfig.Brightness), 20, 0.2)]
    [InlineData("GlassShadowOpacitySlider", nameof(LiquidGlassConfig.ShadowOpacity), 40, 0.4)]
    [InlineData("GlassShadowSpreadSlider", nameof(LiquidGlassConfig.ShadowSpread), 20, 20)]
    [InlineData("GlassBevelModeSlider", nameof(LiquidGlassConfig.BevelMode), 1, 1)]
    [InlineData("GlassFpsSlider", nameof(LiquidGlassConfig.TargetFps), 120, 120)]
    public void GlassControlsRoundTripDisplayUnitsAndHiddenOptics(string control, string property, double value, double expected) => SharedStaTestRunner.Run(() =>
    {
        double Read(LiquidGlassConfig settings) => property switch
        {
            nameof(LiquidGlassConfig.BlurAmount) => settings.BlurAmount,
            nameof(LiquidGlassConfig.Refraction) => settings.Refraction,
            nameof(LiquidGlassConfig.EdgeBend) => settings.EdgeBend,
            nameof(LiquidGlassConfig.ChromaticAberration) => settings.ChromaticAberration,
            nameof(LiquidGlassConfig.EdgeHighlight) => settings.EdgeHighlight,
            nameof(LiquidGlassConfig.TouchLight) => settings.TouchLight,
            nameof(LiquidGlassConfig.Specular) => settings.Specular,
            nameof(LiquidGlassConfig.Fresnel) => settings.Fresnel,
            nameof(LiquidGlassConfig.Distortion) => settings.Distortion,
            nameof(LiquidGlassConfig.Noise) => settings.Noise,
            nameof(LiquidGlassConfig.ZRadius) => settings.ZRadius,
            nameof(LiquidGlassConfig.Opacity) => settings.Opacity,
            nameof(LiquidGlassConfig.Saturation) => settings.Saturation,
            nameof(LiquidGlassConfig.Brightness) => settings.Brightness,
            nameof(LiquidGlassConfig.ShadowOpacity) => settings.ShadowOpacity,
            nameof(LiquidGlassConfig.ShadowSpread) => settings.ShadowSpread,
            nameof(LiquidGlassConfig.BevelMode) => settings.BevelMode,
            nameof(LiquidGlassConfig.TargetFps) => settings.TargetFps,
            _ => throw new ArgumentOutOfRangeException(nameof(property))
        };
        using var fixture = new Fixture();
        var window = fixture.Window;
        Assert.IsAssignableFrom<RangeBase>(window.FindName(control)).Value = value;
        var snapshot = window.ReadSettingsFromUi();
        Assert.Equal(expected, Read(snapshot.LiquidGlass), 5);
        Assert.Equal("custom", snapshot.LiquidGlassPreset);
        window.ApplyPreview(snapshot);
        Assert.Equal(value, Assert.IsAssignableFrom<RangeBase>(window.FindName(control)).Value);
    });

    [Theory]
    [InlineData(0, 3)]
    [InlineData(3, 0)]
    [InlineData(1, 2)]
    public void SettingsTabDragReordersAndVisibilityTogglePersists(int from, int to) => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        NotchSettings? previewed = null;
        window.SettingsChanged += (_, s) => previewed = s;
        var rows = window.NavTabsSettingsContainer.Children.OfType<Border>().ToList();
        var expected = rows.Select(row => row.Tag.ToString()!).ToList();
        string moved = expected[from];
        expected.RemoveAt(from);
        expected.Insert(to, moved);
        var row = rows[from];
        window.BeginSettingsNavDragForTest(row, from);
        ((TransformGroup)row.RenderTransform).Children.OfType<TranslateTransform>().Single().Y = (to - from) * 44;
        window.UpdateSettingsNavNeighborDisplacements();
        Assert.Equal(to, window.DragTargetSlot);
        window.UpdateSettingsNavNeighborDisplacements();
        window.EndSettingsNavRowDrag();
        await WpfFrameWaiter.UntilAsync(() => previewed?.NavTabOrder == string.Join(',', expected), "settings tab order previewed", ct);
        Assert.Equal(expected, window.NavTabsSettingsContainer.Children.OfType<Border>().Select(child => child.Tag.ToString()!));
        foreach (var restored in window.NavTabsSettingsContainer.Children.OfType<Border>().ToList())
        {
            var check = ((StackPanel)((Grid)restored.Child).Children[0]).Children.OfType<CheckBox>().Single();
            if ((string)restored.Tag == "Media") { Assert.False(check.IsEnabled); Assert.True(check.IsChecked); continue; }
            check.IsChecked = false;
            Assert.DoesNotContain((string)restored.Tag, previewed!.VisibleNavTabs.Split(','));
            check.IsChecked = true;
            Assert.Contains((string)restored.Tag, previewed.VisibleNavTabs.Split(','));
            Assert.Null(restored.Effect);
            Assert.Equal(0, Panel.GetZIndex(restored));
        }
        Assert.Null(fixture.Service.Applied);
        await window.ApplyWithoutClosingAsync();
        Assert.Equal(string.Join(',', expected), fixture.Service.Applied!.NavTabOrder);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ResetRequiresConfirmationAndRestoresEditableDefaults(bool confirm) => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.WidthSlider.Value = 350;
        window.HeightSlider.Value = 48;
        window.DynamicIslandModeCheck.IsChecked = true;
        window.HideCameraCheck.IsChecked = true;
        window.IgnoreYouTubeAutoSubtitlesCheck.IsChecked = true;
        window.Show();
        window.Dispatcher.Invoke(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
        var before = window.ReadSettingsFromUi();
        bool answered = false;
        var timer = new System.Windows.Threading.DispatcherTimer { Interval = TimeSpan.FromMilliseconds(30) };
        timer.Tick += (_, _) =>
        {
            var dialog = Application.Current.Windows.OfType<VNotch.Windows.ConfirmationDialog>().LastOrDefault();
            if (dialog == null) return;
            timer.Stop();
            BackgroundTestWindows.ProtectInput(dialog);
            answered = true;
            (confirm ? dialog.ConfirmButton : dialog.CancelButton).RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        };
        timer.Start();
        try { window.Reset_Click(window, new RoutedEventArgs()); }
        finally { timer.Stop(); }
        Assert.True(answered);
        var result = window.ReadSettingsFromUi();
        if (!confirm)
        {
            Assert.True(before.ValueEquals(result));
            return;
        }
        var defaults = new NotchSettings();
        Assert.Equal(defaults.Width, result.Width);
        Assert.Equal(defaults.Height, result.Height);
        Assert.Equal(defaults.EnableDynamicIslandMode, result.EnableDynamicIslandMode);
        Assert.Equal(defaults.HideCamera, result.HideCamera);
        Assert.Equal(defaults.IgnoreYouTubeAutoSubtitles, result.IgnoreYouTubeAutoSubtitles);
        Assert.Equal(defaults.ExpandedWidget, result.ExpandedWidget);
        Assert.Equal(defaults.NavTabOrder, result.NavTabOrder);
        Assert.Equal(defaults.SubtitlePriority, result.SubtitlePriority);
        Assert.False(result.EnableSpotifyCanvas);
    });

    [Fact]
    public void ContinuousSliderEditsKeepTheirDeadlineAndReleaseFlushesTheLatestPreview() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() => window.IsLoaded, "settings loaded", ct);
        window.FlushLivePreview();
        var previews = new List<double>();
        window.SettingsChanged += (_, settings) => previews.Add(settings.Opacity);
        window.OpacitySlider.Value = 40;
        var schedule = window.PreviewDebounce ?? throw new InvalidOperationException("Expected a scheduled preview.");
        long deadline = schedule.DueTimestamp;
        for (int value = 41; value <= 75; value++) window.OpacitySlider.Value = value;
        Assert.Equal(deadline, schedule.DueTimestamp);
        await WpfFrameWaiter.UntilAsync(() => previews.Count > 0, "continuous preview publishes before release", ct);
        Assert.Equal(.75, previews[^1], 3);

        window.OpacitySlider.Value = 80;
        window.RaiseEvent(new MouseButtonEventArgs(Mouse.PrimaryDevice, 0, MouseButton.Left) { RoutedEvent = Mouse.MouseUpEvent });
        Assert.Equal(.8, previews[^1], 3);
        Assert.False(schedule.IsEnabled);
        Assert.Null(fixture.Service.Applied);
    });

    [Fact]
    public void SearchModeKeepsSidebarHeightAndScrollExtentUnchanged() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.Show();
        window.NavigateToSection("Privacy");
        window.SyncNavIndicators(animate: false);
        window.UpdateLayout();
        var sidebarScroll = Assert.IsType<ScrollViewer>(window.NavItemsHost.Parent);
        double originalHeight = window.NavItemsStack.ActualHeight;
        double originalExtent = sidebarScroll.ExtentHeight;
        var originalScrollbar = sidebarScroll.ComputedVerticalScrollBarVisibility;
        var originalAppearanceSlot = LayoutInformation.GetLayoutSlot(window.NavAppearance);
        int originalRowCount = window.NavItemsStack.Children.OfType<Border>()
            .Count(row => row.Visibility == Visibility.Visible);

        foreach (string query in new[] { "opacity", "zzzzzz-no-setting-12345" })
        {
            window.ExecuteSearch(query);
            window.UpdateLayout();

            Assert.Equal(Visibility.Collapsed, window.NavSearching.Visibility);
            Assert.Equal(Visibility.Collapsed, window.NavActiveIndicator.Visibility);
            Assert.False(window.SelectionMotion.IsMoving);
            Assert.Equal(originalRowCount, window.NavItemsStack.Children.OfType<Border>()
                .Count(row => row.Visibility == Visibility.Visible));
            Assert.Equal(originalHeight, window.NavItemsStack.ActualHeight, 3);
            Assert.Equal(originalExtent, sidebarScroll.ExtentHeight, 3);
            Assert.Equal(originalScrollbar, sidebarScroll.ComputedVerticalScrollBarVisibility);
            Assert.Equal(originalAppearanceSlot, LayoutInformation.GetLayoutSlot(window.NavAppearance));
            Assert.Equal(window.NavSearchingText.Text, window.SectionHeroTitle.Text);
        }

        window.ExitSearchMode();
        window.SyncNavIndicators(animate: false);
        window.UpdateLayout();

        Assert.Equal("Privacy", window.ActiveSection);
        Assert.Equal(Visibility.Visible, window.NavActiveIndicator.Visibility);
        Assert.Equal(Visibility.Collapsed, window.NavSearching.Visibility);
        Assert.Equal(originalExtent, sidebarScroll.ExtentHeight, 3);
        Assert.Equal(LayoutInformation.GetLayoutSlot(window.NavPrivacy).Y + window.NavPrivacy.Margin.Top,
            window.NavActiveIndicatorTranslate.Y, 3);
    });

    [Fact]
    public void ExpandSearchExcludesUnrelatedSettingsMentioningExpandedNotch() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.ExecuteSearch("expand");

        Assert.NotEmpty(window.SearchResultsStack.Children);
        Assert.True(window.SearchResultsStack.IsAncestorOf(window.HoverExpandCheck));
        Assert.True(window.SearchResultsStack.IsAncestorOf(window.ExpandedWidgetLabel));
        Assert.False(window.SearchResultsStack.IsAncestorOf(window.BatterySourceRow));
        Assert.False(window.SearchResultsStack.IsAncestorOf(window.EnableWeatherCheck));
        Assert.False(window.SearchResultsStack.IsAncestorOf(window.SpotifyLyricsRow));

        window.ExecuteSearch("clock");
        Assert.True(window.SearchResultsStack.IsAncestorOf(window.WidgetCombo));
        window.ExecuteSearch("expand");
        Assert.False(window.SearchResultsStack.IsAncestorOf(window.EnableWeatherCheck));
        window.ExitSearchMode();
        Assert.False(window.SearchResultsStack.IsAncestorOf(window.HoverExpandCheck));
    });

    [Fact]
    public void HiddenTitleMatchesDoNotSuppressVisibleDescriptionResults() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var style = (Style)window.FindResource("SettingRowBorder");
        var hidden = new StackPanel { Visibility = Visibility.Collapsed };
        var titleMatch = new Border { Style = style, Child = new TextBlock { Text = "searchspecifictoken" } };
        hidden.Children.Add(titleMatch);
        var content = new StackPanel();
        content.Children.Add(new TextBlock { Text = "Other setting" });
        content.Children.Add(new TextBlock { Text = "Description searchspecifictoken" });
        var visible = new Border { Style = style, Child = content };
        window.PanelAppearance.Children.Add(hidden);
        window.PanelAppearance.Children.Add(visible);

        window.ExecuteSearch("searchspecifictoken");

        Assert.Contains(visible, window.SearchResultsStack.Children.Cast<UIElement>());
        Assert.DoesNotContain(titleMatch, window.SearchResultsStack.Children.Cast<UIElement>());
        hidden.Visibility = Visibility.Visible;
        window.ExecuteSearch("searchspecifictoken");
        Assert.Contains(titleMatch, window.SearchResultsStack.Children.Cast<UIElement>());
        Assert.DoesNotContain(visible, window.SearchResultsStack.Children.Cast<UIElement>());
    });

    [Theory]
    [InlineData("label")]
    [InlineData("toggle")]
    [InlineData("slider")]
    public void NestedSettingNamesRemainSearchableAlongsideTopLevelMatches(string kind) => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var style = (Style)window.FindResource("SettingRowBorder");
        FrameworkElement nested = kind switch
        {
            "label" => new TextBlock { Text = "nestedsearchlabel", Style = (Style)window.FindResource("SettingTitleText") },
            "toggle" => new CheckBox { Content = "nestedsearchlabel" },
            "slider" => new ElasticSlider { Label = "nestedsearchlabel" },
            _ => throw new ArgumentOutOfRangeException(nameof(kind))
        };
        var content = new StackPanel();
        content.Children.Add(new TextBlock { Text = "Parent setting" });
        content.Children.Add(nested);
        var parentRow = new Border { Style = style, Child = content };
        var directRow = new Border { Style = style, Child = new TextBlock { Text = "nestedsearchlabel" } };
        window.PanelAppearance.Children.Add(parentRow);
        window.PanelAppearance.Children.Add(directRow);

        window.ExecuteSearch("nestedsearchlabel");

        Assert.Contains(parentRow, window.SearchResultsStack.Children.Cast<UIElement>());
        Assert.Contains(directRow, window.SearchResultsStack.Children.Cast<UIElement>());
    });

    [Fact]
    public void RepeatedSettingsQueriesReuseTextAndKeepUnchangedRowsAttached() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var title = new TextBlock { Text = "perfcachealpha" };
        var row = new ParentTrackingBorder { Style = (Style)window.FindResource("SettingRowBorder"), Child = title };
        window.PanelAppearance.Children.Add(row);
        window.ExecuteSearch("perfcachealpha");
        Assert.Contains(row, window.SearchResultsStack.Children.Cast<UIElement>());
        int parentChanges = row.ParentChanges;
        var indexedText = window.IndexedSearchText(row);
        window.ExecuteSearch("perfcachealpha");
        Assert.Equal(parentChanges, row.ParentChanges);
        Assert.Same(indexedText, window.IndexedSearchText(row));

        title.Text = "perfcacherenamed";
        window.ExecuteSearch("perfcacherenamed");
        Assert.Contains(row, window.SearchResultsStack.Children.Cast<UIElement>());
        Assert.NotEqual(indexedText, window.IndexedSearchText(row));
        window.ExecuteSearch("perfcachealpha");
        Assert.DoesNotContain(row, window.SearchResultsStack.Children.Cast<UIElement>());
    });

    [Fact]
    public void SettingsSearchReleasesReplacedDropdownItemsWhileTheWindowIsOpen() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        window.ExecuteSearch("clock");
        var combo = window.WidgetCombo;
        var retired = combo.Items.Cast<ComboBoxItem>().Select(item => new WeakReference(item)).ToArray();
        Assert.NotEmpty(retired);
        window.RepopulateWidgetComboPreservingSelection();
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
        Assert.All(retired, item => Assert.False(item.IsAlive));

        window.ExecuteSearch("newwidgetlabel");
        Assert.Empty(window.SearchResultsStack.Children);
        ((ComboBoxItem)combo.Items[0]).Content = "newwidgetlabel";
        window.ExecuteSearch("newwidgetlabel");
        Assert.NotEmpty(window.SearchResultsStack.Children);
    });

    [Fact]
    public void SearchDiffRestoresSourceOrderAndTracksAuthoredVisibilityAndItems() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new Fixture();
        var window = fixture.Window;
        var style = (Style)window.FindResource("SettingRowBorder");
        var first = new ParentTrackingBorder { Style = style, Child = new TextBlock { Text = "perfdiffalpha" } };
        var spacer = new TextBlock { Text = "spacer" };
        var choices = new ComboBox();
        choices.Items.Add("perfdiffbeta");
        var second = new ParentTrackingBorder { Style = style, Child = choices, Visibility = Visibility.Hidden };
        var third = new ParentTrackingBorder { Style = style, Child = new TextBlock { Text = "perfdiffgamma" } };
        foreach (UIElement child in new UIElement[] { first, spacer, second, third }) window.PanelAppearance.Children.Add(child);
        var original = window.PanelAppearance.Children.Cast<UIElement>().ToArray();

        window.ExecuteSearch("perfdiff");
        Assert.Equal(Visibility.Visible, second.Visibility);
        second.Visibility = Visibility.Collapsed;
        choices.Items.Clear();
        choices.Items.Add("perfdiffupdated");
        window.ExecuteSearch("perfdiffupdated");
        Assert.Contains(second, window.SearchResultsStack.Children.Cast<UIElement>());
        window.ExecuteSearch("perfdiffalpha");
        Assert.Same(window.PanelAppearance, second.Parent);
        Assert.Equal(Visibility.Collapsed, second.Visibility);
        window.ExitSearchMode();
        Assert.Equal(original, window.PanelAppearance.Children.Cast<UIElement>());
        Assert.Equal(Visibility.Collapsed, second.Visibility);
    });

    [Fact]
    public void OpeningSettingsDuringHiddenPreparationKeepsTheClaimedWindowVisible() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var fixture = new Fixture();
        var settings = new NotchSettings { Language = "en", AutoCheckUpdates = false };
        var window = new SettingsWindow(settings, fixture.Service, prepareForFirstShow: true);
        BackgroundTestWindows.ProtectInput(window);
        double expectedOpacity = window.Opacity;
        bool expectedActivation = window.ShowActivated;
        try
        {
            var preparation = window.PrepareForFirstShowAsync();
            window.ActivatePreparedWindow(settings, snapshotMatches: true, isHotkeyRegistered: true);
            Assert.Equal(0, window.MainShell.Opacity);
            window.Show();
            await preparation.WaitAsync(ct);
            Assert.True(window.IsVisible);
            Assert.Equal(expectedOpacity, window.Opacity);
            Assert.Equal(expectedActivation, window.ShowActivated);
            await WpfFrameWaiter.UntilAsync(() => window.MainShell.Opacity > 0, "settings first frame", ct);
            Assert.True(window.HasCompletedFirstShow);
            Assert.True(window.ShellScale.HasAnimatedProperties);
        }
        finally { window.Close(); }
    });

    private sealed class ParentTrackingBorder : Border
    {
        internal int ParentChanges { get; private set; }
        protected override void OnVisualParentChanged(DependencyObject oldParent)
        {
            ParentChanges++;
            base.OnVisualParentChanged(oldParent);
        }
    }

    private sealed class RecordingService : ISettingsApplicationService
    {
        internal NotchSettings? Applied { get; private set; }
        public NotchSettings Load() => new();
        public Task ApplyAsync(NotchSettings settings, CancellationToken ct = default)
        {
            Applied = settings.Clone();
            return Task.CompletedTask;
        }
        public Task<(NotchSettings Settings, bool RequiresRestart)> ImportAsync(string filePath, NotchSettings? currentSettings = null, CancellationToken ct = default) =>
            Task.FromResult((new NotchSettings(), false));
        public void Export(string filePath, NotchSettings settings) { }
        public bool IsAutoStartEnabled() => false;
    }
}
