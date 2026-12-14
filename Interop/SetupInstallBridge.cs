using System.IO;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Services;

namespace VNotch.Interop;

internal static unsafe partial class SetupInstallBridge
{
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int Callback(uint operation, byte* json, uint length);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_setup_install_with_callbacks(byte* json, uint length, nint callback, out VnOwnedBytes error);

    internal static void Install(SetupInstallOptions options, Action<SetupProgressInfo> progress,
        SetupInstallCallbacks callbacks, string? recoveryRoot)
    {
        ExceptionDispatchInfo? failure = null;
        Callback callback = (op, data, length) =>
        {
            try
            {
                using var document = JsonDocument.Parse(new ReadOnlySpan<byte>(data, checked((int)length)).ToArray());
                Dispatch(op, document.RootElement, progress, callbacks);
                return 0;
            }
            catch (Exception ex) { failure ??= ExceptionDispatchInfo.Capture(ex); return -3; }
        };
        byte[] bytes = JsonSerializer.SerializeToUtf8Bytes(new { options, recoveryRoot }, Options);
        VnOwnedBytes error = default;
        try
        {
            int status;
            fixed (byte* p = bytes)
                status = vn_setup_install_with_callbacks(p, (uint)bytes.Length, Marshal.GetFunctionPointerForDelegate(callback), out error);
            GC.KeepAlive(callback);
            failure?.Throw();
            if (status == 0) return;
            if (error.Len == 0) NativeResult.RequireSuccess(status, nameof(vn_setup_install_with_callbacks));
            using var payload = JsonDocument.Parse(error.AsSpan().ToArray());
            string message = payload.RootElement.GetProperty("message").GetString() ?? "Installation failed.";
            throw payload.RootElement.GetProperty("kind").GetString() switch
            {
                "argument" => new ArgumentException(message),
                "directory" => new DirectoryNotFoundException(message),
                "file" => new FileNotFoundException(message),
                _ => new IOException(message)
            };
        }
        finally { error.Free(); GC.KeepAlive(callback); }
    }

    private static void Dispatch(uint op, JsonElement data, Action<SetupProgressInfo> progress, SetupInstallCallbacks callbacks)
    {
        switch (op)
        {
            case 0: RunOffSyncContext(callbacks.StopRunningInstances); break;
            case 1: callbacks.CreateShortcuts(data[0].GetString()!, data[1].GetString()!); break;
            case 2: callbacks.ConfigureStartup(data[0].GetString()!, data[1].GetBoolean()); break;
            case 3: callbacks.RegisterUninstall(data[0].GetString()!, data[1].GetString()!); break;
            case 4: callbacks.SaveSettings(data.GetString()!); break;
            case 5:
                string key = data.GetProperty("statusKey").GetString()!;
                if (key == "setup.install.complete") break;
                string? detail = data.GetProperty("detail").GetString();
                progress(new(detail is null ? Loc.Get(key) : Loc.Get(key, detail),
                    data.GetProperty("currentStep").GetInt32(), data.GetProperty("totalSteps").GetInt32(),
                    data.GetProperty("isIndeterminate").GetBoolean()));
                break;
        }
    }

    private static void RunOffSyncContext(Func<Task> action)
    {
        if (SynchronizationContext.Current is null)
        {
            action().GetAwaiter().GetResult();
            return;
        }

        Task.Run(action).GetAwaiter().GetResult();
    }
}
