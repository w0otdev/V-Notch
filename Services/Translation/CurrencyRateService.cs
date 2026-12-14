using System.Globalization;
using System.IO;
using System.Net.Http;
using System.Text;
using VNotch.Interop;

namespace VNotch.Services.Translation;

internal sealed record CurrencyRate(string Base, string Quote, decimal Rate, DateOnly Date, DateOnly Checked);
internal sealed record CurrencyConversion(SelectedPrice Price, string Target, decimal Amount, CurrencyRate? Rate, bool Cached);

// Managed async/consent adapter. Validation, decimals, rate caching and retry policy live in Rust.
internal sealed class CurrencyRateService : IDisposable
{
    internal static CurrencyRateService Shared { get; } = new();
    private readonly HttpClient? _testClient;
    private readonly NetworkPrivacy _privacy;
    private readonly Func<DateTimeOffset> _now;
    private readonly Lazy<CurrencyStoreSafeHandle> _store;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private volatile bool _disposed;

    internal CurrencyRateService(HttpClient? client = null, NetworkPrivacy? privacy = null, string? root = null, Func<DateTimeOffset>? now = null)
    {
        _testClient = client;
        _privacy = privacy ?? NetworkPrivacy.Current;
        _now = now ?? (() => DateTimeOffset.Now);
        _store = new(() => CurrencyStoreSafeHandle.Create(root ?? Path.Combine(AppPaths.LocalAppDataRoot, "currency-rates")));
    }

    internal async Task<CurrencyConversion> ConvertAsync(SelectedPrice price, string target, CancellationToken ct)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        await _gate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            ct.ThrowIfCancellationRequested();
            ObjectDisposedException.ThrowIf(_disposed, this);
            DateTimeOffset now = _now();
            var request = new CurrencyStoreSafeHandle.Request(price.Amount.ToString(CultureInfo.InvariantCulture),
                price.Currency, target, now.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture), now.ToUnixTimeSeconds(),
                _privacy.IsAllowed(NetworkFeature.CurrencyRates));
            var reply = _store.Value.Resolve(request);
            if (reply.Url is { } url)
            {
                string? body = null;
                try
                {
                    using var permission = CancellationTokenSource.CreateLinkedTokenSource(ct, _privacy.Acquire(NetworkFeature.CurrencyRates));
                    permission.CancelAfter(TimeSpan.FromSeconds(8));
                    body = _testClient is null
                        ? Encoding.UTF8.GetString(await DownloadSafeHandle.DownloadAsync(url, 8000, 16384, permission.Token).ConfigureAwait(false))
                        : await _testClient.GetStringAsync(url, permission.Token).ConfigureAwait(false);
                }
                catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
                catch (Exception ex) when (ex is HttpRequestException or OperationCanceledException or InvalidOperationException)
                {
                    RuntimeLog.Warn("CURRENCY", $"Currency rate download failed ({ex.GetType().Name}).");
                }
                ct.ThrowIfCancellationRequested();
                ObjectDisposedException.ThrowIf(_disposed, this);
                reply = _store.Value.Resolve(
                    request with
                    {
                        Completed = true,
                        Body = body,
                        Allowed = _privacy.IsAllowed(NetworkFeature.CurrencyRates),
                    });
            }
            ct.ThrowIfCancellationRequested();
            if (reply.Error is { } error) throw new TranslationException(error);
            return new(price, target, decimal.Parse(reply.Amount!, CultureInfo.InvariantCulture), reply.Rate, reply.Cached);
        }
        finally
        {
            try
            {
                _gate.Release();
            }
            catch (ObjectDisposedException)
            {
            }
        }
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        bool acquired = false;
        try
        {
            acquired = _gate.Wait(TimeSpan.FromSeconds(2));
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        if (!acquired)
        {
            RuntimeLog.Warn("CURRENCY", "Timed out waiting for currency conversion to finish during disposal.");
            return;
        }

        try
        {
            if (_store.IsValueCreated)
            {
                _store.Value.Dispose();
            }
        }
        finally
        {
            _gate.Dispose();
        }
    }
}
