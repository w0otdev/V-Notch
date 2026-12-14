using System.Collections.Concurrent;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using VNotch.Models;

namespace VNotch.Services.AiUsage;

internal sealed record AiUsageAppearance
{
    private const int MaxBrushCacheEntries = 64;
    private static readonly ConcurrentDictionary<string, Brush> CustomFillCache = new(StringComparer.OrdinalIgnoreCase);

    internal static AiUsageAppearance Current { get; private set; } = new();
    internal static event Action? Changed;
    internal bool ShowCodex { get; init; } = true;
    internal bool ShowClaude { get; init; } = true;
    internal bool ClaudeFirst { get; init; }
    internal bool Compact { get; init; }
    internal bool ShowUsed { get; init; }
    internal bool ShowWeekly { get; init; } = true;
    internal bool ShowResets { get; init; } = true;
    internal bool ShowPlan { get; init; } = true;
    internal bool ShowLogos { get; init; } = true;
    internal bool StatusColors { get; init; } = true;
    internal int BarHeight { get; init; } = 5;
    internal int MotionIntensity { get; init; } = 75;
    internal string CodexColor { get; init; } = "#00D491";
    internal string ClaudeColor { get; init; } = "#D97757";

    internal static AiUsageAppearance From(NotchSettings settings) => new()
    {
        ShowCodex = settings.AiUsageShowCodex, ShowClaude = settings.AiUsageShowClaude,
        ClaudeFirst = settings.AiUsageClaudeFirst, Compact = settings.AiUsageCompact,
        ShowUsed = settings.AiUsageShowUsedPercent, ShowWeekly = settings.AiUsageShowWeekly,
        ShowResets = settings.AiUsageShowResets, ShowPlan = settings.AiUsageShowPlan,
        ShowLogos = settings.AiUsageShowLogos,
        StatusColors = settings.AiUsageStatusColors, BarHeight = settings.AiUsageBarHeight,
        MotionIntensity = settings.AiUsageMotionIntensity, CodexColor = settings.AiUsageCodexColor,
        ClaudeColor = settings.AiUsageClaudeColor
    };

    internal static void Apply(NotchSettings settings) => Apply(From(settings));

    internal static void Apply(AiUsageAppearance appearance)
    {
        if (Current == appearance) return;
        Current = appearance;
        Changed?.Invoke();
    }

    internal bool Shows(string provider) => provider == "Claude" ? ShowClaude : ShowCodex;
    internal double Percent(AiQuotaWindow window) => ShowUsed ? window.UsedPercent : window.RemainingPercent;
    internal string PercentText(double percent) => Loc.Get(ShowUsed ? "aiUsage.used" : "aiUsage.left", percent.ToString("0.#", Loc.GetCulture()));
    internal Brush Fill(string provider)
    {
        if (SystemParameters.HighContrast) return SystemColors.HighlightBrush;
        if (StatusColors)
        {
            return Application.Current?.TryFindResource("AccentBrush") as Brush
                ?? AccentTheme.Brush(AccentTheme.GetSwatch("default").Color);
        }
        string hex = provider == "Claude" ? ClaudeColor : CodexColor;
        if (CustomFillCache.TryGetValue(hex, out var cached))
            return cached;
        var brush = new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
        brush.Freeze();
        if (CustomFillCache.Count >= MaxBrushCacheEntries)
            CustomFillCache.Clear();
        return CustomFillCache.GetOrAdd(hex, brush);
    }

    internal void BindFill(Border fill, string provider)
    {
        fill.Background = Fill(provider);
        // AccentTheme replaces its resource brushes; keep existing quota bars live.
        if (!SystemParameters.HighContrast && StatusColors &&
            Application.Current?.TryFindResource("AccentBrush") is Brush)
            fill.SetResourceReference(Border.BackgroundProperty, "AccentBrush");
    }
}
