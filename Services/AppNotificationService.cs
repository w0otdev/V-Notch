using System.IO;
using System.Text.Json;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Models;
using Windows.UI.Notifications;
using Windows.UI.Notifications.Management;

namespace VNotch.Services;

public sealed partial class AppNotificationService : IDisposable
{
    private const string LogTag = "APP-NOTIFY";

    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web)
    {
        PropertyNameCaseInsensitive = true,
    };

    private static readonly Lazy<NotificationMonitorHandle> _sharedHandle = new(
        () => NotificationMonitorHandle.Create(session: 0, enabled: false),
        LazyThreadSafetyMode.ExecutionAndPublication);

    private readonly Func<bool> _isEnabledCheck;
    private readonly object _listenerGate = new();
    private CancellationToken _listenerToken;
    private CancellationTokenSource? _cts;
    private UserNotificationListener? _listener;
    private bool _notificationChangedSubscribed;
    private int _pollGate;
    private volatile bool _disposed;

    public AppNotificationService(Func<bool>? isEnabledCheck = null)
    {
        _isEnabledCheck = isEnabledCheck ?? (() => true);
    }

    public event Action<AppNotificationInfo>? NotificationReceived;

    public static void ResetNativeState() => _sharedHandle.Value.ResetState();

    public static void SeedExistingId(uint notificationId, long creationUnixMs) =>
        _sharedHandle.Value.SeedExistingId(notificationId, creationUnixMs);

    public static bool TryEvaluateAndFormat(
        uint notificationId,
        long creationUnixMs,
        long nowUnixMs,
        ReadOnlySpan<char> appId,
        ReadOnlySpan<char> appName,
        ReadOnlySpan<char> title,
        ReadOnlySpan<char> body,
        out string normalizedAppName,
        out string normalizedTitle,
        out string normalizedBody)
    {
        normalizedAppName = string.Empty;
        normalizedTitle = string.Empty;
        normalizedBody = string.Empty;

        string reqJson = JsonSerializer.Serialize(new EvalRequestDto(
            notificationId,
            creationUnixMs,
            nowUnixMs,
            appId.ToString(),
            appName.ToString(),
            title.ToString(),
            body.ToString()),
            JsonOptions);
        string resJson = _sharedHandle.Value.EvaluateAndFormatJson(reqJson);
        EvalResultDto? dto = JsonSerializer.Deserialize<EvalResultDto>(resJson, JsonOptions);
        if (dto is not { Accepted: true })
        {
            return false;
        }

        normalizedAppName = dto.NormalizedApp ?? string.Empty;
        normalizedTitle = dto.NormalizedTitle ?? string.Empty;
        normalizedBody = dto.NormalizedBody ?? string.Empty;
        return true;
    }

    internal static VnAppNotificationBannerMetrics ComputeBannerMetrics(
        double collapsedWidth,
        double collapsedHeight,
        double expandedWidth,
        double cornerRadiusCollapsed,
        double cornerRadiusExpanded,
        bool isDynamicIsland,
        bool reduceMotion,
        int configuredDurationMs,
        string? title,
        string? body)
    {
        string safeTitle = title ?? string.Empty;
        string safeBody = body ?? string.Empty;
        bool hasNewline = safeBody.IndexOf('\n') >= 0;

        string reqJson = JsonSerializer.Serialize(new BannerMetricsRequestDto(
            collapsedWidth,
            collapsedHeight,
            expandedWidth,
            cornerRadiusCollapsed,
            cornerRadiusExpanded,
            isDynamicIsland,
            reduceMotion,
            configuredDurationMs,
            safeTitle.Length,
            safeBody.Length,
            hasNewline),
            JsonOptions);

        string resJson = M05Native.ComputeBannerMetricsJson(reqJson);
        BannerMetricsDto dto = JsonSerializer.Deserialize<BannerMetricsDto>(resJson, JsonOptions)
            ?? throw new InvalidOperationException("Failed to deserialize banner metrics from native.");
        return new VnAppNotificationBannerMetrics
        {
            TargetWidth = dto.TargetWidth,
            TargetHeight = dto.TargetHeight,
            TargetCornerRadius = dto.TargetCornerRadius,
            MorphDurationMs = dto.MorphDurationMs,
            ContentFadeMs = dto.ContentFadeMs,
            DismissDurationMs = dto.DismissDurationMs,
            HasBody = dto.HasBody ? (byte)1 : (byte)0,
            IsMultilineBody = dto.IsMultilineBody ? (byte)1 : (byte)0,
        };
    }

    public static bool TryActivateApp(string? appId, string? appName) =>
        _sharedHandle.Value.ActivateApp(appId, appName);

    public static string? TryResolveAppIconSourcePath(string? appId, string? appName)
    {
        string path = M05Native.ResolveAppIconSource(appId, appName);
        return string.IsNullOrEmpty(path) ? null : path;
    }

    public static ImageSource? TryResolveAppIcon(string? appId, string? appName)
    {
        string? resolvedPath = TryResolveAppIconSourcePath(appId, appName);
        return string.IsNullOrEmpty(resolvedPath) ? null : TryLoadAppIconSource(resolvedPath);
    }

    public static string ExtractInitials(string? title, string? appName)
    {
        string initials = M05Native.ExtractNotifyInitials(title, appName);
        return string.IsNullOrEmpty(initials) ? "VN" : initials;
    }

    private sealed record EvalRequestDto(
        uint NotificationId,
        long CreationUnixMs,
        long NowUnixMs,
        string AppId,
        string AppName,
        string Title,
        string Body);

    private sealed class EvalResultDto
    {
        public bool Accepted { get; set; }
        public string? NormalizedApp { get; set; }
        public string? NormalizedTitle { get; set; }
        public string? NormalizedBody { get; set; }
    }

    private sealed record BannerMetricsRequestDto(
        double CollapsedWidth,
        double CollapsedHeight,
        double ExpandedWidth,
        double CornerRadiusCollapsed,
        double CornerRadiusExpanded,
        bool IsDynamicIsland,
        bool ReduceMotion,
        int ConfiguredDurationMs,
        int TitleLen,
        int BodyLen,
        bool HasNewlineInBody);

    private sealed class BannerMetricsDto
    {
        public double TargetWidth { get; set; }
        public double TargetHeight { get; set; }
        public double TargetCornerRadius { get; set; }
        public int MorphDurationMs { get; set; }
        public int ContentFadeMs { get; set; }
        public int DismissDurationMs { get; set; }
        public bool HasBody { get; set; }
        public bool IsMultilineBody { get; set; }
    }

    public void Start()
    {
        lock (_listenerGate)
        {
            if (_disposed || _cts != null) return;
            var cts = new CancellationTokenSource();
            _cts = cts;
            _listenerToken = cts.Token;
            RunListenerLoopAsync(cts).SafeFireAndForget(LogTag);
        }
    }

    private async Task RunListenerLoopAsync(CancellationTokenSource cts)
    {
        CancellationToken ct = cts.Token;
        try
        {
            var listener = UserNotificationListener.Current;
            // Keep the WinRT apartment/UI context through NotificationChanged subscription;
            // resuming inline on the WinRT async completion callback crashes CsWinRT EventSource.
            var access = await listener.RequestAccessAsync();
            if (access != UserNotificationListenerAccessStatus.Allowed || ct.IsCancellationRequested || _disposed)
            {
                RuntimeLog.Log(LogTag, $"UserNotificationListener access status: {access}");
                return;
            }

            await SeedInitialNotificationsAsync(listener, ct);
            if (ct.IsCancellationRequested || _disposed)
            {
                return;
            }

            try
            {
                lock (_listenerGate)
                {
                    if (_disposed || ct.IsCancellationRequested) return;
                    listener.NotificationChanged += OnListenerNotificationChanged;
                    _listener = listener;
                    _notificationChangedSubscribed = true;
                }
            }
            catch
            {
                // Unpackaged desktop sessions may not support COM push subscription; polling loop handles it.
            }

            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(1100));
            while (await timer.WaitForNextTickAsync(ct).ConfigureAwait(false))
            {
                if (!_isEnabledCheck()) continue;
                await PollNotificationsAsync(listener, ct).ConfigureAwait(false);
            }
        }
        catch (OperationCanceledException)
        {
            // Expected on shutdown.
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn(LogTag, $"Notification listener stopped: {ex.Message}");
        }
        finally
        {
            lock (_listenerGate)
            {
                if (ReferenceEquals(_cts, cts))
                    _cts = null;
            }
            cts.Dispose();
        }
    }

    private void OnListenerNotificationChanged(UserNotificationListener sender, UserNotificationChangedEventArgs args)
    {
        if (_disposed || args.ChangeKind != UserNotificationChangedKind.Added || !_isEnabledCheck())
        {
            return;
        }

        var token = _listenerToken;
        PollNotificationsAsync(sender, token).SafeFireAndForget(LogTag);
    }

    private static async Task SeedInitialNotificationsAsync(UserNotificationListener listener, CancellationToken ct)
    {
        try
        {
            var existing = await listener.GetNotificationsAsync(NotificationKinds.Toast);
            if (existing == null || ct.IsCancellationRequested) return;

            for (int i = 0; i < existing.Count; i++)
            {
                var item = existing[i];
                SeedExistingId(item.Id, item.CreationTime.ToUnixTimeMilliseconds());
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn(LogTag, $"Initial notification seed failed: {ex.Message}");
        }
    }

    private async Task PollNotificationsAsync(UserNotificationListener listener, CancellationToken ct)
    {
        if (Interlocked.Exchange(ref _pollGate, 1) != 0) return;
        try
        {
            var list = await listener.GetNotificationsAsync(NotificationKinds.Toast);
            if (list == null || list.Count == 0 || ct.IsCancellationRequested) return;

            long nowUnixMs = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            for (int i = 0; i < list.Count; i++)
            {
                if (ct.IsCancellationRequested) break;
                var userNotif = list[i];
                var info = await TryExtractNotificationAsync(userNotif, nowUnixMs).ConfigureAwait(false);
                if (info != null)
                {
                    NotificationReceived?.Invoke(info);
                }
            }
        }
        catch
        {
            // Transient WinRT notification center error; ignore and retry next tick.
        }
        finally
        {
            Interlocked.Exchange(ref _pollGate, 0);
        }
    }

    private static async Task<AppNotificationInfo?> TryExtractNotificationAsync(UserNotification userNotif, long nowUnixMs)
    {
        uint id = userNotif.Id;
        long creationMs = userNotif.CreationTime.ToUnixTimeMilliseconds();

        string appId = string.Empty;
        string appName = string.Empty;
        global::Windows.ApplicationModel.AppDisplayInfo? displayInfo = null;
        try
        {
            var appInfo = userNotif.AppInfo;
            appId = appInfo?.AppUserModelId ?? string.Empty;
            displayInfo = appInfo?.DisplayInfo;
            appName = displayInfo?.DisplayName ?? string.Empty;
        }
        catch
        {
            // Some system toast sources omit AppInfo metadata.
        }

        string rawTitle = string.Empty;
        string rawBody = string.Empty;
        try
        {
            var binding = userNotif.Notification?.Visual?.GetBinding(KnownNotificationBindings.ToastGeneric);
            if (binding != null)
            {
                var texts = binding.GetTextElements();
                if (texts != null && texts.Count > 0)
                {
                    rawTitle = texts[0]?.Text ?? string.Empty;
                    if (texts.Count == 2)
                    {
                        rawBody = texts[1]?.Text ?? string.Empty;
                    }
                    else if (texts.Count > 2)
                    {
                        string line1 = texts[1]?.Text ?? string.Empty;
                        string line2 = texts[2]?.Text ?? string.Empty;
                        rawBody = string.IsNullOrEmpty(line1) ? line2 : (string.IsNullOrEmpty(line2) ? line1 : string.Concat(line1, "\n", line2));
                    }
                }
            }
        }
        catch
        {
            return null;
        }

        if (!TryEvaluateAndFormat(
                id,
                creationMs,
                nowUnixMs,
                appId,
                appName,
                rawTitle,
                rawBody,
                out string normApp,
                out string normTitle,
                out string normBody))
        {
            return null;
        }

        ImageSource? icon = await TryLoadAppLogoAsync(displayInfo).ConfigureAwait(false)
            ?? TryResolveAppIcon(appId, normApp);

        return new AppNotificationInfo
        {
            Id = id,
            AppId = appId,
            AppName = normApp,
            Title = normTitle,
            Body = normBody,
            AppIcon = icon,
            CreationTime = userNotif.CreationTime
        };
    }

    internal static async Task<ImageSource?> TryLoadAppLogoAsync(global::Windows.ApplicationModel.AppDisplayInfo? displayInfo)
    {
        try
        {
            if (displayInfo == null) return null;

            var streamRef = displayInfo.GetLogo(new global::Windows.Foundation.Size(64, 64));
            if (streamRef == null) return null;

            using var winrtStream = await streamRef.OpenReadAsync().AsTask().ConfigureAwait(false);
            using var netStream = winrtStream.AsStreamForRead();
            using var ms = new MemoryStream();
            await netStream.CopyToAsync(ms).ConfigureAwait(false);
            ms.Position = 0;

            var bmp = new BitmapImage();
            bmp.BeginInit();
            bmp.CacheOption = BitmapCacheOption.OnLoad;
            bmp.DecodePixelWidth = AppIconDecodeSize;
            bmp.StreamSource = ms;
            bmp.EndInit();
            bmp.Freeze();
            return NormalizeAppIcon(bmp);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn(LogTag, $"Failed to load notification logo: {ex.Message}");
            return null;
        }
    }

    public void Dispose()
    {
        CancellationTokenSource? cts;
        lock (_listenerGate)
        {
            if (_disposed) return;
            _disposed = true;
            if (_listener != null && _notificationChangedSubscribed)
            {
                try { _listener.NotificationChanged -= OnListenerNotificationChanged; }
                catch (Exception ex) { RuntimeLog.Debug("APP-NOTIFY", $"Listener unsubscribe failed: {ex.Message}"); }
            }
            _listener = null;
            cts = _cts;
            _cts = null;
        }
        try { cts?.Cancel(); }
        catch (ObjectDisposedException) { /* RunListenerLoopAsync disposes cts on exit. */ }
    }
}
