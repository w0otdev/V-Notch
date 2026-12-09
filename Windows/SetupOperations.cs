using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading.Tasks;
using System.Windows;
using Microsoft.Win32;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch;

internal sealed record SetupInstallOptions(
    string SourceDirectory,
    string InstallDirectory,
    bool StartWithWindows,
    string Language = "en");

internal sealed record SetupProgressInfo(
    string StatusText,
    int CurrentStep = 0,
    int TotalSteps = 0,
    bool IsIndeterminate = false);

internal sealed record SetupInstallCallbacks(
    Func<Task> StopRunningInstances,
    Action<string, string> CreateShortcuts,
    Action<string, bool> ConfigureStartup,
    Action<string, string> RegisterUninstall,
    Action<string> SaveSettings);

internal static class SetupOperations
{

    internal const string UninstallRegistryPath = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\V-Notch";
    internal const string StartupRegistryPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
    internal const string AppRegistryPath = @"Software\V-Notch";
    internal const string LegacyInnoUninstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B2567AF4-8BAE-46D2-B83E-56539C82F888}_is1";

    public static string GetDefaultInstallDirectory() =>
        M14Native.SelectDefaultInstallDir();

    internal static string?[] ReadInstallDirectories(RegistryKey root) =>
        SetupUtilitiesNative.Execute<string?[]>(new { operation = "readDirectories", root = root.Name });

    internal static string SelectInstallDirectory(IEnumerable<string?> candidates, string fallback) =>
        SetupUtilitiesNative.Execute<string>(new { operation = "selectDirectory", candidates, fallback });

    internal static bool GetInitialStartupPreference(string installDirectory) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "initialStartup", path = installDirectory });

    public static bool IsRunningAsAdministrator() =>
        M14Native.CheckRequiresAdmin(Environment.SystemDirectory).IsAdmin;

    public static bool RequiresAdministratorForInstallPath(string installPath) =>
        M14Native.CheckRequiresAdmin(installPath).RequiresAdmin;

    public static async Task InstallAsync(SetupInstallOptions options, Action<SetupProgressInfo> reportProgress)
    {
        AppSessionCoordinator? ownedSession = null;
        AppSessionCoordinator? coordinator = AppSessionCoordinator.Current;
        if (coordinator is null)
        {
            ownedSession = AppSessionCoordinator.Create(
                language: options.Language,
                appVersion: AppIntegrityService.GetAppVersion(),
                setAsCurrent: false);
            coordinator = ownedSession;
        }

        try
        {
            _ = await coordinator.RunInstallAsync(options, reportProgress).ConfigureAwait(false);
        }
        finally
        {
            if (ownedSession is not null)
            {
                await ownedSession.DisposeAsync().ConfigureAwait(false);
            }
        }
    }

    internal static Task InstallAsync(
        SetupInstallOptions options,
        Action<SetupProgressInfo> reportProgress,
        SetupInstallCallbacks callbacks,
        string? recoveryRoot = null) =>
        Task.Run(() => SetupInstallBridge.Install(options, reportProgress, callbacks, recoveryRoot));

    public static void LaunchInstalledApp(string installDirectory) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "launchInstalled", directory = installDirectory, mode = "app" });

    public static void RunUninstallFlow(bool silent = false)
    {
        string installDirectory = InstallDirectoryCleanup.ValidateDirectory(AppContext.BaseDirectory);
        if (TryLaunchStandaloneUninstaller(installDirectory, silent))
        {
            Application.Current.Shutdown(0);
            return;
        }

        if (!SetupUtilitiesNative.Execute<bool>(new { operation = "validInstall", path = installDirectory }))
        {
            ShowUninstallMessageIfInteractive(silent, "setup.uninstall.invalidDir", "setup.uninstall.title", MessageBoxImage.Error);
            Application.Current.Shutdown(1);
            return;
        }

        if (!silent && MessageBox.Show(
                Loc.Get("setup.uninstall.confirm"),
                Loc.Get("setup.uninstall.title"),
                MessageBoxButton.YesNo,
                MessageBoxImage.Question) != MessageBoxResult.Yes)
        {
            Application.Current.Shutdown(1);
            return;
        }

        (bool requiresAdmin, bool isAdmin) = M14Native.CheckRequiresAdmin(installDirectory);
        if (requiresAdmin && !isAdmin)
        {
            ShowUninstallMessageIfInteractive(silent, "setup.uninstall.adminRequired", "setup.windowTitle", MessageBoxImage.Information);
            Application.Current.Shutdown(1);
            return;
        }

        Application.Current.Shutdown(ExecuteUninstallCleanupSteps(installDirectory) ? 0 : 2);
    }

    internal static bool ExecuteUninstallCleanupSteps(
        string installDirectory,
        Action? validateCleanupStartInfo = null,
        Action? stopRunningInstances = null,
        Action? removeStartup = null,
        Action? removeUninstallRegistry = null,
        Action? removeShortcuts = null,
        Action<string>? removeAppData = null,
        Action<string>? scheduleDirectoryCleanup = null)
    {
        bool allDefault = validateCleanupStartInfo is null
            && stopRunningInstances is null
            && removeStartup is null
            && removeUninstallRegistry is null
            && removeShortcuts is null
            && removeAppData is null
            && scheduleDirectoryCleanup is null;

        if (allDefault)
        {
            bool rustOk = M14Native.ExecuteUninstallSteps(installDirectory, out IReadOnlyList<string> warnings);
            foreach (string warning in warnings)
            {
                RuntimeLog.Warn("SETUP", warning);
            }

            if (!rustOk)
            {
                return false;
            }

            return RunBestEffortStep(() => InstallDirectoryCleanup.Schedule(installDirectory));
        }

        return SetupUninstallBridge.Execute(installDirectory,
        [
            validateCleanupStartInfo, stopRunningInstances, removeStartup, removeUninstallRegistry, removeShortcuts,
            removeAppData is null ? null : () => removeAppData(installDirectory),
            scheduleDirectoryCleanup is null ? null : () => scheduleDirectoryCleanup(installDirectory)
        ]);
    }

    internal static Task StopRunningInstanceAsync(Process process) =>
        AppProcessShutdown.StopAsync(process);

    internal static void CopyFileWithRetry(string sourceFile, string destinationFile, int maxRetries = 5, Action<int>? delay = null) =>
        SetupUtilitiesNative.Copy(sourceFile, destinationFile, maxRetries, delay);

    internal static void ConfigureStartup(string installedExePath, bool startWithWindows, Func<RegistryKey?> openKey)
    {
        using var key = openKey() ?? throw new InvalidOperationException(Loc.Get("setup.install.startupRegistryUnavailable"));
        SetupUtilitiesNative.Execute<bool>(new { operation = "configureStartup", key = key.Name, exe = installedExePath, start = startWithWindows });
    }

    internal static void InitializeSettingsFile(string settingsPath, string language) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "initializeSettings", path = settingsPath, language });

    internal static void RegisterUninstall(string installedExePath, string installDirectory, Func<string, RegistryKey?> openKey)
    {
        using var key = openKey(UninstallRegistryPath) ?? throw new InvalidOperationException(Loc.Get("setup.install.uninstallRegistryUnavailable"));
        using var app = openKey(AppRegistryPath);
        SetupUtilitiesNative.Execute<bool>(new { operation = "registerUninstall", key = key.Name, app = app?.Name,
            exe = installedExePath, directory = installDirectory, version = AppIntegrityService.GetAppVersion() });
    }

    internal static void RemoveUninstallRegistration(RegistryKey currentUserRoot, RegistryKey localMachineRoot) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "removeRegistration", user = currentUserRoot.Name, machine = localMachineRoot.Name });

    internal static void RemoveStartupRegistration(RegistryKey currentUserRoot) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "removeStartup", root = currentUserRoot.Name });

    internal static void RemoveInstalledAppFiles(string installDirectory) =>
        InstallDirectoryCleanup.RemoveInstalledAppFiles(installDirectory);

    internal static void RemoveTempInstallerArtifacts(string? tempDirectory = null) =>
        InstallDirectoryCleanup.RemoveTempInstallerArtifacts(tempDirectory);

    internal static void CreateShortcut(string shortcutPath, string targetPath, string workingDirectory) =>
        SetupUtilitiesNative.Execute<bool>(new { operation = "shortcut", path = shortcutPath, target = targetPath, directory = workingDirectory });

    private static bool TryLaunchStandaloneUninstaller(string installDirectory, bool silent)
    {
        try { return SetupUtilitiesNative.Execute<bool>(new { operation = "launchInstalled", directory = installDirectory,
            mode = silent ? "uninstallSilent" : "uninstall" }); }
        catch (Exception ex) { RuntimeLog.Warn("SETUP", $"Standalone uninstaller launch failed: {ex.Message}"); return false; }
    }

    private static void ShowUninstallMessageIfInteractive(
        bool silent,
        string messageKey,
        string titleKey,
        MessageBoxImage icon)
    {
        if (!silent)
        {
            MessageBox.Show(Loc.Get(messageKey), Loc.Get(titleKey), MessageBoxButton.OK, icon);
        }
    }

    private static bool RunBestEffortStep(Action? action)
    {
        if (action is null)
        {
            return true;
        }

        try
        {
            action();
            return true;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SETUP", $"Uninstall step failed: {ex.Message}");
            return false;
        }
    }

}
