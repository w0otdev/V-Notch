using System.Collections.Generic;
using System.Linq.Expressions;
using System.Reflection;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Interop;

namespace VNotch.Models;

public partial class NotchSettings : IJsonOnDeserialized
{
    private static int ClampInt(int value, int min, int max) =>
        min <= max ? Math.Clamp(value, min, max) : value;

    private static double ClampDouble(double value, double min, double max, double fallback) =>
        double.IsFinite(value) && double.IsFinite(min) && double.IsFinite(max) && min <= max
            ? Math.Clamp(value, min, max) : fallback;

    public const string SystemBatteryDeviceId = "";
    public const string AutoBluetoothBatteryDeviceId = "__auto_bluetooth__";
    public const string DefaultControlCenterOrder = "bluetooth,battery,network,display,settings";

    public int SettingsVersion { get; set; } = 0;
    public bool InvisibleMode { get; set; }
    public bool EnableInteractionSounds { get; set; } = true;
    private double _interactionSoundVolume = .55;
    public double InteractionSoundVolume
    {
        get => _interactionSoundVolume;
        set => _interactionSoundVolume = ClampDouble(value, 0, 1, .55);
    }

    public string LastRunVersion { get; set; } = "";

    public string AccentColor { get; set; } = "default";
    public string IdleWidget { get; set; } = "none";
    public bool IdleShowSeconds { get; set; }
    public bool IdleShowDate { get; set; }
    public bool IdleHoverOnly { get; set; }
    public double IdleOpacity { get; set; } = 100;
    public string NotchFillColor { get; set; } = "#000000";
    public bool EnableNotchBorder { get; set; }
    public string NotchBorderColor { get; set; } = "#D7D9DE";

    private int _width = 230;
    public int Width { get => _width; set => _width = ClampInt(value, 1, 8192); }
    private int _dynamicIslandWidth = 220;
    public int DynamicIslandWidth { get => _dynamicIslandWidth; set => _dynamicIslandWidth = ClampInt(value, 1, 8192); }
    private int _dynamicIslandHeight = 40;
    public int DynamicIslandHeight { get => _dynamicIslandHeight; set => _dynamicIslandHeight = ClampInt(value, 1, 8192); }
    private int _height = 34;
    public int Height { get => _height; set => _height = ClampInt(value, 1, 8192); }
    private int _cornerRadius = 8;
    public int CornerRadius { get => _cornerRadius; set => _cornerRadius = ClampInt(value, 0, 4096); }
    public double Opacity { get; set; } = 1.0;
    public double MediaBlurBrightnessBoost { get; set; } = 2.0;
    public double MediaBlurDarkOverlay { get; set; } = 0.0;
    public bool BrightenDarkLyricsBackground { get; set; } = false;
    public bool EnableBlurEffects { get; set; } = true;
    public bool ShowMediaArtBackground { get; set; } = true;
    public int AnimationFps { get; set; } = 240;
    public bool AutoAnimationFps { get; set; } = true;

    public bool AllowNotchDragging { get; set; }
    public NotchPosition? CustomNotchPosition { get; set; }
    public int MonitorIndex { get; set; } = 0;
    public string MonitorDeviceId { get; set; } = "";

    public bool HideCamera { get; set; } = false;
    public bool ClipboardAutoDeleteSensitive { get; set; }
    public bool ClipboardCaptureText { get; set; } = true;
    public bool ClipboardCaptureImages { get; set; } = true;
    public bool ClipboardCaptureFiles { get; set; } = true;
    private int _clipboardCaptureDelay = 250;
    public int ClipboardCaptureDelay { get => _clipboardCaptureDelay; set => _clipboardCaptureDelay = ClampInt(value, 100, 2000); }
    public string ClipboardHotkey { get; set; } = "";

