using System.Diagnostics;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Interop;
using VNotch.Modules;
using VNotch.Services;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using VNotch.Windows;

namespace VNotch;

public partial class App : Application
{
    private SingleInstanceGuard? _guard;
    private AppSessionCoordinator? _session;
    private static int _fatalUiExceptionInProgress;
    private static string MutexName => SingleInstanceGuard.GetCurrentUserMutexName();
    private Task? _shutdownTask;
    private bool _servicesDisposed;
    internal bool IsShutdownRequested => _shutdownTask != null;

    internal static Task RequestShutdownAsync(int exitCode = 0)
    {
        if (Current is not App app) return Task.CompletedTask;
        if (!app.Dispatcher.CheckAccess())
            return app.Dispatcher.InvokeAsync(() => RequestShutdownAsync(exitCode)).Task.Unwrap();
        return app._shutdownTask ??= app.ShutdownCoreAsync(exitCode);
    }

    private async Task ShutdownCoreAsync(int exitCode)
    {
        // Keep the dispatcher pumping until queued disk writes and media shutdown finish.
        await Task.Yield();
        try
        {
            if (MainWindow is MainWindow window) await window.CleanupAsync();
            await VNotch.Services.AiUsage.AiAccountUsageMonitor.Shared.DisposeAsync();
            if (Services?.GetService<IMediaDetectionService>() is MediaDetectionService media)
                await media.DrainShutdownAsync();
            if (Services is IAsyncDisposable asyncDisposable)
                await asyncDisposable.DisposeAsync();
            else if (Services is IDisposable disposable)
                disposable.Dispose();
            _servicesDisposed = true;
            VNotch.Interop.M12Native.ShutdownBackdrop();
            VNotch.Interop.M05SessionChannel.Shared.Dispose();
            VNotch.Interop.M10SessionChannel.Shared.Dispose();
            await GpuMonitorService.DisposeSharedAsync();
            if (_session is not null)
            {
                await _session.DisposeAsync();
                _session = null;
            }
        }
        catch (Exception ex) { RuntimeLog.Error("APP-SHUTDOWN", ex, "Cleanup failed"); }
        finally
        {
            RuntimeLog.Log("SYSTEM", "Application exit");
            await RuntimeLog.ShutdownAsync(TimeSpan.FromSeconds(2));
            Shutdown(exitCode);
        }
    }

    private const int LOAD_LIBRARY_SEARCH_DEFAULT_DIRS = 0x00001000;
    private const int LOAD_LIBRARY_SEARCH_SYSTEM32 = 0x00000800;

    [LibraryImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetDefaultDllDirectories(int directoryFlags);

    public App()
    {
        TextRenderingPolicy.Initialize();
        WindowAnimationPolicy.Initialize();
        try
        {
            if (OperatingSystem.IsWindows())
            {
                SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS | LOAD_LIBRARY_SEARCH_SYSTEM32);
            }
        }
        catch
        {
            // Best effort on supported Windows platforms
        }

        CrashReporter.Initialize();
    }

    private const string IntegrityWarningTitleKey = "integrity.warningTitle";

    public static IServiceProvider Services { get; private set; } = null!;

    private static void SetServices(IServiceProvider services)
    {
        Services = services;
    }

