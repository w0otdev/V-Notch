namespace VNotch.Models;

internal sealed record AiQuotaAlert(string Provider, AiQuotaWindow Window, int ThresholdPercent);
