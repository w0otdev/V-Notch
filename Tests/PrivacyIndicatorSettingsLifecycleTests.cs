using System.Reflection;
using System.Windows;
using System.Windows.Threading;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class PrivacyIndicatorSettingsLifecycleTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Fact]
    public void DisabledIndicatorsStopPollingAndReenableUsesFreshActivity() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var privacy = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(200));
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
            configureSettings: settings => { settings.EnablePrivacyIndicators = false; settings.EnableLocalOnlyMode = true; },
            configureServices: services =>
            {
                services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService());
                services.AddSingleton(_ => privacy);
            });
        var window = fixture.Window;
        var module = Field<PrivacyIndicatorModule>(window, "_privacyModule");
        var settings = Field<NotchSettings>(window, "_settings");
        Assert.False(module.IsRunning);
        typeof(MainWindow).GetField("_coreModulesStarted", Private)!.SetValue(window, true);
        Apply(window, settings, false);
        Assert.False(module.IsRunning);

        Apply(window, settings, true);
        Assert.True(module.IsRunning);
        privacy.PublishTestState(PrivacyIndicatorState.Empty with { ScreenRecordingActive = true });
        await WpfFrameWaiter.UntilAsync(() => module.CurrentState.ScreenRecordingActive &&
            window.PrivacyIndicatorPanel.Visibility == Visibility.Visible, "first privacy evidence", ct);

        Apply(window, settings, false);
        Assert.False(module.IsRunning);
        await WpfFrameWaiter.UntilAsync(() => window.PrivacyIndicatorPanel.Visibility == Visibility.Collapsed, "disabled privacy dot", ct);

        Apply(window, settings, true);
        Assert.False(module.CurrentState.ScreenRecordingActive);
        Assert.Equal(Visibility.Collapsed, window.PrivacyIndicatorPanel.Visibility);
    });

    [Fact]
    public void QueuedPrivacyEvidenceIsRejectedAcrossToggleButPreservedWhenSettingsAreReapplied() => SharedStaTestRunner.RunAsync(async ct =>
    {
        using var privacy = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(200));
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
            configureSettings: settings => { settings.EnablePrivacyIndicators = false; settings.EnableLocalOnlyMode = true; },
            configureServices: services =>
            {
                services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService());
                services.AddSingleton(_ => privacy);
            });
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        typeof(MainWindow).GetField("_coreModulesStarted", Private)!.SetValue(window, true);
        try
        {
            Apply(window, settings, true);
            QueueActiveEvidence(window);
            Apply(window, settings, false);
            Apply(window, settings, true);
            await window.Dispatcher.InvokeAsync(() => { }, DispatcherPriority.Background, ct);
            Assert.Equal(Visibility.Collapsed, window.PrivacyIndicatorPanel.Visibility);
            Assert.False(Field<PrivacyIndicatorState>(window, "_lastPrivacyState").AnyInUse);

            QueueActiveEvidence(window);
            typeof(MainWindow).GetMethod("ApplySettings", Private, null, new[] { typeof(NotchSettings), typeof(bool) }, null)!
                .Invoke(window, new object?[] { null, false });
            await window.Dispatcher.InvokeAsync(() => { }, DispatcherPriority.Background, ct);
            Assert.Equal(Visibility.Visible, window.PrivacyIndicatorPanel.Visibility);
        }
        finally
        {
            Apply(window, settings, false);
        }
    });

    private static void QueueActiveEvidence(MainWindow window)
        => typeof(MainWindow).GetMethod("PrivacyModule_StateChanged", Private)!
            .Invoke(window, new object?[] { null, PrivacyIndicatorState.Empty with { ScreenRecordingActive = true } });

    private static void Apply(MainWindow window, NotchSettings settings, bool enabled)
    {
        var previous = settings.Clone();
        settings.EnablePrivacyIndicators = enabled;
        typeof(MainWindow).GetMethod("ApplySettings", Private, null, new[] { typeof(NotchSettings), typeof(bool) }, null)!
            .Invoke(window, new object?[] { previous, false });
    }

    private static T Field<T>(object target, string name)
        => (T)target.GetType().GetField(name, Private)!.GetValue(target)!;
}