    public string TranslationModelId { get; set; } = "small100-int8-v1";
    public bool EnableLiveTranslation { get; set; } = false;
    public bool TranslationIgnoreFullscreen { get; set; } = true;
    public string TranslationExcludedApps { get; set; } = "cs2;csgo;VALORANT-Win64-Shipping;GenshinImpact";
    public bool AutoLiveTranslation { get; set; } = false;
    public bool FormatTranslationText { get; set; } = true;
    public bool EnableTranslationHumanizer { get; set; } = true;
    public string TranslationSourceLanguage { get; set; } = "auto";
    public string TranslationTargetLanguage { get; set; } = "vi";
    public bool EnableCurrencyConversion { get; set; } = true;
    public string TranslationTargetCurrency { get; set; } = "auto";
    private int _translationModelIdleMinutes = 5;
    public int TranslationModelIdleMinutes { get => _translationModelIdleMinutes; set => _translationModelIdleMinutes = ClampInt(value, 0, 60); }
    private int _translationCacheMinutes = 30;
    public int TranslationCacheMinutes { get => _translationCacheMinutes; set => _translationCacheMinutes = ClampInt(value, 1, 240); }
    private int _translationCacheEntries = 128;
    public int TranslationCacheEntries { get => _translationCacheEntries; set => _translationCacheEntries = ClampInt(value, 0, 512); }
    private int _translationGpuLayers = 36;
    public int TranslationGpuLayers { get => _translationGpuLayers; set => _translationGpuLayers = ClampInt(value, 0, 128); }
    private int _translationThreads = 0;
    public int TranslationThreads { get => _translationThreads; set => _translationThreads = ClampInt(value, 0, 64); }
    private int _translationBatchThreads = 0;
    public int TranslationBatchThreads { get => _translationBatchThreads; set => _translationBatchThreads = ClampInt(value, 0, 64); }
    private int _translationContextSize = 2048;
    public int TranslationContextSize { get => _translationContextSize; set => _translationContextSize = ClampInt(value, 2048, 8192); }
    private int _translationBatchSize = 512;
    public int TranslationBatchSize { get => _translationBatchSize; set => _translationBatchSize = ClampInt(value, 32, 512); }
    private int _translationOutputTokens = 768;
    public int TranslationOutputTokens { get => _translationOutputTokens; set => _translationOutputTokens = ClampInt(value, 128, 1024); }
    private int _translationTemperaturePercent = 20;
    public int TranslationTemperaturePercent { get => _translationTemperaturePercent; set => _translationTemperaturePercent = ClampInt(value, 0, 100); }
    private int _translationTopPPercent = 80;
    public int TranslationTopPPercent { get => _translationTopPPercent; set => _translationTopPPercent = ClampInt(value, 1, 100); }
    private int _translationTopK = 20;
    public int TranslationTopK { get => _translationTopK; set => _translationTopK = ClampInt(value, 1, 100); }
    private int _translationTimeoutSeconds = 90;
    public int TranslationTimeoutSeconds { get => _translationTimeoutSeconds; set => _translationTimeoutSeconds = ClampInt(value, 15, 600); }

    public string CameraDeviceId { get; set; } = "";
    public string VisualizerAudioDeviceId { get; set; } = "";
    public string BatteryDeviceId { get; set; } = SystemBatteryDeviceId;

    public bool AutoStart { get; set; } = true;
    public bool StayBehindWindows { get; set; } = false;
    public bool EnableHoverExpand { get; set; } = false;
    public bool DisableMouseLeaveAutoClose { get; set; } = true;
    public bool KeepMediaPinnedOnTrackChange { get; set; } = true;
    public bool ReopenLastViewOnExpand { get; set; } = false;

    public double AnimationSpeed { get; set; } = 2.0;

    public int HoverExpandDelay { get; set; } = 0;
    public int HoverCollapseDelay { get; set; } = 500;
    public int HoverZoneMargin { get; set; } = 60;

    public double CompactExpandMultiplier { get; set; } = 1.2;
    public double MediumExpandMultiplier { get; set; } = 1.8;
    public double LargeExpandMultiplier { get; set; } = 2.5;

    public bool EnableShadow { get; set; } = true;
    public string NotchStyle { get; set; } = "default";

    public LiquidGlassConfig LiquidGlass { get; set; } = new();

    // User's custom Liquid Glass settings; kept separate so applying presets
    // does not overwrite hand-tuned values when switching back to Custom.
    public LiquidGlassConfig? LiquidGlassCustom { get; set; }