    protected override async void OnStartup(StartupEventArgs e)
    {
        try
        {
            RegisterExceptionHandlers();

            M14Native.CliParseOutcome cli = M14Native.ParseCli(e.Args, Environment.ProcessPath);
            if (cli.Decision.Mode == M14Native.CliModePreviewQuota)
            {
                int result = cli.Parsed.PreviewQuotaArg is not null
                    ? VNotch.Services.AiUsage.AiQuotaPreview.Send(
                        cli.Parsed.PreviewQuotaArg,
                        cli.Parsed.PreviewQuotaProvider ?? "Codex")
                    : -1;
                Shutdown(result == 0 ? 0 : 2);
                return;
            }

            bool isSetupOrUninstall = cli.Parsed.IsSetupOrUninstall;
            bool specialStartup = isSetupOrUninstall;
#if DEBUG
            bool isDebugIntegrityTest = e.Args.Contains("--test-integrity") || e.Args.Contains("--test-hash");
            specialStartup |= isDebugIntegrityTest;
#endif
            if (!specialStartup && !EnsureSingleInstance(cli.Decision.Mode == M14Native.CliModeRestart)) return;

            System.Windows.Forms.Application.SetHighDpiMode(System.Windows.Forms.HighDpiMode.PerMonitorV2);

            if (isSetupOrUninstall)
            {
                using var earlySettings = new SettingsService();
                var loadedSettings = earlySettings.Load();
                NetworkPrivacy.Current.Apply(loadedSettings);
                AccentTheme.Apply(loadedSettings.AccentColor);
                WindowAnimationPolicy.SetInvisibleMode(loadedSettings.InvisibleMode);
                WindowAnimationPolicy.SetShadowEnabled(loadedSettings.EnableShadow);
                LocalizedPresentation.Initialize();
                Loc.SetLanguage(loadedSettings.Language);
                AnimationConfig.Configure(loadedSettings.AnimationFps, loadedSettings.AutoAnimationFps);
                _session = AppSessionCoordinator.Create(
                    language: loadedSettings.Language,
                    appVersion: AppIntegrityService.GetAppVersion());
                base.OnStartup(e);
                RunSetupOrUninstallAsync(cli, loadedSettings.Language).SafeFireAndForget("SETUP-STARTUP");
                return;
            }

            if (!specialStartup && System.IO.Path.Exists(AppPaths.LegacyLocalAppDataRoot)) M14Native.MigrateLegacyLocalData();
            var services = new ServiceCollection();
            ServiceConfigurator.ConfigureServices(services);
            SetServices(services.BuildServiceProvider());
            var mainSettingsService = Services.GetRequiredService<ISettingsService>();
            var mainSettings = mainSettingsService.Load();
            RuntimeLog.MinimumLevel = mainSettings.EnableDiagnosticLogging ? LogLevel.Debug : LogLevel.None;
            _session = AppSessionCoordinator.Create(
                language: mainSettings.Language,
                appVersion: AppIntegrityService.GetAppVersion());
            AccentTheme.Apply(mainSettings.AccentColor);
            NetworkPrivacy.Current.Apply(mainSettings);
            Services.GetRequiredService<IMediaDetectionService>().EnableBrowserUrlInspection =
                mainSettings.EnableBrowserUrlInspection;
            WindowAnimationPolicy.SetInvisibleMode(mainSettings.InvisibleMode);
            WindowAnimationPolicy.SetShadowEnabled(mainSettings.EnableShadow);
            LocalizedPresentation.Initialize();
            Loc.SetLanguage(mainSettings.Language);
            AppIntegrityService.IntegrityAlertPrompt = ShowIntegrityConfirmationDialog;
            AnimationConfig.Configure(mainSettings.AnimationFps, mainSettings.AutoAnimationFps);

#if DEBUG
            if (isDebugIntegrityTest)
            {
                if (e.Args.Contains("--test-hash"))
                {
                    AppIntegrityService.ShowIntegrityAlert(
                        Loc.Get(IntegrityWarningTitleKey),
                        Loc.Get("integrity.hashMismatch", AppIntegrityService.GetAppVersion()));
                }
                else
                {
                    AppIntegrityService.ShowIntegrityAlert(
                        Loc.Get(IntegrityWarningTitleKey),
                        Loc.Get("integrity.untrustedSource", "https://untrusted.example.invalid/V-Notch.exe"));
                }
                Shutdown(0);
                return;
            }
#endif

            ApplyProcessPriority(mainSettings.ProcessPriority);
            InteractionSounds.Initialize(mainSettings.EnableInteractionSounds, mainSettings.InteractionSoundVolume);

            var mainWindow = Services.GetRequiredService<MainWindow>();
            mainWindow.Show();

            // Let WPF present the shell before optional disk work and service warmup.
            await Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle);
            if (IsShutdownRequested || Dispatcher.HasShutdownStarted) return;
            SettingsWindow.ApplyGpuPreference(SettingsWindow.GetEffectiveGpuPreference(mainSettings));
            await RuntimeLog.InitializeNewSessionAsync("vnotch-debug.log");
            RuntimeLog.Log("SYSTEM", $"Application startup. Log file: {RuntimeLog.LogPath}");
            Services.GetRequiredService<AppFileCleanupService>().Start();
            mainWindow.RecordCurrentVersion();
            ServicePrewarmer.Prewarm(Services).SafeFireAndForget("PREWARM");

            base.OnStartup(e);
        }
        catch (Exception ex)
        {
            HandleStartupFailure(ex);
        }
    }

    internal static bool IsSetupOrUninstall(string[] args, string? processPath = null) =>
        M14Native.ParseCli(args, processPath).Parsed.IsSetupOrUninstall;

    private async Task RunSetupOrUninstallAsync(M14Native.CliParseOutcome cli, string language)
    {
        try
        {
            await HandleSetupOrUninstallAsync(cli, language);
        }
        catch (Exception ex)
        {
            HandleStartupFailure(ex);
        }
    }

    private void HandleStartupFailure(Exception ex)
    {
        CrashReporter.LogCrash("App.OnStartup", ex, "Fatal exception during application startup", isTerminating: true);
        try
        {
            MessageBox.Show(
                $"V-Notch encountered a fatal error during startup and must close.\n\nCrash details saved to:\n{CrashReporter.CrashLogPath}\n\nError: {ex.Message}",
                "V-Notch Startup Error", MessageBoxButton.OK, MessageBoxImage.Error);
        }
        catch
        {
            // The crash report remains available if displaying the error fails.
        }
        Shutdown(1);
    }

    private async Task<bool> HandleSetupOrUninstallAsync(M14Native.CliParseOutcome cli, string language)
    {
        await Task.Yield();
        bool isAutoUpdate = cli.Decision.Mode == M14Native.CliModeAutoUpdate;
        bool launchSetup = cli.Decision.Mode is M14Native.CliModeSetup or M14Native.CliModeAutoUpdate;

        if (launchSetup)
        {
            string installerPath = cli.Parsed.InstallerPath ?? Environment.ProcessPath ?? "";
            var (isTrusted, untrustedUrl) = AppIntegrityService.CheckDownloadOrigin(installerPath);
            if (!isTrusted && !string.IsNullOrWhiteSpace(untrustedUrl))
            {
                var options = new ConfirmationDialog.DialogOptions(
                    Title: Loc.Get(IntegrityWarningTitleKey),
                    ConfirmText: Loc.Get("integrity.openOfficialRepo"),
                    CancelText: Loc.Get("integrity.ignore"),
                    Icon: ConfirmationDialog.DialogIcon.Warning,
                    Style: ConfirmationDialog.DialogStyle.Danger);

                if (ConfirmationDialog.Show(null, Loc.Get("integrity.untrustedSource", untrustedUrl), options))
                {
                    SafeLauncher.TryOpenUrl(AppIntegrityService.OfficialReleasesUrl);
                    Shutdown(0);
                    return true;
                }
            }

            var setupWindow = new SetupWindow(cli.Parsed.SetupSource, language, isAutoUpdate: isAutoUpdate);
            setupWindow.ShowDialog();
            Shutdown(setupWindow.ResultExitCode);
            return true;
        }

        if (cli.Decision.Mode == M14Native.CliModeUninstall)
        {
            SetupOperations.RunUninstallFlow(cli.Decision.IsSilent != 0);
            return true;
        }

        return false;
    }

    private bool EnsureSingleInstance(bool isRestart)
    {
        _guard = new SingleInstanceGuard(MutexName);
        bool ownsMutex = _guard.TryAcquire();

        if (!ownsMutex && isRestart)
        {
            ownsMutex = _guard.TryWaitForPreviousInstance(TimeSpan.FromSeconds(10));
        }

        if (!ownsMutex)
        {
            MessageBox.Show(Loc.Get("error.alreadyRunning"), "V-Notch",
                MessageBoxButton.OK, MessageBoxImage.Information);
            Shutdown();
            return false;
        }

        return true;
    }

    private void RegisterExceptionHandlers()
    {
        DispatcherUnhandledException += OnDispatcherUnhandledException;
        AppDomain.CurrentDomain.UnhandledException += OnUnhandledDomainException;
        System.Threading.Tasks.TaskScheduler.UnobservedTaskException += OnUnobservedTaskException;
    }

    private static async void OnDispatcherUnhandledException(object? sender, System.Windows.Threading.DispatcherUnhandledExceptionEventArgs args)
    {
        // MessageBox.Show runs a nested dispatcher loop; guard against recursive
        // error dialogs from queued UI callbacks while a fatal dialog is open.
        if (Volatile.Read(ref _fatalUiExceptionInProgress) != 0)
        {
            args.Handled = true;
            return;
        }

        if (IsRecoverableException(args.Exception))
        {
            CrashReporter.LogCrash("DispatcherUnhandledException (Recovered)", args.Exception,
                "Recovered a known animation or media exception on the UI dispatcher", isTerminating: false);
            RuntimeLog.Error("UNHANDLED-UI-RECOVERED", args.Exception,
                "Recovered a known animation or media exception on the UI dispatcher");
            args.Handled = true;
            return;
        }

        if (Interlocked.Exchange(ref _fatalUiExceptionInProgress, 1) != 0)
        {
            args.Handled = true;
            return;
        }

        args.Handled = true;
        CrashReporter.LogCrash("DispatcherUnhandledException (Fatal)", args.Exception,
            "Fatal UI dispatcher exception; shutting down to avoid continuing in an unknown state", isTerminating: true);
        RuntimeLog.Error("UNHANDLED-UI-FATAL", args.Exception,
            "Unexpected UI dispatcher exception; shutting down to avoid continuing in an unknown state");
        try
        {
            await RuntimeLog.FlushAsync().WaitAsync(TimeSpan.FromSeconds(1));
        }
        catch (Exception)
        {
            // Best-effort log flush during fatal UI error; ignore timeouts or flush failures
        }

        try
        {
            string message = Loc.Get("app.fatalClose", $"{RuntimeLog.LogPath}\n{CrashReporter.CrashLogPath}");
            MessageBox.Show(
                message,
                "V-Notch Error",
                MessageBoxButton.OK,
                MessageBoxImage.Error);
        }
        finally
        {
            await RequestShutdownAsync(1);
        }
    }

    private static void OnUnhandledDomainException(object? sender, UnhandledExceptionEventArgs args)
    {
        CrashReporter.LogCrash("AppDomain.UnhandledException", args.ExceptionObject,
            "Background thread crash", isTerminating: args.IsTerminating);

        if (args.ExceptionObject is Exception ex)
        {
            RuntimeLog.Error("UNHANDLED-BG", ex, "Background thread crash");
        }
        else if (args.ExceptionObject != null)
        {
            RuntimeLog.Error("UNHANDLED-BG", $"Background thread crash with non-CLS object: {args.ExceptionObject}");
        }

        // CrashReporter above synchronously persists the fatal report. This
        // callback cannot delay CLR termination by awaiting the regular log queue.
        if (args.IsTerminating)
        {
            try
            {
                RuntimeLog.FlushAsync().SafeFireAndForget("CRASH-LOG-FLUSH");
            }
            catch (Exception)
            {
                // Best-effort flush before process termination; ignore flush failures
            }
        }
    }

    private static void OnUnobservedTaskException(object? sender, System.Threading.Tasks.UnobservedTaskExceptionEventArgs args)
    {
        CrashReporter.LogCrash("TaskScheduler.UnobservedTaskException", args.Exception,
            "Unobserved task exception", isTerminating: false);
        RuntimeLog.Error("UNOBSERVED-TASK", args.Exception?.InnerException ?? args.Exception!,
            "Unobserved task exception");
        args.SetObserved();
    }

    internal static void DisposeServicesOnExit(IServiceProvider services)
    {
        // Direct WPF exit can bypass ShutdownCoreAsync and the main window's asynchronous cleanup.
        if (services.GetService<Controllers.ISpotlightController>() is { } spotlight)
        {
            try
            {
                Task shutdownTask = spotlight.ShutdownAsync();
                if (!WaitWithDispatcherPump(shutdownTask, TimeSpan.FromSeconds(5)))
                {
                    RuntimeLog.Warn("SPOTLIGHT", "Timed out waiting for spotlight shutdown on exit.");
                }
                else
                {
                    shutdownTask.GetAwaiter().GetResult();
                }
            }
            catch (Exception ex)
            {
                RuntimeLog.Error("SPOTLIGHT", ex, "Spotlight shutdown failed during exit");
            }
        }
        if (services is IDisposable disposable) disposable.Dispose();
    }

    private static bool WaitWithDispatcherPump(Task task, TimeSpan timeout)
    {
        if (task.IsCompleted) return true;

        var dispatcher = System.Windows.Threading.Dispatcher.FromThread(Thread.CurrentThread);
        if (dispatcher is not { HasShutdownStarted: false, HasShutdownFinished: false })
            return task.Wait(timeout);

        var frame = new System.Windows.Threading.DispatcherFrame();
        using var timer = new System.Threading.Timer(
            _ => dispatcher.BeginInvoke(() => frame.Continue = false),
            null, timeout, Timeout.InfiniteTimeSpan);
        _ = task.ContinueWith(
            _ => dispatcher.BeginInvoke(() => frame.Continue = false),
            CancellationToken.None,
            TaskContinuationOptions.ExecuteSynchronously,
            TaskScheduler.Default);
        if (!task.IsCompleted)
            System.Windows.Threading.Dispatcher.PushFrame(frame);
        return task.IsCompleted;
    }

    protected override void OnExit(ExitEventArgs e)
    {
        InteractionSounds.Shutdown();
        SpotlightSfxPlayer.Shutdown();
        try { WhiteNoiseService.Shutdown(); } catch { /* Best-effort pause during shutdown. */ }
        try
        {
            if (!_servicesDisposed && Services != null)
                DisposeServicesOnExit(Services);

            _guard?.Dispose();
            _session?.Dispose();
            _session = null;
            VNotch.Controllers.MagnifierCaptureSource.ShutdownShared();
            VNotch.Interop.M12Native.ShutdownBackdrop();
            VNotch.Interop.M05SessionChannel.Shared.Dispose();
            VNotch.Interop.M10SessionChannel.Shared.Dispose();
            if (!_servicesDisposed) RuntimeLog.Log("SYSTEM", "Application exit");
            base.OnExit(e);
        }
        finally
        {
            RuntimeLog.ShutdownAsync(TimeSpan.FromSeconds(2)).SafeFireAndForget("EXIT-LOG-DRAIN");
        }
    }

    public static void RestartApplication() => RestartApplication(Process.Start);

    internal static void RestartApplication(Func<ProcessStartInfo, Process?> startProcess)
    {
        var app = Current as App;
        if (app != null && !app.Dispatcher.CheckAccess())
        {
            app.Dispatcher.Invoke(() => RestartApplication(startProcess));
            return;
        }

        var exePath = Environment.ProcessPath;
        if (string.IsNullOrEmpty(exePath)) return;

        if (app?.IsShutdownRequested == true) return;

        try
        {
            var startInfo = new ProcessStartInfo(exePath)
            {
                UseShellExecute = false,
                WorkingDirectory = AppContext.BaseDirectory
            };
            startInfo.ArgumentList.Add("--restart");
            using var process = startProcess(startInfo);
            if (process == null)
            {
                return;
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("APP", ex, "Restart failed");
            return;
        }

        RequestShutdownAsync().SafeFireAndForget("APP-RESTART");
    }

    private static bool IsRecoverableException(Exception ex)
    {
        return ex is RecoverableAnimationException
            or RecoverableMediaException
            or System.Runtime.InteropServices.COMException { HResult: not unchecked((int)0x88980406) };
    }

    internal static void ApplyProcessPriority(string priority)
    {
        ProcessPriorityPolicy.Apply(priority);
    }

    private static bool ShowIntegrityConfirmationDialog(string title, string message)
    {
        var options = new ConfirmationDialog.DialogOptions(
            Title: title,
            ConfirmText: Loc.Get("integrity.openOfficialRepo"),
            CancelText: Loc.Get("integrity.ignore"),
            Icon: ConfirmationDialog.DialogIcon.Warning,
            Style: ConfirmationDialog.DialogStyle.Danger);
        return ConfirmationDialog.Show(Current?.MainWindow, message, options);
    }
}
