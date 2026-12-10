using System.Windows;
using System.Windows.Media;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Contracts;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowDependencyTests
{
    [Fact]
    public void ClosingMainWindowLeavesInjectedDependenciesAliveUntilProviderDisposal() => SharedStaTestRunner.Run(() =>
    {
        BackgroundTestWindows.EnsureApplicationResources();
        var settings = new FakeSettingsService(new NotchSettings
        {
            EnableSpotlight = false,
            AutoCheckUpdates = false,
            EnableWeather = false,
            KeepMediaPinnedOnTrackChange = true,
            EnableSmartCrop = true
        });
        var media = new FakeMediaDetectionService();
        var spotlight = new TrackingSpotlightController();
        var moduleHost = new TrackingModuleHost();
        var services = new ServiceCollection();
        ServiceConfigurator.ConfigureServices(services);
        services.AddSingleton<ISettingsService>(settings);
        // Factory registrations make the container own these tracking instances.
        services.AddSingleton<IMediaDetectionService>(_ => media);
        services.AddSingleton<ISpotlightController>(_ => spotlight);
        services.AddSingleton<IModuleLifecycleManager>(_ => moduleHost);
        services.AddSingleton<IDispatcherService>(new FakeDispatcherService());
        using var provider = services.BuildServiceProvider();
        var window = provider.GetRequiredService<MainWindow>();
        try
        {
            Assert.Same(provider.GetRequiredService<ShellViewModel>(), window.DataContext);
            Assert.Same(settings, provider.GetRequiredService<ISettingsService>());
            Assert.Same(media, provider.GetRequiredService<IMediaDetectionService>());

            var viewModel = provider.GetRequiredService<ShellViewModel>();
            var coordinator = provider.GetRequiredService<NotchTransitionCoordinator>();
            int mediaUpdates = 0;
            viewModel.MediaInfoUpdated += (_, _) => mediaUpdates++;
            window.RecordCurrentVersion();
            var latest = settings.Load();
            Assert.Equal(AppVersion.Current, latest.LastRunVersion);
            window.Close();

            Assert.Equal(0, media.DisposeCount);
            Assert.Equal(0, spotlight.DisposeCount);
            Assert.Equal(0, moduleHost.DisposeCount);
            Assert.Null(viewModel.Progress.IsExpandedCheck);
            Assert.Null(coordinator.CanInitiateTransition);
            media.RaiseMediaChanged(new MediaInfo { CurrentTrack = "Still running", IsAnyMediaPlaying = true });
            Assert.Equal(1, mediaUpdates);
            coordinator.RequestView(NotchView.Timer, "AfterWindowClose");
            Assert.Equal(NotchView.Timer, coordinator.Snapshot.TargetView);

            provider.Dispose();
            Assert.Equal(1, media.DisposeCount);
            Assert.Equal(1, spotlight.DisposeCount);
            Assert.Equal(1, moduleHost.DisposeCount);
            media.RaiseMediaChanged(new MediaInfo { CurrentTrack = "After disposal" });
            Assert.Equal(1, mediaUpdates);
        }
        finally { window.Close(); }
    });

    [Fact]
    public void StartupVersionWriteKeepsTheResolvedMonitorAcrossReopen() => SharedStaTestRunner.RunAsync(async () =>
    {
        BackgroundTestWindows.EnsureApplicationResources();
        using var folder = new TempFolder();
        string path = System.IO.Path.Combine(folder.Path, "settings.json");
        var monitor = MonitorSelection.GetChoices().First();
        await using (var settings = new SettingsService(path))
        {
            await settings.SaveAsync(new NotchSettings
            {
                MonitorIndex = monitor.Index,
                MonitorDeviceId = "",
                LastRunVersion = "1.0",
                EnableSpotlight = false,
                AutoCheckUpdates = false,
                EnableWeather = false
            });
            var appSnapshot = settings.Load();
            Assert.Empty(appSnapshot.MonitorDeviceId);
            var services = new ServiceCollection();
            ServiceConfigurator.ConfigureServices(services);
            services.AddSingleton<ISettingsService>(settings);
            services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService());
            services.AddSingleton<IModuleLifecycleManager>(new TrackingModuleHost());
            services.AddSingleton<IDispatcherService>(new FakeDispatcherService());
            await using var provider = services.BuildServiceProvider();
            var window = provider.GetRequiredService<MainWindow>();
            try
            {
                window.RecordCurrentVersion();
                Assert.Empty(appSnapshot.MonitorDeviceId);
                Assert.Equal("1.0", appSnapshot.LastRunVersion);
            }
            finally
            {
                window.Close();
            }
        }

        using var reopened = new SettingsService(path);
        var persisted = reopened.Load();
        Assert.Equal(monitor.Id, persisted.MonitorDeviceId);
        Assert.Equal(AppVersion.Current, persisted.LastRunVersion);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void FailedTrayRestartKeepsTheIconAndModulesActive(bool throws) => SharedStaTestRunner.RunAsync(async ct =>
    {
        var modules = new TrackingModuleHost();
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
            configureServices: services => services.AddSingleton<IModuleLifecycleManager>(modules));
        var window = fixture.Window;
        window.ShowActivated = false;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() => window.TrayIcon.Icon != null, "tray icon loaded", ct);
        var icon = window.TrayIcon.Icon!;
        System.Diagnostics.ProcessStartInfo? attempt = null;
        window.StartRestartProcess = info =>
        {
            attempt = info;
            if (throws) throw new System.ComponentModel.Win32Exception("Test launch failure");
            return null;
        };
        window.MenuRestart.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.MenuItem.ClickEvent));
        Assert.NotNull(attempt);
        Assert.Contains("--restart", attempt.ArgumentList);
        Assert.Equal(0, modules.StopCount);
        Assert.Same(icon, window.TrayIcon.Icon);
        Assert.NotEqual(IntPtr.Zero, icon.Handle);
    });

    private sealed class TrackingSpotlightController : ISpotlightController
    {
        public int DisposeCount { get; private set; }
        public bool IsHotkeyRegistered => false;
        public void Initialize(Window host, NotchSettings settings) { }
        public void ApplySettings(NotchSettings settings) { }
        public Task ShutdownAsync() => Task.CompletedTask;
        public void Dispose() => DisposeCount++;
    }

    private sealed class TrackingModuleHost : IModuleLifecycleManager
    {
        public int DisposeCount { get; private set; }
        public IReadOnlyCollection<INotchModule> Modules => Array.Empty<INotchModule>();
        public void Register(INotchModule module) { }
        public void InitializeAll() { }
        public void StartAll() { }
        public int StopCount { get; private set; }
        public void StopAll() => StopCount++;
        public T? Get<T>() where T : class, INotchModule => null;
        public void Dispose() => DisposeCount++;
    }
}
