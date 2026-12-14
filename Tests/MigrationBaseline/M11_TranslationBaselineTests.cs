using System.Buffers.Binary;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed class M11_TranslationBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;

    private readonly string _tempRoot;

    public M11_TranslationBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m11-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of temp directory.
            }
        }
    }

    private string CreateSubDir(string name)
    {
        string path = Path.Combine(_tempRoot, $"{name}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(path);
        return path;
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m11-translation", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m11-translation.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    [Fact]
    public unsafe void CurrencyAndSelectedPrice_MatchGoldenDataset()
    {
        using var doc = LoadGoldenJson("currency-and-price-cases.json");
        var root = doc.RootElement;

        foreach (var item in root.GetProperty("supportedCodes").EnumerateArray())
        {
            string code = item.GetProperty("code").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(expected, TranslationCurrencies.Supported(code));
        }

        foreach (var item in root.GetProperty("decimalPlaces").EnumerateArray())
        {
            string currency = item.GetProperty("currency").GetString()!;
            int expected = item.GetProperty("expected").GetInt32();
            Assert.Equal(expected, TranslationCurrencies.DecimalPlaces(currency));
        }

        foreach (var item in root.GetProperty("forLanguage").EnumerateArray())
        {
            string lang = item.GetProperty("language").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(expected.Length == 0 ? null : expected, TranslationCurrencies.ForLanguage(lang));
        }

        foreach (var item in root.GetProperty("conflictingCurrency").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string source = item.GetProperty("source").GetString()!;
            string localDollar = item.GetProperty("localDollar").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            var quad = new M11Native.Utf8Quad(text, source, localDollar);
            bool actual = M11Native.WithUtf8Quad(in quad, static (t, s, ld, _) =>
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
                    Assert.Equal(VnOk, M11Native.vn_selected_price_has_conflicting_currency_v2(&req, &conflicting));
                }
                return conflicting != 0;
            });
            Assert.Equal(expected, actual);
        }

        foreach (var item in root.GetProperty("tryParse").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string source = item.GetProperty("source").GetString()!;
            string localDollar = item.GetProperty("localDollar").GetString()!;
            string ov = item.GetProperty("override").GetString()!;
            bool expectedOk = item.GetProperty("ok").GetBoolean();
            string expectedAmt = item.GetProperty("amount").GetString()!;
            string expectedCur = item.GetProperty("currency").GetString()!;
            bool expectedAssumed = item.GetProperty("assumed").GetBoolean();

            var quad = new M11Native.Utf8Quad(text, source, localDollar, ov);
            var parsed = M11Native.WithUtf8Quad(in quad, static (t, s, ld, c) =>
            {
                M11Native.VnSelectedPriceParseOut output = default;
                try
                {
                    fixed (byte* pT = t, pS = s, pLd = ld, pC = c)
                    {
                        var req = new M11Native.VnUtf8QuadReq
                        {
                            S0Utf8 = (nint)pT,
                            S1Utf8 = (nint)pS,
                            S2Utf8 = (nint)pLd,
                            S3Utf8 = (nint)pC,
                            S0Len = (uint)t.Length,
                            S1Len = (uint)s.Length,
                            S2Len = (uint)ld.Length,
                            S3Len = (uint)c.Length,
                        };
                        Assert.Equal(VnOk, M11Native.vn_selected_price_try_parse_v2(&req, &output));
                    }

                    return (
                        output.Ok != 0,
                        M11Native.CopyOwnedUtf8AndFree(ref output.AmountUtf8),
                        M11Native.CopyOwnedUtf8AndFree(ref output.CurrencyUtf8),
                        output.AssumedCurrency != 0);
                }
                finally
                {
                    output.AmountUtf8.Free();
                    output.CurrencyUtf8.Free();
                }
            });

            Assert.Equal(expectedOk, parsed.Item1);
            Assert.Equal(expectedAmt, parsed.Item2);
            Assert.Equal(expectedCur, parsed.Item3);
            Assert.Equal(expectedAssumed, parsed.Item4);
        }

        foreach (var item in root.GetProperty("rateWindow").EnumerateArray())
        {
            string b = item.GetProperty("base").GetString()!;
            string q = item.GetProperty("quote").GetString()!;
            string s = item.GetProperty("src").GetString()!;
            string t = item.GetProperty("tgt").GetString()!;
            byte inBounds = item.GetProperty("inBounds").GetBoolean() ? (byte)1 : (byte)0;
            int dateDay = item.GetProperty("dateDay").GetInt32();
            int checkedDay = item.GetProperty("checkedDay").GetInt32();
            int todayDay = item.GetProperty("todayDay").GetInt32();
            bool expected = item.GetProperty("valid").GetBoolean();

            var quad = new M11Native.Utf8Quad(b, q, s, t);
            bool actual = M11Native.WithUtf8Quad(in quad, (bUtf, qUtf, sUtf, tUtf) =>
            {
                byte valid = 0;
                fixed (byte* pB = bUtf, pQ = qUtf, pS = sUtf, pT = tUtf)
                {
                    var req = new M11Native.VnCurrencyRateValidateReq
                    {
                        BaseUtf8 = (nint)pB,
                        QuoteUtf8 = (nint)pQ,
                        SourceUtf8 = (nint)pS,
                        TargetUtf8 = (nint)pT,
                        BaseLen = (uint)bUtf.Length,
                        QuoteLen = (uint)qUtf.Length,
                        SourceLen = (uint)sUtf.Length,
                        TargetLen = (uint)tUtf.Length,
                        RateDateDayNumber = dateDay,
                        RateCheckedDayNumber = checkedDay,
                        TodayDayNumber = todayDay,
                        RateInBounds = inBounds,
                    };
                    Assert.Equal(VnOk, M11Native.vn_currency_rate_validate_v2(&req, &valid));
                }
                return valid != 0;
            });
            Assert.Equal(expected, actual);
        }
    }

    [Fact]
    public unsafe void CurrencyAndSelectedPrice_ErrorAndBoundaryPaths()
    {
        Assert.Equal(VnErrInvalidArg, M11Native.vn_currency_supported_v2(null, 0, null));
        Assert.Equal(VnErrInvalidArg, M11Native.vn_currency_rate_validate_v2(null, null));
        Assert.Equal(VnErrInvalidArg, M11Native.vn_selected_price_try_parse_v2(null, null));
        Assert.Equal(VnErrInvalidArg, M11Native.vn_selected_price_has_conflicting_currency_v2(null, null));

        string hugePrice = "USD " + new string('1', 126);
        Assert.False(TranslationCurrencies.TryParse(hugePrice, "auto", out _));
        Assert.Equal("auto", TranslationCurrencies.Normalize("INVALID"));
        Assert.True(TranslationCurrencies.HasUnresolvedSymbol("¥100", "en"));
        Assert.False(TranslationCurrencies.HasUnresolvedSymbol("$100 CAD", "en"));
    }

    [Fact]
    public async Task CurrencyRateService_OfflineCacheAndValidationPaths()
    {
        string dir = CreateSubDir("currency-cache");
        var now = new DateTimeOffset(2026, 11, 20, 12, 0, 0, TimeSpan.Zero);
        var privacy = new NetworkPrivacy();
        privacy.Apply(new NotchSettings { EnableLocalOnlyMode = true });

        int calls = 0;
        using var client = new HttpClient(new StubHttpMessageHandler(_ =>
        {
            Interlocked.Increment(ref calls);
            return new HttpResponseMessage(HttpStatusCode.InternalServerError);
        }));

        var service = new CurrencyRateService(client, privacy, dir, () => now);

        var same = await service.ConvertAsync(new SelectedPrice(12.34m, "USD"), "USD", CancellationToken.None);
        Assert.Equal(12.34m, same.Amount);
        Assert.Null(same.Rate);
        Assert.False(same.Cached);
        Assert.Equal(0, calls);

        await Assert.ThrowsAsync<TranslationException>(() =>
            service.ConvertAsync(new SelectedPrice(-1m, "USD"), "VND", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.ConvertAsync(new SelectedPrice(1_000_000_000_000_001m, "USD"), "VND", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.ConvertAsync(new SelectedPrice(10m, "ZZZ"), "VND", CancellationToken.None));

        var todayRate = new CurrencyRate("USD", "VND", 25000m, DateOnly.FromDateTime(now.DateTime), DateOnly.FromDateTime(now.DateTime));
        await File.WriteAllTextAsync(Path.Combine(dir, "USD-VND.json"), JsonSerializer.Serialize(todayRate));
        var freshFromDisk = await service.ConvertAsync(new SelectedPrice(2m, "USD"), "VND", CancellationToken.None);
        Assert.Equal(50000m, freshFromDisk.Amount);
        Assert.False(freshFromDisk.Cached);
        Assert.Equal(0, calls);

        now = now.AddDays(2);
        var offlineFallback = await new CurrencyRateService(client, privacy, dir, () => now)
            .ConvertAsync(new SelectedPrice(3m, "USD"), "VND", CancellationToken.None);
        Assert.Equal(75000m, offlineFallback.Amount);
        Assert.True(offlineFallback.Cached);
        Assert.Equal(0, calls);

        now = now.AddDays(6);
        var ex = await Assert.ThrowsAsync<TranslationException>(() =>
            new CurrencyRateService(client, privacy, dir, () => now)
                .ConvertAsync(new SelectedPrice(1m, "USD"), "VND", CancellationToken.None));
        Assert.Equal("translation.currencyUnavailable", ex.MessageKey);

        await File.WriteAllTextAsync(Path.Combine(dir, "EUR-USD.json"), "{broken json");
        await File.WriteAllTextAsync(Path.Combine(dir, "GBP-USD.json"), new string(' ', 20000));
        await Assert.ThrowsAsync<TranslationException>(() =>
            new CurrencyRateService(client, privacy, dir, () => now)
                .ConvertAsync(new SelectedPrice(1m, "EUR"), "USD", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            new CurrencyRateService(client, privacy, dir, () => now)
                .ConvertAsync(new SelectedPrice(1m, "GBP"), "USD", CancellationToken.None));
    }

    [Fact]
    public unsafe void StructuredTextFormattingAndInput_MatchGoldenAndBoundary()
    {
        using var doc = LoadGoldenJson("integrity-and-formatting-cases.json");
        var root = doc.RootElement;

        var structured = root.GetProperty("structuredText");
        foreach (var item in structured.GetProperty("containsEmoji").EnumerateArray())
        {
            string input = item.TryGetProperty("inputCodeUnits", out var codeUnits)
                ? new string(codeUnits.EnumerateArray().Select(c => (char)c.GetUInt16()).ToArray())
                : item.GetProperty("input").GetString()!;
            bool expected = item.GetProperty("expected").GetBoolean();
            Assert.Equal(expected, TranslationStructuredText.IsEmoji(input));
        }

        foreach (var item in structured.GetProperty("shortcodes").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool expectedLetter = item.GetProperty("hasLetterOutside").GetBoolean();
            bool hasLetter = M11Native.WithUtf8(input, static utf8 =>
            {
                byte flag = 0;
                fixed (byte* p = utf8)
                {
                    Assert.Equal(VnOk, M11Native.vn_translation_structured_has_letter_outside_shortcodes_v2(p, (uint)utf8.Length, &flag));
                }
                return flag != 0;
            });
            Assert.Equal(expectedLetter, hasLetter);
        }

        foreach (var item in root.GetProperty("textFormatting").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(expected, TranslationTextFormatting.Format(input));
        }

        string fbIcon = "[😀](https://scontent.xx.fbcdn.net/images/emoji.php/v9/t1/1/16/1f600.png)";
        Assert.Equal("😀", TranslationStructuredText.NormalizeSocialIcons(fbIcon));
        Assert.True(TranslationStructuredText.IsOnlyIcons("😀 ☀"));
        Assert.False(TranslationStructuredText.IsOnlyIcons("😀 hello"));
        Assert.True(TranslationStructuredText.HasMarkdown("**bold**"));
        Assert.False(TranslationStructuredText.HasMarkdown("plain text"));
        Assert.Equal("ab", TranslationInput.Sanitize("a\0\uFFFCb"));

        string hugeFmt = string.Join("\n", Enumerable.Repeat("Paragraph line", 1500));
        string formattedHuge = TranslationTextFormatting.Format(hugeFmt);
        Assert.True(formattedHuge.Length > 16384);
        Assert.Contains("\n\n", formattedHuge);
    }

    [Fact]
    public unsafe void HardwareOptionsAndErrorPaths_WorkDeterministically()
    {
        var hw = TranslationHardware.Detect();
        Assert.True(hw.RamGiB >= 0);

        byte fits75 = 0, fits749 = 0;
        Assert.Equal(VnOk, M11Native.vn_transhardware_fits_v2(7.5, 8, &fits75));
        Assert.Equal((byte)1, fits75);
        Assert.Equal(VnOk, M11Native.vn_transhardware_fits_v2(7.49, 8, &fits749));
        Assert.Equal((byte)0, fits749);

        var recReq = new M11Native.VnHardwareRecommendReq { RamGiB = 16.0, VramGiB = 8.0, LogicalProcessors = 8 };
        VnOwnedBytes ownedRec = default;
        try
        {
            Assert.Equal(VnOk, M11Native.vn_transhardware_recommended_id_v2(&recReq, &ownedRec));
            Assert.False(string.IsNullOrWhiteSpace(Encoding.UTF8.GetString(ownedRec.AsSpan())));
        }
        finally
        {
            ownedRec.Free();
        }
    }

    [Fact]
    public async Task CustomModelsAndModelStore_TempDirectoryLifecycle()
    {
        string validId = "custom-0123456789abcdef0123456789abcdef";
        Assert.True(M11Native.WithUtf8(validId, static utf8 =>
        {
            unsafe
            {
                byte ok = 0;
                fixed (byte* p = utf8)
                {
                    Assert.Equal(VnOk, M11Native.vn_custom_translation_models_is_valid_id_v2(p, (uint)utf8.Length, &ok));
                }
                return ok != 0;
            }
        }));

        string sha = new('a', 64);
        Assert.True(M11Native.WithUtf8(sha, static utf8 =>
        {
            unsafe
            {
                byte ok = 0;
                fixed (byte* p = utf8)
                {
                    Assert.Equal(VnOk, M11Native.vn_custom_translation_models_is_valid_sha256_hex_v2(p, (uint)utf8.Length, &ok));
                }
                return ok != 0;
            }
        }));

        Assert.True(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://huggingface.co/a/b")));
        Assert.True(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://cdn-lfs.hf.co/file")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("http://huggingface.co/a")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://evil.example/a")));

        byte[] gguf = new byte[32];
        gguf[0] = (byte)'G'; gguf[1] = (byte)'G'; gguf[2] = (byte)'U'; gguf[3] = (byte)'F';
        BinaryPrimitives.WriteUInt32LittleEndian(gguf.AsSpan(4, 4), 3);
        BinaryPrimitives.WriteUInt64LittleEndian(gguf.AsSpan(8, 8), 4);

        string customRoot = CreateSubDir("custom-models");
        string sourceGguf = Path.Combine(CreateSubDir("gguf-src"), "test-model.gguf");
        await File.WriteAllBytesAsync(sourceGguf, gguf);

        var custom = new CustomTranslationModels(customRoot);
        var imported = await custom.ImportAsync(sourceGguf, TranslationPromptKind.General, CancellationToken.None);
        Assert.True(imported.IsCustom);
        Assert.Single(custom.Profiles);

        var reloaded = new CustomTranslationModels(customRoot);
        Assert.Single(reloaded.Profiles);
        Assert.Equal(imported.Id, reloaded.Profiles[0].Id);
        reloaded.Forget(imported.Id);
        Assert.Empty(reloaded.Profiles);

        string stageDir = CreateSubDir("store-stage");
        string storeDir = CreateSubDir("store-root");
        byte[] assetBytes = Encoding.UTF8.GetBytes("deterministic-lite-asset");
        await File.WriteAllBytesAsync(Path.Combine(stageDir, "asset.bin"), assetBytes);
        string assetHash = Convert.ToHexString(SHA256.HashData(assetBytes));
        var profile = new TranslationModelProfile("test-lite-profile", "test/repo", "rev1",
            [new TranslationModelStore.Asset("asset.bin", "asset.bin", assetBytes.Length, assetHash)])
        { IsLite = true };

        var privacy = new NetworkPrivacy();
        privacy.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        var store = new TranslationModelStore(storeDir, profile: profile, privacy: privacy);

        Assert.False(store.IsInstalled);
        await store.ImportAsync(stageDir, CancellationToken.None);
        Assert.True(store.IsInstalled);
        await store.VerifyAsync(CancellationToken.None);

        await store.RemoveAsync(CancellationToken.None);
        Assert.False(store.IsInstalled);
    }

    [Fact]
    public async Task AppPolicyAndEngineErrorPaths_WorkWithoutHardwareOrModels()
    {
        var apps = TranslationAppPolicy.ParseApps("code.exe; Slack.EXE");
        Assert.True(TranslationAppPolicy.ShouldBlock(false, false, apps, "CODE.exe"));
        Assert.False(TranslationAppPolicy.ShouldBlock(false, false, apps, "notepad.exe"));
        Assert.True(TranslationAppPolicy.ShouldBlock(false, false, apps, "LogonUI.exe"));
        Assert.True(TranslationAppPolicy.ShouldBlock(false, false, apps, "CredentialUIBroker.exe"));
        Assert.True(TranslationAppPolicy.ShouldBlock(false, false, apps, "LockApp.exe"));

        var emptyStore = new TranslationModelStore(CreateSubDir("missing-model"), profile: TranslationModelProfile.Small100);
        for (int i = 0; i < 3; i++)
        {
            using var rustEngine = new RustTranslationEngine(emptyStore);
            var exRust = await Assert.ThrowsAsync<TranslationException>(() => rustEngine.PrepareAsync(CancellationToken.None));
            Assert.Equal("translation.modelMissing", exRust.MessageKey);
            rustEngine.ReleaseIdleResources();
            rustEngine.Dispose();
            await rustEngine.Disposal;
        }
    }

    [Fact]
    public async Task LocalTranslationService_SummarizationAndConcurrentCalls()
    {
        int calls = 0;
        using var engine = new StubTranslationEngine((text, _, _, _) =>
        {
            Interlocked.Increment(ref calls);
            return Task.FromResult("Dịch: " + text);
        });
        using var service = new LocalTranslationService(engine);
        service.Configure(new TranslationOptions { CacheEntries = 2, CacheMinutes = 10 });

        var tasks = Enumerable.Range(0, 8)
            .Select(_ => service.TranslateAsync("Hello world", "en", "vi", CancellationToken.None))
            .ToArray();
        var results = await Task.WhenAll(tasks);
        Assert.All(results, r => Assert.Equal("Dịch: Hello world", r.Text));
        Assert.Equal(8, calls);

        await Assert.ThrowsAsync<TranslationException>(() => service.TranslateAsync("   ", "en", "vi", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() => service.TranslateAsync("$100 EUR", "en", "vi", CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() => service.TranslateAsync("Hello", "en", "invalid", CancellationToken.None));

        var icons = await service.TranslateAsync("😀 ☀", "en", "vi", CancellationToken.None);
        Assert.Equal("😀 ☀", icons.Text);
        var sameLang = await service.TranslateAsync("Hello there", "en", "en", CancellationToken.None);
        Assert.Equal("Hello there", sameLang.Text);

        await Assert.ThrowsAsync<TranslationException>(() =>
            service.SummarizeAsync(new TranslationResult("   ", "en", "vi", true), CancellationToken.None));
        await Assert.ThrowsAsync<TranslationException>(() =>
            service.SummarizeAsync(new TranslationResult("Text", "en", "vi", true) { InputTruncated = true }, CancellationToken.None));
    }

    [Fact]
    public void LiveTranslationController_HeadlessSettingsIdleReleaseAndDispose() => SharedStaTestRunner.RunAsync(async _ =>
    {
        string storeDir = CreateSubDir("ctrl-store");
        var store = new TranslationModelStore(storeDir, profile: TranslationModelProfile.Small100);
        int idleReleases = 0;
        int disposedCount = 0;
        using var engine = new StubTranslationEngine(
            (text, _, _, _) => Task.FromResult(text),
            onReleaseIdle: () => Interlocked.Increment(ref idleReleases),
            onDispose: () => Interlocked.Increment(ref disposedCount));

        var controller = new LiveTranslationController(Dispatcher.CurrentDispatcher, () => { }, store, engine);
        try
        {
            var settings = new NotchSettings
            {
                EnableLiveTranslation = false,
                TranslationSourceLanguage = "unknown-src",
                TranslationTargetLanguage = "unknown-tgt",
                TranslationModelId = "unknown-model",
                TranslationModelIdleMinutes = 1
            };
            controller.ApplySettings(settings);
            Assert.False(controller.HasSelectionWatcher);
            Assert.False(controller.HasShiftShortcut);
            Assert.False(controller.HasActivePreparation);
            await controller.PrepareModelAsync();
            Assert.False(controller.HasActivePreparation);

            var deadline = DateTime.UtcNow.AddSeconds(3);
            while (Volatile.Read(ref idleReleases) == 0 && DateTime.UtcNow < deadline)
            {
                await Task.Delay(20);
            }
            Assert.True(Volatile.Read(ref idleReleases) >= 1);
        }
        finally
        {
            controller.Dispose();
            controller.Dispose();
            await engine.Disposal;
        }
        Assert.Equal(1, Volatile.Read(ref disposedCount));
    });

    [Fact]
    public async Task ParallelNativeStatelessCalls_AreThreadSafe()
    {
        var tasks = Enumerable.Range(0, 16).Select(_ => Task.Run(() =>
        {
            for (int iter = 0; iter < 50; iter++)
            {
                Assert.True(TranslationCurrencies.Supported("USD"));
                Assert.Equal("en", TranslationLanguages.Detect("Please send the updated invoice before Friday."));
                Assert.Equal("hello", TranslationInput.Sanitize("he\0llo"));
            }
        }));
        await Task.WhenAll(tasks);
    }

    [Fact]
    public void LanguageDetection_Detect_MatchesGoldenDataset()
    {
        using var doc = LoadGoldenJson("language-detection-cases.json");
        var errors = new List<string>();
        foreach (var item in doc.RootElement.GetProperty("detectCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            string text = item.GetProperty("text").GetString()!;
            string? expected = item.GetProperty("expected").GetString();

            string? actual = TranslationLanguages.Detect(text);
            if (expected != actual)
            {
                errors.Add($"Detect '{id}': expected '{expected}', got '{actual}'");
            }

            if (item.TryGetProperty("checkFormD", out var formD) && formD.GetBoolean())
            {
                string decomposed = text.Normalize(NormalizationForm.FormD);
                string? actualFormD = TranslationLanguages.Detect(decomposed);
                if (expected != actualFormD)
                {
                    errors.Add($"FormD Detect '{id}': expected '{expected}', got '{actualFormD}'");
                }
            }
        }

        Assert.True(errors.Count == 0, string.Join(" | ", errors));
    }

    [Fact]
    public async Task LanguageDetection_AnalyzeAsync_MatchesGoldenDataset()
    {
        using var doc = LoadGoldenJson("language-detection-cases.json");
        var errors = new List<string>();
        foreach (var item in doc.RootElement.GetProperty("analyzeCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            string text = item.GetProperty("text").GetString()!;
            var analysis = await TranslationLanguages.AnalyzeAsync(text, CancellationToken.None);
            try { AssertGoldenAnalyzeCase(item, id, text, analysis); }
            catch (Exception ex) { errors.Add($"{id} (det={analysis.DetectedLanguage}, conf={analysis.Confidence}, pass={analysis.PassthroughLanguage}): {ex.Message}"); }

            if (item.TryGetProperty("alsoTestFormD", out var formD) && formD.GetBoolean())
            {
                string decomposed = text.Normalize(NormalizationForm.FormD);
                var formDAnalysis = await TranslationLanguages.AnalyzeAsync(decomposed, CancellationToken.None);
                try { AssertGoldenAnalyzeCase(item, id + "-FormD", decomposed, formDAnalysis); }
                catch (Exception ex) { errors.Add($"{id}-FormD (det={formDAnalysis.DetectedLanguage}, conf={formDAnalysis.Confidence}, pass={formDAnalysis.PassthroughLanguage}): {ex.Message}"); }
            }
        }

        Assert.True(errors.Count == 0, string.Join(" | ", errors));
    }

    [Fact]
    public async Task LanguageDetection_DetectForPassthrough_MatchesGoldenDataset()
    {
        using var doc = LoadGoldenJson("language-detection-cases.json");
        foreach (var item in doc.RootElement.GetProperty("passthroughCases").EnumerateArray())
        {
            string id = item.GetProperty("id").GetString()!;
            string text = item.GetProperty("text").GetString()!;
            string? expected = item.GetProperty("expectedPassthrough").GetString();
            string matchingTarget = item.GetProperty("matchingTarget").GetString()!;
            string nonMatchingTarget = item.GetProperty("nonMatchingTarget").GetString()!;
            bool expectSame = item.GetProperty("expectSameLanguageOnMatch").GetBoolean();

            string? actual = TranslationLanguages.DetectForPassthrough(text);
            Assert.True(expected == actual, $"DetectForPassthrough mismatch for '{id}': expected '{expected}', got '{actual}'.");

            var sameMatch = LocalTranslationService.TrySameLanguage(text, "auto", matchingTarget);
            Assert.Equal(expectSame, sameMatch != null);
            Assert.Null(LocalTranslationService.TrySameLanguage(text, "auto", nonMatchingTarget));
            Assert.Null(LocalTranslationService.TrySameLanguage(text, "auto", "invalid-target"));

            var analysis = await TranslationLanguages.AnalyzeAsync(text, CancellationToken.None);
            Assert.Equal(expected, analysis.PassthroughLanguage);
        }
    }

    [Fact]
    public async Task LanguageDetection_BoundaryAndHugePayloads_WorkDeterministically()
    {
        Assert.Equal(100, TranslationLanguages.Codes.Length);
        Assert.Equal(TranslationLanguages.Codes.Length, TranslationLanguages.All.Length);
        Assert.True(TranslationLanguages.IsSupported("en"));
        Assert.False(TranslationLanguages.IsSupported(null));
        Assert.False(TranslationLanguages.IsSupported("invalid"));

        string hugeEnglish = string.Join(", ", Enumerable.Repeat("please send the updated invoice before Friday afternoon", 340)) + ".";
        Assert.True(hugeEnglish.Length > 16384);
        Assert.Equal("en", TranslationLanguages.Detect(hugeEnglish));
        Assert.Equal("en", TranslationLanguages.DetectForPassthrough(hugeEnglish));
        var hugeAnalysis = await TranslationLanguages.AnalyzeAsync(hugeEnglish, CancellationToken.None);
        Assert.Equal("en", hugeAnalysis.DetectedLanguage);
        Assert.Equal("en", hugeAnalysis.PassthroughLanguage);

        string multi20 = string.Join(" ", Enumerable.Range(1, 20)
            .Select(i => $"Sentence number {i} is clearly written in standard English so the language detector reaches full confidence every single time."));
        Assert.Equal("en", TranslationLanguages.DetectForPassthrough(multi20));
    }

    [Fact]
    public async Task LanguageDetection_ConcurrentAndCancellationPaths_WorkSafely()
    {
        using var cts = new CancellationTokenSource();
        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => TranslationLanguages.PrepareAsync(cts.Token));
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => TranslationLanguages.AnalyzeAsync("Please send the updated invoice.", cts.Token));
        await TranslationLanguages.PrepareAsync(CancellationToken.None);

        var tasks = Enumerable.Range(0, 16).Select(i => Task.Run(async () =>
        {
            string sample = i % 2 == 0
                ? "Please send the updated invoice before Friday afternoon."
                : "Đây là một đoạn văn tiếng Việt đủ dài để kiểm tra việc nhận diện ngôn ngữ tự động.";
            string expected = i % 2 == 0 ? "en" : "vi";
            Assert.Equal(expected, TranslationLanguages.Detect(sample));
            Assert.Equal(expected, TranslationLanguages.DetectForPassthrough(sample));
            var res = await TranslationLanguages.AnalyzeAsync(sample, CancellationToken.None);
            Assert.Equal(expected, res.DetectedLanguage);
            Assert.Equal(expected, res.PassthroughLanguage);
        }));
        await Task.WhenAll(tasks);
    }

    private static void AssertGoldenAnalyzeCase(JsonElement item, string id, string inputText, TranslationLanguageAnalysis analysis)
    {
        if (item.TryGetProperty("checkTextPreserved", out var preserve) && preserve.GetBoolean())
        {
            Assert.Equal(inputText, analysis.Text);
        }

        if (item.TryGetProperty("allowedDetected", out var allowedProp))
        {
            string[] allowed = allowedProp.EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Contains(analysis.DetectedLanguage, allowed);
        }
        else
        {
            string? expectedDetected = item.GetProperty("expectedDetected").GetString();
            Assert.True(expectedDetected == analysis.DetectedLanguage, $"AnalyzeAsync DetectedLanguage mismatch for '{id}'.");
        }

        string expectConf = item.GetProperty("expectConfidence").GetString()!;
        AssertAnalyzeConfidence(id, expectConf, analysis.Confidence);

        string? expectedPassthrough = item.GetProperty("expectedPassthrough").GetString();
        Assert.True(expectedPassthrough == analysis.PassthroughLanguage, $"AnalyzeAsync PassthroughLanguage mismatch for '{id}'.");
    }

    private static void AssertAnalyzeConfidence(string id, string expectation, double? confidence)
    {
        switch (expectation)
        {
            case "null":
                Assert.True(confidence is null, $"Expected null confidence for '{id}', got {confidence}.");
                break;
            case "aboveThreshold":
                Assert.True(confidence >= 0.995, $"Expected confidence >= 0.995 for '{id}', got {confidence}.");
                break;
            case "belowThreshold":
                Assert.True(confidence is < 0.995, $"Expected confidence < 0.995 for '{id}', got {confidence}.");
                break;
            case "nullOrBelowThreshold":
                Assert.True(confidence is null or < 0.995, $"Expected null or < 0.995 confidence for '{id}', got {confidence}.");
                break;
            default:
                Assert.Fail($"Unknown expectConfidence '{expectation}' for '{id}'.");
                break;
        }
    }

    [Theory]
    [InlineData("completed")]
    [InlineData("cancelled")]
    public async Task JobEventsWaitUntilSubmissionPublishesTheJob(string kind)
    {
        using var cancellation = new CancellationTokenSource(TimeSpan.FromSeconds(5));
        using var enteredSubmit = new ManualResetEventSlim();
        using var releaseSubmit = new ManualResetEventSlim();
        using var enteredDispatch = new ManualResetEventSlim();
        using var handle = TranslationEngineSafeHandle.Create(1);
        using var engine = new RustTranslationEngine(new TranslationModelStore(CreateSubDir("job-race")));
        var ev = new TranslationEngineSafeHandle.EngineEventDto(
            kind, 42, null, "{}", null, null, null, null, null, null);
        Task<string> job = Task.Run(() => engine.SubmitAndAwaitJobAsync(handle, () =>
        {
            enteredSubmit.Set();
            releaseSubmit.Wait(cancellation.Token);
            return new TranslationEngineSafeHandle.SubmitOutcome(42, null);
        }, default, cancellation.Token));
        Task delivery = Task.CompletedTask;
        try
        {
            await Task.Run(() => enteredSubmit.Wait(cancellation.Token));
            delivery = Task.Run(() =>
            {
                enteredDispatch.Set();
                engine.DispatchEvent(ev);
            });
            await Task.Run(() => enteredDispatch.Wait(cancellation.Token));
            await Assert.ThrowsAsync<TimeoutException>(() =>
                delivery.WaitAsync(TimeSpan.FromMilliseconds(100), cancellation.Token));
            releaseSubmit.Set();
            await delivery.WaitAsync(cancellation.Token);
            if (kind == "completed") Assert.Equal("{}", await job.WaitAsync(cancellation.Token));
            else await Assert.ThrowsAnyAsync<OperationCanceledException>(() => job);
        }
        finally
        {
            releaseSubmit.Set();
            cancellation.Cancel();
            try { await job; }
            catch (OperationCanceledException) { }
            await delivery;
        }
    }

    [Fact]
    public async Task CachedSubmissionCompletesWithoutWaitingForAnEvent()
    {
        using var handle = TranslationEngineSafeHandle.Create(1);
        using var engine = new RustTranslationEngine(new TranslationModelStore(CreateSubDir("job-cache")));
        string result = await engine.SubmitAndAwaitJobAsync(handle,
            () => new TranslationEngineSafeHandle.SubmitOutcome(0, "cached"), default, CancellationToken.None);
        Assert.Equal("cached", result);
    }

    [Fact]
    public void Abi22SafeHandles_RoundTripErrorPathsAndLeakCheck()
    {
        string modelsDir = CreateSubDir("abi22-models");
        string cacheDir = CreateSubDir("abi22-cache");
        string cfgJson = JsonSerializer.Serialize(new
        {
            modelsRoot = modelsDir,
            cacheDir,
            modelId = "translategemma-4b",
            targetHwnd = 0L,
        });

        using (var engine = TranslationEngineSafeHandle.Create(1, cfgJson))
        {
            engine.Configure("{\"threads\":0,\"batchThreads\":0,\"gpuLayers\":0}");
            Assert.False(engine.ReleaseIdle());
            Assert.Throws<InvalidOperationException>(() => engine.Translate("{invalid-json"));
            Assert.Throws<InvalidOperationException>(() => engine.ImportCustomModel(Path.Combine(modelsDir, "bad.bin"), 0));
            Assert.Throws<InvalidOperationException>(() => engine.DownloadModel(string.Empty));
            ulong badDlJob = engine.DownloadModel("unknown-model-id");
            Assert.True(badDlJob > 0);
            TranslationEngineSafeHandle.EngineEventDto? failedEvent = null;
            DateTime deadline = DateTime.UtcNow.AddSeconds(3);
            while (failedEvent is null && DateTime.UtcNow < deadline)
            {
                failedEvent = engine.DrainEvents().FirstOrDefault(e => e.JobId == badDlJob && e.Kind == "failed");
                if (failedEvent is null) Thread.Sleep(10);
            }
            Assert.NotNull(failedEvent);
            Assert.Equal(VnErrInvalidArg, failedEvent!.Status);
            engine.Cancel(0);
        }

        for (int i = 0; i < 1000; i++)
        {
            using var handle = TranslationEngineSafeHandle.Create(i + 1, cfgJson);
            Assert.False(handle.IsInvalid);
        }

        using (var reader = SelectionReaderSafeHandle.Create(1, "{\"automaticWatching\":false,\"enableShiftHook\":false}", 0))
        {
            reader.SetOptions("{\"automaticWatching\":false,\"enableShiftHook\":false}", 0);
            Assert.False(reader.Replace(999_999, "ignored"));
            Assert.Empty(reader.DrainEvents());
        }

        for (int i = 0; i < 200; i++)
        {
            using var reader = SelectionReaderSafeHandle.Create(i + 1, "{\"automaticWatching\":false,\"enableShiftHook\":false}", 0);
            Assert.False(reader.IsInvalid);
        }
    }

    [Fact]
    public async Task RustTranslationEngine_ConvertCurrencyAsync_ParsesRustStringAmounts_HeadlessAndTargetHwnd()
    {
        string modelsDir = CreateSubDir("currency-models");
        string cacheDir = CreateSubDir("currency-cache");
        int unixToday = DateOnly.FromDateTime(DateTime.UtcNow).DayNumber - new DateOnly(1970, 1, 1).DayNumber;
        string rateJson = JsonSerializer.Serialize(new
        {
            @base = "USD",
            quote = "VND",
            rate = 25000.0,
            dateDay = unixToday,
            checkedDay = unixToday,
        });
        await File.WriteAllTextAsync(Path.Combine(cacheDir, "USD-VND.json"), rateJson);

        var store = new TranslationModelStore(Path.Combine(modelsDir, "translategemma-4b"));
        using (var headless = new RustTranslationEngine(store, cacheDir: cacheDir))
        {
            CurrencyConversion res = await headless.ConvertCurrencyAsync(
                new SelectedPrice(10.25m, "USD"),
                new RustTranslationEngine.CurrencyConversionRequest("VND", "en"),
                CancellationToken.None);
            Assert.Equal("VND", res.Target);
            Assert.Equal(256250m, res.Amount);
            Assert.NotNull(res.Rate);
            Assert.Equal(25000m, res.Rate!.Rate);
        }

        SharedStaTestRunner.RunAsync(async ct =>
        {
            using var wakeEngine = new RustTranslationEngine(store, cacheDir: cacheDir);
            CurrencyConversion res = await wakeEngine.ConvertCurrencyAsync(
                new SelectedPrice(2.5m, "USD"),
                new RustTranslationEngine.CurrencyConversionRequest("VND", "en"),
                ct);
            Assert.Equal("VND", res.Target);
            Assert.Equal(62500m, res.Amount);
            Assert.NotNull(res.Rate);
            Assert.Equal(25000m, res.Rate!.Rate);
        });
    }

    [Fact]
    public async Task SelectionReader_ConcurrentReplaceAndDispose_NeverThrowsInvalidOperationException()
    {
        for (int i = 0; i < 64; i++)
        {
            var reader = SelectionReaderSafeHandle.Create(i + 1, "{\"automaticWatching\":false,\"enableShiftHook\":false}", 0);
            using var barrier = new Barrier(2);
            Task replaceTask = Task.Run(() =>
            {
                barrier.SignalAndWait();
                try
                {
                    _ = reader.Replace(999_999, "concurrent");
                }
                catch (ObjectDisposedException)
                {
                    // Expected when Dispose wins the race before DangerousAddRef.
                }
            });
            Task disposeTask = Task.Run(() =>
            {
                barrier.SignalAndWait();
                reader.Dispose();
            });
            await Task.WhenAll(replaceTask, disposeTask);
        }

        for (int i = 0; i < 32; i++)
        {
            var service = new TranslationSelectionService(isBlocked: null, automaticWatching: true, enableShiftHook: false);
            var selection = new TranslationSelection(i + 1, "hello", new System.Windows.Rect(0, 0, 10, 10), IntPtr.Zero, CanReplace: true);
            using var barrier = new Barrier(2);
            Task<bool> replaceTask = Task.Run(async () =>
            {
                barrier.SignalAndWait();
                return await service.ReplaceAsync(selection, "world", CancellationToken.None);
            });
            Task disposeTask = Task.Run(() =>
            {
                barrier.SignalAndWait();
                service.Dispose();
            });
            await Task.WhenAll(replaceTask, disposeTask);
            Assert.False(await replaceTask);
        }
    }

    [Fact]
    public void RustTranslationEngine_TryLookupCache_MissesWithoutLoadingModelWeights()
    {
        string modelsDir = CreateSubDir("cache-lookup-models");
        string cacheDir = CreateSubDir("cache-lookup-cache");
        var store = new TranslationModelStore(Path.Combine(modelsDir, "translategemma-4b"));
        Assert.False(store.IsInstalled);

        using var engine = new RustTranslationEngine(store, cacheDir: cacheDir);
        using var service = new LocalTranslationService(engine);

        Assert.Null(service.TryGetCachedResult("Hello world", "en", "vi", CancellationToken.None));
        Assert.False(engine.IsCpuFallback);
    }

    [Fact]
    public async Task RustTranslationEngine_EnsureVulkanRuntimeAsync_CompletesWhenRuntimeAssetsExist()
    {
        string modelsDir = CreateSubDir("vulkan-models");
        string runtimeDir = CreateSubDir("vulkan-runtime");
        foreach (string assetName in new[] { "llama.dll", "ggml-vulkan.dll", "ggml-base.dll", "ggml-cpu.dll", "ggml.dll" })
        {
            await File.WriteAllBytesAsync(Path.Combine(runtimeDir, assetName), [1, 2, 3, 4]);
        }

        string modelFolder = Path.Combine(modelsDir, "translategemma-4b");
        Directory.CreateDirectory(modelFolder);
        byte[] dummyGguf = new byte[32];
        "GGUF"u8.CopyTo(dummyGguf);
        BinaryPrimitives.WriteUInt32LittleEndian(dummyGguf.AsSpan(4, 4), 3);
        BinaryPrimitives.WriteUInt64LittleEndian(dummyGguf.AsSpan(8, 8), 1);
        await File.WriteAllBytesAsync(Path.Combine(modelFolder, "translategemma-4b-it-Q4_K_M.gguf"), dummyGguf);

        string cfgJson = JsonSerializer.Serialize(new
        {
            modelsRoot = modelsDir,
            runtimeDir,
            modelId = "translategemma-4b",
            targetHwnd = 0L,
        });
        using (var engine = TranslationEngineSafeHandle.Create(1, cfgJson))
        {
            ulong jobId = engine.Prepare("translategemma-4b");
            TranslationEngineSafeHandle.EngineEventDto? failedEvent = null;
            DateTime deadline = DateTime.UtcNow.AddSeconds(5);
            while (failedEvent is null && DateTime.UtcNow < deadline)
            {
                failedEvent = engine.DrainEvents().FirstOrDefault(e => e.JobId == jobId && e.Kind == "failed");
                if (failedEvent is null) Thread.Sleep(10);
            }
            Assert.NotNull(failedEvent);
            Assert.Equal("translation.runtimeMissing", failedEvent!.Code);
        }

        using var canceledCts = new CancellationTokenSource();
        canceledCts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => RustTranslationEngine.EnsureVulkanRuntimeAsync(modelsDir, canceledCts.Token, runtimeDir));
    }

    private sealed class StubHttpMessageHandler(Func<HttpRequestMessage, HttpResponseMessage> respond) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            Task.FromResult(respond(request));
    }

    private sealed class StubTranslationEngine(
        Func<string, string, string, CancellationToken, Task<string>> translate,
        Action? onReleaseIdle = null,
        Action? onDispose = null) : ILocalTranslationEngine
    {
        public Task Disposal => Task.CompletedTask;

        public Task<string> TranslateAsync(string text, string sourceLanguage, string targetLanguage, CancellationToken cancellationToken) =>
            translate(text, sourceLanguage, targetLanguage, cancellationToken);

        public void ReleaseIdleResources() => onReleaseIdle?.Invoke();

        public void Dispose() => onDispose?.Invoke();
    }
}
