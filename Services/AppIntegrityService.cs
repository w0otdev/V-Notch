using System;
using System.Buffers;
using System.IO;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using VNotch.Interop;

namespace VNotch.Services;

public static class AppIntegrityService
{
    private const string LogCategory = "INTEGRITY";
    private const int StreamCopyBufferBytes = 81920;

#pragma warning disable S1075 // Official project repository releases URL
    public const string OfficialReleasesUrl = "https://github.com/w0otdev/V-Notch/releases";
#pragma warning restore S1075

    public static Func<string, string, bool>? IntegrityAlertPrompt { get; set; }

    public static (bool IsTrusted, string? UntrustedUrl) CheckDownloadOrigin(string filePath) =>
        SecurityNative.CheckDownloadOrigin(filePath);

    public static (string? HostUrl, string? ReferrerUrl) ParseZoneIdentifier(string content) =>
        SecurityNative.ParseZoneIdentifier(content);

    public static bool IsTrustedDownloadDomain(string url) =>
        SecurityNative.IsTrustedDownloadDomain(url);

    internal static bool IsOfficialReleaseUrl(Uri uri) =>
        SecurityNative.IsOfficialReleaseUrl(uri);

    internal static bool IsReleaseAssetHost(string host) =>
        SecurityNative.IsReleaseAssetHost(host);

    internal static bool IsTrustedReleaseRedirect(Uri uri) =>
        SecurityNative.IsTrustedReleaseRedirect(uri);

    public static Task<string> ComputeFileSha256Async(string filePath, CancellationToken cancellationToken = default)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(filePath);
        return Task.Run(() =>
        {
            cancellationToken.ThrowIfCancellationRequested();
            return SecurityNative.ComputeFileSha256(filePath);
        }, cancellationToken);
    }

    public static async Task<string> ComputeFileSha256Async(Stream stream, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(stream);
        if (stream.CanSeek)
        {
            stream.Position = 0;
        }

        using var hasher = Sha256SafeHandle.Create();
        byte[] buffer = ArrayPool<byte>.Shared.Rent(StreamCopyBufferBytes);
        try
        {
            while (true)
            {
                int read = await stream.ReadAsync(buffer.AsMemory(0, StreamCopyBufferBytes), cancellationToken).ConfigureAwait(false);
                if (read == 0)
                {
                    break;
                }

                hasher.Update(buffer.AsSpan(0, read));
            }

            cancellationToken.ThrowIfCancellationRequested();
            return hasher.FinishHex();
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(buffer);
        }
    }

    public static void ShowIntegrityAlert(string title, string message)
    {
        Action show = () =>
        {
            Func<string, string, bool>? prompt = IntegrityAlertPrompt;
            if (prompt is not null)
            {
                try
                {
                    if (prompt(title, message))
                    {
                        OpenOfficialRepo();
                    }

                    return;
                }
                catch (Exception ex)
                {
                    RuntimeLog.Error(LogCategory, ex, "Failed to show IntegrityAlertPrompt, falling back to MessageBox");
                }
            }

            MessageBoxResult result = MessageBox.Show(message, title, MessageBoxButton.OKCancel, MessageBoxImage.Warning);
            if (result == MessageBoxResult.OK)
            {
                OpenOfficialRepo();
            }
        };

        var dispatcher = Application.Current?.Dispatcher;
        if (dispatcher is not null)
        {
            dispatcher.Invoke(show);
        }
        else if (IntegrityAlertPrompt is not null)
        {
            show();
        }
    }

    private static void OpenOfficialRepo()
    {
        try
        {
            SafeLauncher.TryOpenUrl(OfficialReleasesUrl);
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "Failed to open official releases repository URL");
        }
    }

    public static string GetAppVersion() => AppVersion.Current;
}
