using System.Globalization;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal sealed record SelectedPrice(decimal Amount, string Currency, bool AssumedCurrency = false);

internal static unsafe class TranslationCurrencies
{
    private const decimal MaxPriceAmount = 1_000_000_000_000_000m;
    private const int MaxInputLength = 128;

    internal static readonly string[] Codes =
        "AED ARS AUD BDT BGN BHD BRL CAD CHF CLP CNY COP CZK DKK EGP EUR GBP HKD HUF IDR ILS INR ISK JPY KRW KWD LAK LKR MAD MMK MXN MYR NOK NPR NZD PEN PHP PKR PLN QAR RON RSD RUB SAR SEK SGD THB TRY TWD UAH USD UZS VND ZAR"
            .Split(' ');

    internal static bool Supported(string? code)
    {
        if (string.IsNullOrEmpty(code))
        {
            return false;
        }

        return M11Native.WithUtf8(code, static utf8 =>
        {
            byte supported = 0;
            fixed (byte* p = utf8)
            {
                _ = M11Native.vn_currency_supported_v2(p, (uint)utf8.Length, &supported);
            }

            return supported != 0;
        });
    }

    internal static string Normalize(string? code) => Supported(code) ? code! : "auto";

    internal static string? ForLanguage(string language)
    {
        if (string.IsNullOrEmpty(language))
        {
            return null;
        }

        string code = M11Native.WithUtf8(language, static utf8 =>
        {
            VnOwnedBytes owned = default;
            fixed (byte* p = utf8)
            {
                if (M11Native.vn_currency_for_language_v2(p, (uint)utf8.Length, &owned) != 0)
                {
                    owned.Free();
                    return string.Empty;
                }
            }

            return M11Native.CopyOwnedUtf8AndFree(ref owned);
        });

        return code.Length > 0 ? code : null;
    }

    internal static int DecimalPlaces(string currency) =>
        M11Native.WithUtf8(currency ?? string.Empty, static utf8 =>
        {
            int places = 0;
            fixed (byte* p = utf8)
            {
                _ = M11Native.vn_currency_decimal_places_v2(p, (uint)utf8.Length, &places);
            }

            return places;
        });

    internal static bool HasConflictingCurrency(string text, string sourceLanguage)
    {
        if (string.IsNullOrEmpty(text))
        {
            return false;
        }

        string? localDollar = text.Contains('$') ? LocalDollar() : null;
        return M11Native.WithUtf8Quad(text, sourceLanguage ?? string.Empty, localDollar ?? string.Empty, string.Empty,
            static (t, s, ld, _) =>
            {
                byte conflicting = 0;
                fixed (byte* pT = t, pS = s, pLd = ld)
                {
                    var req = new M11Native.VnUtf8QuadReq
                    {
                        S0Utf8 = (nint)pT,
                        S1Utf8 = (nint)pS,
                        S2Utf8 = (nint)pLd,
                        S0Len = (uint)t.Length,
                        S1Len = (uint)s.Length,
                        S2Len = (uint)ld.Length,
                    };
                    return M11Native.vn_selected_price_has_conflicting_currency_v2(&req, &conflicting) == 0 &&
                           conflicting != 0;
                }
            });
    }

    internal static bool TryParse(
        string text,
        string sourceLanguage,
        out SelectedPrice price,
        string? currencyOverride = null)
    {
        price = null!;
        if (string.IsNullOrEmpty(text) || text.Length > MaxInputLength)
        {
            return false;
        }

        string? localDollar = text.Contains('$') ? LocalDollar() : null;
        (bool ok, string amountText, string currency, bool assumed) parsed = M11Native.WithUtf8Quad(
            text,
            sourceLanguage ?? string.Empty,
            localDollar ?? string.Empty,
            currencyOverride ?? string.Empty,
            static (t, s, ld, ov) =>
            {
                M11Native.VnSelectedPriceParseOut output = default;
                try
                {
                    fixed (byte* pT = t, pS = s, pLd = ld, pOv = ov)
                    {
                        var req = new M11Native.VnUtf8QuadReq
                        {
                            S0Utf8 = (nint)pT,
                            S1Utf8 = (nint)pS,
                            S2Utf8 = (nint)pLd,
                            S3Utf8 = (nint)pOv,
                            S0Len = (uint)t.Length,
                            S1Len = (uint)s.Length,
                            S2Len = (uint)ld.Length,
                            S3Len = (uint)ov.Length,
                        };
                        if (M11Native.vn_selected_price_try_parse_v2(&req, &output) != 0 || output.Ok == 0)
                        {
                            return (false, string.Empty, string.Empty, false);
                        }
                    }

                    string amountStr = M11Native.CopyOwnedUtf8AndFree(ref output.AmountUtf8);
                    string currencyStr = M11Native.CopyOwnedUtf8AndFree(ref output.CurrencyUtf8);
                    return (
                        amountStr.Length > 0 && currencyStr.Length > 0,
                        amountStr,
                        currencyStr,
                        output.AssumedCurrency != 0);
                }
                finally
                {
                    output.AmountUtf8.Free();
                    output.CurrencyUtf8.Free();
                }
            });

        if (!parsed.ok ||
            !decimal.TryParse(
                parsed.amountText,
                NumberStyles.AllowDecimalPoint,
                CultureInfo.InvariantCulture,
                out decimal amount) ||
            amount > MaxPriceAmount)
        {
            return false;
        }

        price = new SelectedPrice(amount, parsed.currency, parsed.assumed);
        return true;
    }

    internal static bool HasUnresolvedSymbol(string text, string sourceLanguage) =>
        !TryParse(text, sourceLanguage, out _) && TryParse(text, sourceLanguage, out _, "USD");

    private static string? LocalDollar()
    {
        try
        {
            var region = new RegionInfo(CultureInfo.CurrentCulture.Name);
            return region.ISOCurrencySymbol is "USD" or "CAD" or "AUD" or "NZD" or "HKD" or "SGD"
                ? region.ISOCurrencySymbol
                : null;
        }
        catch (ArgumentException)
        {
            return null;
        }
    }
}
