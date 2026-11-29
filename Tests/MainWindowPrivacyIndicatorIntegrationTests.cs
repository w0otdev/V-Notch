using System.Reflection;
using System.Windows;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Modules;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowPrivacyIndicatorIntegrationTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Fact]
    public void CameraStopClearsTheAnimatedDotCleanly()
        => SharedStaTestRunner.RunAsync(async ct =>
    {
        int uiThread = Environment.CurrentManagedThreadId;
        var service = new PrivacyIndicatorService(TimeSpan.FromMilliseconds(500));
        GreetingAcceptanceTests.MainWindowFixture? fixture = null;
        try
        {
            fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
                configureSettings: settings =>
                {
                    settings.EnableLocalOnlyMode = true;
                    settings.EnablePrivacyIndicators = true;
                },
                configureServices: services =>
                {
                    services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService());
                    services.AddSingleton(service);
                });
            var window = fixture.Window;
            window.NotchBorder.Width = 300;
            window.NotchBorder.Height = 40;
            var module = Field<PrivacyIndicatorModule>(window, "_privacyModule");
            var publishThreads = new System.Collections.Concurrent.ConcurrentBag<int>();
            service.StateChanged += (_, _) => publishThreads.Add(Environment.CurrentManagedThreadId);
            module.Start();

            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
            deadline.CancelAfter(TimeSpan.FromSeconds(10));
            for (int cycle = 0; cycle < 2; cycle++)
            {
                await Task.Run(() => service.PublishTestState(new PrivacyIndicatorState(
                    MicrophoneInUse: false,
                    CameraInUse: true,
                    ScreenRecordingActive: false,
                    MicrophoneConsumers: Array.Empty<string>(),
                    CameraConsumers: new[] { "Recorder" })), deadline.Token);

                await WpfFrameWaiter.UntilAsync(() =>
                    window.PrivacyIndicatorPanel.Visibility == Visibility.Visible &&
                    DependencyPropertyHelper.GetValueSource(window.PrivacyDot, UIElement.OpacityProperty).IsAnimated,
                    "camera privacy dot is visible and breathing", deadline.Token);
                Assert.True(service.CurrentState.CameraInUse);
                Assert.False(service.CurrentState.MicrophoneInUse);

                await Task.Run(() => service.PublishTestState(PrivacyIndicatorState.Empty), deadline.Token);

                await WpfFrameWaiter.UntilAsync(() =>
                    window.PrivacyIndicatorPanel.Visibility == Visibility.Collapsed &&
                    window.PrivacyDot.Visibility == Visibility.Collapsed,
                    "camera stop hides the privacy dot", deadline.Token);

                Assert.Equal(PrivacyIndicatorState.Empty, service.CurrentState);
                Assert.False(DependencyPropertyHelper.GetValueSource(window.PrivacyDot, UIElement.OpacityProperty).IsAnimated);
                Assert.Equal(1d, window.PrivacyDot.Opacity);
                Assert.True(module.IsRunning);
            }

            Assert.NotEmpty(publishThreads);
            Assert.All(publishThreads, thread => Assert.Equal(uiThread, thread));
        }
        finally
        {
            service.Stop();
            service.Dispose();
            try { await service.CleanupCompletion.WaitAsync(TimeSpan.FromSeconds(5)); }
            finally { fixture?.Dispose(); }
        }
    });

    private static T Field<T>(object target, string name)
        => (T)target.GetType().GetField(name, Private)!.GetValue(target)!;
}
