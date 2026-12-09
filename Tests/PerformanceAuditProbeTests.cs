using System.Diagnostics;
using System.Text.Json;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class PerformanceAuditProbeTests(ITestOutputHelper output)
{
    [Fact]
    [Trait("Category", "PerformanceProbe")]
    public void IsolatedWindowStartupAndMemory() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var samples = new List<object>();
        using var process = Process.GetCurrentProcess();
        for (int sample = 0; sample < 3; sample++)
        {
            long allocated = GC.GetTotalAllocatedBytes(true);
            long started = Stopwatch.GetTimestamp();
            await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
                settings =>
                {
                    settings.EnableLocalOnlyMode = true;
                    settings.EnableAiUsageMonitoring = false;
                    settings.EnablePrivacyIndicators = false;
                }, services =>
                {
                    services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService());
                    services.AddSingleton<IVolumeService>(new FakeVolumeService());
                });
            double constructionMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds;
            fixture.Window.ShowActivated = false;
            fixture.Window.Show();
            await WpfFrameWaiter.UntilAsync(() => fixture.Window.IsLoaded, "isolated window loaded", ct);
            Assert.True(fixture.Window.IsVisible);
            process.Refresh();
            samples.Add(new
            {
                sample,
                constructionMs,
                loadedMs = Stopwatch.GetElapsedTime(started).TotalMilliseconds,
                allocatedBytes = GC.GetTotalAllocatedBytes(true) - allocated,
                managedHeapBytes = GC.GetTotalMemory(false),
                process.WorkingSet64,
                process.PrivateMemorySize64
            });
        }
        output.WriteLine("PERF_WINDOW " + JsonSerializer.Serialize(new
        {
            samples,
            scope = "In-process WPF fixture; private desktop; local-only settings and fake media/audio. Includes test-host memory; not production process cold start or GPU memory."
        }));
    });
}
