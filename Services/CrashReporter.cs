using System;
using System.Collections;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Interop;

namespace VNotch.Services;

public static class CrashReporter
{
    private static readonly object _crashLock = new();
    private static readonly DateTime _processStartTime = DateTime.UtcNow;
    private static string _crashLogPath = string.Empty;
    private static string _secondaryCrashLogPath = string.Empty;
    private static string _fallbackCrashLogPath = string.Empty;
    private static volatile bool _initialized;

    public const string CrashLogFileName = "vnotch-crash.log";

    [ThreadStatic]
    private static bool _isLogging;

    public static string CrashLogPath
    {
        get
        {
            if (string.IsNullOrEmpty(_crashLogPath))
            {
                _crashLogPath = ResolvePrimaryCrashLogPath();
            }

            return _crashLogPath;
        }
        internal set => _crashLogPath = value;
    }

    internal static string SecondaryCrashLogPath
    {
        get
        {
            if (string.IsNullOrEmpty(_secondaryCrashLogPath))
            {
                _secondaryCrashLogPath = Path.Combine(AppContext.BaseDirectory, CrashLogFileName);
            }

            return _secondaryCrashLogPath;
        }
        set => _secondaryCrashLogPath = value;
    }

    internal static string FallbackCrashLogPath
    {
        get
        {
            if (string.IsNullOrEmpty(_fallbackCrashLogPath))
            {
                _fallbackCrashLogPath = Path.Combine(Path.GetTempPath(), CrashLogFileName);
            }

            return _fallbackCrashLogPath;
        }
        set => _fallbackCrashLogPath = value;
    }

    public static void Initialize()
    {
        if (_initialized)
        {
            return;
        }

        lock (_crashLock)
        {
            if (_initialized)
            {
                return;
            }

            try
            {
                _crashLogPath = ResolvePrimaryCrashLogPath();
                AppDomain.CurrentDomain.UnhandledException += OnUnhandledDomainException;
                TaskScheduler.UnobservedTaskException += OnUnobservedTaskException;
                _initialized = true;
            }
            catch (Exception ex)
            {
                try
                {
                    LogDirectToDisk("CrashReporter.Initialize", ex, "Failed to register global exception hooks", isTerminating: false);
                }
                catch
                {
                    // Fail-safe: never throw from Initialize.
                }
            }
        }
    }

    public static void LogCrash(string source, object? exceptionOrError, string? context = null, bool isTerminating = false)
    {
        if (_isLogging)
        {
            return;
        }

        try
        {
            _isLogging = true;
            LogDirectToDisk(source, exceptionOrError, context, isTerminating);
        }
        catch (Exception ex)
        {
            try
            {
                string scrubbedMessage = SecurityNative.ScrubSensitiveText(ex.Message);
                Console.Error.WriteLine($"[CRASH-REPORTER-FATAL] Failed to write crash log: {scrubbedMessage}");
                Trace.TraceError("[CRASH-REPORTER-FATAL] Failed to write crash log: {0}", scrubbedMessage);
            }
            catch
            {
                // Swallow stderr/trace failure.
            }
        }
        finally
        {
            _isLogging = false;
        }
    }

    public static string FormatCrashReport(string source, object? exceptionOrError, string? context, bool isTerminating)
    {
        DateTime nowUtc = DateTime.UtcNow;
        DateTime nowLocal = DateTime.Now;
        var sb = new StringBuilder();

        AppendHeader(sb, nowUtc, nowLocal);
        AppendProcessAndMemoryInfo(sb);
        AppendCrashDetails(sb, source, exceptionOrError, context, isTerminating);

        return SecurityNative.WriteCrashReport(null, sb.ToString(), writeDisk: false);
    }

    internal static void TryWriteReport(string report)
    {
        if (!RuntimeLog.IsDiskCaptureEnabled)
        {
            return;
        }

        string primaryPath = CrashLogPath;
        if (string.IsNullOrWhiteSpace(primaryPath))
        {
            return;
        }

        _ = SecurityNative.WriteCrashReport(primaryPath, report, writeDisk: true);
    }

    internal static void DeleteCrashLogs()
    {
        lock (_crashLock)
        {
            TryDeleteLogAndBackup(CrashLogPath);
            TryDeleteLogAndBackup(ResolvePrimaryCrashLogPath());
            TryDeleteLogAndBackup(SecondaryCrashLogPath);
            TryDeleteLogAndBackup(Path.Combine(AppContext.BaseDirectory, CrashLogFileName));
            TryDeleteLogAndBackup(FallbackCrashLogPath);
            TryDeleteLogAndBackup(Path.Combine(Path.GetTempPath(), CrashLogFileName));
        }
    }