    // Which Liquid Glass preset is active: "custom", "frosted" or "dark".
    public string LiquidGlassPreset { get; set; } = "custom";

    public bool EnableDynamicIslandMode { get; set; } = false;

    public bool HideOnExclusiveFullscreen { get; set; } = false;
    public bool HideOnWindowedFullscreen { get; set; } = false;

    public bool EnableDebugMode { get; set; } = false;
    public double? DebugWindowX { get; set; }
    public double? DebugWindowY { get; set; }

    public bool EnableIdleAutoHide { get; set; } = false;
    public int IdleAutoHideDelay { get; set; } = 5000;

    public bool ShowMusicNotifications { get; set; } = true;
    public bool ShowSystemNotifications { get; set; } = true;
    public bool AutoDismissNotifications { get; set; } = true;

    public bool ShowBatteryIndicator { get; set; } = true;
    public bool ShowBatteryPercentage { get; set; } = false;
    public bool ShowNetworkIndicator { get; set; } = true;
    public bool ShowDisplayIndicator { get; set; } = true;
    public bool ShowSettingsButton { get; set; } = true;
    public string ControlCenterOrder { get; set; } = DefaultControlCenterOrder;
    public int NotificationDuration { get; set; } = 5000;

    public bool EnableSmartCrop { get; set; } = true;

    public bool EnableSubjectBlur { get; set; } = true;

    public bool EnableGestureControls { get; set; } = true;

    public bool EnableHelloGreeting { get; set; } = true;

    public bool EnableSpotlight { get; set; } = true;
    public bool SpotlightDefaultAi { get; set; } = false;
    public int SpotlightAiWordsPerSecond { get; set; } = 9;
    public string SpotlightAiProvider { get; set; } = "OpenAI";
    [JsonConverter(typeof(VNotch.Services.DpapiJsonConverter))]
    public string SpotlightOpenAIApiKey { get; set; } = "";
    public string SpotlightOpenAIModel { get; set; } = "";
    [JsonConverter(typeof(VNotch.Services.DpapiJsonConverter))]
    public string SpotlightGeminiApiKey { get; set; } = "";
    public string SpotlightGeminiModel { get; set; } = "";
    [JsonConverter(typeof(VNotch.Services.DpapiJsonConverter))]
    public string SpotlightClaudeApiKey { get; set; } = "";
    public string SpotlightClaudeModel { get; set; } = "";
    [JsonConverter(typeof(VNotch.Services.DpapiJsonConverter))]
    public string SpotlightDeepSeekApiKey { get; set; } = "";
    public string SpotlightDeepSeekModel { get; set; } = "";

    public bool EnableSpotifyLyrics { get; set; } = true;
    public string LyricsProviderPriority { get; set; } = VNotch.Services.LyricsProviderOrder.Default;

    public bool EnableSpotifyCanvas { get; set; } = true;
    public int SpotifyCanvasConsentVersion { get; set; } = Services.SpotifyCanvasConsent.CurrentNoticeVersion;

    public double SpotifyCanvasBrightness { get; set; } = 0.7;

    public bool EnableYouTubeSubtitles { get; set; } = true;
    public bool IgnoreYouTubeAutoSubtitles { get; set; } = true;

    public bool EnableWeather { get; set; } = false;
    public string ManualCity { get; set; } = string.Empty;

    public bool EnableYouTubeApi { get; set; } = false;

    [JsonConverter(typeof(VNotch.Services.DpapiJsonConverter))]
    public string YouTubeApiKey { get; set; } = "";

    public string SubtitlePriority { get; set; } = "native,english,auto";

    public string Language { get; set; } = "en";

    public string ExpandedWidget { get; set; } = "clock";
    public bool EnableAiUsageMonitoring { get; set; } = false;
    public bool TrackCodexUsage { get; set; } = true;
    public bool TrackClaudeUsage { get; set; } = true;
    public string CodexUsageExecutable { get; set; } = "";
    public string NavTabOrder { get; set; } = "Media,Secondary,Timer,AudioMixer,Camera,AiUsage";
    public string VisibleNavTabs { get; set; } = "Media,Secondary,Timer,AudioMixer,Camera,AiUsage";
    public string ClockPageStyle { get; set; } = "analog";

