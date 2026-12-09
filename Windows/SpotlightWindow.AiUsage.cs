using System.Security.Cryptography;
using System.Text;
using System.Windows;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Spotlight;

namespace VNotch;

public partial class SpotlightWindow
{
    private AiUsageSnapshot? _usageSnapshot;
    private string? _usageIdentity;
    private string? _balanceIdentity;
    private string? _balanceText;
    private DateTimeOffset _balanceUpdated;
    private bool _balanceLoading;

    private static string UsageIdentity(NotchSettings settings, string? provider = null, string? conversationModel = null)
    {
        provider ??= settings.SpotlightAiProvider;
        var (key, model) = SpotlightAiService.Configuration(settings, provider);
        model = conversationModel ?? model;
        byte[] bytes = Encoding.UTF8.GetBytes(key);
        try
        {
            using var hash = VNotch.Interop.Sha256SafeHandle.Create();
            hash.Update(bytes);
            return provider + ":" + model + ":" + hash.FinishHex();
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
    }

    private void UpdateAiUsage()
    {
        var (provider, model) = CurrentAiIdentity();
        string identity = UsageIdentity(_settings, provider, model);
        var usage = identity == _usageIdentity ? _usageSnapshot : null;
        var parts = new List<string>();
        if (usage?.Tokens is long count)
            parts.Add(Loc.Get("spotlight.ai.usage.tokens", count.ToString("N0", Loc.GetCulture())));
        if (usage?.Remaining is long remaining)
            parts.Add(Loc.Get("spotlight.ai.usage.quota", remaining.ToString("N0", Loc.GetCulture()) +
                (usage.Limit is long limit ? " / " + limit.ToString("N0", Loc.GetCulture()) : "")));
        if (provider == "DeepSeek" && identity == _balanceIdentity &&
            !string.IsNullOrEmpty(_balanceText) && _balanceText != "—")
            parts.Add(Loc.Get("spotlight.ai.usage.balance", _balanceText));
        AiUsageText.Text = string.Join(" · ", parts);
        var visibility = parts.Count > 0 ? Visibility.Visible : Visibility.Collapsed;
        if (AiUsageRow.Visibility != visibility)
        {
            AiUsageRow.Visibility = visibility;
            if (visibility == Visibility.Visible && AiBottomActionRow.Visibility != Visibility.Visible)
            {
                AiBottomActionRow.Visibility = Visibility.Visible;
            }
            ScheduleContentResize();
        }
        AiUsageText.ToolTip = Loc.Get("spotlight.ai.usage.scope") +
            (usage?.Updated is { } updated ? $"\n{updated:HH:mm:ss} · {provider}" : "") +
            (usage?.Reset is { } reset ? "\n" + Loc.Get("spotlight.ai.usage.reset", reset) : "") +
            (identity == _balanceIdentity ? "\n" + Loc.Get("spotlight.ai.usage.balanceUpdated", _balanceUpdated.ToString("T", Loc.GetCulture())) : "");
        if (usage is { Remaining: long remainingTokens, Limit: > 0 and long limitTokens })
        {
            AiQuotaBar.Visibility = Visibility.Visible;
            AiQuotaBar.Value = Math.Clamp(100d * remainingTokens / limitTokens, 0, 100);
        }
        else
        {
            AiQuotaBar.Visibility = Visibility.Collapsed;
            AiQuotaBar.Value = 0;
        }
        AiUsageRefresh.Visibility = provider == "DeepSeek" ? Visibility.Visible : Visibility.Collapsed;
        AiUsageRefresh.IsEnabled = !_balanceLoading;
        AiUsageRefresh.ToolTip = Loc.Get("spotlight.ai.usage.refresh");
    }

    private void AiUsageRefresh_Click(object sender, RoutedEventArgs e) =>
        RefreshDeepSeekBalanceAsync().SafeFireAndForget("SPOTLIGHT-AI");

    private async Task RefreshDeepSeekBalanceAsync()
    {
        if (_balanceLoading || CurrentAiIdentity().Provider != "DeepSeek") return;
        if (_settings.EnableLocalOnlyMode || !_settings.AllowOnlineAi) { SetAiStatus("spotlight.ai.privacyBlocked"); return; }
        _balanceLoading = true;
        var settings = CreateAiRequestSettings();
        string identity = UsageIdentity(settings);
        UpdateAiUsage();
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(10));
            string result = await _aiService.GetBalanceAsync(settings, timeout.Token);
            _balanceIdentity = identity;
            _balanceText = result;
            _balanceUpdated = DateTimeOffset.Now;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-AI", $"DeepSeek balance refresh failed: {ex.GetType().Name}");
            _balanceIdentity = identity;
            _balanceText = null;
            _balanceUpdated = DateTimeOffset.Now;
        }
        finally { _balanceLoading = false; UpdateAiUsage(); }
    }
}
