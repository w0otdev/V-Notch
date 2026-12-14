using System;
using System.Collections.Generic;
using System.IO;
using System.Security;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class AuditWave1RegressionTests : IDisposable
{
    private readonly string _tempDir;

    public AuditWave1RegressionTests()
    {
        _tempDir = Path.Combine(Path.GetTempPath(), "vnotch-wave1-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tempDir);
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
    }

    public void Dispose()
    {
        NetworkPrivacy.Current.Apply(new NotchSettings { EnableLocalOnlyMode = true });
        for (int i = 0; i < 5; i++)
        {
            try
            {
                if (Directory.Exists(_tempDir))
                {
                    Directory.Delete(_tempDir, recursive: true);
                }
                return;
            }
            catch (IOException)
            {
                Thread.Sleep(40);
            }
            catch (UnauthorizedAccessException)
            {
                Thread.Sleep(40);
            }
        }
    }

    [Fact]
    public async Task WeatherService_PrivacyGateBlocksRequestsWhenDisallowed()
    {
        int gateChecks = 0;
        using var injected = new WeatherService(() =>
        {
            gateChecks++;
            return false;
        });
        Assert.Null(await injected.GetCurrentWeatherAsync("Hanoi"));
        Assert.True(gateChecks >= 1);

        NetworkPrivacy.Current.Apply(new NotchSettings
        {
            EnableLocalOnlyMode = true,
            AllowOnlineWeather = false,
        });
        using var live = new WeatherService();
        Assert.Null(await live.GetCurrentWeatherAsync("Hanoi"));
    }

    [Fact]
    public void ClipboardDropReader_RejectsOversizedPngStreamWithoutMaterializing() => SharedStaTestRunner.Run(() =>
    {
        using var oversizedStream = new OversizedMemoryStream(ClipboardDropReader.MaxDropImageBytes + 1L);
        var data = new DataObject();
        data.SetData("image/png", oversizedStream);

        Assert.Null(ClipboardDropReader.ReadBinaryFormat(data, "image/png"));
        var image = ClipboardDropReader.ReadImage(data);
        Assert.Empty(image.Bytes);
        Assert.Equal(0, image.Width);
        Assert.Equal(0, image.Height);
        Assert.False(oversizedStream.ReadAttempted);
    });

    [Fact]
    public void ClipboardDropReader_RejectsOversizedBitmapPixelCountBeforeCopyingPixels() => SharedStaTestRunner.Run(() =>
    {
        var oversized = new OversizedBitmapSource(8000, 5000);
        oversized.Freeze();
        var data = new DataObject();
        data.SetData(DataFormats.Bitmap, oversized);

        var image = ClipboardDropReader.ReadImage(data);
        Assert.Empty(image.Bytes);
        Assert.Equal(0, image.Width);
        Assert.Equal(0, image.Height);
        Assert.False(oversized.CopyPixelsCalled);
    });

    [Fact]
    public void ClipboardDropReader_AcceptsSmallBitmapWithinLimits() => SharedStaTestRunner.Run(() =>
    {
        var small = new WriteableBitmap(2, 2, 96, 96, PixelFormats.Bgra32, null);
        small.Freeze();
        var data = new DataObject();
        data.SetData(DataFormats.Bitmap, small);

        var image = ClipboardDropReader.ReadImage(data);
        Assert.Equal(2, image.Width);
        Assert.Equal(2, image.Height);
        Assert.Equal(8, image.Stride);
        Assert.Equal(16, image.Bytes.Length);
    });

    [Fact]
    public void SettingsService_ExportSettingsDoesNotMutateCallerNonFiniteOptionals()
    {
        string settingsPath = Path.Combine(_tempDir, "settings.json");
        string exportPath = Path.Combine(_tempDir, "exported.vns");
        using var service = new SettingsService(settingsPath, _ => { });

        var input = new NotchSettings
        {
            DebugWindowX = double.NaN,
            DebugWindowY = double.PositiveInfinity,
            ManualCity = "Hanoi",
        };

        string exportedString = service.ExportSettingsToString(input);
        Assert.False(string.IsNullOrWhiteSpace(exportedString));
        Assert.True(input.DebugWindowX.HasValue && double.IsNaN(input.DebugWindowX.Value));
        Assert.True(input.DebugWindowY.HasValue && double.IsPositiveInfinity(input.DebugWindowY.Value));

        service.ExportSettingsToFile(exportPath, input);
        Assert.True(input.DebugWindowX.HasValue && double.IsNaN(input.DebugWindowX.Value));
        Assert.True(input.DebugWindowY.HasValue && double.IsPositiveInfinity(input.DebugWindowY.Value));
    }

    [Fact]
    public void SettingsService_ImportSettingsDoesNotMutateCallerNonFiniteOptionals()
    {
        var current = new NotchSettings
        {
            DebugWindowX = double.NaN,
            DebugWindowY = double.PositiveInfinity,
            ManualCity = "Hanoi",
        };

        string raw = "{\"SettingsVersion\":14,\"ManualCity\":\"Da Nang\"}";
        _ = SettingsService.ImportSettingsFromString(raw, current);

        Assert.True(current.DebugWindowX.HasValue && double.IsNaN(current.DebugWindowX.Value));
        Assert.True(current.DebugWindowY.HasValue && double.IsPositiveInfinity(current.DebugWindowY.Value));
        Assert.Equal("Hanoi", current.ManualCity);
    }

    [Fact]
    public void SpotlightWindow_ShutdownFlushesOwnedChatStoreBeforeDisposing() => SharedStaTestRunner.RunAsync(async () =>
    {
        var events = new List<string>();
        using var repo = new RecordingChatRepository(events);
        using var channel = new SpotlightSessionChannel();
        using var search = new SpotlightSearchService(channel);
        using var usage = new SpotlightUsageStore(Path.Combine(_tempDir, "usage.json"));
        using var launcher = new SpotlightLauncher(search);
        var vm = new SpotlightViewModel(search, usage, Dispatcher.CurrentDispatcher);

        var window = new SpotlightWindow(
            vm,
            launcher,
            new NotchSettings { SaveAiChatHistory = true },
            aiService: null,
            chatStore: repo,
            ownsChatStore: true);

        window.Shutdown();
        await window.FlushPersistenceAsync();

        int flushIndex = events.IndexOf("flush");
        int disposeIndex = events.IndexOf("dispose");
        Assert.True(flushIndex >= 0, "Expected chat repository FlushAsync to run.");
        Assert.True(disposeIndex > flushIndex, $"Expected Dispose after FlushAsync, order: [{string.Join(", ", events)}]");
    });

    [Fact]
    public void SpotlightWindow_PreShutdownFlushDoesNotDisposeStoreOrSkipShutdownFlush() => SharedStaTestRunner.RunAsync(async () =>
    {
        var events = new List<string>();
        using var repo = new RecordingChatRepository(events);
        using var channel = new SpotlightSessionChannel();
        using var search = new SpotlightSearchService(channel);
        using var usage = new SpotlightUsageStore(Path.Combine(_tempDir, "usage.json"));
        using var launcher = new SpotlightLauncher(search);
        var vm = new SpotlightViewModel(search, usage, Dispatcher.CurrentDispatcher);

        var window = new SpotlightWindow(
            vm,
            launcher,
            new NotchSettings { SaveAiChatHistory = true },
            aiService: null,
            chatStore: repo,
            ownsChatStore: true);

        await window.FlushPersistenceAsync();
        Assert.Equal(["flush"], events);

        window.Shutdown();
        await window.FlushPersistenceAsync();

        Assert.Equal(["flush", "flush", "dispose"], events);
    });

    [Fact]
    public void ClipboardHistoryController_ZeroizesPersonalImageOnLockRaceAndDisposesSafely() => SharedStaTestRunner.RunAsync(async () =>
    {
        string historyRoot = Path.Combine(_tempDir, "clipboard");
        using var store = new ClipboardHistoryStore(historyRoot);
        await store.InitializeAsync();
        using var pin = MakePin("123456");
        Assert.True(await store.UnlockPersonalAsync(pin, create: true));

        byte[] tinyPng = Convert.FromBase64String(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=");
        var entry = (await store.ImportAsync(new ClipboardCapture
        {
            ImagePng = tinyPng,
            TargetCategory = "Personal",
        })).Entry!;

        byte[]? observedBuffer = null;
        int lockEvents = 0;
        var controller = new ClipboardHistoryController(
            Dispatcher.CurrentDispatcher,
            store,
            async png =>
            {
                observedBuffer = png;
                await store.LockPersonalAsync();
                var bmp = new WriteableBitmap(1, 1, 96, 96, PixelFormats.Bgra32, null);
                bmp.Freeze();
                return bmp;
            });
        controller.PersonalLocked += () => lockEvents++;

        await Assert.ThrowsAsync<InvalidOperationException>(() => controller.CopyAsync(entry));
        Assert.NotNull(observedBuffer);
        Assert.All(observedBuffer!, b => Assert.Equal(0, b));

        await controller.LockPersonalAsync();
        Assert.False(store.IsPersonalUnlocked);
        Assert.Equal(1, lockEvents);

        controller.Dispose();
        controller.Dispose();
    });

    [Fact]
    public void BluetoothNotificationController_PostDisposeOperationsAreSafeNoOps()
    {
        var controller = new BluetoothNotificationController();
        controller.Dispose();
        controller.Dispose();

        controller.AutoDismissMs = 2500;
        Assert.False(controller.TryShow(
            new BluetoothDeviceInfo
            {
                Id = "bt-device-1",
                Name = "Test Headphones",
                DeviceType = BluetoothDeviceType.Headphones,
            },
            connected: true,
            isNotchVisible: true,
            isAnimating: false,
            isExpanded: false,
            isMusicExpanded: false));
        controller.MarkDismissed();
        Assert.False(controller.IsVisible);
    }

    [Fact]
    public async Task ClipboardHistoryStore_UpdateManyAsync_DemotesPersonalAtomicallyWithGroups()
    {
        string historyRoot = Path.Combine(_tempDir, "clipboard-updatemany");
        using var store = new ClipboardHistoryStore(historyRoot);
        await store.InitializeAsync();
        using var pin = MakePin("123456");
        Assert.True(await store.UnlockPersonalAsync(pin, create: true));

        var first = (await store.ImportAsync(new ClipboardCapture { Text = "secret one", TargetCategory = "Personal" })).Entry!;
        var second = (await store.ImportAsync(new ClipboardCapture { Text = "secret two", TargetCategory = "Personal" })).Entry!;
        Assert.Equal(2, store.Snapshot(personal: true).Count);

        await store.UpdateManyAsync(
            [first.Id, second.Id],
            pinned: true,
            archived: false,
            addGroup: "Work",
            demotePersonal: true);

        Assert.Empty(store.Snapshot(personal: true));
        IReadOnlyList<ClipboardEntry> publicItems = store.Snapshot(personal: false);
        Assert.Equal(2, publicItems.Count);
        Assert.All(publicItems, entry =>
        {
            Assert.False(entry.IsPersonal);
            Assert.True(entry.IsPinned);
            Assert.False(entry.IsArchived);
            Assert.Contains("Work", entry.Groups);
            Assert.False(Directory.Exists(Path.Combine(historyRoot, "personal", entry.Id.ToString("N"))));
            Assert.True(Directory.Exists(Path.Combine(historyRoot, "items", entry.Id.ToString("N"))));
        });
    }

    [Fact]
    public void ClipboardHistoryController_AssignCategoryManyAsync_AtomicallyDemotesPersonalItems() => SharedStaTestRunner.RunAsync(async () =>
    {
        string historyRoot = Path.Combine(_tempDir, "clipboard-assignmany");
        using var store = new ClipboardHistoryStore(historyRoot);
        await store.InitializeAsync();
        using var pin = MakePin("123456");
        Assert.True(await store.UnlockPersonalAsync(pin, create: true));

        var publicEntry = (await store.ImportAsync(new ClipboardCapture { Text = "public note" })).Entry!;
        var personalEntry = (await store.ImportAsync(new ClipboardCapture { Text = "personal note", TargetCategory = "Personal" })).Entry!;

        using var controller = new ClipboardHistoryController(Dispatcher.CurrentDispatcher, store);
        await controller.AssignCategoryManyAsync([publicEntry, personalEntry], "Pin");

        Assert.Empty(store.Snapshot(personal: true));
        IReadOnlyList<ClipboardEntry> publicItems = store.Snapshot(personal: false);
        Assert.Equal(2, publicItems.Count);
        Assert.All(publicItems, entry =>
        {
            Assert.False(entry.IsPersonal);
            Assert.True(entry.IsPinned);
        });
    });

    private static SecureString MakePin(string digits)
    {
        var secure = new SecureString();
        foreach (char c in digits)
        {
            secure.AppendChar(c);
        }
        secure.MakeReadOnly();
        return secure;
    }

    private sealed class OversizedMemoryStream(long reportedLength) : MemoryStream
    {
        public bool ReadAttempted { get; private set; }

        public override long Length => reportedLength;

        public override byte[] ToArray()
        {
            ReadAttempted = true;
            return [];
        }

        public override int Read(byte[] buffer, int offset, int count)
        {
            ReadAttempted = true;
            return 0;
        }
    }

    private sealed class OversizedBitmapSource(int width, int height) : BitmapSource
    {
        public bool CopyPixelsCalled { get; private set; }

        public override PixelFormat Format => PixelFormats.Bgra32;
        public override int PixelWidth => width;
        public override int PixelHeight => height;
        public override double DpiX => 96;
        public override double DpiY => 96;

        protected override Freezable CreateInstanceCore() => new OversizedBitmapSource(width, height);

        public override void CopyPixels(Int32Rect sourceRect, Array pixels, int stride, int offset) =>
            CopyPixelsCalled = true;

        public override void CopyPixels(Int32Rect sourceRect, IntPtr buffer, int bufferSize, int stride) =>
            CopyPixelsCalled = true;
    }

    private sealed class RecordingChatRepository(List<string> events) : IChatRepository, IDisposable
    {
        public Task<ChatPage> ListAsync(int offset, int count, CancellationToken cancellation = default) =>
            Task.FromResult(new ChatPage([], 0));

        public Task<SpotlightSavedChat?> LoadAsync(
            string id,
            int before = int.MaxValue,
            int count = 32,
            CancellationToken cancellation = default) =>
            Task.FromResult<SpotlightSavedChat?>(null);

        public Task<ChatSummary?> LatestAsync(
            string provider,
            string model,
            CancellationToken cancellation = default) =>
            Task.FromResult<ChatSummary?>(null);

        public Task SaveChatAsync(SpotlightSavedChat chat, CancellationToken cancellation = default)
        {
            events.Add("save");
            return Task.CompletedTask;
        }

        public Task DeleteAsync(string id, CancellationToken cancellation = default) => Task.CompletedTask;

        public async Task FlushAsync()
        {
            await Task.Delay(20).ConfigureAwait(false);
            events.Add("flush");
        }

        public void Dispose() => events.Add("dispose");
    }
}