    public string ProcessPriority { get; set; } = "Normal";
    public int GpuPreference { get; set; } = 0;

    public bool HasSeenCpp26Notice { get; set; } = false;

    public bool EnableLocalOnlyMode { get; set; } = false;
    public bool AllowOnlineAi { get; set; } = true;
    public bool AllowOnlineSubtitles { get; set; } = true;
    public bool AllowOnlineCanvas { get; set; } = true;
    public bool AllowOnlineWeather { get; set; } = true;
    public bool SaveAiChatHistory { get; set; } = true;
    public bool AutoCheckUpdates { get; set; } = true;
    public bool IncludePrereleaseUpdates { get; set; } = false;
    public bool EnableOnlineArtworkLookup { get; set; } = true;
    public bool EnableOnlineLyrics { get; set; } = true;
    public bool EnableBrowserUrlInspection { get; set; } = true;
    public bool EnablePrivacyIndicators { get; set; } = true;
    public bool EnableDiagnosticLogging { get; set; } = true;
    public bool EnableSpotlightHistory { get; set; } = true;

    [JsonExtensionData]
    public Dictionary<string, JsonElement>? ExtensionData { get; set; }

    public void OnDeserialized()
    {
        ExtensionData?.Remove("SpotifySpDc");
        if (SettingsVersion <= Services.SettingsMigrator.CurrentVersion)
            ExtensionData = null;
    }

    internal static string[] NormalizeControlCenterOrder(string? value)
    {
        var defaults = DefaultControlCenterOrder.Split(',');
        var order = (value ?? "").Split(',', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries)
            .Select(token => token.ToLowerInvariant())
            .Where(token => defaults.Contains(token, StringComparer.Ordinal))
            .Distinct(StringComparer.Ordinal).ToList();
        // Older layouts stored Bluetooth and battery as one slot.
        int batteryIndex = order.IndexOf("battery");
        if (!order.Contains("bluetooth") && batteryIndex >= 0)
            order.Insert(batteryIndex, "bluetooth");
        return order.Concat(defaults).Distinct(StringComparer.Ordinal).ToArray();
    }

    [JsonIgnore]
    public bool IsDirty { get; set; } = false;

    private static readonly PropertyInfo[] _cloneableProperties = Array.FindAll(
        typeof(NotchSettings).GetProperties(BindingFlags.Public | BindingFlags.Instance),
        p => p.CanRead && p.CanWrite && p.GetCustomAttribute<JsonIgnoreAttribute>() == null);

    private static readonly Func<NotchSettings, NotchSettings, bool> _scalarValueEquals = BuildScalarValueEquals();

    private static bool DoubleEquals(double d1, double d2) =>
        d1 == d2 || (double.IsFinite(d1) && double.IsFinite(d2) && Math.Abs(d1 - d2) <= 0.0001);

    private static bool NullableDoubleEquals(double? d1, double? d2)
    {
        if (d1.HasValue != d2.HasValue)
            return false;
        return !d1.HasValue || DoubleEquals(d1.Value, d2!.Value);
    }

    private static bool OrdinalStringEquals(string? s1, string? s2) =>
        string.Equals(s1, s2, StringComparison.Ordinal);

