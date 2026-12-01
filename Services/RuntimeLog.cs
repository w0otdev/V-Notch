using System;
using System.IO;
using System.Runtime.CompilerServices;
using System.Threading;
using System.Threading.Tasks;
using VNotch.Interop;

namespace VNotch.Services;

public enum LogLevel
{
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
    None = 5
}

public static class RuntimeLog
{
    private const uint DefaultShutdownTimeoutMs = 2000;
    private static readonly object _lifecycleLock = new();
    private static readonly SemaphoreSlim _lifecycleGate = new(1, 1);
    private static string _logPath = Path.Combine(AppContext.BaseDirectory, "vnotch-debug.log");
    private static RuntimeLogSafeHandle? _handle;
    private static volatile bool _initialized;
    private static int _minimumLevel =
#if DEBUG
        (int)LogLevel.Debug;
#else
        (int)LogLevel.Info;
#endif
    private static int _diskCaptureEnabled = 1;

    public static LogLevel MinimumLevel
    {
        get => (LogLevel)Volatile.Read(ref _minimumLevel);
        set
        {
            Volatile.Write(ref _minimumLevel, (int)value);
            bool enabled = value != LogLevel.None;
            Volatile.Write(ref _diskCaptureEnabled, enabled ? 1 : 0);
            lock (_lifecycleLock)
            {
                _handle?.SetLevel(value, enabled);
            }
        }
    }

    public static bool IsDiskCaptureEnabled
    {
        get => Volatile.Read(ref _diskCaptureEnabled) != 0 && MinimumLevel != LogLevel.None;
        set => SetDiskCaptureEnabled(value);
    }

    public static void SetDiskCaptureEnabled(bool enabled)
    {
        Volatile.Write(ref _diskCaptureEnabled, enabled ? 1 : 0);
        if (!enabled)
        {
            Volatile.Write(ref _minimumLevel, (int)LogLevel.None);
        }
        else if ((LogLevel)Volatile.Read(ref _minimumLevel) == LogLevel.None)
        {
            Volatile.Write(
                ref _minimumLevel,
#if DEBUG
                (int)LogLevel.Debug
#else
                (int)LogLevel.Info
#endif
            );
        }

        lock (_lifecycleLock)
        {
            _handle?.SetLevel(MinimumLevel, enabled);
        }
    }

    public static event Action<LogLevel, string, string>? EntryWritten;

    public static string LogPath => _logPath;

    public static bool IsEnabled(LogLevel level) =>
        _initialized && IsDiskCaptureEnabled && level >= MinimumLevel;

