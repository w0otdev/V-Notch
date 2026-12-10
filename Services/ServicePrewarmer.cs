using System;
using System.Threading.Tasks;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;

namespace VNotch.Services;

internal static class ServicePrewarmer
{
    private const string LogCategory = "PREWARM";
    private static int _trimPending;

    public static Task Prewarm(IServiceProvider provider)
    {
        if (provider == null) throw new ArgumentNullException(nameof(provider));

        return Task.Run(async () =>
        {
            try
            {
                // Give MainWindow time to finish its first frame layout and render before background warmups
                await Task.Delay(1200).ConfigureAwait(false);
                var currentThread = System.Threading.Thread.CurrentThread;
                var previousPriority = currentThread.Priority;
                try
                {
                    currentThread.Priority = System.Threading.ThreadPriority.BelowNormal;
                    RunBackgroundWarmups(provider);
                }
                finally
                {
                    currentThread.Priority = previousPriority;
                }
            }
            catch (Exception ex)
            {
                RuntimeLog.Error(LogCategory, ex, "Background warmup loop failed");
            }
        });
    }

    private static void RunBackgroundWarmups(IServiceProvider provider)
    {
        var settings = WarmupSettings(provider);
        bool warmSpotlight = settings?.EnableSpotlight != false;
        if (warmSpotlight)
        {
            WarmupSpotlight(provider);
        }

        WarmupBattery(provider);
        WarmupVolume(provider);

        RuntimeLog.Log(LogCategory, "background warmup complete");

        if (!warmSpotlight)
        {
            TrimWorkingSetIfRunningApp();
        }
    }

    internal static void ScheduleWorkingSetTrim()
    {
        if (System.Windows.Application.Current is not App { IsShutdownRequested: false })
        {
            return;
        }

        if (System.Threading.Interlocked.CompareExchange(ref _trimPending, 1, 0) != 0)
        {
            return;
        }

        _ = Task.Run(async () =>
        {
            try
            {
                // WPF releases closed-window composition resources on later frames.
                await Task.Delay(2000).ConfigureAwait(false);
                TrimWorkingSetIfRunningApp();
            }
            finally
            {
                System.Threading.Volatile.Write(ref _trimPending, 0);
            }
        });
    }

    internal static void TrimWorkingSetIfRunningApp()
    {
        if (System.Windows.Application.Current is not App { IsShutdownRequested: false })
        {
            return;
        }

        try
        {
            // These lifecycle calls discard UI/cache graphs; Optimized may skip
            // collection and leave them occupying old-generation heap regions.
            System.Runtime.GCSettings.LargeObjectHeapCompactionMode =
                System.Runtime.GCLargeObjectHeapCompactionMode.CompactOnce;
            GC.Collect(2, GCCollectionMode.Forced, blocking: false, compacting: true);
            _ = VNotch.Interop.ImagingNative.TrimWorkingSet();
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Working-set trim failed");
        }
    }

    private static void WarmupSpotlight(IServiceProvider provider)
    {
        try
        {
            provider.GetService<VNotch.Services.Spotlight.ISpotlightSearchBackend>()?.StartWarmupInBackground();
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Spotlight warmup failed");
        }
    }

    private static NotchSettings? WarmupSettings(IServiceProvider provider)
    {
        try
        {
            var settings = provider.GetService<ISettingsService>()?.Load();
            if (settings != null)
            {
                RuntimeLog.Log(LogCategory, $"settings loaded (lang={settings.Language})");

                if (settings.EnableSmartCrop)
                {
                    var artwork = provider.GetService<IMediaArtworkService>();
                    artwork?.ConfigureSmartCrop(true);
                }
            }
            return settings;
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Settings warmup failed");
            return null;
        }
    }

    private static void WarmupBattery(IServiceProvider provider)
    {
        try
        {
            var battery = provider.GetService<IBatteryService>();
            _ = battery?.GetBatteryInfo();
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Battery warmup failed");
        }
    }

    private static void WarmupVolume(IServiceProvider provider)
    {
        try
        {
            var volume = provider.GetService<IVolumeService>();
            if (volume != null && volume.IsAvailable)
            {
                _ = volume.GetVolume();
                _ = volume.GetMute();
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Volume warmup failed");
        }
    }

}