    private static Func<NotchSettings, NotchSettings, bool> BuildScalarValueEquals()
    {
        var left = Expression.Parameter(typeof(NotchSettings), "left");
        var right = Expression.Parameter(typeof(NotchSettings), "right");
#pragma warning disable S3011
        var doubleEqualsMethod = typeof(NotchSettings).GetMethod(nameof(DoubleEquals), BindingFlags.NonPublic | BindingFlags.Static)!;
        var nullableDoubleEqualsMethod = typeof(NotchSettings).GetMethod(nameof(NullableDoubleEquals), BindingFlags.NonPublic | BindingFlags.Static)!;
        var stringEqualsMethod = typeof(NotchSettings).GetMethod(nameof(OrdinalStringEquals), BindingFlags.NonPublic | BindingFlags.Static)!;
#pragma warning restore S3011

        Expression? combined = null;
        for (int i = 0; i < _cloneableProperties.Length; i++)
        {
            var prop = _cloneableProperties[i];
            if (prop.PropertyType == typeof(LiquidGlassConfig) || prop.PropertyType == typeof(Dictionary<string, JsonElement>))
                continue;

            var p1 = Expression.Property(left, prop);
            var p2 = Expression.Property(right, prop);
            Expression check;

            if (prop.PropertyType == typeof(double))
            {
                check = Expression.Call(doubleEqualsMethod, p1, p2);
            }
            else if (prop.PropertyType == typeof(double?))
            {
                check = Expression.Call(nullableDoubleEqualsMethod, p1, p2);
            }
            else if (prop.PropertyType == typeof(string))
            {
                check = Expression.Call(stringEqualsMethod, p1, p2);
            }
            else if (prop.PropertyType.IsPrimitive || prop.PropertyType.IsEnum)
            {
                check = Expression.Equal(p1, p2);
            }
            else
            {
                var eqMethod = typeof(object).GetMethod(nameof(Equals), BindingFlags.Public | BindingFlags.Static)!;
                check = Expression.Call(
                    eqMethod,
                    Expression.Convert(p1, typeof(object)),
                    Expression.Convert(p2, typeof(object)));
            }

            combined = combined is null ? check : Expression.AndAlso(combined, check);
        }

        var body = combined ?? Expression.Constant(true);
        return Expression.Lambda<Func<NotchSettings, NotchSettings, bool>>(body, left, right).Compile();
    }

    public NotchSettings Clone()
    {
        var clone = (NotchSettings)MemberwiseClone();
        clone.IsDirty = false;
        clone.LiquidGlass = LiquidGlass?.Clone() ?? new LiquidGlassConfig();
        clone.LiquidGlassCustom = LiquidGlassCustom?.Clone();
        clone.ExtensionData = ExtensionData != null
            ? new Dictionary<string, JsonElement>(ExtensionData, StringComparer.Ordinal)
            : null;
        clone.ExtensionData?.Remove("SpotifySpDc");
        return clone;
    }

    internal static bool ExtensionDataEquals(
        Dictionary<string, JsonElement>? left,
        Dictionary<string, JsonElement>? right)
    {
        int leftCount = left?.Count ?? 0;
        int rightCount = right?.Count ?? 0;
        if (leftCount != rightCount) return false;
        if (leftCount == 0) return true;
        foreach (var (key, leftVal) in left!)
        {
            if (!right!.TryGetValue(key, out var rightVal)) return false;
            if (!string.Equals(leftVal.GetRawText(), rightVal.GetRawText(), StringComparison.Ordinal))
                return false;
        }
        return true;
    }

    public bool ValueEquals(NotchSettings? other)
    {
        if (ReferenceEquals(this, other)) return true;
        if (other is null) return false;

        if (!_scalarValueEquals(this, other))
            return false;

        if ((LiquidGlass == null) != (other.LiquidGlass == null))
            return false;
        if (LiquidGlass != null && other.LiquidGlass != null && !LiquidGlass.ValueEquals(other.LiquidGlass))
            return false;

        if ((LiquidGlassCustom == null) != (other.LiquidGlassCustom == null))
            return false;
        if (LiquidGlassCustom != null && other.LiquidGlassCustom != null && !LiquidGlassCustom.ValueEquals(other.LiquidGlassCustom))
            return false;

        return ExtensionDataEquals(ExtensionData, other.ExtensionData);
    }
}

public class LiquidGlassConfig
{
    // Defaults are tuned from OverShifted/LiquidGlass Apple squircle shader architecture.
    public double BlurAmount { get; set; } = 0.3;
    public double Refraction { get; set; } = 1.0;
    public double EdgeBend { get; set; } = 1.65;
    public double ChromaticAberration { get; set; } = 0.56;
    public double EdgeHighlight { get; set; } = 0.1;
    public double TouchLight { get; set; } = 0.9;
    public double Specular { get; set; } = 0.0;
    public double Fresnel { get; set; } = 0.0;
    public double Distortion { get; set; } = 0.32;
    public int CornerRadius { get; set; } = 20;
    public double ZRadius { get; set; } = 0.23;
    public double Opacity { get; set; } = 1.0;
    public double Saturation { get; set; } = 0.15;
    public double Brightness { get; set; } = -0.05;
    public double ShadowOpacity { get; set; } = 0.85;
    public int ShadowSpread { get; set; } = 24;
    public int BevelMode { get; set; } = 0;
    public int TargetFps { get; set; } = 0;
    public int Variant { get; set; } = 0; // 0 = Regular (Adaptive), 1 = Clear (highly transparent, non-adaptive)

