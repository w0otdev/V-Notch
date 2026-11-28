using System;
using System.Collections.Concurrent;
using System.Collections.Frozen;
using System.Collections.Generic;
using System.ComponentModel;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M02_SecurityI18nLogBaselineTests : IDisposable
{
    private readonly string _tempRoot;

    public M02_SecurityI18nLogBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m02-baseline-{Guid.NewGuid():N}");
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
            string candidate = Path.Combine(dir, "tests", "golden", "m02-security-i18n-log", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }
            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m02-security-i18n-log.");
    }

    private static JsonDocument LoadGoldenJson(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    // =========================================================================
    // AppPaths
    // =========================================================================

    [Fact]
    public void AppPaths_RootsAndConstants_MatchExpectedNames()
    {
        Assert.Equal("V-Notch", AppPaths.DirectoryName);
        Assert.Equal("VNotch", AppPaths.LegacyDirectoryName);
        Assert.EndsWith(Path.Combine(string.Empty, "V-Notch"), AppPaths.LocalAppDataRoot, StringComparison.Ordinal);
        Assert.EndsWith(Path.Combine(string.Empty, "VNotch"), AppPaths.LegacyLocalAppDataRoot, StringComparison.Ordinal);
        Assert.EndsWith(Path.Combine(string.Empty, "V-Notch"), AppPaths.RoamingAppDataRoot, StringComparison.Ordinal);
    }

    [Fact]
    public void AppPaths_MigrateLegacyLocalData_MissingSourceIsNoOp()
    {
        string isolatedParent = Path.Combine(_tempRoot, $"missing-{Guid.NewGuid():N}");
        AppPaths.MigrateLegacyLocalData(isolatedParent);
        Assert.False(Directory.Exists(isolatedParent));
    }

    [Fact]
    public void AppPaths_MigrateLegacyLocalData_MovesTreeAndPreservesRepeatedConflicts()
    {
        string parent = CreateSubDir("app-paths-migrate");
        string legacy = Path.Combine(parent, AppPaths.LegacyDirectoryName);
        string canonical = Path.Combine(parent, AppPaths.DirectoryName);

        WriteFile(Path.Combine(legacy, "settings.json"), "legacy-v1");
        WriteFile(Path.Combine(legacy, "nested", "models", "weights.bin"), "weights-data");
        WriteFile(Path.Combine(canonical, "settings.json"), "canonical-current");

        AppPaths.MigrateLegacyLocalData(parent);

        Assert.False(Directory.Exists(legacy));
        Assert.Equal("canonical-current", File.ReadAllText(Path.Combine(canonical, "settings.json")));
        Assert.Equal("legacy-v1", File.ReadAllText(Path.Combine(canonical, "legacy-migration-conflicts", "settings.json")));
        Assert.Equal("weights-data", File.ReadAllText(Path.Combine(canonical, "nested", "models", "weights.bin")));

        // Second conflict on same relative path must produce a unique GUID-suffixed conflict file.
        WriteFile(Path.Combine(legacy, "settings.json"), "legacy-v2");
        AppPaths.MigrateLegacyLocalData(parent);

        string conflictDir = Path.Combine(canonical, "legacy-migration-conflicts");
        string[] conflictFiles = Directory.GetFiles(conflictDir, "settings.json*");
        Assert.Equal(2, conflictFiles.Length);
        Assert.Contains(conflictFiles, f => File.ReadAllText(f) == "legacy-v2");
    }

    // =========================================================================
    // AppVersion & UpdateService version parsing/comparison
    // =========================================================================

    [Fact]
    public void AppVersion_CurrentAndUserAgent_AreWellFormed()
    {
        Assert.False(string.IsNullOrWhiteSpace(AppVersion.Current));
        Assert.Equal($"V-Notch/{AppVersion.Current} (https://github.com/w0otdev/V-Notch)", AppVersion.UserAgent);
        Assert.Equal(AppVersion.Current, AppIntegrityService.GetAppVersion());
    }

    [Fact]
    public void AppVersion_GoldenResolveParseAndCompare_MatchBaseline()
    {
        using JsonDocument doc = LoadGoldenJson("version-cases.json");

        foreach (JsonElement item in doc.RootElement.GetProperty("resolveCases").EnumerateArray())
        {
            bool hasVersion = item.GetProperty("hasVersion").GetBoolean();
            Version? ver = hasVersion
                ? CreateVersionAllowingNegativeBuild(
                    item.GetProperty("major").GetInt32(),
                    item.GetProperty("minor").GetInt32(),
                    item.GetProperty("build").GetInt32(),
                    item.GetProperty("revision").GetInt32())
                : null;
            string? informational = item.GetProperty("informational").GetString();
            string expected = item.GetProperty("expected").GetString()!;

            Assert.Equal(expected, AppVersion.Resolve(ver, informational));
        }

        foreach (JsonElement item in doc.RootElement.GetProperty("compareCases").EnumerateArray())
        {
            string left = item.GetProperty("left").GetString()!;
            string right = item.GetProperty("right").GetString()!;
            int expected = item.GetProperty("expected").GetInt32();

            Assert.Equal(expected, UpdateService.CompareVersions(left, right));
        }

        foreach (JsonElement item in doc.RootElement.GetProperty("parseCases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool valid = item.GetProperty("valid").GetBoolean();
            bool actualOk = UpdateService.TryParseReleaseVersion(input, out Version actualVer, out string[] actualPre);

            Assert.Equal(valid, actualOk);
            if (valid)
            {
                Assert.Equal(item.GetProperty("version").GetString(), actualVer.ToString());
                string[] expectedPre = item.GetProperty("prerelease").EnumerateArray().Select(e => e.GetString()!).ToArray();
                Assert.Equal(expectedPre, actualPre);
            }
            else
            {
                Assert.Equal(new Version(0, 0, 0, 0), actualVer);
                Assert.Empty(actualPre);
            }
        }
    }

    private static Version CreateVersionAllowingNegativeBuild(int major, int minor, int build, int revision)
    {
        if (build < 0)
        {
            return new Version(major, minor);
        }

        return revision < 0
            ? new Version(major, minor, build)
            : new Version(major, minor, build, revision);
    }

    // =========================================================================
    // LocalPathPolicy
    // =========================================================================

    [Fact]
    public void LocalPathPolicy_GoldenUncCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGoldenJson("path-unc-cases.json");
        foreach (JsonElement item in doc.RootElement.GetProperty("uncCases").EnumerateArray())
        {
            string? input = item.GetProperty("input").GetString();
            bool expected = item.GetProperty("isUnc").GetBoolean();
            Assert.Equal(expected, LocalPathPolicy.IsUncPath(input));
        }
    }

    // =========================================================================
    // DataProtection & DpapiJsonConverter
    // =========================================================================

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    public void DataProtection_NullOrEmpty_RoundTripsToEmpty(string? input)
    {
        Assert.Equal(string.Empty, DataProtection.Protect(input));
        Assert.Equal(string.Empty, DataProtection.Unprotect(input));
        Assert.False(DataProtection.IsEncrypted(input));
    }

    [Theory]
    [InlineData("sk-test-ascii-key-123456")]
    [InlineData("UTF-8 🔐 日本語 café résumé \r\n\t line2")]
    [InlineData("   ")]
    public void DataProtection_RoundTripsTextAndMarksPrefix(string plaintext)
    {
        string protectedValue = DataProtection.Protect(plaintext);
        Assert.True(DataProtection.IsEncrypted(protectedValue));
        Assert.StartsWith("enc:", protectedValue, StringComparison.Ordinal);
        Assert.NotEqual(plaintext, protectedValue);
        Assert.Equal(plaintext, DataProtection.Unprotect(protectedValue));
    }

    [Fact]
    public void DataProtection_LargePayloadAndNativeEmptySpan_RoundTripCleanly()
    {
        string hugeSecret = new string('K', 64 * 1024);
        string encrypted = DataProtection.Protect(hugeSecret);
        Assert.Equal(hugeSecret, DataProtection.Unprotect(encrypted));

        byte[] emptyEncrypted = DataProtection.ProtectBytesNative(ReadOnlySpan<byte>.Empty);
        Assert.NotEmpty(emptyEncrypted);
        byte[] emptyDecrypted = DataProtection.UnprotectBytesNative(emptyEncrypted);
        Assert.Empty(emptyDecrypted);

        Assert.Throws<CryptographicException>(() => DataProtection.UnprotectBytesNative(ReadOnlySpan<byte>.Empty));
    }

    [Theory]
    [InlineData("plaintext-without-prefix")]
    [InlineData("enc:")]
    [InlineData("enc:!!!not-base64!!!")]
    [InlineData("enc:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")]
    public void DataProtection_InvalidCiphertext_ThrowsCryptographicException(string stored)
    {
        Assert.Throws<CryptographicException>(() => DataProtection.Unprotect(stored));
    }

    [Fact]
    public void DataProtection_ProtectFailureHook_WrapsInCryptographicException()
    {
        Func<byte[], byte[]> previous = DataProtection.ProtectBytes;
        try
        {
            DataProtection.ProtectBytes = static _ => throw new InvalidOperationException("simulated dpapi failure");
            Assert.Throws<CryptographicException>(() => DataProtection.Protect("secret"));
        }
        finally
        {
            DataProtection.ProtectBytes = previous;
        }
    }

    [Fact]
    public void DataProtection_RepeatedCyclesAndConcurrentCalls_AreDeterministic()
    {
        for (int i = 0; i < 40; i++)
        {
            string value = $"cycle-{i}-{Guid.NewGuid():N}";
            string enc = DataProtection.Protect(value);
            Assert.Equal(value, DataProtection.Unprotect(enc));
        }

        Parallel.For(0, 24, i =>
        {
            string payload = $"concurrent-secret-{i}-🔐";
            string enc = DataProtection.Protect(payload);
            Assert.True(DataProtection.IsEncrypted(enc));
            Assert.Equal(payload, DataProtection.Unprotect(enc));
        });
    }

    private sealed class SecretHolder
    {
        [System.Text.Json.Serialization.JsonConverter(typeof(DpapiJsonConverter))]
        public string ApiKey { get; set; } = string.Empty;
    }

    [Fact]
    public void DpapiJsonConverter_RoundTripsAndRejectsPlaintextOrInvalidData()
    {
        var dto = new SecretHolder { ApiKey = "sk-converter-secret-987654" };
        string json = JsonSerializer.Serialize(dto);

        using (var parsed = JsonDocument.Parse(json))
        {
            string? raw = parsed.RootElement.GetProperty("ApiKey").GetString();
            Assert.True(DataProtection.IsEncrypted(raw));
        }

        SecretHolder? roundTripped = JsonSerializer.Deserialize<SecretHolder>(json);
        Assert.NotNull(roundTripped);
        Assert.Equal("sk-converter-secret-987654", roundTripped.ApiKey);

        // Empty string serializes to "" and deserializes to "".
        string emptyJson = JsonSerializer.Serialize(new SecretHolder { ApiKey = string.Empty });
        Assert.Equal("{\"ApiKey\":\"\"}", emptyJson);
        Assert.Equal(string.Empty, JsonSerializer.Deserialize<SecretHolder>(emptyJson)!.ApiKey);

        // JSON null handled directly by converter.Read returns "".
        var converter = new DpapiJsonConverter();
        var nullReader = new Utf8JsonReader("null"u8);
        Assert.True(nullReader.Read());
        Assert.Equal(string.Empty, converter.Read(ref nullReader, typeof(string), JsonSerializerOptions.Default));

        // Legacy plaintext or corrupted enc: throws CryptographicException.
        Assert.Throws<CryptographicException>(() =>
            JsonSerializer.Deserialize<SecretHolder>("{\"ApiKey\":\"unencrypted-legacy-key\"}"));
        Assert.Throws<CryptographicException>(() =>
            JsonSerializer.Deserialize<SecretHolder>("{\"ApiKey\":\"enc:bad-base64!\"}"));
    }

    // =========================================================================
    // SensitiveDataScrubber
    // =========================================================================

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    public void SensitiveDataScrubber_NullOrEmpty_ReturnsEmpty(string? input)
    {
        Assert.Equal(string.Empty, SensitiveDataScrubber.Scrub(input));
    }

    [Fact]
    public void SensitiveDataScrubber_GoldenDataset_RedactsSecretsAndPreservesBenignText()
    {
        using JsonDocument doc = LoadGoldenJson("scrubber-cases.json");

        foreach (JsonElement item in doc.RootElement.GetProperty("cases").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            string expected = item.GetProperty("expected").GetString()!;

            string actual = SensitiveDataScrubber.Scrub(input);
            Assert.Equal(expected, actual);
            Assert.Equal(actual, SensitiveDataScrubber.Scrub(actual));

            foreach (JsonElement secret in item.GetProperty("secrets").EnumerateArray())
            {
                Assert.DoesNotContain(secret.GetString()!, actual, StringComparison.Ordinal);
            }
        }

        foreach (JsonElement benign in doc.RootElement.GetProperty("unchanged").EnumerateArray())
        {
            string input = benign.GetString()!;
            Assert.Same(input, SensitiveDataScrubber.Scrub(input));
        }
    }

    [Fact]
    public void SensitiveDataScrubber_OneMiBPayload_AndConcurrentCalls_Succeed()
    {
        string filler = new string('x', 500_000);
        string hugePayload =
            $"start sk-proj-StartSecret123456 {filler} " +
            $"\"password\":\"MidSecretValue\" {filler} " +
            $"Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.c2lnbmF0dXJl end";

        Assert.True(hugePayload.Length > 1_000_000);

        string scrubbed = SensitiveDataScrubber.Scrub(hugePayload);
        Assert.DoesNotContain("StartSecret123456", scrubbed, StringComparison.Ordinal);
        Assert.DoesNotContain("MidSecretValue", scrubbed, StringComparison.Ordinal);
        Assert.DoesNotContain("eyJhbGciOiJIUzI1NiJ9", scrubbed, StringComparison.Ordinal);
        Assert.Contains("[REDACTED]", scrubbed, StringComparison.Ordinal);

        Parallel.For(0, 24, i =>
        {
            string line = $"worker={i} api_key=key_{i}_secret999 ghp_abcdef1234567890abcdef";
            string outLine = SensitiveDataScrubber.Scrub(line);
            Assert.Equal($"worker={i} api_key=[REDACTED] [REDACTED]", outLine);
        });
    }

    // =========================================================================
    // AppIntegrityService
    // =========================================================================

    [Fact]
    public void AppIntegrityService_ZoneIdentifierAndUriPolicies_MatchBaseline()
    {
        var (emptyHost, emptyRef) = AppIntegrityService.ParseZoneIdentifier(string.Empty);
        Assert.Null(emptyHost);
        Assert.Null(emptyRef);

        var (nulHost, nulRef) = AppIntegrityService.ParseZoneIdentifier("HostUrl=https://evil\0.com\r\nReferrerUrl=https://github.com/w0otdev/V-Notch");
        Assert.Null(nulHost);
        Assert.Equal("https://github.com/w0otdev/V-Notch", nulRef);

        Assert.True(AppIntegrityService.IsTrustedDownloadDomain(string.Empty));
        Assert.True(AppIntegrityService.IsTrustedDownloadDomain("about:internet"));
        Assert.True(AppIntegrityService.IsTrustedDownloadDomain("https://github.com/w0otdev/V-Notch/releases"));
        Assert.True(AppIntegrityService.IsTrustedDownloadDomain("https://raw.githubusercontent.com/rainaku/V-Notch/main/README.md"));
        Assert.False(AppIntegrityService.IsTrustedDownloadDomain("http://github.com/w0otdev/V-Notch/releases"));
        Assert.False(AppIntegrityService.IsTrustedDownloadDomain("https://github.com:8443/w0otdev/V-Notch/releases"));
        Assert.False(AppIntegrityService.IsTrustedDownloadDomain("https://user@github.com/w0otdev/V-Notch/releases"));
        Assert.False(AppIntegrityService.IsTrustedDownloadDomain("https://evil.example/V-Notch"));

        Assert.True(AppIntegrityService.IsOfficialReleaseUrl(new Uri("https://github.com/w0otdev/V-Notch/releases/download/v2.4.2/V-Notch-Setup.exe")));
        Assert.False(AppIntegrityService.IsOfficialReleaseUrl(new Uri("https://github.com/w0otdev/V-Notch/releases")));
        Assert.False(AppIntegrityService.IsOfficialReleaseUrl(new Uri("/w0otdev/V-Notch/releases/download/v1/a.exe", UriKind.Relative)));

        Assert.True(AppIntegrityService.IsReleaseAssetHost("objects.githubusercontent.com"));
        Assert.True(AppIntegrityService.IsReleaseAssetHost("RELEASE-ASSETS.GITHUBUSERCONTENT.COM"));
        Assert.False(AppIntegrityService.IsReleaseAssetHost("github.com"));

        Assert.True(AppIntegrityService.IsTrustedReleaseRedirect(new Uri("https://objects.githubusercontent.com/asset/1")));
        Assert.False(AppIntegrityService.IsTrustedReleaseRedirect(new Uri("https://untrusted.example/asset/1")));
    }

    [Fact]
    public void AppIntegrityService_CheckDownloadOrigin_IsolatedFilesAndNtfsZoneStream()
    {
        string dir = CreateSubDir("integrity");
        string cleanFile = Path.Combine(dir, "clean.bin");
        File.WriteAllText(cleanFile, "payload");

        var (missingOk, missingUrl) = AppIntegrityService.CheckDownloadOrigin(Path.Combine(dir, "does-not-exist.bin"));
        Assert.True(missingOk);
        Assert.Null(missingUrl);

        var (cleanOk, cleanUrl) = AppIntegrityService.CheckDownloadOrigin(cleanFile);
        Assert.True(cleanOk);
        Assert.Null(cleanUrl);

        // Write Zone.Identifier NTFS alternate data stream on an isolated temp file.
        string untrustedFile = Path.Combine(dir, "untrusted.bin");
        File.WriteAllText(untrustedFile, "payload");
        File.WriteAllText($"{untrustedFile}:Zone.Identifier", "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://untrusted.example/app.exe\r\n");

        var (untrustedOk, untrustedUrl) = AppIntegrityService.CheckDownloadOrigin(untrustedFile);
        Assert.False(untrustedOk);
        Assert.Equal("https://untrusted.example/app.exe", untrustedUrl);

        // Trusted CDN redirect with official repo referrer is allowed.
        string cdnFile = Path.Combine(dir, "cdn.bin");
        File.WriteAllText(cdnFile, "payload");
        File.WriteAllText($"{cdnFile}:Zone.Identifier",
            "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://objects.githubusercontent.com/github-production-release-asset/123\r\nReferrerUrl=https://github.com/w0otdev/V-Notch/releases\r\n");

        var (cdnOk, cdnUrl) = AppIntegrityService.CheckDownloadOrigin(cdnFile);
        Assert.True(cdnOk);
        Assert.Null(cdnUrl);
    }

    [Fact]
    public async Task AppIntegrityService_ComputeFileSha256Async_FileAndStreamPositions()
    {
        string dir = CreateSubDir("sha256");
        string emptyPath = Path.Combine(dir, "empty.bin");
        await File.WriteAllBytesAsync(emptyPath, Array.Empty<byte>());

        Assert.Equal("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            await AppIntegrityService.ComputeFileSha256Async(emptyPath));

        byte[] data = Encoding.UTF8.GetBytes("vnotch-sha256-determinism");
        await using var ms = new MemoryStream(data);
        ms.Position = 10; // Must reset seekable stream to 0 before hashing.
        string expected = Convert.ToHexString(SHA256.HashData(data)).ToLowerInvariant();
        Assert.Equal(expected, await AppIntegrityService.ComputeFileSha256Async(ms));

        await Assert.ThrowsAsync<ArgumentNullException>(() => AppIntegrityService.ComputeFileSha256Async((Stream)null!));
    }

    // =========================================================================
    // DiagnosticLogCapturePolicy & RuntimeLog
    // =========================================================================

    [Fact]
    public void DiagnosticLogCapturePolicy_EnforcesPerSecondCapAndConcurrentSafety()
    {
        var policy = new DiagnosticLogCapturePolicy();
        for (int i = 0; i < DiagnosticLogCapturePolicy.MaxEntriesPerSecond; i++)
        {
            Assert.True(policy.TryCapture(10_000 + i));
        }

        Assert.False(policy.TryCapture(10_999));

        // Next 1000ms window resets the counter.
        Assert.True(policy.TryCapture(11_000));

        var concurrentPolicy = new DiagnosticLogCapturePolicy();
        int captured = 0;
        Parallel.For(0, 128, _ =>
        {
            if (concurrentPolicy.TryCapture(50_000))
            {
                Interlocked.Increment(ref captured);
            }
        });
        Assert.InRange(captured, 1, DiagnosticLogCapturePolicy.MaxEntriesPerSecond);
    }

    [Fact]
    public async Task RuntimeLog_SessionLifecycleScrubbingConcurrencyAndRotation_WorkInIsolatedTempDir()
    {
        LogLevel prevLevel = RuntimeLog.MinimumLevel;
        bool prevDisk = RuntimeLog.IsDiskCaptureEnabled;
        string prevCrashPath = CrashReporter.CrashLogPath;

        string dir = CreateSubDir("runtime-log");
        string logFile = Path.Combine(dir, "runtime.log");
        string crashFile = Path.Combine(dir, "crash.log");
        var observedEvents = new ConcurrentQueue<(LogLevel Level, string Category, string Message)>();

        void Handler(LogLevel level, string category, string message) =>
            observedEvents.Enqueue((level, category, message));

        RuntimeLog.EntryWritten += Handler;
        try
        {
            CrashReporter.CrashLogPath = crashFile;
            await RuntimeLog.ShutdownAsync(TimeSpan.FromSeconds(5));
            Assert.False(RuntimeLog.IsEnabled(LogLevel.Info));

            // Calling Error while uninitialized forwards to CrashReporter (except CRASH* categories).
            RuntimeLog.SetDiskCaptureEnabled(true);
            RuntimeLog.MinimumLevel = LogLevel.Info;
            RuntimeLog.Error("M02-INIT", "error before init sk-proj-LeakSecret123456");
            Assert.True(File.Exists(crashFile));
            string crashContent = await File.ReadAllTextAsync(crashFile);
            Assert.DoesNotContain("LeakSecret123456", crashContent, StringComparison.Ordinal);

            File.Delete(crashFile);
            RuntimeLog.Error("CRASH:SELF", "must not recurse into crash reporter");
            Assert.False(File.Exists(crashFile));

            // Initialize isolated session.
            await RuntimeLog.InitializeNewSessionAsync(logFile);
            Assert.Equal(logFile, RuntimeLog.LogPath);
            Assert.True(RuntimeLog.IsEnabled(LogLevel.Info));
            Assert.False(RuntimeLog.IsEnabled(LogLevel.Debug));

            bool factoryCalled = false;
            RuntimeLog.Debug("M02", () =>
            {
                factoryCalled = true;
                return "should not evaluate";
            });
            Assert.False(factoryCalled);

            Parallel.For(0, 20, i =>
            {
                RuntimeLog.Info("M02", $"entry-{i} token=secret_{i}_abc");
            });
            RuntimeLog.Warn("M02", "warn message");
            await RuntimeLog.FlushAsync();
            Assert.True(await RuntimeLog.ShutdownAsync(TimeSpan.FromSeconds(5)));

            string written = await File.ReadAllTextAsync(logFile);
            Assert.Contains("New session started", written, StringComparison.Ordinal);
            Assert.Contains("entry-0 token=[REDACTED]", written, StringComparison.Ordinal);
            Assert.DoesNotContain("secret_0_abc", written, StringComparison.Ordinal);
            Assert.Contains(observedEvents, e => e.Category == "M02" && e.Message.Contains("[REDACTED]", StringComparison.Ordinal));

            // Re-initializing session on existing non-empty log rotates it to .old.
            await RuntimeLog.InitializeNewSessionAsync(logFile);
            await RuntimeLog.ShutdownAsync(TimeSpan.FromSeconds(5));
            Assert.True(File.Exists(logFile + ".old"));

            // Disabled disk capture sets MinimumLevel to None.
            RuntimeLog.SetDiskCaptureEnabled(false);
            Assert.False(RuntimeLog.IsDiskCaptureEnabled);
            Assert.Equal(LogLevel.None, RuntimeLog.MinimumLevel);
            Assert.False(RuntimeLog.IsEnabled(LogLevel.Error));

            RuntimeLog.SetDiskCaptureEnabled(true);
            Assert.True(RuntimeLog.IsDiskCaptureEnabled);
            Assert.NotEqual(LogLevel.None, RuntimeLog.MinimumLevel);
        }
        finally
        {
            RuntimeLog.EntryWritten -= Handler;
            await RuntimeLog.ShutdownAsync(TimeSpan.FromSeconds(5));
            RuntimeLog.MinimumLevel = prevLevel;
            RuntimeLog.IsDiskCaptureEnabled = prevDisk;
            CrashReporter.CrashLogPath = prevCrashPath;
        }
    }

    [Fact]
    public async Task RuntimeLog_AsyncLogWriter_TruncatesOversizedEntryAndStopsCleanly()
    {
        string dir = CreateSubDir("async-writer");
        string path = Path.Combine(dir, "writer.log");

        var writer = new RuntimeLog.AsyncLogWriter(path);
        string hugeLine = new string('Z', 70_000);
        Assert.True(writer.TryEnqueue(hugeLine, LogLevel.Info));
        await writer.EnqueueFlush();

        writer.RequestStop();
        Assert.False(writer.TryEnqueue("after-stop", LogLevel.Error));
        await writer.Completion.WaitAsync(TimeSpan.FromSeconds(5));

        string content = await File.ReadAllTextAsync(path);
        Assert.Contains("[truncated]", content, StringComparison.Ordinal);
        Assert.DoesNotContain("after-stop", content, StringComparison.Ordinal);
    }

    // =========================================================================
    // CrashReporter
    // =========================================================================

    [Fact]
    public void CrashReporter_FormatCrashReport_HandlesExceptionTypesAndScrubsSecrets()
    {
        var inner = new Win32Exception(5, "Access denied api_key=inner_secret_123");
        var agg = new AggregateException("agg", inner, new InvalidOperationException("second ghp_1234567890abcdef1234"));
        agg.Data["AuthToken"] = "sk-proj-DataSecret123456";

        string report = CrashReporter.FormatCrashReport("M02Test", agg, "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln", isTerminating: true);

        Assert.Contains("V-NOTCH CRASH REPORT", report, StringComparison.Ordinal);
        Assert.Contains("Machine / User: [REDACTED] / [REDACTED]", report, StringComparison.Ordinal);
        Assert.Contains("Terminating   : True", report, StringComparison.Ordinal);
        Assert.Contains("AggregateException contains 2 inner exceptions", report, StringComparison.Ordinal);
        Assert.DoesNotContain("inner_secret_123", report, StringComparison.Ordinal);
        Assert.DoesNotContain("ghp_1234567890abcdef1234", report, StringComparison.Ordinal);
        Assert.DoesNotContain("DataSecret123456", report, StringComparison.Ordinal);
        Assert.DoesNotContain("eyJhbGciOiJIUzI1NiJ9", report, StringComparison.Ordinal);

        string nullExReport = CrashReporter.FormatCrashReport("M02Null", null, null, isTerminating: false);
        Assert.Contains("No exception or error object was provided.", nullExReport, StringComparison.Ordinal);
    }

    [Fact]
    public void CrashReporter_TryWriteReport_RotatesOverTwoMiBInIsolatedTempDir()
    {
        string prevCrashPath = CrashReporter.CrashLogPath;
        bool prevDisk = RuntimeLog.IsDiskCaptureEnabled;
        LogLevel prevLevel = RuntimeLog.MinimumLevel;
        string dir = CreateSubDir("crash-rotate");
        string crashPath = Path.Combine(dir, CrashReporter.CrashLogFileName);

        try
        {
            RuntimeLog.SetDiskCaptureEnabled(true);
            if (RuntimeLog.MinimumLevel == LogLevel.None)
            {
                RuntimeLog.MinimumLevel = LogLevel.Info;
            }
            CrashReporter.CrashLogPath = crashPath;

            // Seed file slightly over 2 MiB to trigger rotation on next TryWriteReport.
            File.WriteAllBytes(crashPath, new byte[(2 * 1024 * 1024) + 128]);
            CrashReporter.TryWriteReport("new-crash-report-entry\n");

            Assert.True(File.Exists(crashPath + ".old"));
            Assert.True(File.Exists(crashPath));
            Assert.Equal("new-crash-report-entry\n", File.ReadAllText(crashPath));
        }
        finally
        {
            CrashReporter.CrashLogPath = prevCrashPath;
            RuntimeLog.MinimumLevel = prevLevel;
            RuntimeLog.IsDiskCaptureEnabled = prevDisk;
        }
    }

    // =========================================================================
    // LocalizationService & LocalizedPresentation
    // =========================================================================

    [Fact]
    public void LocalizationService_GoldenCulturesFallbackAndMerge_MatchBaseline()
    {
        using JsonDocument doc = LoadGoldenJson("locale-fallback-cases.json");
        string previousLanguage = Loc.CurrentLanguage;

        try
        {
            var available = Loc.GetAvailableLanguages();
            Assert.True(available.Count >= 17);

            foreach (JsonElement item in doc.RootElement.GetProperty("cultures").EnumerateArray())
            {
                string lang = item.GetProperty("language").GetString()!;
                string expectedCulture = item.GetProperty("expectedCulture").GetString()!;
                bool expectedRtl = item.GetProperty("isRtl").GetBoolean();

                Loc.SetLanguage(lang);
                Assert.Equal(lang, Loc.CurrentLanguage);
                CultureInfo culture = Loc.GetCulture();
                Assert.Equal(expectedCulture, culture.Name);
                Assert.Equal(expectedRtl, culture.TextInfo.IsRightToLeft);
            }

            foreach (JsonElement item in doc.RootElement.GetProperty("fallbackCases").EnumerateArray())
            {
                string requested = item.GetProperty("requestedLanguage").GetString()!;
                string expectedLang = item.GetProperty("expectedLanguage").GetString()!;
                string key = item.GetProperty("key").GetString()!;
                string expectedValue = item.GetProperty("expectedValue").GetString()!;

                Loc.SetLanguage(requested);
                Assert.Equal(expectedLang, Loc.CurrentLanguage);
                Assert.Equal(expectedValue, Loc.Get(key));
            }

            // Format error fallback returns template instead of throwing.
            const string badFormatKey = "bad {0} {1}";
            Assert.Equal(badFormatKey, Loc.Get(badFormatKey, "only-one-arg"));

            // MergeLocaleJson rules verified through Rust LocaleSafeHandle overlay directories.
            foreach (JsonElement mergeCase in doc.RootElement.GetProperty("mergeCases").EnumerateArray())
            {
                string mergeDir1 = CreateSubDir("locale-merge-1");
                string mergeDir2 = CreateSubDir("locale-merge-2");
                string initialJson = mergeCase.GetProperty("initial").GetRawText();
                File.WriteAllText(Path.Combine(mergeDir1, "en.json"), initialJson, new UTF8Encoding(false));

                byte[] utf8WithBom = Encoding.UTF8.GetPreamble()
                    .Concat(Encoding.UTF8.GetBytes(mergeCase.GetProperty("json").GetString()!))
                    .ToArray();
                File.WriteAllBytes(Path.Combine(mergeDir2, "en.json"), utf8WithBom);

                using var mergedLocale = LocaleSafeHandle.Create([mergeDir1, mergeDir2]);
                foreach (JsonProperty expectedProp in mergeCase.GetProperty("expected").EnumerateObject())
                {
                    Assert.Equal(expectedProp.Value.GetString()!, mergedLocale.Get(expectedProp.Name));
                }
            }
        }
        finally
        {
            Loc.SetLanguage(previousLanguage);
        }
    }

    [Fact]
    public unsafe void LocalizationService_InvalidInputsExternalFilesAndTranslationIndex_BehaveDeterministically()
    {
        Assert.Throws<ArgumentNullException>(() => Loc.SetLanguage(null!));

        // Verify Rust vn_locale_create rejects malformed config JSON cleanly.
        byte[] badConfig = "{invalid"u8.ToArray();
        fixed (byte* pBad = badConfig)
        {
            long outHandle = 99;
            int rc = vn_locale_create(pBad, (uint)badConfig.Length, &outHandle);
            Assert.Equal((int)NativeStatus.InvalidArgument, rc);
            Assert.Equal(0L, outHandle);
        }

        string dir = CreateSubDir("locales");
        string emptyFile = Path.Combine(dir, "empty.json");
        string validFile = Path.Combine(dir, "valid.json");
        string oversizedFile = Path.Combine(dir, "huge.json");

        File.WriteAllBytes(emptyFile, Array.Empty<byte>());
        File.WriteAllText(validFile, "{\"_metadata\":{\"name\":\"Test\",\"culture\":\"en-US\"}}");
        using (var fs = new FileStream(oversizedFile, FileMode.Create, FileAccess.Write))
        {
            fs.SetLength(Loc.MaxExternalLocaleFileBytes + 1);
        }

        Assert.False(Loc.IsValidExternalLocaleFile(string.Empty));
        Assert.False(Loc.IsValidExternalLocaleFile(Path.Combine(dir, "missing.json")));
        Assert.False(Loc.IsValidExternalLocaleFile(emptyFile));
        Assert.True(Loc.IsValidExternalLocaleFile(validFile));
        Assert.False(Loc.IsValidExternalLocaleFile(oversizedFile));

        List<string> closeMatches = Loc.GetAllTranslations("close");
        Assert.Equal(["Close", "Đóng"], closeMatches.Take(2).ToArray());

        string twoLocaleDir = CreateSubDir("two-locale-iso");
        WriteFile(Path.Combine(twoLocaleDir, "en.json"), """{"_metadata":{"name":"English","culture":"en-US"},"k.iso.close":"M02IsoClose","k.iso.dup":"M02ISOCLOSE"}""");
        WriteFile(Path.Combine(twoLocaleDir, "vi.json"), """{"_metadata":{"name":"Tiếng Việt","culture":"vi-VN"},"k.iso.close":"M02IsoĐóng"}""");
        using var isolatedLocale = LocaleSafeHandle.Create([twoLocaleDir]);
        Assert.Equal(["M02IsoClose", "M02IsoĐóng"], isolatedLocale.FindTranslations("m02isoclose"));

        Assert.Equal(["unmatched"], Loc.GetAllTranslations("unmatched"));
        Assert.Empty(Loc.GetAllTranslations("   "));
    }

    [Fact]
    public void LocalizedPresentation_Apply_SetsRtlForArabicAndLtrForEnglishOnStaThread()
    {
        string previousLanguage = Loc.CurrentLanguage;
        Exception? staException = null;

        var thread = new Thread(() =>
        {
            try
            {
                var element = new Border();

                Loc.SetLanguage("ar");
                LocalizedPresentation.Apply(element);
                Assert.Equal(FlowDirection.RightToLeft, element.FlowDirection);
                Assert.Equal("ar-SA", element.Language.IetfLanguageTag, StringComparer.OrdinalIgnoreCase);

                Loc.SetLanguage("en");
                LocalizedPresentation.Apply(element);
                Assert.Equal(FlowDirection.LeftToRight, element.FlowDirection);
                Assert.Equal("en-US", element.Language.IetfLanguageTag, StringComparer.OrdinalIgnoreCase);
            }
            catch (Exception ex)
            {
                staException = ex;
            }
            finally
            {
                Loc.SetLanguage(previousLanguage);
            }
        });

        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        thread.Join();

        if (staException != null)
        {
            ExceptionDispatchInfo.Capture(staException).Throw();
        }
    }

    // =========================================================================
    // SafeFileDeletion & SafeLauncher
    // =========================================================================

    [Fact]
    public void SafeFileDeletion_GoldenPolicyAndIsolatedTreeDeletion_MatchBaseline()
    {
        using JsonDocument doc = LoadGoldenJson("path-unc-cases.json");

        foreach (JsonElement item in doc.RootElement.GetProperty("overlapCases").EnumerateArray())
        {
            string first = item.GetProperty("first").GetString()!;
            string second = item.GetProperty("second").GetString()!;
            bool expected = item.GetProperty("overlaps").GetBoolean();
            Assert.Equal(expected, SafeFileDeletion.PathsOverlap(first, second));
        }

        foreach (JsonElement item in doc.RootElement.GetProperty("reparseTagCases").EnumerateArray())
        {
            uint tag = Convert.ToUInt32(item.GetProperty("tagHex").GetString()!, 16);
            bool expected = item.GetProperty("isBlocked").GetBoolean();
            Assert.Equal(expected, SafeFileDeletion.IsBlockedReparseTag(tag));
        }

        Assert.Throws<IOException>(() => SafeFileDeletion.ValidatePath("relative\\file.txt"));
        Assert.Throws<IOException>(() => SafeFileDeletion.ValidatePath(@"\\fileserver\share\file.txt"));
        string driveRoot = Path.GetPathRoot(_tempRoot)!;
        Assert.Throws<IOException>(() => SafeFileDeletion.ValidatePath(driveRoot));
        Assert.True(SafeFileDeletion.HasBlockedReparsePoint(driveRoot));

        // DeleteFile, DeleteDirectory, and DeleteShortcutDirectory inside isolated temp dir.
        string workDir = CreateSubDir("safe-delete");
        string singleFile = Path.Combine(workDir, "single.txt");
        File.WriteAllText(singleFile, "delete-me");
        SafeFileDeletion.DeleteFile(singleFile);
        Assert.False(File.Exists(singleFile));

        string treeDir = Path.Combine(workDir, "tree");
        WriteFile(Path.Combine(treeDir, "a.txt"), "a");
        WriteFile(Path.Combine(treeDir, "sub", "b.txt"), "b");
        SafeFileDeletion.DeleteDirectory(treeDir);
        Assert.False(Directory.Exists(treeDir));

        string shortcutDir = Path.Combine(workDir, "shortcut");
        WriteFile(Path.Combine(shortcutDir, "V-Notch.lnk"), "lnk");
        SafeFileDeletion.DeleteShortcutDirectory(shortcutDir);
        Assert.False(Directory.Exists(shortcutDir));
    }

    [Theory]
    [InlineData("https://github.com/w0otdev/V-Notch", true)]
    [InlineData("http://example.com/path?a=1", true)]
    [InlineData("mailto:support@example.com", true)]
    [InlineData("ms-settings:batterysaver", true)]
    [InlineData("MS-SETTINGS:BatterySaver", true)]
    [InlineData(null, false)]
    [InlineData("", false)]
    [InlineData("   ", false)]
    [InlineData("ms-settings:windowsupdate", false)]
    [InlineData("javascript:alert(1)", false)]
    [InlineData("vbscript:msgbox(1)", false)]
    [InlineData("file:///C:/Windows/System32/cmd.exe", false)]
    [InlineData("data:text/html,<script>alert(1)</script>", false)]
    [InlineData("/relative/path", false)]
    [InlineData("https://[::1", false)]
    public void SafeLauncher_IsSafeUrl_AndUnsafeTryOpenUrl_ValidateWithoutSpawning(string? url, bool expectedSafe)
    {
        bool actualSafe = SafeLauncher.IsSafeUrl(url, out Uri? parsed);
        Assert.Equal(expectedSafe, actualSafe);
        if (expectedSafe)
        {
            Assert.NotNull(parsed);
            Assert.True(SafeLauncher.IsSafeUri(parsed));
        }
        else
        {
            Assert.False(SafeLauncher.TryOpenUrl(url));
        }
    }

    [Fact]
    public void SafeLauncher_IsSafeUri_AndTryOpenUrlUri_RejectRelativeAndDisallowedSchemes()
    {
        Assert.False(SafeLauncher.IsSafeUri(null));
        Assert.False(SafeLauncher.TryOpenUrl((Uri?)null));

        var relative = new Uri("/settings", UriKind.Relative);
        Assert.False(SafeLauncher.IsSafeUri(relative));
        Assert.False(SafeLauncher.TryOpenUrl(relative));

        var fileUri = new Uri("file:///C:/Windows/notepad.exe");
        Assert.False(SafeLauncher.IsSafeUri(fileUri));
        Assert.False(SafeLauncher.TryOpenUrl(fileUri));

        var disallowedSettings = new Uri("ms-settings:display");
        Assert.False(SafeLauncher.IsSafeUri(disallowedSettings));
        Assert.False(SafeLauncher.TryOpenUrl(disallowedSettings));
    }

    private static void WriteFile(string path, string content)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllText(path, content, Encoding.UTF8);
    }

    // =========================================================================
    // DualBackendRouter & 1000-cycle SafeHandle Leak / Error-Path Checks
    // =========================================================================

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_create(byte* configJson, uint jsonLen, long* outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_scrub_utf8(
        SecurityNative.VnBufferTransformRequest* req, uint* outLen, byte* outChanged);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_protect_utf8(
        SecurityNative.VnBufferTransformRequest* req, uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_unprotect_utf8(
        SecurityNative.VnBufferTransformRequest* req, uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_log_create(
        RuntimeLogSafeHandle.VnRuntimeLogCreateRequest* req, long* outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_log_write(
        long handle, RuntimeLogSafeHandle.VnRuntimeLogWriteRequest* req, uint* outScrubbedLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_log_flush(long handle, uint timeoutMs);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_log_set_level(long handle, int minLevel, byte diskEnabled);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_log_clear(long handle, byte* crashPathUtf8, uint crashLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_diagnostic_log_try_capture(
        long* stateWindowAndCount, long tickCountMs, byte* outCaptured);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_crash_reporter_write_utf8(
        SecurityNative.VnCrashReportWriteRequest* req, VnOwnedBytes* outScrubbedReport);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_check_origin_utf8(
        byte* filePathUtf8, uint pathLen, byte* outIsTrusted, VnOwnedBytes* outUntrustedUrl);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_sha256_file_utf8(
        SecurityNative.VnBufferTransformRequest* req, uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_local_path_is_unc_utf8(
        byte* pathUtf8, uint pathLen, byte* outIsUnc);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_path_utf8(
        SecurityNative.VnSafeDeleteRequest* req);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_launcher_validate_url_utf8(
        byte* urlUtf8, uint urlLen, byte* outAllowed, int* outClass);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_app_paths_migrate_legacy_utf8(
        byte* localAppDataUtf8, uint len);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_app_version_resolve_utf8(
        SecurityNative.VnAppVersionResolveRequest* req, uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_protect_bytes(
        SecurityNative.VnBufferTransformRequest* req, VnOwnedBytes* outBytes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_dpapi_unprotect_bytes(
        SecurityNative.VnBufferTransformRequest* req, VnOwnedBytes* outBytes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_parse_zone_utf8(
        byte* contentUtf8, uint contentLen, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_integrity_eval_url_utf8(
        SecurityNative.VnUrlEvalRequest* req, byte* outAllowed);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_discover_dir_utf8(
        long handle, byte* dirUtf8, uint dirLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_keys_utf8(
        long handle, byte* langUtf8, uint langLen, VnOwnedBytes* outJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_locale_canonical_language_utf8(
        long handle, byte* langUtf8, uint langLen, VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_validate_utf8(
        SecurityNative.VnSafeDeleteValidateRequest* req, uint* outFlags);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_paths_overlap_utf8(
        SecurityNative.VnPathsOverlapRequest* req, byte* outOverlaps);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_is_blocked_reparse_tag(
        uint tag, byte* outBlocked);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_safe_delete_is_drive_root_utf8(
        byte* pathUtf8, uint pathLen, byte* outIsRoot);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_crash_reporter_format_duration_utf8(
        double seconds, VnOwnedBytes* outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_runtime_log_should_forward(
        uint level, byte* outForward);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_sha256_create(long* outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_sha256_update(
        long handle, byte* dataPtr, uint dataLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_sec_sha256_finish_hex(
        long handle, VnOwnedBytes* outUtf8);

    [Fact]
    public unsafe void DualBackendRouter_M02RepresentativeExports_MatchCppAndRust()
    {
        using var router = new NativeBackendRouter();

        // 1. SensitiveDataScrubber
        var cppScrub = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_sensitive_data_scrub");
        var rustScrub = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_sensitive_data_scrub");
        string scrubInput = "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig api_key=secret123";
        Span<char> scrubOutC = stackalloc char[128], scrubOutR = stackalloc char[128];
        int scrubLenC = 0, scrubLenR = 0;
        byte scrubChangedC = 0, scrubChangedR = 0;
        fixed (char* pIn = scrubInput, pOutC = scrubOutC, pOutR = scrubOutR)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_sensitive_data_scrub",
                cppScrub(pIn, scrubInput.Length, pOutC, scrubOutC.Length, &scrubLenC, &scrubChangedC),
                rustScrub(pIn, scrubInput.Length, pOutR, scrubOutR.Length, &scrubLenR, &scrubChangedR));
        }
        Assert.Equal(scrubChangedC, scrubChangedR);
        Assert.Equal(1, scrubChangedR);
        Assert.Equal(scrubOutC[..scrubLenC].ToString(), scrubOutR[..scrubLenR].ToString());

        // 2. DPAPI bytes round-trip across C++ and Rust
        var cppProtect = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_dpapi_protect_bytes");
        var rustProtect = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_dpapi_protect_bytes");
        var cppUnprotect = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_dpapi_unprotect_bytes");
        var rustUnprotect = (delegate* unmanaged[Stdcall]<byte*, int, byte*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_dpapi_unprotect_bytes");
        byte[] dpapiPlain = "m02-dual-dpapi-secret"u8.ToArray();
        byte[] cipherC = new byte[512], cipherR = new byte[512], backC = new byte[64], backR = new byte[64];
        int cLenC = 0, cLenR = 0, bLenC = 0, bLenR = 0;
        fixed (byte* pPlain = dpapiPlain, pCC = cipherC, pCR = cipherR, pBC = backC, pBR = backR)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_dpapi_protect_bytes",
                cppProtect(pPlain, dpapiPlain.Length, pCC, cipherC.Length, &cLenC),
                rustProtect(pPlain, dpapiPlain.Length, pCR, cipherR.Length, &cLenR));
            NativeBackendRouter.CompareStatus("m02", "vn_dpapi_unprotect_bytes",
                cppUnprotect(pCR, cLenR, pBC, backC.Length, &bLenC),
                rustUnprotect(pCC, cLenC, pBR, backR.Length, &bLenR));
        }
        Assert.Equal(dpapiPlain, backC[..bLenC]);
        Assert.Equal(dpapiPlain, backR[..bLenR]);

        // 3. RuntimeLog & DiagnosticLogCapturePolicy & CrashReporter predicates
        var cppLvl = (delegate* unmanaged[Stdcall]<byte, int, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_runtime_log_is_level_enabled");
        var rustLvl = (delegate* unmanaged[Stdcall]<byte, int, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_runtime_log_is_level_enabled");
        byte enC = 0, enR = 0;
        NativeBackendRouter.CompareStatus("m02", "vn_runtime_log_is_level_enabled",
            cppLvl(1, (int)LogLevel.Warn, (int)LogLevel.Info, &enC),
            rustLvl(1, (int)LogLevel.Warn, (int)LogLevel.Info, &enR));
        Assert.Equal(enC, enR);

        var cppCap = (delegate* unmanaged[Stdcall]<long*, long, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_diagnostic_log_try_capture");
        var rustCap = (delegate* unmanaged[Stdcall]<long*, long, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_diagnostic_log_try_capture");
        long stateC = -1, stateR = -1;
        byte capC = 0, capR = 0;
        for (int i = 0; i < 34; i++)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_diagnostic_log_try_capture",
                cppCap(&stateC, 5000 + i, &capC),
                rustCap(&stateR, 5000 + i, &capR));
            Assert.Equal(capC, capR);
            Assert.Equal(stateC, stateR);
        }

        var cppDur = (delegate* unmanaged[Stdcall]<double, double, double, double, int, int, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_crash_reporter_format_duration");
        var rustDur = (delegate* unmanaged[Stdcall]<double, double, double, double, int, int, int, char*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_crash_reporter_format_duration");
        Span<char> durC = stackalloc char[32], durR = stackalloc char[32];
        int durLenC = 0, durLenR = 0;
        fixed (char* pDurC = durC, pDurR = durR)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_crash_reporter_format_duration",
                cppDur(1.5, 36.0, 2160.0, 129600.0, 12, 5, 9, pDurC, 32, &durLenC),
                rustDur(1.5, 36.0, 2160.0, 129600.0, 12, 5, 9, pDurR, 32, &durLenR));
        }
        Assert.Equal(durC[..durLenC].ToString(), durR[..durLenR].ToString());

        // 4. AppIntegrity, Localization, LocalPath, SafeLauncher, AppPaths, AppVersion
        var cppZone = (delegate* unmanaged[Stdcall]<char*, int, int*, int*, int*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_app_integrity_parse_zone_identifier");
        var rustZone = (delegate* unmanaged[Stdcall]<char*, int, int*, int*, int*, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_app_integrity_parse_zone_identifier");
        string zoneText = "[ZoneTransfer]\r\nHostUrl=https://github.com/w0otdev/V-Notch/releases\r\n";
        int hsC = 0, hlC = 0, rsC = 0, rlC = 0, hsR = 0, hlR = 0, rsR = 0, rlR = 0;
        fixed (char* pZone = zoneText)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_app_integrity_parse_zone_identifier",
                cppZone(pZone, zoneText.Length, &hsC, &hlC, &rsC, &rlC),
                rustZone(pZone, zoneText.Length, &hsR, &hlR, &rsR, &rlR));
        }
        Assert.Equal((hsC, hlC, rsC, rlC), (hsR, hlR, rsR, rlR));

        var cppCulture = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_localization_resolve_default_culture");
        var rustCulture = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_localization_resolve_default_culture");
        Span<char> culC = stackalloc char[16], culR = stackalloc char[16];
        int clC = 0, clR = 0;
        fixed (char* pLang = "vi", pCC = culC, pCR = culR)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_localization_resolve_default_culture",
                cppCulture(pLang, 2, pCC, 16, &clC),
                rustCulture(pLang, 2, pCR, 16, &clR));
        }
        Assert.Equal(culC[..clC].ToString(), culR[..clR].ToString());

        var cppUnc = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_local_path_is_unc");
        var rustUnc = (delegate* unmanaged[Stdcall]<char*, int, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_local_path_is_unc");
        byte uncC = 0, uncR = 0;
        fixed (char* pUnc = @"\\server\share\file.txt")
        {
            NativeBackendRouter.CompareStatus("m02", "vn_local_path_is_unc",
                cppUnc(pUnc, 23, &uncC),
                rustUnc(pUnc, 23, &uncR));
        }
        Assert.Equal(uncC, uncR);
        Assert.Equal(1, uncR);

        var cppVer = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_app_version_strip_informational");
        var rustVer = (delegate* unmanaged[Stdcall]<char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_app_version_strip_informational");
        string rawVer = "v2.4.2+build.99";
        Span<char> verC = stackalloc char[32], verR = stackalloc char[32];
        int vlC = 0, vlR = 0;
        fixed (char* pVer = rawVer, pVC = verC, pVR = verR)
        {
            NativeBackendRouter.CompareStatus("m02", "vn_app_version_strip_informational",
                cppVer(pVer, rawVer.Length, pVC, 32, &vlC),
                rustVer(pVer, rawVer.Length, pVR, 32, &vlR));
        }
        Assert.Equal(verC[..vlC].ToString(), verR[..vlR].ToString());

        // 5. Verify all M02 ABI 2.2 coarse UTF-8 exports exist on router.RustModule
        string[] abi22Exports =
        [
            "vn_sec_scrub_utf8",
            "vn_sec_dpapi_protect_utf8",
            "vn_sec_dpapi_unprotect_utf8",
            "vn_log_create",
            "vn_log_destroy",
            "vn_log_write",
            "vn_log_flush",
            "vn_log_set_level",
            "vn_log_clear",
            "vn_diagnostic_log_try_capture",
            "vn_crash_reporter_write_utf8",
            "vn_sec_integrity_check_origin_utf8",
            "vn_sec_integrity_sha256_file_utf8",
            "vn_locale_create",
            "vn_locale_destroy",
            "vn_locale_set_language",
            "vn_locale_get",
            "vn_locale_available_languages",
            "vn_locale_find_translations",
            "vn_sec_local_path_is_unc_utf8",
            "vn_sec_safe_delete_path_utf8",
            "vn_sec_safe_launcher_validate_url_utf8",
            "vn_sec_app_paths_migrate_legacy_utf8",
            "vn_sec_app_version_resolve_utf8",
            "vn_sec_dpapi_protect_bytes",
            "vn_sec_dpapi_unprotect_bytes",
            "vn_sec_integrity_parse_zone_utf8",
            "vn_sec_integrity_eval_url_utf8",
            "vn_locale_discover_dir_utf8",
            "vn_locale_keys_utf8",
            "vn_locale_canonical_language_utf8",
            "vn_sec_safe_delete_validate_utf8",
            "vn_sec_safe_delete_paths_overlap_utf8",
            "vn_sec_safe_delete_is_blocked_reparse_tag",
            "vn_sec_safe_delete_is_drive_root_utf8",
            "vn_crash_reporter_format_duration_utf8",
            "vn_runtime_log_should_forward",
            "vn_sec_sha256_create",
            "vn_sec_sha256_update",
            "vn_sec_sha256_finish_hex",
            "vn_sec_sha256_destroy"
        ];
        foreach (string export in abi22Exports)
        {
            Assert.NotEqual(0, router.GetExportPointer(router.RustModule, export));
        }
    }

    [Fact]
    public unsafe void M02SafeHandles_RepeatedCreateDestroy1000CyclesAndErrorPaths_DoNotLeak()
    {
        Assert.Equal(24, sizeof(SecurityNative.VnBufferTransformRequest));
        Assert.Equal(24, sizeof(RuntimeLogSafeHandle.VnRuntimeLogCreateRequest));
        Assert.Equal(40, sizeof(RuntimeLogSafeHandle.VnRuntimeLogWriteRequest));
        Assert.Equal(32, sizeof(SecurityNative.VnCrashReportWriteRequest));
        Assert.Equal(32, sizeof(SecurityNative.VnSafeDeleteRequest));
        Assert.Equal(48, sizeof(SecurityNative.VnAppVersionResolveRequest));
        Assert.Equal(16, sizeof(SecurityNative.VnUrlEvalRequest));
        Assert.Equal(24, sizeof(SecurityNative.VnSafeDeleteValidateRequest));
        Assert.Equal(24, sizeof(SecurityNative.VnPathsOverlapRequest));
        Assert.Equal(24, sizeof(SettingsStoreSafeHandle.VnSettingsProtectHook));

        string logDir = CreateSubDir("m02-leak");
        string logPath = Path.Combine(logDir, "leak.log");
        byte[] shaSample = "m02-sha256-cycle"u8.ToArray();

        for (int i = 0; i < 1000; i++)
        {
            using LocaleSafeHandle locale = LocaleSafeHandle.Create();
            Assert.False(locale.IsInvalid);
            Assert.Equal("vi-VN", locale.SetLanguage("vi"));
            Assert.Equal("Đóng", locale.Get("common.close"));

            using RuntimeLogSafeHandle log = RuntimeLogSafeHandle.Create(logPath, LogLevel.Info, forceRotate: false);
            Assert.False(log.IsInvalid);
            Assert.True(log.Write(LogLevel.Info, "LEAK", $"cycle={i}", returnScrubbed: false, out _));

            using Sha256SafeHandle hasher = Sha256SafeHandle.Create();
            Assert.False(hasher.IsInvalid);
            hasher.Update(shaSample);
            Assert.Equal(64, hasher.FinishHex().Length);
        }

        Assert.True(LocaleSafeHandle.DestroyRaw(0) < 0);
        Assert.True(LocaleSafeHandle.DestroyRaw(-1) < 0);
        Assert.True(RuntimeLogSafeHandle.DestroyRaw(0) < 0);
        Assert.True(RuntimeLogSafeHandle.DestroyRaw(-1) < 0);
        Assert.True(Sha256SafeHandle.DestroyRaw(0) < 0);
        Assert.True(Sha256SafeHandle.DestroyRaw(-1) < 0);

        using (Sha256SafeHandle hasher = Sha256SafeHandle.Create())
        {
            hasher.Update(shaSample);
            string digest = hasher.FinishHex();
            Assert.Equal(64, digest.Length);
            Assert.Throws<InvalidOperationException>(() => hasher.Update(shaSample));
            Assert.Throws<InvalidOperationException>(() => hasher.FinishHex());
            hasher.Dispose();
            Assert.Throws<ObjectDisposedException>(() => hasher.Update(shaSample));
            Assert.Throws<ObjectDisposedException>(() => hasher.FinishHex());
        }

        using (LocaleSafeHandle locale = LocaleSafeHandle.Create())
        {
            locale.Dispose();
            Assert.Throws<ObjectDisposedException>(() => locale.SetLanguage("en"));
            Assert.Throws<ObjectDisposedException>(() => locale.Get("common.close"));
            Assert.Throws<ObjectDisposedException>(() => locale.GetAvailableLanguages());
            Assert.Throws<ObjectDisposedException>(() => locale.FindTranslations("Close"));
            Assert.Throws<ObjectDisposedException>(() => locale.DiscoverDirectory(logDir));
            Assert.Throws<ObjectDisposedException>(() => locale.GetKeys("en"));
            Assert.Throws<ObjectDisposedException>(() => locale.ResolveCanonicalLanguage("en"));
        }

        using (RuntimeLogSafeHandle log = RuntimeLogSafeHandle.Create(logPath, LogLevel.Info, forceRotate: true))
        {
            Assert.True(log.Clear(null));
            log.Dispose();
            Assert.False(log.Write(LogLevel.Info, "M02", "after-dispose", returnScrubbed: true, out _));
            Assert.False(log.Flush());
            Assert.Throws<ObjectDisposedException>(() => log.Clear(null));
        }

        // ABI 2.2 null/invalid-argument & buffer-too-small error-path checks.
        uint outLen = 0;
        byte outFlag = 0;
        int outClass = 0;
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_scrub_utf8(null, &outLen, &outFlag));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_dpapi_protect_utf8(null, &outLen));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_dpapi_unprotect_utf8(null, &outLen));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_dpapi_protect_bytes(null, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_dpapi_unprotect_bytes(null, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_log_create(null, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_log_write(0, null, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_log_flush(0, 100));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_log_set_level(0, 2, 1));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_log_clear(0, null, 0));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_diagnostic_log_try_capture(null, 0, &outFlag));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_crash_reporter_write_utf8(null, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_crash_reporter_format_duration_utf8(1.0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_runtime_log_should_forward(999u, &outFlag));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_runtime_log_should_forward(3u, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_integrity_check_origin_utf8(null, 0, &outFlag, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_integrity_parse_zone_utf8(null, 0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_integrity_eval_url_utf8(null, &outFlag));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_integrity_sha256_file_utf8(null, &outLen));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_sha256_create(null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_sha256_update(0, null, 0));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_sha256_finish_hex(0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_locale_create(null, 0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_locale_discover_dir_utf8(0, null, 0));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_locale_keys_utf8(0, null, 0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_locale_canonical_language_utf8(0, null, 0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_local_path_is_unc_utf8(null, 0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_delete_path_utf8(null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_delete_validate_utf8(null, &outLen));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_delete_paths_overlap_utf8(null, &outFlag));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_delete_is_blocked_reparse_tag(0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_delete_is_drive_root_utf8(null, 0, null));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_launcher_validate_url_utf8(null, 1, &outFlag, &outClass));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_safe_launcher_validate_url_utf8(null, 0, null, null));
        Assert.Equal((int)NativeStatus.Ok, vn_sec_safe_launcher_validate_url_utf8(null, 0, &outFlag, &outClass));
        Assert.Equal((byte)0, outFlag);
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_app_paths_migrate_legacy_utf8(null, 1));
        Assert.Equal((int)NativeStatus.InvalidArgument, vn_sec_app_version_resolve_utf8(null, &outLen));

        byte[] tinyBuf = new byte[4];
        byte[] shaPath = Encoding.UTF8.GetBytes(logPath);
        File.WriteAllText(logPath, "sha256-error-path-check");
        fixed (byte* pPath = shaPath, pTiny = tinyBuf)
        {
            var shaReq = new SecurityNative.VnBufferTransformRequest
            {
                InPtr = (nint)pPath,
                OutBuf = (nint)pTiny,
                InLen = (uint)shaPath.Length,
                OutCap = (uint)tinyBuf.Length
            };
            Assert.Equal((int)NativeStatus.BufferTooSmall, vn_sec_integrity_sha256_file_utf8(&shaReq, &outLen));
            Assert.Equal(64u, outLen);
        }
    }
}
