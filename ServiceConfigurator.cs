using System.Windows;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using VNotch.Windows;

namespace VNotch;

/// <summary>Registers the application composition without constructing a WPF Application.</summary>
public static class ServiceConfigurator
{
    public static void ConfigureServices(IServiceCollection services)
    {
        services.AddSingleton<ISettingsService, SettingsService>();
        services.AddSingleton<IStartupManager, WindowsStartupManager>();
        services.AddSingleton<ISettingsApplicationService, SettingsApplicationService>();
        services.AddSingleton<IMediaMetadataLookupService>(sp =>
            new MediaMetadataLookupService(sp.GetRequiredService<ISettingsService>()));
        services.AddSingleton<IMediaArtworkService, MediaArtworkService>();
        services.AddSingleton<IWindowTitleScanner, WindowTitleScanner>();
        services.AddSingleton<IMediaDetectionService, MediaDetectionService>();
        services.AddSingleton<IVolumeService, VolumeService>();
        services.AddSingleton<AudioMixerService>();
        services.AddSingleton<Func<AudioMixerService>>(sp => () => sp.GetRequiredService<AudioMixerService>());
        services.AddSingleton<Func<IVolumeService>>(sp => () => sp.GetRequiredService<IVolumeService>());
        services.AddSingleton<IBatteryService, BatteryServiceImpl>();
        services.AddSingleton(sp => new BluetoothMonitorService(Application.Current.Dispatcher));
        services.AddSingleton<PrivacyIndicatorService>();
        services.AddSingleton<IDispatcherService>(sp =>
            new DispatcherService(Application.Current.Dispatcher));
        services.AddSingleton<IUpdateService, UpdateService>();
        services.AddSingleton<AppFileCleanupService>();
        services.AddSingleton<IWeatherService, WeatherService>();
        services.AddSingleton<SpotlightSessionChannel>();
        services.AddSingleton<SpotlightSearchService>(sp =>
            new SpotlightSearchService(sp.GetRequiredService<SpotlightSessionChannel>()));
        services.AddSingleton<ISpotlightSearchBackend>(sp => sp.GetRequiredService<SpotlightSearchService>());
        services.AddSingleton<SpotlightUsageStore>(sp =>
            new SpotlightUsageStore(sp.GetRequiredService<SpotlightSearchService>()));
        services.AddSingleton<SpotlightLauncher>(sp =>
            new SpotlightLauncher(sp.GetRequiredService<SpotlightSearchService>()));
        services.AddSingleton<SpotlightViewModel>();
        services.AddSingleton<SpotlightAiService>(sp =>
            new SpotlightAiService(sp.GetRequiredService<SpotlightSessionChannel>()));
        services.AddSingleton<IChatRepository>(sp =>
            new SpotlightChatStore(sp.GetRequiredService<SpotlightSessionChannel>()));
        services.AddSingleton(sp => new SpotlightWindow(
            sp.GetRequiredService<SpotlightViewModel>(),
            sp.GetRequiredService<SpotlightLauncher>(),
            aiService: sp.GetRequiredService<SpotlightAiService>(),
            chatStore: sp.GetRequiredService<IChatRepository>()));
        services.AddSingleton<Controllers.ISpotlightController>(sp =>
            new Controllers.SpotlightController(() => sp.GetRequiredService<SpotlightWindow>()));
        services.AddSingleton<Controllers.NotchTransitionCoordinator>();
        services.AddSingleton<INotchNavigation>(sp => sp.GetRequiredService<Controllers.NotchTransitionCoordinator>());
        // This is the application state owner used by both the running window and unit tests.
        services.AddSingleton<ShellViewModel>();

        services.AddSingleton<BatteryModule>();
        services.AddSingleton<CalendarModule>();
        services.AddSingleton<BluetoothModule>();
        services.AddSingleton<PrivacyIndicatorModule>();
        services.AddSingleton<WeatherModule>();
        services.AddSingleton<SystemMonitorModule>();
        services.AddSingleton<IModuleLifecycleManager>(sp =>
        {
            var host = new ModuleLifecycleManager();
            host.Register(sp.GetRequiredService<BatteryModule>());
            host.Register(sp.GetRequiredService<CalendarModule>());
            host.Register(sp.GetRequiredService<BluetoothModule>());
            host.Register(sp.GetRequiredService<PrivacyIndicatorModule>());
            host.Register(sp.GetRequiredService<WeatherModule>());
            host.Register(sp.GetRequiredService<SystemMonitorModule>());
            return host;
        });

        services.AddSingleton<MainWindow>();
    }
}