    // OverShifted LiquidGlass Core Parameters (matching showcase preset)
    public double PowerFactor { get; set; } = 3.0;
    public double RefractionA { get; set; } = 0.7;
    public double RefractionB { get; set; } = 2.3;
    public double RefractionC { get; set; } = 5.2;
    public double RefractionD { get; set; } = 6.9;
    public double FPower { get; set; } = 1.0;
    public double Noise { get; set; } = 0.066;
    public double GlowWeight { get; set; } = 0.692;
    public double GlowBias { get; set; } = -0.040;
    public double GlowEdge0 { get; set; } = 0.441;
    public double GlowEdge1 { get; set; } = -0.474;

    // Legacy CPU capture preference. GPU desktop capture always excludes the
    // glass window to prevent recursive feedback.
    // Legacy value retained for settings compatibility. Ghost mode owns capture visibility.
    public bool HideFromScreenCapture { get; set; } = false;

    // New installations use the native-resolution GPU lens. Existing settings keep
    // their serialized value, including an explicit false from the old opt-in UI.
    public bool UseGpuRefraction { get; set; } = true;

    // Uncapped-by-display pacing to TargetFps. Shared capture/render textures use
    // the adapter driving the window's monitor, including in this mode.
    public bool UseUltimateGpu { get; set; } = false;

    [JsonExtensionData]
    public Dictionary<string, JsonElement>? ExtensionData { get; set; }

    public LiquidGlassConfig Clone()
    {
        var clone = (LiquidGlassConfig)MemberwiseClone();
        if (ExtensionData != null)
            clone.ExtensionData = new Dictionary<string, JsonElement>(ExtensionData, StringComparer.Ordinal);
        return clone;
    }

    private M12Native.VnLiquidGlassScalarsV2 ToNative() => new()
    {
        BlurAmount = BlurAmount,
        Refraction = Refraction,
        EdgeBend = EdgeBend,
        ChromaticAberration = ChromaticAberration,
        EdgeHighlight = EdgeHighlight,
        TouchLight = TouchLight,
        Specular = Specular,
        Fresnel = Fresnel,
        Distortion = Distortion,
        ZRadius = ZRadius,
        Opacity = Opacity,
        Saturation = Saturation,
        Brightness = Brightness,
        ShadowOpacity = ShadowOpacity,
        PowerFactor = PowerFactor,
        RefractionA = RefractionA,
        RefractionB = RefractionB,
        RefractionC = RefractionC,
        RefractionD = RefractionD,
        FPower = FPower,
        Noise = Noise,
        GlowWeight = GlowWeight,
        GlowBias = GlowBias,
        GlowEdge0 = GlowEdge0,
        GlowEdge1 = GlowEdge1,
        CornerRadius = CornerRadius,
        ShadowSpread = ShadowSpread,
        BevelMode = BevelMode,
        TargetFps = TargetFps,
        Variant = Variant,
        HideFromScreenCapture = HideFromScreenCapture ? (byte)1 : (byte)0,
        UseGpuRefraction = UseGpuRefraction ? (byte)1 : (byte)0,
        UseUltimateGpu = UseUltimateGpu ? (byte)1 : (byte)0,
    };

    public bool ValueEquals(LiquidGlassConfig? other)
    {
        if (ReferenceEquals(this, other)) return true;
        if (other is null) return false;

        var left = ToNative();
        var right = other.ToNative();
        return M12Native.LiquidGlassConfigEquals(in left, in right) &&
            NotchSettings.ExtensionDataEquals(ExtensionData, other.ExtensionData);
    }
}
