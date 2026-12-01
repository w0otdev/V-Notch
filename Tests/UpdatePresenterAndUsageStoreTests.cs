using System.IO;
using System.Reflection;
using System.Text.Json;
using System.Windows;
using System.Windows.Controls;
using VNotch.Models;
using VNotch.Presenters;
using VNotch.Services;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class UpdatePresenterAndUsageStoreTests : IDisposable
{
    private readonly string _tempDir;
    private readonly string _usagePath;
    private readonly DateTime _now = new(2026, 10, 31, 12, 0, 0, DateTimeKind.Utc);

    public UpdatePresenterAndUsageStoreTests()
    {
        _tempDir = Directory.CreateTempSubdirectory("vnotch-update-usage-").FullName;
        _usagePath = Path.Combine(_tempDir, "spotlight-usage.json");
    }

    public void Dispose()
    {
        for (int i = 0; i < 10; i++)
        {
            try
            {
                if (Directory.Exists(_tempDir))
                    Directory.Delete(_tempDir, recursive: true);
                return;
            }
            catch (IOException)
            {
                Thread.Sleep(50);
            }
            catch (UnauthorizedAccessException)
            {
                Thread.Sleep(50);
            }
        }
    }

    [Fact]
    public void CheckForUpdatesAndDownload_ProceedWhenCompareVersionsFindsNewerDespiteIsNewerVersionFalse() =>
        SharedStaTestRunner.RunAsync(async () =>
        {
            var updateInfo = new UpdateInfo
            {
                Version = "99.0.0",
                IsNewerVersion = false,
                DownloadUrl = "https://github.com/w0otdev/V-Notch/releases/download/v99.0.0/V-Notch-Setup.exe"
            };
            var service = new FakeUpdateService(updateInfo);
            var refs = new SettingsUpdateViewRefs(new Window(), new TextBlock(), new Button(), new Button());
            using var presenter = new SettingsUpdatePresenter(service, refs, () => true);

            await presenter.CheckForUpdatesAsync();

            Assert.Equal(Loc.Get("settings.updateAvailable", "99.0.0"), refs.Status.Text);
            Assert.Equal(Visibility.Visible, refs.Download.Visibility);

            await presenter.DownloadUpdateAsync();

            Assert.Equal(1, service.DownloadCallCount);
            Assert.Same(updateInfo, service.LastDownloadedUpdate);
        });

    [Fact]
    public async Task ClearHistory_PersistsEmptyStateAcrossInstances()
    {
        var item = new SpotlightSearchItem(
            "app:one",
            SpotlightResultKind.Application,
            "One App",
            "Application",
            "shell:AppsFolder\\One!App");

        await using (var store = new SpotlightUsageStore(_usagePath))
        {
            store.RecordLaunch(item);
            await store.WaitForPendingSavesAsync();
            Assert.True(File.Exists(_usagePath));
            using (var doc = JsonDocument.Parse(await File.ReadAllTextAsync(_usagePath)))
                Assert.True(doc.RootElement.TryGetProperty("app:one", out _));

            store.ClearHistory();
            await store.WaitForPendingSavesAsync();
            Assert.False(File.Exists(_usagePath));
        }

        await using var reloaded = new SpotlightUsageStore(_usagePath);
        reloaded.RecordLaunch(item);
        await reloaded.WaitForPendingSavesAsync();
        using var reloadedDoc = JsonDocument.Parse(await File.ReadAllTextAsync(_usagePath));
        Assert.Equal(1, reloadedDoc.RootElement.GetProperty("app:one").GetProperty("Count").GetInt32());
    }

    [Fact]
    public async Task ClearHistory_WithInFlightFlush_NeverResurrectsUsageFile()
    {
        var item = new SpotlightSearchItem(
            "app:race",
            SpotlightResultKind.Application,
            "Race App",
            "Application",
            "shell:AppsFolder\\Race!App");

        await using (var store = new SpotlightUsageStore(_usagePath))
        {
            for (int round = 0; round < 15; round++)
            {
                store.RecordLaunch(item, $"race-{round}");
                store.RecordLaunch(item, $"race-b-{round}");
                await Task.Run(() => store.ClearHistory());
                await store.WaitForPendingSavesAsync();
                Assert.False(File.Exists(_usagePath));
            }
        }

        await using var reloaded = new SpotlightUsageStore(_usagePath);
        reloaded.RecordLaunch(item);
        await reloaded.WaitForPendingSavesAsync();
        using var reloadedDoc = JsonDocument.Parse(await File.ReadAllTextAsync(_usagePath));
        Assert.Equal(1, reloadedDoc.RootElement.GetProperty("app:race").GetProperty("Count").GetInt32());
    }

    private sealed class FakeUpdateService(UpdateInfo? nextUpdate) : IUpdateService
    {
        public int DownloadCallCount { get; private set; }
        public UpdateInfo? LastDownloadedUpdate { get; private set; }
        public string CurrentVersion => "1.0.0";
        public UpdateInfo? LatestUpdateInfo => nextUpdate;
        public event EventHandler<UpdateInfo?>? UpdateCheckCompleted { add { } remove { } }

        public Task<UpdateInfo?> CheckForUpdatesAsync(bool includePrereleases = false, bool forceRefresh = false) =>
            Task.FromResult(nextUpdate);

        public Task<IReadOnlyList<UpdateInfo>> GetAllReleasesAsync() =>
            Task.FromResult<IReadOnlyList<UpdateInfo>>([]);

        public Task<bool> DownloadAndInstallUpdateAsync(
            UpdateInfo updateInfo,
            IProgress<double>? progress = null,
            CancellationToken cancellationToken = default)
        {
            DownloadCallCount++;
            LastDownloadedUpdate = updateInfo;
            return Task.FromResult(true);
        }
    }
}
