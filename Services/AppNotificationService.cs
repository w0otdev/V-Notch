using System.Text.Json;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

/// <summary>
/// Thin WPF facade over native Rust M05 <see cref="NotificationMonitorHandle"/> WinRT toast listener and AUMID icon loader.
/// </summary>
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
    private readonly M05SessionChannel _session;
    private readonly bool _ownsSession;
    private readonly NotificationMonitorHandle _handle;
    private IDisposable? _subscription;
    private bool _started;
    private volatile bool _disposed;

    public AppNotificationService(Func<bool>? isEnabledCheck = null)
    {
        _isEnabledCheck = isEnabledCheck ?? (() => true);
        bool useShared = Application.Current is not null;
        _session = useShared ? M05SessionChannel.Shared : new M05SessionChannel();
        _ownsSession = !useShared;
        _handle = NotificationMonitorHandle.Create(_session.SessionId, enabled: false);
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

    internal static Task<bool> OpenNotificationSourceAsync(AppNotificationInfo notification) =>
        Task.Run(() => M05Native.ActivateNotification(notification.Id,
            notification.CreationTime.ToUnixTimeMilliseconds(), notification.AppId));

    public static string? TryResolveAppIconSourcePath(string? appId, string? appName)
    {
        string path = M05Native.ResolveAppIconSource(appId, appName);
        return string.IsNullOrEmpty(path) ? null : path;
    }

    public static ImageSource? TryResolveAppIcon(string? appId, string? appName)
    {
        string? resolvedPath = TryResolveAppIconSourcePath(appId, appName);
        return resolvedPath is not null
            ? TryLoadAppIconSource(resolvedPath)
            : NormalizeAppIcon(FileIconProvider.GetRegisteredAppIcon(appId, AppIconDecodeSize));
    }

    internal static ImageSource? TryLoadAppLogoByAumid(string? aumid)
    {
        if (string.IsNullOrWhiteSpace(aumid))
        {
            return null;
        }

        try
        {
            byte[] bytes = M05Native.LoadNotifyAumidLogoBytes(aumid);
            if (bytes.Length == 0)
            {
                return null;
            }

            using var ms = new ReleasingImageStream(bytes, bytes.Length);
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
            RuntimeLog.Warn(LogTag, $"Failed to decode native notification logo: {ex.Message}");
            return null;
        }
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

    public void Start() => SetEnabled(_isEnabledCheck());

    internal void SetEnabled(bool enabled)
    {
        lock (_listenerGate)
        {
            if (_disposed || _started == enabled) return;
            if (enabled) _subscription ??= _session.Subscribe(OnSessionEvent);
            _handle.SetEnabled(enabled);
            _started = enabled;
        }
    }

    private void OnSessionEvent(string kind, JsonElement ev)
    {
        if (_disposed || !string.Equals(kind, "appNotificationReceived", StringComparison.Ordinal) || !_isEnabledCheck())
        {
            return;
        }

        uint id = ev.TryGetProperty("notificationId", out JsonElement idProp) && idProp.TryGetUInt32(out uint parsedId)
            ? parsedId
            : 0;
        long creationMs = ev.TryGetProperty("creationUnixMs", out JsonElement cProp) && cProp.TryGetInt64(out long parsedMs)
            ? parsedMs
            : DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        string appId = ev.TryGetProperty("appId", out JsonElement aProp) ? aProp.GetString() ?? string.Empty : string.Empty;
        string normApp = ev.TryGetProperty("normalizedApp", out JsonElement nApp) ? nApp.GetString() ?? string.Empty : string.Empty;
        string normTitle = ev.TryGetProperty("normalizedTitle", out JsonElement nTitle) ? nTitle.GetString() ?? string.Empty : string.Empty;
        string normBody = ev.TryGetProperty("normalizedBody", out JsonElement nBody) ? nBody.GetString() ?? string.Empty : string.Empty;

        ThreadPool.QueueUserWorkItem(_ =>
        {
            if (_disposed || !_isEnabledCheck())
            {
                return;
            }

            try
            {
                ImageSource? icon = ResolveCachedAppIcon(appId, normApp);
                if (_disposed || !_isEnabledCheck())
                {
                    return;
                }

                NotificationReceived?.Invoke(new AppNotificationInfo
                {
                    Id = id,
                    AppId = appId,
                    AppName = normApp,
                    Title = normTitle,
                    Body = normBody,
                    AppIcon = icon,
                    CreationTime = DateTimeOffset.FromUnixTimeMilliseconds(Math.Max(0, creationMs)),
                });
            }
            catch (Exception ex)
            {
                RuntimeLog.Error(LogTag, ex, "Notification icon resolution or dispatch failed");
            }
        });
    }

    public void Dispose()
    {
        IDisposable? sub;
        lock (_listenerGate)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _started = false;
            sub = _subscription;
            _subscription = null;
            if (!_handle.IsClosed && !_handle.IsInvalid)
            {
                _handle.SetEnabled(false);
            }
        }

        sub?.Dispose();
        _handle.Dispose();
        if (_ownsSession)
        {
            _session.Dispose();
        }
    }
}
