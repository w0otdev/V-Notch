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
    private const string AppName = "V-Notch";
    private const string AppExeName = "V-Notch.exe";
    private const string UninstallerExeName = "uninstall.exe";
    private const string Publisher = "w0otdev";
#pragma warning disable S1075 // Official project repository URL for Windows uninstall registry
    private static readonly string AppUrl = string.Concat("https://", "github.com/w0otdev/V-Notch");
#pragma warning restore S1075

    internal const string UninstallRegistryPath = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\V-Notch";
    internal const string StartupRegistryPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
    internal const string AppRegistryPath = @"Software\V-Notch";
    internal const string LegacyInnoUninstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B2567AF4-8BAE-46D2-B83E-56539C82F888}_is1";

    public static string GetDefaultInstallDirectory() =>
        M14Native.SelectDefaultInstallDir();

    internal static string?[] ReadInstallDirectories(RegistryKey root)
    {
        using var uninstallKey = root.OpenSubKey(UninstallRegistryPath);
        using var appKey = root.OpenSubKey(AppRegistryPath);
        using var legacyKey = root.OpenSubKey(LegacyInnoUninstallKey);
        return
        [
            uninstallKey?.GetValue("InstallLocation") as string,
            appKey?.GetValue("InstallDir") as string,
            legacyKey?.GetValue("InstallLocation") as string,
            legacyKey?.GetValue("Inno Setup: App Path") as string
        ];
    }

    internal static string SelectInstallDirectory(IEnumerable<string?> candidates, string fallback)
    {
        foreach (string? candidate in candidates)
        {
            if (string.IsNullOrWhiteSpace(candidate))
            {
                continue;
            }

            try
            {
                string directory = InstallDirectoryCleanup.ValidateDirectory(candidate);
                if (File.Exists(Path.Combine(directory, AppExeName)))
                {
                    return directory;
                }
            }
            catch (Exception ex) when (ex is ArgumentException or IOException or UnauthorizedAccessException)
            {
                // Ignore invalid or inaccessible candidate paths during install discovery.
            }
        }

        return fallback;
    }

    internal static bool GetInitialStartupPreference(string installDirectory)
    {
        if (!File.Exists(Path.Combine(installDirectory, AppExeName)))
        {
            return true;
        }

        using var runKey = Registry.CurrentUser.OpenSubKey(StartupRegistryPath);
        return runKey?.GetValue(AppName) is string command && !string.IsNullOrWhiteSpace(command);
    }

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

    internal static async Task InstallAsync(
        SetupInstallOptions options,
        Action<SetupProgressInfo> reportProgress,
        SetupInstallCallbacks callbacks,
        string? recoveryRoot = null)
    {
        await Task.Run(async () =>
        {
            string sourceDirectory = Path.GetFullPath(options.SourceDirectory);
            string installDirectory = InstallDirectoryCleanup.ValidateInstallDirectory(options.InstallDirectory);
            if (SafeFileDeletion.PathsOverlap(sourceDirectory, installDirectory))
            {
                throw new ArgumentException("The installation payload and destination must be separate folders.");
            }

            string sourceExePath = Path.Combine(sourceDirectory, AppExeName);
            if (!Directory.Exists(sourceDirectory))
            {
                throw new DirectoryNotFoundException(Loc.Get("setup.install.sourceFolderMissing", sourceDirectory));
            }

            if (!File.Exists(sourceExePath))
            {
                throw new FileNotFoundException(Loc.Get("setup.install.sourceExeMissing", AppExeName), sourceExePath);
            }

            SafeFileDeletion.ValidatePath(sourceDirectory);
            List<(string SourcePath, string RelativePath)> payloadEntries = CollectPayloadEntries(sourceDirectory);
            Dictionary<string, InstallDirectoryCleanup.InstalledFile> previousFiles = LoadPreviousManifestMap(installDirectory);

            string backup = Path.Combine(
                recoveryRoot ?? Path.Combine(Path.GetTempPath(), AppName),
                Guid.NewGuid().ToString("N") + ".recovery");
            SafeFileDeletion.ValidatePath(backup);
            using IDisposable backupLease = AppFileCleanupService.Protect(backup);
            Directory.CreateDirectory(backup);

            var originals = new Dictionary<string, string?>();
            var unownedBackups = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            bool committed = false;
            bool recoveryFailed = false;
            try
            {
                reportProgress(new SetupProgressInfo(Loc.Get("setup.install.closingRunning"), IsIndeterminate: true));
                await callbacks.StopRunningInstances().ConfigureAwait(false);

                reportProgress(new SetupProgressInfo(Loc.Get("setup.install.preparingFolder"), IsIndeterminate: true));
                Directory.CreateDirectory(installDirectory);

                int totalFiles = payloadEntries.Count;
                if (totalFiles == 0)
                {
                    throw new InvalidOperationException(Loc.Get("setup.install.payloadEmpty"));
                }

                CopyPayloadAndTrackOriginals(
                    payloadEntries,
                    installDirectory,
                    backup,
                    previousFiles,
                    originals,
                    unownedBackups,
                    reportProgress);

                WriteInstallManifestAndTrackOriginal(installDirectory, backup, payloadEntries, originals);
                committed = true;

                PruneStaleFiles(installDirectory, payloadEntries, previousFiles);
                RunPostInstallCallbacks(installDirectory, options, totalFiles, reportProgress, callbacks);
            }
            catch (Exception installError) when (!committed)
            {
                recoveryFailed = RollbackPreCommit(originals, backup, installError);
                throw;
            }
            finally
            {
                CleanupRecoveryFolder(recoveryFailed, committed, backup, originals, unownedBackups);
            }
        });
    }

    public static void LaunchInstalledApp(string installDirectory)
    {
        string installedExePath = Path.Combine(installDirectory, AppExeName);
        if (!File.Exists(installedExePath))
        {
            return;
        }

        using var launched = Process.Start(new ProcessStartInfo(installedExePath)
        {
            UseShellExecute = true,
            WorkingDirectory = installDirectory
        });
    }

    public static void RunUninstallFlow(bool silent = false)
    {
        string installDirectory = InstallDirectoryCleanup.ValidateDirectory(AppContext.BaseDirectory);
        string uninstallerPath = Path.Combine(installDirectory, UninstallerExeName);
        if (File.Exists(uninstallerPath) && TryLaunchStandaloneUninstaller(uninstallerPath, installDirectory, silent))
        {
            Application.Current.Shutdown(0);
            return;
        }

        string? driveRoot = Path.GetPathRoot(installDirectory);
        bool isDriveRoot = string.Equals(
            driveRoot?.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar),
            installDirectory,
            StringComparison.OrdinalIgnoreCase);

        if (string.IsNullOrWhiteSpace(installDirectory) || isDriveRoot || !File.Exists(Path.Combine(installDirectory, AppExeName)))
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

        if (!RunBestEffortStep(validateCleanupStartInfo))
        {
            return false;
        }

        if (!RunBestEffortStep(stopRunningInstances))
        {
            return false;
        }

        _ = RunBestEffortStep(removeStartup);
        _ = RunBestEffortStep(removeUninstallRegistry);
        _ = RunBestEffortStep(removeShortcuts);
        _ = RunBestEffortStep(removeAppData is null ? null : () => removeAppData(installDirectory));
        return RunBestEffortStep(scheduleDirectoryCleanup is null ? null : () => scheduleDirectoryCleanup(installDirectory));
    }

    internal static Task StopRunningInstanceAsync(Process process) =>
        AppProcessShutdown.StopAsync(process);

    internal static void CopyFileWithRetry(
        string sourceFile,
        string destinationFile,
        int maxRetries = 5,
        Action<int>? delay = null)
    {
        const int errorSharingViolation = 32;
        const int errorLockViolation = 33;
        for (int attempt = 0; attempt <= maxRetries; attempt++)
        {
            try
            {
                File.Copy(sourceFile, destinationFile, overwrite: true);
                return;
            }
            catch (IOException ex) when (attempt < maxRetries && (ex.HResult & 0xFFFF) is errorSharingViolation or errorLockViolation)
            {
                (delay ?? Thread.Sleep)(800 * (attempt + 1));
            }
        }
    }

    internal static void ConfigureStartup(string installedExePath, bool startWithWindows, Func<RegistryKey?> openKey)
    {
        using var runKey = openKey();
        if (runKey is null)
        {
            throw new InvalidOperationException(Loc.Get("setup.install.startupRegistryUnavailable"));
        }

        if (startWithWindows)
        {
            runKey.SetValue(AppName, $"\"{installedExePath}\"");
        }
        else
        {
            runKey.DeleteValue(AppName, false);
        }
    }

    internal static void InitializeSettingsFile(string settingsPath, string language)
    {
        if (File.Exists(settingsPath))
        {
            return;
        }

        var settings = new Models.NotchSettings
        {
            Language = language,
            SettingsVersion = SettingsMigrator.CurrentVersion
        };
        string json = System.Text.Json.JsonSerializer.Serialize(
            settings,
            new System.Text.Json.JsonSerializerOptions { WriteIndented = true });
        using var file = new FileStream(settingsPath, FileMode.CreateNew, FileAccess.Write);
        using var writer = new StreamWriter(file);
        writer.Write(json);
    }

    internal static void RegisterUninstall(string installedExePath, string installDirectory, Func<string, RegistryKey?> openKey)
    {
        using var uninstallKey = openKey(UninstallRegistryPath);
        if (uninstallKey is null)
        {
            throw new InvalidOperationException(Loc.Get("setup.install.uninstallRegistryUnavailable"));
        }

        uninstallKey.SetValue("DisplayName", AppName);
        uninstallKey.SetValue("DisplayVersion", AppIntegrityService.GetAppVersion());
        uninstallKey.SetValue("Publisher", Publisher);
        uninstallKey.SetValue("URLInfoAbout", AppUrl);
        uninstallKey.SetValue("DisplayIcon", installedExePath);
        uninstallKey.SetValue("InstallLocation", installDirectory);

        string uninstallerPath = Path.Combine(installDirectory, UninstallerExeName);
        if (File.Exists(uninstallerPath))
        {
            uninstallKey.SetValue("UninstallString", $"\"{uninstallerPath}\"");
            uninstallKey.SetValue("QuietUninstallString", $"\"{uninstallerPath}\" /S");
        }
        else
        {
            uninstallKey.SetValue("UninstallString", $"\"{installedExePath}\" --uninstall");
            uninstallKey.SetValue("QuietUninstallString", $"\"{installedExePath}\" --uninstall --quiet");
        }

        using var appKey = openKey($@"Software\{AppName}");
        appKey?.SetValue("InstallDir", installDirectory);
    }

    internal static void RemoveUninstallRegistration(RegistryKey currentUserRoot, RegistryKey localMachineRoot)
    {
        DeleteSubKeyTreeBestEffort(currentUserRoot, UninstallRegistryPath);
        DeleteSubKeyTreeBestEffort(localMachineRoot, UninstallRegistryPath);
        DeleteSubKeyTreeBestEffort(currentUserRoot, AppRegistryPath);
        DeleteSubKeyTreeBestEffort(currentUserRoot, LegacyInnoUninstallKey);
        DeleteSubKeyTreeBestEffort(localMachineRoot, LegacyInnoUninstallKey);
    }

    internal static void RemoveStartupRegistration(RegistryKey currentUserRoot)
    {
        try
        {
            using var runKey = currentUserRoot.OpenSubKey(StartupRegistryPath, writable: true);
            runKey?.DeleteValue(AppName, throwOnMissingValue: false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SETUP", $"Could not remove startup registration: {ex.Message}");
        }
    }

    internal static void RemoveInstalledAppFiles(string installDirectory) =>
        InstallDirectoryCleanup.RemoveInstalledAppFiles(installDirectory, DeleteSetupFileIfExists);

    internal static void RemoveTempInstallerArtifacts(string? tempDirectory = null) =>
        InstallDirectoryCleanup.RemoveTempInstallerArtifacts(tempDirectory, DeleteSetupFileIfExists);

    internal static void CreateShortcut(string shortcutPath, string targetPath, string workingDirectory)
    {
        Type? shellType = Type.GetTypeFromProgID("WScript.Shell");
        if (shellType is null)
        {
            throw new InvalidOperationException("Windows Script Host is unavailable for creating shortcuts.");
        }

        dynamic shell = Activator.CreateInstance(shellType)!;
        try
        {
            dynamic shortcut = shell.CreateShortcut(shortcutPath);
            try
            {
                shortcut.TargetPath = targetPath;
                shortcut.WorkingDirectory = workingDirectory;
                shortcut.IconLocation = targetPath;
                shortcut.Description = AppName;
                shortcut.Save();
            }
            finally
            {
                if (System.Runtime.InteropServices.Marshal.IsComObject(shortcut))
                {
                    System.Runtime.InteropServices.Marshal.FinalReleaseComObject(shortcut);
                }
            }
        }
        finally
        {
            if (System.Runtime.InteropServices.Marshal.IsComObject(shell))
            {
                System.Runtime.InteropServices.Marshal.FinalReleaseComObject(shell);
            }
        }
    }

    private static bool TryLaunchStandaloneUninstaller(string uninstallerPath, string installDirectory, bool silent)
    {
        try
        {
            var startInfo = new ProcessStartInfo(uninstallerPath)
            {
                UseShellExecute = false,
                WorkingDirectory = installDirectory
            };
            if (silent)
            {
                startInfo.ArgumentList.Add("/S");
            }

            using Process? launched = Process.Start(startInfo);
            return launched is not null;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SETUP", $"Standalone uninstaller launch failed: {ex.Message}");
            return false;
        }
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

    private static List<(string SourcePath, string RelativePath)> CollectPayloadEntries(string sourceDirectory)
    {
        var entries = new List<(string SourcePath, string RelativePath)>();
        foreach (string candidateFile in EnumeratePayloadFiles(sourceDirectory))
        {
            string relPath = Path.GetRelativePath(sourceDirectory, candidateFile);
            if (!relPath.Equals(InstallDirectoryCleanup.ManifestFileName, StringComparison.OrdinalIgnoreCase))
            {
                entries.Add((candidateFile, relPath));
            }
        }

        return entries;
    }

    private static IEnumerable<string> EnumeratePayloadFiles(string directory)
    {
        foreach (string entry in Directory.EnumerateFileSystemEntries(directory))
        {
            SafeFileDeletion.ValidatePath(entry);
            if (Directory.Exists(entry))
            {
                foreach (string file in EnumeratePayloadFiles(entry))
                {
                    yield return file;
                }
            }
            else
            {
                yield return entry;
            }
        }
    }

    private static Dictionary<string, InstallDirectoryCleanup.InstalledFile> LoadPreviousManifestMap(string installDirectory)
    {
        var previousFiles = new Dictionary<string, InstallDirectoryCleanup.InstalledFile>(StringComparer.OrdinalIgnoreCase);
        foreach (InstallDirectoryCleanup.InstalledFile entry in InstallDirectoryCleanup.ReadManifest(installDirectory))
        {
            previousFiles[entry.Path] = entry;
        }

        return previousFiles;
    }

    private static void CopyPayloadAndTrackOriginals(
        List<(string SourcePath, string RelativePath)> payloadEntries,
        string installDirectory,
        string backup,
        Dictionary<string, InstallDirectoryCleanup.InstalledFile> previousFiles,
        Dictionary<string, string?> originals,
        HashSet<string> unownedBackups,
        Action<SetupProgressInfo> reportProgress)
    {
        int totalFiles = payloadEntries.Count;
        for (int i = 0; i < totalFiles; i++)
        {
            (string sourceFile, string relativePath) = payloadEntries[i];
            string destinationFile = Path.Combine(installDirectory, relativePath);
            string? destinationFolder = Path.GetDirectoryName(destinationFile);
            if (!string.IsNullOrEmpty(destinationFolder))
            {
                _ = InstallDirectoryCleanup.ValidateDirectory(destinationFolder);
            }

            if (Path.Exists(destinationFile) && (File.GetAttributes(destinationFile) & FileAttributes.ReparsePoint) != 0)
            {
                throw new IOException("Installation cannot replace file links.");
            }

            BackupExistingTarget(destinationFile, relativePath, backup, previousFiles, originals, unownedBackups);
            if (!string.IsNullOrEmpty(destinationFolder))
            {
                Directory.CreateDirectory(destinationFolder);
            }

            CopyFileWithRetry(sourceFile, destinationFile);
            reportProgress(new SetupProgressInfo(
                Loc.Get("setup.install.installingFile", relativePath),
                i + 1,
                totalFiles));
        }
    }

    private static void BackupExistingTarget(
        string destinationFile,
        string relativePath,
        string backup,
        Dictionary<string, InstallDirectoryCleanup.InstalledFile> previousFiles,
        Dictionary<string, string?> originals,
        HashSet<string> unownedBackups)
    {
        if (!File.Exists(destinationFile))
        {
            originals.Add(destinationFile, null);
            return;
        }

        string saved = Path.Combine(backup, originals.Count.ToString(System.Globalization.CultureInfo.InvariantCulture));
        File.Copy(destinationFile, saved);
        originals.Add(destinationFile, saved);
        if (!previousFiles.TryGetValue(relativePath, out InstallDirectoryCleanup.InstalledFile? previous) ||
            !InstallDirectoryCleanup.HashFile(saved).Equals(previous.Sha256, StringComparison.OrdinalIgnoreCase))
        {
            unownedBackups.Add(saved);
        }
    }

    private static void WriteInstallManifestAndTrackOriginal(
        string installDirectory,
        string backup,
        List<(string SourcePath, string RelativePath)> payloadEntries,
        Dictionary<string, string?> originals)
    {
        string manifest = Path.Combine(installDirectory, InstallDirectoryCleanup.ManifestFileName);
        if (!originals.ContainsKey(manifest))
        {
            string? saved = File.Exists(manifest) ? Path.Combine(backup, "manifest") : null;
            if (saved is not null)
            {
                File.Copy(manifest, saved);
            }

            originals.Add(manifest, saved);
        }

        var manifestFiles = new InstallDirectoryCleanup.InstalledFile[payloadEntries.Count];
        for (int i = 0; i < payloadEntries.Count; i++)
        {
            string relPath = payloadEntries[i].RelativePath;
            manifestFiles[i] = new InstallDirectoryCleanup.InstalledFile(
                relPath,
                InstallDirectoryCleanup.HashFile(Path.Combine(installDirectory, relPath)));
        }

        File.WriteAllText(
            manifest,
            System.Text.Json.JsonSerializer.Serialize(new InstallDirectoryCleanup.InstallManifest(2, manifestFiles)));
    }

    private static void PruneStaleFiles(
        string installDirectory,
        List<(string SourcePath, string RelativePath)> payloadEntries,
        Dictionary<string, InstallDirectoryCleanup.InstalledFile> previousFiles)
    {
        var ownedPaths = new HashSet<string>(payloadEntries.Count, StringComparer.OrdinalIgnoreCase);
        foreach ((_, string relPath) in payloadEntries)
        {
            ownedPaths.Add(relPath);
        }

        foreach (InstallDirectoryCleanup.InstalledFile previous in previousFiles.Values)
        {
            if (ownedPaths.Contains(previous.Path))
            {
                continue;
            }

            string stalePath = Path.Combine(installDirectory, previous.Path);
            try
            {
                if (File.Exists(stalePath) &&
                    InstallDirectoryCleanup.HashFile(stalePath).Equals(previous.Sha256, StringComparison.OrdinalIgnoreCase))
                {
                    DeleteSetupFileIfExists(stalePath);
                }
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                Debug.WriteLine($"[Setup] Could not remove stale file '{stalePath}': {ex.Message}");
            }
        }
    }

    private static void RunPostInstallCallbacks(
        string installDirectory,
        SetupInstallOptions options,
        int totalFiles,
        Action<SetupProgressInfo> reportProgress,
        SetupInstallCallbacks callbacks)
    {
        string installedExePath = Path.Combine(installDirectory, AppExeName);
        reportProgress(new SetupProgressInfo(Loc.Get("setup.install.creatingShortcuts"), totalFiles, totalFiles));
        callbacks.CreateShortcuts(installedExePath, installDirectory);

        reportProgress(new SetupProgressInfo(Loc.Get("setup.install.savingStartup"), totalFiles, totalFiles));
        callbacks.ConfigureStartup(installedExePath, options.StartWithWindows);

        reportProgress(new SetupProgressInfo(Loc.Get("setup.install.registeringUninstall"), totalFiles, totalFiles));
        callbacks.RegisterUninstall(installedExePath, installDirectory);

        reportProgress(new SetupProgressInfo(Loc.Get("setup.install.savingPreferences"), totalFiles, totalFiles));
        callbacks.SaveSettings(options.Language);
    }

    private static bool RollbackPreCommit(
        Dictionary<string, string?> originals,
        string backup,
        Exception installError)
    {
        var failures = new List<Exception> { installError };
        foreach (KeyValuePair<string, string?> original in originals.Reverse())
        {
            try
            {
                if (original.Value is null)
                {
                    File.Delete(original.Key);
                }
                else
                {
                    if (File.Exists(original.Key))
                    {
                        File.SetAttributes(original.Key, FileAttributes.Normal);
                    }

                    File.Copy(original.Value, original.Key, overwrite: true);
                }
            }
            catch (Exception restoreError)
            {
                failures.Add(restoreError);
            }
        }

        if (failures.Count <= 1)
        {
            return false;
        }

        try
        {
            File.WriteAllText(
                Path.Combine(backup, "restore-map.json"),
                System.Text.Json.JsonSerializer.Serialize(originals));
        }
        catch (Exception mapError)
        {
            failures.Add(mapError);
        }

        throw new AggregateException($"Installation rollback failed. Recovery copies remain at {backup}.", failures);
    }

    private static void CleanupRecoveryFolder(
        bool recoveryFailed,
        bool committed,
        string backup,
        Dictionary<string, string?> originals,
        HashSet<string> unownedBackups)
    {
        if (recoveryFailed)
        {
            return;
        }

        try
        {
            if (committed && unownedBackups.Count > 0)
            {
                foreach (string saved in originals.Values.OfType<string>())
                {
                    if (!unownedBackups.Contains(saved))
                    {
                        SafeFileDeletion.DeleteFile(saved);
                    }
                }

                Dictionary<string, string?> preservedMap = originals
                    .Where(pair => pair.Value is not null && unownedBackups.Contains(pair.Value))
                    .ToDictionary(pair => pair.Key, pair => pair.Value);
                File.WriteAllText(
                    Path.Combine(backup, "restore-map.json"),
                    System.Text.Json.JsonSerializer.Serialize(preservedMap));
                RuntimeLog.Warn("SETUP", $"Replaced unverified files were preserved at {backup}.");
            }
            else
            {
                SafeFileDeletion.DeleteDirectory(backup);
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            RuntimeLog.Warn("SETUP", "Installation recovery folder cleanup deferred.");
        }
    }

    private static void DeleteSubKeyTreeBestEffort(RegistryKey root, string subKeyPath)
    {
        try
        {
            root.DeleteSubKeyTree(subKeyPath, throwOnMissingSubKey: false);
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or System.Security.SecurityException or IOException or ArgumentException)
        {
            Debug.WriteLine($"[Setup] Could not remove registry key '{subKeyPath}': {ex.Message}");
        }
    }

    private static void DeleteSetupFileIfExists(string filePath)
    {
        if (!File.Exists(filePath))
        {
            return;
        }

        try
        {
            SafeFileDeletion.DeleteFile(filePath);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            Debug.WriteLine($"[Setup] Could not remove file '{filePath}': {ex.Message}");
        }
    }
}