    public static async Task InitializeNewSessionAsync(string? fileName = null)
    {
        await _lifecycleGate.WaitAsync().ConfigureAwait(false);
        try
        {
            await InitializeNewSessionCoreAsync(fileName).ConfigureAwait(false);
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }

    private static async Task InitializeNewSessionCoreAsync(string? fileName)
    {
        if (!await ShutdownCoreAsync(TimeSpan.FromMilliseconds(DefaultShutdownTimeoutMs)).ConfigureAwait(false))
        {
            return;
        }

        lock (_lifecycleLock)
        {
            if (!string.IsNullOrWhiteSpace(fileName))
            {
                _logPath = Path.Combine(AppContext.BaseDirectory, fileName);
            }

            try
            {
                _handle = RuntimeLogSafeHandle.Create(_logPath, MinimumLevel, forceRotate: true);
                _initialized = true;
            }
            catch (Exception)
            {
                _handle = null;
                _initialized = false;
            }
        }
    }

    public static void Debug(string category, string message) => WriteEntry(LogLevel.Debug, category, message);

    public static void Debug(string category, ref DebugMessageHandler message)
    {
        if (message.Enabled)
        {
            WriteEntry(LogLevel.Debug, category, message.GetText());
        }
    }

    public static void Debug(string category, Func<string> messageFactory)
    {
        if (IsEnabled(LogLevel.Debug))
        {
            WriteEntry(LogLevel.Debug, category, messageFactory());
        }
    }

    [InterpolatedStringHandler]
    public ref struct DebugMessageHandler
    {
        private DefaultInterpolatedStringHandler _builder;
        public bool Enabled { get; }

        public DebugMessageHandler(int literalLength, int formattedCount, out bool enabled)
        {
            Enabled = enabled = IsEnabled(LogLevel.Debug);
            _builder = enabled ? new(literalLength, formattedCount) : default;
        }

        public void AppendLiteral(string value) => _builder.AppendLiteral(value);
        public void AppendFormatted<T>(T value) => _builder.AppendFormatted(value);
        public void AppendFormatted<T>(T value, string? format) => _builder.AppendFormatted(value, format);
        public void AppendFormatted<T>(T value, int alignment, string? format = null) => _builder.AppendFormatted(value, alignment, format);
        internal string GetText() => _builder.ToStringAndClear();
    }

    public static void Log(string category, string message) => WriteEntry(LogLevel.Info, category, message);

    public static void Info(string category, string message) => WriteEntry(LogLevel.Info, category, message);

    public static void Warn(string category, string message) => WriteEntry(LogLevel.Warn, category, message);

    public static void Error(string category, string message)
    {
        WriteEntry(LogLevel.Error, category, message);
        if (ShouldForwardToCrashReporter(LogLevel.Error, category))
        {
            CrashReporter.LogCrash($"RuntimeLog.{category}", message);
        }
    }

    public static void Error(string category, Exception ex, string? context = null)
    {
        string msg = context is not null
            ? $"{context}: {ex.GetType().Name}: {ex.Message}"
            : $"{ex.GetType().Name}: {ex.Message}";
        WriteEntry(LogLevel.Error, category, $"{msg}{Environment.NewLine}{ex}");

        if (ShouldForwardToCrashReporter(LogLevel.Error, category))
        {
            CrashReporter.LogCrash($"RuntimeLog.{category}", ex, context);
        }

#if DEBUG
        System.Diagnostics.Debug.WriteLine($"[{category}] {msg}");
        if (ex.StackTrace is not null)
        {
            System.Diagnostics.Debug.WriteLine(ex.StackTrace);
        }
#endif
    }

    public static Task FlushAsync()
    {
        RuntimeLogSafeHandle? handle;
        lock (_lifecycleLock)
        {
            handle = _handle;
        }

        if (handle is null || handle.IsClosed || handle.IsInvalid)
        {
            return Task.CompletedTask;
        }

        return Task.Run(() => handle.Flush(DefaultShutdownTimeoutMs));
    }

    public static async Task<bool> ShutdownAsync(TimeSpan timeout)
    {
        await _lifecycleGate.WaitAsync().ConfigureAwait(false);
        try
        {
            return await ShutdownCoreAsync(timeout).ConfigureAwait(false);
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }

    private static async Task<bool> ShutdownCoreAsync(TimeSpan timeout)
    {
        RuntimeLogSafeHandle? handle;
        lock (_lifecycleLock)
        {
            _initialized = false;
            handle = _handle;
            _handle = null;
        }

        if (handle is null)
        {
            return true;
        }

        uint timeoutMs = timeout <= TimeSpan.Zero
            ? 0u
            : (uint)Math.Min(uint.MaxValue, Math.Max(1.0, timeout.TotalMilliseconds));
        return await Task.Run(() => handle.ShutdownAndDispose(timeoutMs)).ConfigureAwait(false);
    }

    public static async Task ClearLogAsync()
    {
        await _lifecycleGate.WaitAsync().ConfigureAwait(false);
        try
        {
            await ClearLogCoreAsync().ConfigureAwait(false);
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }

    private static async Task ClearLogCoreAsync()
    {
        RuntimeLogSafeHandle? handle;
        lock (_lifecycleLock)
        {
            handle = _handle;
        }

        if (handle is { IsClosed: false, IsInvalid: false })
        {
            await Task.Run(() => handle.Clear(CrashReporter.CrashLogPath)).ConfigureAwait(false);
            CrashReporter.DeleteCrashLogs();
            return;
        }

        await Task.Run(DeleteUnownedLogFiles).ConfigureAwait(false);
        CrashReporter.DeleteCrashLogs();
    }

    private static void DeleteUnownedLogFiles()
    {
        lock (_lifecycleLock)
        {
            try
            {
                if (File.Exists(_logPath))
                {
                    File.Delete(_logPath);
                }

                string oldPath = _logPath + ".old";
                if (File.Exists(oldPath))
                {
                    File.Delete(oldPath);
                }
            }
            catch (Exception)
            {
                // Ignore file deletion errors when clearing log.
            }
        }
    }

    private static bool ShouldForwardToCrashReporter(LogLevel level, string? category) =>
        !_initialized
        && IsDiskCaptureEnabled
        && RuntimeLogSafeHandle.ShouldForwardLevel(level)
        && (category is null || !category.StartsWith("CRASH", StringComparison.OrdinalIgnoreCase));

    private static void WriteEntry(LogLevel level, string category, string message)
    {
        if (!IsEnabled(level))
        {
            return;
        }

        RuntimeLogSafeHandle? handle;
        lock (_lifecycleLock)
        {
            if (!_initialized)
            {
                return;
            }

            handle = _handle;
        }

        if (handle is null)
        {
            return;
        }

        Action<LogLevel, string, string>? subscribers = EntryWritten;
        bool needScrubbed = subscribers is not null;
        if (!handle.Write(level, category, message, needScrubbed, out string scrubbedMessage))
        {
            return;
        }

        if (subscribers is not null)
        {
            try
            {
                subscribers.Invoke(level, category, scrubbedMessage);
            }
            catch (Exception)
            {
                // Subscriber exceptions should not disrupt the logging pipeline.
            }
        }
    }

    internal sealed class AsyncLogWriter : IDisposable
    {
        private const uint FlushTimeoutMs = 5000;
        private readonly RuntimeLogSafeHandle _handle;
        private readonly TaskCompletionSource _completion = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private int _stopRequested;

        public AsyncLogWriter(string path)
        {
            _handle = RuntimeLogSafeHandle.Create(path, LogLevel.Trace, forceRotate: false);
        }

        public Task Completion => _completion.Task;

        public bool TryEnqueue(string line, LogLevel level = LogLevel.Info)
        {
            if (Volatile.Read(ref _stopRequested) != 0)
            {
                return false;
            }

            return _handle.Write(level, "ASYNC", line, returnScrubbed: false, out _);
        }

        public Task EnqueueFlush()
        {
            if (Volatile.Read(ref _stopRequested) != 0)
            {
                return Task.CompletedTask;
            }

            return Task.Run(() => _handle.Flush(FlushTimeoutMs));
        }

        public void RequestStop()
        {
            if (Interlocked.Exchange(ref _stopRequested, 1) != 0)
            {
                return;
            }

            _ = Task.Run(() =>
            {
                try
                {
                    _handle.ShutdownAndDispose(DefaultShutdownTimeoutMs);
                }
                finally
                {
                    _completion.TrySetResult();
                }
            });
        }

        public void Dispose() => RequestStop();
    }
}
