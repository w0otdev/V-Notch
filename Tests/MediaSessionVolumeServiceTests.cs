using System.Collections.Concurrent;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class MediaSessionVolumeServiceTests
{
    [Theory]
    [InlineData("Chrome.Profile.1", "chrome")]
    [InlineData("MSEdge.Dev", "msedge")]
    [InlineData("Brave.Browser", "brave")]
    [InlineData("Firefox.Profile", "firefox")]
    [InlineData("Opera GXStable", "opera")]
    [InlineData("Vivaldi.Profile", "vivaldi")]
    [InlineData("Chromium.Profile", "chromium")]
    [InlineData("CocCoc", "browser")]
    [InlineData("Arc", "arc")]
    [InlineData("Sidekick", "sidekick")]
    [InlineData("Zen", "zen")]
    [InlineData("Floorp", "floorp")]
    [InlineData("LibreWolf", "librewolf")]
    [InlineData("Waterfox", "waterfox")]
    [InlineData("MullvadBrowser", "mullvadbrowser")]
    [InlineData("Thorium", "thorium")]
    [InlineData("custom-browser", "custom-browser")]
    public void BrowserAppIdsResolveTheirAudioExecutableViaNativeMatcher(string source, string executable)
    {
        string sessionId = $@"{{endpoint}}.\Device\HarddiskVolume3\Browsers\{executable}.exe%b{{session}}";
        Assert.True(M10Native.VolumeSessionMatchesSource("", sessionId, "", source));
        Assert.False(M10Native.VolumeSessionMatchesSource("", @"C:\apps\unrelated.exe", "", source));
    }

    [Theory]
    [InlineData("Chrome", "chrome_proxy.exe")]
    [InlineData("Chrome", "notchrome.exe")]
    [InlineData("edge", "knowledge.exe")]
    public void BrowserNamesCannotMatchAnUnrelatedExecutableBySubstring(string source, string executable)
    {
        Assert.False(M10Native.VolumeSessionMatchesSource("", @"C:\apps\" + executable, "", source));
    }

    [Theory]
    [InlineData("display")]
    [InlineData("identifier")]
    [InlineData("instance")]
    public void MetadataCanResolveASessionAcrossDisplayIdentifierAndInstanceFields(string match)
    {
        string display = match == "display" ? "fixture.exe" : "";
        string identifier = match == "identifier" ? "fixture.exe" : "";
        string instance = match == "instance" ? "prefix|fixture.exe|instance" : "";
        Assert.True(M10Native.VolumeSessionMatchesSource(display, identifier, instance, "fixture.exe"));
    }

    [Fact]
    public void ActiveSessionOutranksStickyInactiveSessionAndExpiredSessionsScoreNegativeInfinity()
    {
        var stickyInactive = new M10Native.VnVolumeSessionScoreReq
        {
            Pid = 11,
            LastPid = 11,
            State = 0,
            ProcessMatch = 1,
            MetadataMatch = 1,
            SameSource = 1,
            SameSession = 1,
        };
        var freshActive = new M10Native.VnVolumeSessionScoreReq
        {
            Pid = 22,
            LastPid = 11,
            State = 1,
            ProcessMatch = 1,
            MetadataMatch = 0,
            SameSource = 1,
            SameSession = 0,
        };
        var expired = stickyInactive with { State = 2 };

        Assert.True(M10Native.ComputeVolumeSessionScore(in freshActive) > M10Native.ComputeVolumeSessionScore(in stickyInactive));
        Assert.True(M10Native.ComputeVolumeSessionScore(in expired) < -1e100);
    }

    [Fact]
    public void NativeProcessLookupResolvesCurrentExecutableAndRejectsUnknownSource()
    {
        using var process = System.Diagnostics.Process.GetCurrentProcess();
        Assert.Contains((uint)process.Id, MediaSessionVolumeService.GetProcessIds(process.ProcessName + ".exe"));
        Assert.Empty(MediaSessionVolumeService.GetProcessIds("VNotch.NonexistentBrowser.7594D76B"));
    }

    [Theory]
    [InlineData("")]
    [InlineData(" ")]
    [InlineData(null)]
    public void EmptySourcesReturnFalseWithoutThrowing(string? source)
    {
        using var service = new MediaSessionVolumeService();
        Assert.False(service.TryGetVolume(source!, out float vol, out bool muted));
        Assert.Equal(0f, vol);
        Assert.False(muted);
        Assert.False(service.TrySetVolume(source!, 0.5f));
        Assert.False(service.TryToggleMute(source!));
    }

    [Theory]
    [InlineData("edge", "msedge")]
    [InlineData("coccoc", "browser")]
    [InlineData("apple music", "AppleMusic")]
    [InlineData("spotify", "Spotify")]
    [InlineData(@"C:\apps\custom-player.exe!custom-player.exe", "custom-player")]
    public void SessionOwnersResolveAliasesAndExecutableNamesWithoutDuplicates(string source, string expected)
    {
        HashSet<string> names = MediaSessionVolumeService.GetProcessNameCandidates(source);
        Assert.Contains(expected, names, StringComparer.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task ConcurrentNativeRouterOperationsAndInvalidationsAreThreadSafe()
    {
        using var service = new MediaSessionVolumeService(() => [999_999_991u]);
        var exceptions = new ConcurrentBag<Exception>();
        Task[] tasks = new Task[6];
        for (int w = 0; w < tasks.Length; w++)
        {
            tasks[w] = Task.Run(() =>
            {
                try
                {
                    for (int i = 0; i < 60; i++)
                    {
                        _ = service.TryGetVolume("VNotch.NonexistentAudioApp.exe", out _, out _);
                        _ = service.TrySetVolume("VNotch.NonexistentAudioApp.exe", 0.5f);
                        if (i % 5 == 0)
                        {
                            service.InvalidateVolumeSessionCache();
                        }
                    }
                }
                catch (Exception ex)
                {
                    exceptions.Add(ex);
                }
            });
        }

        await Task.WhenAll(tasks);
        Assert.Empty(exceptions);
    }
}