    private static void AppendHeader(StringBuilder sb, DateTime nowUtc, DateTime nowLocal)
    {
        sb.AppendLine(new string('=', 80));
        sb.AppendLine($"V-NOTCH CRASH REPORT - {nowUtc:yyyy-MM-dd HH:mm:ss.fff} UTC ({nowLocal:yyyy-MM-dd HH:mm:ss.fff zzz})");
        sb.AppendLine(new string('=', 80));

        Assembly assembly = Assembly.GetEntryAssembly() ?? Assembly.GetExecutingAssembly();
        string versionAttr = assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion
            ?? assembly.GetName().Version?.ToString()
            ?? "Unknown";

        sb.AppendLine($"Application   : V-Notch v{versionAttr}");
        sb.AppendLine($"Process       : PID {Environment.ProcessId} ({Path.GetFileName(Environment.ProcessPath ?? "V-Notch.exe")})");
        sb.AppendLine($"Uptime        : {FormatDuration(nowUtc - _processStartTime)}");
        sb.AppendLine($"OS            : {RuntimeInformation.OSDescription} ({RuntimeInformation.OSArchitecture})");
        sb.AppendLine($"Process Arch  : {RuntimeInformation.ProcessArchitecture}");
        sb.AppendLine($".NET Runtime  : {RuntimeInformation.FrameworkDescription}");
        sb.AppendLine("Machine / User: [REDACTED] / [REDACTED]");
        sb.AppendLine("User: [REDACTED] (Machine: [REDACTED])");
        sb.AppendLine($"Processors    : {Environment.ProcessorCount} logical cores");
    }

    private static void AppendProcessAndMemoryInfo(StringBuilder sb)
    {
        try
        {
            using Process currentProcess = Process.GetCurrentProcess();
            sb.AppendLine($"Memory (GC)   : {GC.GetTotalMemory(forceFullCollection: false) / (1024.0 * 1024.0):F2} MB");
            sb.AppendLine($"Working Set   : {currentProcess.WorkingSet64 / (1024.0 * 1024.0):F2} MB (Peak: {currentProcess.PeakWorkingSet64 / (1024.0 * 1024.0):F2} MB)");
            sb.AppendLine($"Private Bytes : {currentProcess.PrivateMemorySize64 / (1024.0 * 1024.0):F2} MB");
            sb.AppendLine($"Threads/Handles: {currentProcess.Threads.Count} threads / {currentProcess.HandleCount} handles");
        }
        catch
        {
            sb.AppendLine($"Memory (GC)   : {GC.GetTotalMemory(forceFullCollection: false) / (1024.0 * 1024.0):F2} MB");
        }

        Thread currentThread = Thread.CurrentThread;
        string threadName = string.IsNullOrEmpty(currentThread.Name) ? "<unnamed>" : currentThread.Name;
        sb.AppendLine($"Thread        : ID {currentThread.ManagedThreadId}, Name: '{threadName}', ThreadPool: {currentThread.IsThreadPoolThread}, Background: {currentThread.IsBackground}");
    }

    private static void AppendCrashDetails(
        StringBuilder sb,
        string source,
        object? exceptionOrError,
        string? context,
        bool isTerminating)
    {
        sb.AppendLine(new string('-', 80));
        sb.AppendLine($"Source        : {source}");
        sb.AppendLine($"Terminating   : {isTerminating}");
        if (!string.IsNullOrWhiteSpace(context))
        {
            sb.AppendLine($"Context       : {context}");
        }

        sb.AppendLine(new string('-', 80));

        if (exceptionOrError is Exception ex)
        {
            FormatExceptionChain(sb, ex);
        }
        else if (exceptionOrError is not null)
        {
            sb.AppendLine($"Non-CLS Exception Object: [{exceptionOrError.GetType().FullName}]");
            sb.AppendLine(exceptionOrError.ToString());
        }
        else
        {
            sb.AppendLine("No exception or error object was provided.");
        }

        sb.AppendLine(new string('=', 80));
        sb.AppendLine();
    }

    private static void FormatExceptionChain(StringBuilder sb, Exception rootEx)
    {
        int depth = 1;
        Exception? current = rootEx;

        while (current is not null)
        {
            string indent = depth == 1 ? string.Empty : $"[Inner #{depth - 1}] ";
            AppendSingleException(sb, current, indent);

            if (current is AggregateException aggEx && aggEx.InnerExceptions.Count > 1)
            {
                sb.AppendLine($"{indent}AggregateException contains {aggEx.InnerExceptions.Count} inner exceptions:");
                int childIndex = 1;
                foreach (Exception child in aggEx.InnerExceptions)
                {
                    sb.AppendLine($"{indent}--- Child Exception #{childIndex++} ---");
                    FormatExceptionChain(sb, child);
                }

                break;
            }

            current = current.InnerException;
            depth++;
            if (current is not null)
            {
                sb.AppendLine();
            }
        }
    }

