using System.Diagnostics;
using System.IO;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.AiUsage;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class AiAccountUsageTests
{
    [Fact]
    public void SelectedCodexPathIsAnExistingExecutableAndNeverAShellCommand()
    {
        Assert.False(M05Native.HasCodexExecutable(@"C:\nonexistent\codex.exe"));
        Assert.False(M05Native.HasCodexExecutable(@"C:\codex.exe --run-other-program"));
        using var temp = new UsageTestDirectory();
        string path = Path.Combine(temp.Path, "codex.exe");
        File.WriteAllText(path, "test-only");
        Assert.True(M05Native.HasCodexExecutable(path));
    }

    [Fact]
    public async Task MonitoringIsOptInAndPrivacyBlocksOnlyTheOnlineProvider()
    {
        await using var monitor = new AiAccountUsageMonitor();
        Assert.Equal(AiUsageState.Disabled, monitor.Codex.State);
        Assert.Equal(AiUsageState.Disabled, monitor.Claude.State);
        await monitor.RefreshAsync();
        Assert.Equal(AiUsageState.Disabled, monitor.Codex.State);

        monitor.ApplySettings(new()
        {
            EnableAiUsageMonitoring = true,
            EnableLocalOnlyMode = true,
            TrackCodexUsage = true,
            TrackClaudeUsage = false,
        });
        Assert.Equal(AiUsageState.PrivacyBlocked, monitor.Codex.State);
        Assert.Equal(AiUsageState.Disabled, monitor.Claude.State);
    }

    [Fact]
    public async Task AppearanceChangesPreserveStateAndApplyAppearance()
    {
        var original = AiUsageAppearance.Current;
        await using var monitor = new AiAccountUsageMonitor();
        try
        {
            var settings = new NotchSettings
            {
                EnableAiUsageMonitoring = true,
                TrackCodexUsage = false,
                TrackClaudeUsage = false
            };
            monitor.ApplySettings(settings);
            settings.AiUsageShowCodex = false;
            settings.AiUsageClaudeColor = "#326BFF";
            settings.AiUsageMotionIntensity = 35;
            monitor.ApplySettings(settings);
            await monitor.RefreshAsync();
            Assert.Equal(AiUsageState.Disabled, monitor.Codex.State);
            Assert.False(AiUsageAppearance.Current.ShowCodex);
            Assert.Equal("#326BFF", AiUsageAppearance.Current.ClaudeColor);
        }
        finally
        {
            AiUsageAppearance.Apply(original);
        }
    }

    [Fact]
    public async Task SettingsTransferCannotEnablePollingOrImportAnExecutableToRun()
    {
        using var temp = new UsageTestDirectory();
        using var settingsService = new SettingsService(Path.Combine(temp.Path, "settings.json"));
        var local = new NotchSettings
        {
            EnableAiUsageMonitoring = true,
            CodexUsageExecutable = @"C:\Trusted\codex.exe",
            ExpandedWidget = "aiusage"
        };
        string exported = settingsService.ExportSettingsToString(local);
        Assert.DoesNotContain("Trusted", exported);
        var (imported, _) = SettingsService.ImportSettingsFromString(
            """{"EnableAiUsageMonitoring":true,"CodexUsageExecutable":"C:\\untrusted.exe","ExpandedWidget":"aiusage"}""");
        Assert.False(imported.EnableAiUsageMonitoring);
        Assert.Empty(imported.CodexUsageExecutable);
        Assert.Equal("aiusage", imported.ExpandedWidget);
        var (preserved, _) = SettingsService.ImportSettingsFromString(exported, local);
        Assert.True(preserved.EnableAiUsageMonitoring);
        Assert.Equal(local.CodexUsageExecutable, preserved.CodexUsageExecutable);
        await settingsService.SaveAsync(local);
        Assert.Equal(local.CodexUsageExecutable, settingsService.Load().CodexUsageExecutable);
    }

    [Fact]
    public async Task InspectClaudeBridge_And_ApplySettings_DoNotBlockBehindInFlightRefresh()
    {
        using var refreshStarted = new ManualResetEventSlim();
        using var releaseRefresh = new ManualResetEventSlim();
        await using var monitor = new AiAccountUsageMonitor(_ =>
        {
            refreshStarted.Set();
            _ = releaseRefresh.Wait(TimeSpan.FromSeconds(5));
        });
        monitor.ApplySettings(new NotchSettings
        {
            EnableAiUsageMonitoring = true,
            TrackCodexUsage = false,
            TrackClaudeUsage = true,
        });

        var refreshTask = monitor.RefreshAsync();
        try
        {
            Assert.True(refreshStarted.Wait(TimeSpan.FromSeconds(2)));
            Assert.False(refreshTask.IsCompleted);

            var inspectTask = Task.Run(() => monitor.InspectClaudeBridge());
            var settingsTask = Task.Run(() => monitor.ApplySettings(new NotchSettings
            {
                EnableAiUsageMonitoring = true,
                TrackCodexUsage = false,
                TrackClaudeUsage = false,
            }));
            var snapshotTask = Task.Run(() =>
            {
                var applySnapshot = typeof(AiAccountUsageMonitor).GetMethod(
                    "ApplySnapshotJson",
                    System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
                _ = applySnapshot.Invoke(monitor, ["""{"codex":null,"claude":null,"alerts":[]}""", false]);
            });
            await Task.WhenAll(inspectTask, settingsTask, snapshotTask).WaitAsync(TimeSpan.FromSeconds(1));
            Assert.False(refreshTask.IsCompleted);
        }
        finally
        {
            releaseRefresh.Set();
            await refreshTask.WaitAsync(TimeSpan.FromSeconds(2));
        }
    }
}

public sealed class ClaudeUsageBridgeTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ApiAuthenticationIsExplainedEvenBeforeTheBridgeIsConnected(bool hasCustomStatusLine)
    {
        using var temp = new UsageTestDirectory();
        string settings = Path.Combine(temp.Path, "settings.json");
        File.WriteAllText(settings, hasCustomStatusLine
            ? """{"apiKeyHelper":"helper","statusLine":{"type":"command","command":"custom-script"}}"""
            : """{"apiKeyHelper":"helper"}""");
        var setup = new ClaudeUsageBridge(temp.Path, settings).InspectSetupState();
        Assert.True(setup.HasCustomApiEndpoint);
        uint flags = (setup.HasStatusLine ? 2u : 0u) | 1u | 8u;
        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, flags, out byte action, out int prompt);
        Assert.Equal((byte)1, action);
        Assert.Equal(2, prompt);
    }

    [Fact]
    public void InstallPreservesSettingsMakesABackupAndRemoveOnlyRemovesItsOwnCommand()
    {
        using var temp = new UsageTestDirectory();
        string settings = Path.Combine(temp.Path, "settings.json");
        File.WriteAllText(settings, "{\"env\":{\"EXISTING\":\"yes\"},\"permissions\":{\"deny\":[\"Bash\"]}}");
        var bridge = new ClaudeUsageBridge(temp.Path, settings);
        Assert.Equal(ClaudeBridgeSetup.Installed, bridge.Install());
        Assert.Equal(ClaudeBridgeSetup.AlreadyInstalled, bridge.Install());
        Assert.Single(Directory.GetFiles(temp.Path, "settings.json.v-notch-backup-*"));
        using (var json = JsonDocument.Parse(File.ReadAllText(settings)))
        {
            Assert.Equal("yes", json.RootElement.GetProperty("env").GetProperty("EXISTING").GetString());
            Assert.Equal(bridge.Command, json.RootElement.GetProperty("statusLine").GetProperty("command").GetString());
        }
        Assert.True(bridge.Remove());
        using var removed = JsonDocument.Parse(File.ReadAllText(settings));
        Assert.False(removed.RootElement.TryGetProperty("statusLine", out _));
        Assert.True(removed.RootElement.TryGetProperty("permissions", out _));
        File.WriteAllText(settings, "{\"statusLine\":{\"type\":\"command\",\"command\":\"custom-script\"}}");
        Assert.Equal(ClaudeBridgeSetup.ExistingStatusLine, bridge.Install());
        Assert.False(bridge.Remove());
        Assert.Contains("custom-script", File.ReadAllText(settings));
        Assert.True(File.Exists(Path.Combine(temp.Path, "claude-statusline.ps1")));
    }

    [Fact]
    public void MalformedAndOversizedFilesArePreservedAndNotOverwritten()
    {
        using var temp = new UsageTestDirectory();
        string settings = Path.Combine(temp.Path, "settings.json");
        var bridge = new ClaudeUsageBridge(temp.Path, settings);
        File.WriteAllText(settings, "{broken");
        Assert.ThrowsAny<JsonException>(() => bridge.Install());
        Assert.Equal("{broken", File.ReadAllText(settings));
        File.WriteAllText(settings, new string('x', 1024 * 1024 + 1));
        Assert.Throws<IOException>(() => bridge.Install());
    }

    [Fact]
    public async Task ActualPowerShellBridgeStoresOnlyWhitelistedLimitFieldsAndReplacesOldSamples()
    {
        using var temp = new UsageTestDirectory();
        var bridge = new ClaudeUsageBridge(temp.Path, Path.Combine(temp.Path, "settings.json"));
        bridge.Install();
        string script = Path.Combine(temp.Path, "claude-statusline.ps1");
        var payload = """
        {"session_id":"private-session","transcript_path":"private-path","access_token":"private-token",
         "rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1900000000,"secret":"private-value"},
                        "seven_day":{"used_percentage":91,"resets_at":1900600000}}}
        """;
        string output = await RunBridge(script, temp.Path, payload);
        string data = Path.Combine(temp.Path, "V-Notch", "ai-usage", "claude.json");
        Assert.True(File.Exists(data), output);
        string stored = File.ReadAllText(data);
        Assert.DoesNotContain("private", stored);

        string? prevLocalAppData = Environment.GetEnvironmentVariable("LOCALAPPDATA");
        Environment.SetEnvironmentVariable("LOCALAPPDATA", temp.Path);
        try
        {
            using var aiHandle = AiUsageMonitorHandle.Create(0);
            using (var sampleDoc = JsonDocument.Parse(aiHandle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpSample)))
            {
                var root = sampleDoc.RootElement;
                Assert.Equal("Ready", root.GetProperty("state").GetString());
                var wins = root.GetProperty("windows");
                Assert.Equal(2, wins.GetArrayLength());
                Assert.Equal(23.5, wins[0].GetProperty("usedPercent").GetDouble(), 6);
            }

            Assert.Contains("76.5% left", output);
            await RunBridge(script, temp.Path, "{}");
            using (var waitingDoc = JsonDocument.Parse(aiHandle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpSample)))
            {
                Assert.Equal("Waiting", waitingDoc.RootElement.GetProperty("state").GetString());
            }
        }
        finally
        {
            Environment.SetEnvironmentVariable("LOCALAPPDATA", prevLocalAppData);
        }
    }

    [Fact]
    public void FutureOrMissingObservationTimesAreNotTrusted()
    {
        using var temp = new UsageTestDirectory();
        string dataDir = Path.Combine(temp.Path, "V-Notch", "ai-usage");
        Directory.CreateDirectory(dataDir);
        string path = Path.Combine(dataDir, "claude.json");
        string? prevLocalAppData = Environment.GetEnvironmentVariable("LOCALAPPDATA");
        Environment.SetEnvironmentVariable("LOCALAPPDATA", temp.Path);
        try
        {
            using var aiHandle = AiUsageMonitorHandle.Create(0);
            File.WriteAllText(path, """{"rate_limits":{"five_hour":{"used_percentage":0}}}""");
            using (var d1 = JsonDocument.Parse(aiHandle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpSample)))
                Assert.Equal("Waiting", d1.RootElement.GetProperty("state").GetString());
            File.WriteAllText(path, """{"observed_at":"2099-01-01T00:00:00Z","rate_limits":{"five_hour":{"used_percentage":0}}}""");
            using (var d2 = JsonDocument.Parse(aiHandle.ClaudeBridgeOpJson(M05Native.ClaudeBridgeOpSample)))
                Assert.Equal("Waiting", d2.RootElement.GetProperty("state").GetString());
        }
        finally
        {
            Environment.SetEnvironmentVariable("LOCALAPPDATA", prevLocalAppData);
        }
    }

    private static async Task<string> RunBridge(string script, string localAppData, string payload)
    {
        var start = new ProcessStartInfo("powershell.exe")
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true
        };
        foreach (string arg in new[] { "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", script }) start.ArgumentList.Add(arg);
        start.Environment["LOCALAPPDATA"] = localAppData;
        using var process = Process.Start(start)!;
        var output = process.StandardOutput.ReadToEndAsync();
        var error = process.StandardError.ReadToEndAsync();
        await process.StandardInput.WriteAsync(payload);
        process.StandardInput.Close();
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(15));
        try { await process.WaitForExitAsync(timeout.Token); }
        finally { if (!process.HasExited) process.Kill(entireProcessTree: true); }
        Assert.Equal(0, process.ExitCode);
        Assert.Empty(await error);
        return await output;
    }

    [Fact]
    public async Task EncodedConnectionCommandWorksWithSpacesAndShellMetacharactersInThePath()
    {
        using var temp = new UsageTestDirectory();
        string directory = Path.Combine(temp.Path, "Name's $ bridge & test");
        var bridge = new ClaudeUsageBridge(directory, Path.Combine(temp.Path, "settings.json"));
        bridge.Install();
        string[] command = bridge.Command.Split(' ');
        string exe = Environment.ExpandEnvironmentVariables(command[0].Trim('"'));
        Assert.True(Path.IsPathRooted(exe));
        var start = new ProcessStartInfo(exe)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true
        };
        foreach (string arg in command.Skip(1)) start.ArgumentList.Add(arg);
        start.Environment["LOCALAPPDATA"] = temp.Path;
        using var process = Process.Start(start)!;
        var output = process.StandardOutput.ReadToEndAsync();
        var error = process.StandardError.ReadToEndAsync();
        await process.StandardInput.WriteAsync("{\"rate_limits\":{\"five_hour\":{\"used_percentage\":50}}}");
        process.StandardInput.Close();
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(15));
        try { await process.WaitForExitAsync(timeout.Token); }
        finally { if (!process.HasExited) process.Kill(entireProcessTree: true); }
        Assert.Equal(0, process.ExitCode);
        Assert.Contains("50% left", await output);
        Assert.Empty(await error);
        Assert.True(File.Exists(Path.Combine(temp.Path, "V-Notch", "ai-usage", "claude.json")));
    }

    [Fact]
    public void InspectSetupStateAndNativeClassifierDetectConnectionAndCustomEndpoints()
    {
        using var temp = new UsageTestDirectory();
        string settings = Path.Combine(temp.Path, "settings.json");
        var bridge = new ClaudeUsageBridge(temp.Path, settings);

        var missing = bridge.InspectSetupState();
        Assert.False(missing.HasSettingsFile);
        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, 0u, out byte actionMissing, out int promptMissing);
        Assert.Equal((byte)1, actionMissing);
        Assert.Equal(1, promptMissing);

        bridge.Install();
        var connected = bridge.InspectSetupState();
        Assert.True(connected.HasSettingsFile);
        Assert.True(connected.HasStatusLine);
        Assert.True(connected.MatchesBridgeCommand);
        Assert.False(connected.HasCustomApiEndpoint);
        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, 1u | 2u | 4u, out byte actionReady, out int promptReady);
        Assert.Equal((byte)0, actionReady);
        Assert.Equal(0, promptReady);

        string payload = JsonSerializer.Serialize(new
        {
            statusLine = new { type = "command", command = bridge.Command },
            env = new { ANTHROPIC_BASE_URL = "https://proxy.example/anthropic" }
        });
        File.WriteAllText(settings, payload);
        var customApi = bridge.InspectSetupState();
        Assert.True(customApi.MatchesBridgeCommand);
        Assert.True(customApi.HasCustomApiEndpoint);
        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, 1u | 2u | 4u | 8u, out byte actionCustom, out int promptCustom);
        Assert.Equal((byte)1, actionCustom);
        Assert.Equal(2, promptCustom);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void MissingOrCorruptedOwnedBridgeCanBeRepairedWithoutChangingSettings(bool corruptScript)
    {
        using var temp = new UsageTestDirectory();
        string settings = Path.Combine(temp.Path, "settings.json");
        var bridge = new ClaudeUsageBridge(temp.Path, settings);
        bridge.Install();
        Assert.True(bridge.InspectSetupState().IsConnected);
        string settingsBefore = File.ReadAllText(settings);
        string script = Path.Combine(temp.Path, "claude-statusline.ps1");
        string originalScript = File.ReadAllText(script);
        if (corruptScript) File.WriteAllText(script, "incomplete bridge");
        else File.Delete(script);

        var broken = bridge.InspectSetupState();
        Assert.True(broken.HasStatusLine);
        Assert.True(broken.MatchesBridgeCommand);
        Assert.True(broken.NeedsRepair);
        Assert.False(broken.IsConnected);
        foreach (var state in new[] { AiUsageState.Waiting, AiUsageState.Ready })
        {
            M05Native.ResolveClaudeSetupState((int)state, 1u | 2u | 4u | 16u, out byte action, out int prompt);
            Assert.Equal((byte)1, action);
            Assert.Equal(1, prompt);
        }

        Assert.Equal(ClaudeBridgeSetup.AlreadyInstalled, bridge.Install());
        var repaired = bridge.InspectSetupState();
        Assert.False(repaired.NeedsRepair);
        Assert.True(repaired.IsConnected);
        Assert.Equal(settingsBefore, File.ReadAllText(settings));
        Assert.Equal(originalScript, File.ReadAllText(script));
        File.WriteAllText(script, originalScript.Replace("\r\n", "\n"), new System.Text.UTF8Encoding(true));
        Assert.True(bridge.InspectSetupState().IsConnected);

        File.WriteAllText(settings, "{\"statusLine\":{\"type\":\"command\",\"command\":\"custom-script\"}}");
        File.Delete(script);
        var custom = bridge.InspectSetupState();
        Assert.False(custom.MatchesBridgeCommand);
        Assert.False(custom.NeedsRepair);
        M05Native.ResolveClaudeSetupState((int)AiUsageState.Waiting, 1u | 2u, out _, out int customPrompt);
        Assert.Equal(3, customPrompt);
    }
}

internal sealed class UsageTestDirectory : IDisposable
{
    internal string Path { get; } = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "VNotch_AiUsage_" + Guid.NewGuid().ToString("N"));
    internal UsageTestDirectory() => Directory.CreateDirectory(Path);
    public void Dispose() { if (Directory.Exists(Path)) Directory.Delete(Path, recursive: true); }
}