    private static void AppendSingleException(StringBuilder sb, Exception current, string indent)
    {
        sb.AppendLine($"{indent}Exception Type: {current.GetType().FullName}");
        sb.AppendLine($"{indent}Message       : {current.Message}");
        sb.AppendLine($"{indent}HResult       : 0x{current.HResult:X8} ({current.HResult})");

        if (!string.IsNullOrWhiteSpace(current.Source))
        {
            sb.AppendLine($"{indent}Source        : {current.Source}");
        }

        if (current.TargetSite is not null)
        {
            sb.AppendLine($"{indent}Target Site   : {current.TargetSite.DeclaringType?.FullName}.{current.TargetSite.Name}");
        }

        if (current is Win32Exception win32Ex)
        {
            sb.AppendLine($"{indent}Win32 Error   : {win32Ex.NativeErrorCode} (0x{win32Ex.NativeErrorCode:X8}) - {win32Ex.Message}");
        }

        if (current is ReflectionTypeLoadException typeLoadEx)
        {
            sb.AppendLine($"{indent}Loader Exceptions ({typeLoadEx.LoaderExceptions.Length}):");
            for (int i = 0; i < typeLoadEx.LoaderExceptions.Length; i++)
            {
                Exception? loaderEx = typeLoadEx.LoaderExceptions[i];
                sb.AppendLine($"{indent}  [{i + 1}] {loaderEx?.GetType().Name}: {loaderEx?.Message}");
            }
        }

        if (current.Data.Count > 0)
        {
            sb.AppendLine($"{indent}Exception Data:");
            foreach (DictionaryEntry entry in current.Data)
            {
                sb.AppendLine($"{indent}  {entry.Key} = {entry.Value}");
            }
        }

        if (!string.IsNullOrWhiteSpace(current.StackTrace))
        {
            sb.AppendLine($"{indent}Stack Trace:");
            sb.AppendLine(current.StackTrace);
        }
        else
        {
            sb.AppendLine($"{indent}Stack Trace   : <not available>");
        }
    }

    private static void LogDirectToDisk(string source, object? exceptionOrError, string? context, bool isTerminating)
    {
        string report = FormatCrashReport(source, exceptionOrError, context, isTerminating);

        try
        {
            Console.Error.Write(report);
            Trace.TraceError("{0}", report);
        }
        catch
        {
            // Ignore console writing failures.
        }

        TryWriteReport(report);

        try
        {
            if (RuntimeLog.IsEnabled(LogLevel.Error) && !source.StartsWith("RuntimeLog", StringComparison.OrdinalIgnoreCase))
            {
                if (exceptionOrError is Exception ex)
                {
                    RuntimeLog.Error($"CRASH:{source}", ex, context);
                }
                else if (exceptionOrError is not null)
                {
                    RuntimeLog.Error($"CRASH:{source}", $"{context}: {exceptionOrError}");
                }
            }
        }
        catch
        {
            // Ignore secondary logging failures.
        }
    }

    private static void TryDeleteLogAndBackup(string? filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath))
        {
            return;
        }

        TryDeleteFile(filePath);
        TryDeleteFile(filePath + ".old");
    }

    private static void TryDeleteFile(string path)
    {
        try
        {
            if (VNotch.Interop.DesktopMaintenanceNative.FileExists(path))
            {
                VNotch.Interop.DesktopMaintenanceNative.DeleteFile(path);
            }
        }
        catch
        {
            // Ignore file deletion errors.
        }
    }

    private static string ResolvePrimaryCrashLogPath()
    {
        try
        {
            string appData = Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
            if (!string.IsNullOrEmpty(appData))
            {
                return Path.Combine(appData, "V-Notch", CrashLogFileName);
            }

            if (!string.IsNullOrEmpty(AppPaths.RoamingAppDataRoot))
            {
                return Path.Combine(AppPaths.RoamingAppDataRoot, CrashLogFileName);
            }
        }
        catch
        {
            // Never fall back to shared %TEMP% or application install directory.
        }

        return string.Empty;
    }

    private static string FormatDuration(TimeSpan duration) =>
        SecurityNative.FormatDuration(duration.TotalSeconds);

    private static void OnUnhandledDomainException(object? sender, UnhandledExceptionEventArgs args) =>
        LogCrash(
            "AppDomain.UnhandledException",
            args.ExceptionObject,
            "Unhandled exception on background or worker thread",
            isTerminating: args.IsTerminating);

    private static void OnUnobservedTaskException(object? sender, UnobservedTaskExceptionEventArgs args) =>
        LogCrash(
            "TaskScheduler.UnobservedTaskException",
            args.Exception,
            "Unobserved task exception finalized by Garbage Collector",
            isTerminating: false);
}
