using System.Net.Http;
using System.Reflection;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowUpdateNotificationTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Fact]
    public void NewReleaseShowsAnimatedNotificationAndPulseThenClearsThem() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            var service = new PendingUpdateService();
            await using var fixture = CreateFixture(service);
            var window = fixture.Window;
            await ShowExpandedForPulseAsync(window, ct);
            var restingColor = window.UpdateIconBrush.Color;
            Field<NotchSettings>(window, "_settings").AutoCheckUpdates = true;
            var check = (Task)Invoke(window, "CheckForUpdatesAsync")!;
            service.Requests[0].SetResult(NewRelease("9.5.1"));
            await check;
            await WpfFrameWaiter.UntilAsync(() => Field<UiScheduledTimer?>(window, "_updatePulseTimer")?.IsEnabled == true, "update notification appeared", ct);
            Assert.True(Field<bool>(window, "_isUpdateAvailable"));
            Assert.Equal(Visibility.Visible, window.UpdateNotificationButton.Visibility);
            Assert.Contains("9.5.1", window.UpdateNotificationButton.Tag.ToString());
            Invoke(window, "ShowUpdateNotification");
            Set(window, "_updatePulseStartedAtUtc", DateTime.UtcNow.AddMilliseconds(-1500));
            Invoke(window, "UpdatePulseTimer_Tick", null, EventArgs.Empty);
            Assert.InRange(window.UpdateIconBrush.Color.R, 250, 255);
            Assert.InRange(window.UpdateIconBrush.Opacity, .50, .99);
            Invoke(window, "UpdateNotification_MouseEnter", window, new MouseEventArgs(Mouse.PrimaryDevice, 0));
            Assert.Null(window.UpdateNotificationButton.CacheMode);
            Assert.Null(window.UpdateNotificationButton.ToolTip);
            Invoke(window, "UpdateNotification_MouseLeave", window, new MouseEventArgs(Mouse.PrimaryDevice, 0));
            await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.CacheMode == null, "update hover dismissed", ct);
            var currentCheck = (Task)Invoke(window, "CheckForUpdatesAsync")!;
            service.Requests[1].SetResult(new UpdateInfo { Version = "9.5.1", IsNewerVersion = false });
            await currentCheck;
            await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.Visibility == Visibility.Collapsed, "current version clears notification", ct);
            Assert.Null(Field<UpdateInfo?>(window, "_availableUpdate"));
            Assert.False(Field<UiScheduledTimer>(window, "_updatePulseTimer").IsEnabled);
            Assert.False(window.UpdateNotificationButton.IsHitTestVisible);
            Invoke(window, "ShowUpdateNotification");
            Invoke(window, "UpdatePulseTimer_Tick", null, EventArgs.Empty);
            Assert.Equal(restingColor, window.UpdateIconBrush.Color);
            Assert.Equal(1, window.UpdateIconBrush.Opacity);
            Assert.Equal(0, service.InstallCalls);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void LatestCheckOwnsNotificationAndFailuresPreserveItsState() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var service = new PendingUpdateService();
        await using var fixture = CreateFixture(service);
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        settings.AutoCheckUpdates = true;
        var older = (Task)Invoke(window, "CheckForUpdatesAsync")!;
        var newer = (Task)Invoke(window, "CheckForUpdatesAsync")!;
        service.Requests[1].SetResult(NewRelease("9.5.2"));
        await newer;
        service.Requests[0].SetResult(NewRelease("9.5.1"));
        await older;
        Assert.Equal("9.5.2", Field<UpdateInfo>(window, "_availableUpdate").Version);
        var failed = (Task)Invoke(window, "CheckForUpdatesAsync")!;
        service.Requests[2].SetException(new HttpRequestException("fixture offline"));
        await failed;
        Assert.Equal("9.5.2", Field<UpdateInfo>(window, "_availableUpdate").Version);
        var duringInstall = (Task)Invoke(window, "CheckForUpdatesAsync")!;
        Set(window, "_isUpdateInstalling", true);
        service.Requests[3].SetResult(NewRelease("9.5.3"));
        await duringInstall;
        Assert.Equal("9.5.2", Field<UpdateInfo>(window, "_availableUpdate").Version);
        await (Task)Invoke(window, "CheckForUpdatesAsync")!;
        Set(window, "_isUpdateInstalling", false);
        settings.EnableLocalOnlyMode = true;
        await (Task)Invoke(window, "CheckForUpdatesAsync")!;
        settings.EnableLocalOnlyMode = false;
        settings.AutoCheckUpdates = false;
        await (Task)Invoke(window, "CheckForUpdatesAsync")!;
        Assert.Equal(4, service.Requests.Count);
        Set(window, "_isUpdateAvailable", false);
        Invoke(window, "HideUpdateNotification");
        await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.Visibility == Visibility.Collapsed, "notification cleanup", ct);
    });

    [Fact]
    public void RapidHideAndShowLeavesNewestReleaseVisible() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        AnimationConfig.SetReduceMotion(false);
        try
        {
            await using var fixture = CreateFixture(new PendingUpdateService());
            var window = fixture.Window;
            await ShowExpandedForPulseAsync(window, ct);
            Set(window, "_availableUpdate", NewRelease("9.5.4"));
            Set(window, "_isUpdateAvailable", true);
            Invoke(window, "ShowUpdateNotification");
            Invoke(window, "HideUpdateNotification");
            Invoke(window, "ShowUpdateNotification");
            await WpfFrameWaiter.UntilAsync(() => Field<UiScheduledTimer?>(window, "_updatePulseTimer")?.IsEnabled == true, "latest update survives interrupted hide", ct);
            Assert.Equal(Visibility.Visible, window.UpdateNotificationButton.Visibility);
            Assert.True(window.UpdateNotificationButton.IsHitTestVisible);
            Assert.Equal(1, window.UpdateNotificationButton.Opacity);
            Set(window, "_isUpdateAvailable", false);
            Invoke(window, "HideUpdateNotification");
            await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.Visibility == Visibility.Collapsed, "update hidden", ct);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Fact]
    public void ManualUpdateCheckViaServiceOrSettingsRevealsUpdateNotificationEvenWhenAutoCheckDisabled() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var service = new PendingUpdateService();
        await using var fixture = CreateFixture(service);
        var window = fixture.Window;
        ExpandForUpdateBadge(window);
        var settings = Field<NotchSettings>(window, "_settings");
        settings.AutoCheckUpdates = false;

        var backgroundCheck = (Task)Invoke(window, "CheckForUpdatesAsync")!;
        await backgroundCheck;
        Assert.False(Field<bool>(window, "_isUpdateAvailable"));

        settings.IncludePrereleaseUpdates = true;
        var oldChannel = NewRelease("9.5.8");
        oldChannel.CheckedWithPrereleases = false;
        service.RaiseUpdateCheckCompleted(oldChannel);
        await window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle, ct);
        Assert.False(Field<bool>(window, "_isUpdateAvailable"));

        service.RaiseUpdateCheckCompleted(NewRelease("9.5.5"));
        await WpfFrameWaiter.UntilAsync(() => Field<bool>(window, "_isUpdateAvailable") && window.UpdateNotificationButton.Visibility == Visibility.Visible, "update notification shown via event", ct);
        Assert.Equal("9.5.5", Field<UpdateInfo>(window, "_availableUpdate").Version);

        Invoke(window, "AnimateStatusBarReveal", true);
        Assert.Equal(Visibility.Visible, window.UpdateNotificationButton.Visibility);
        Assert.True(window.UpdateNotificationButton.IsHitTestVisible);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void UpdatesArrivingAfterExpansionStayAlignedWithTheStatusIcons(bool island) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = new GreetingAcceptanceTests.MainWindowFixture("en", greeting: false,
            configureSettings: settings =>
            {
                settings.EnableLocalOnlyMode = true;
                settings.DisableMouseLeaveAutoClose = true;
                settings.EnableDynamicIslandMode = island;
                settings.ShowBatteryIndicator = true;
            }, configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
        var window = fixture.Window;
        var coordinator = Field<VNotch.Controllers.NotchTransitionCoordinator>(window, "_transitionCoordinator");
        window.Show();
        window.NavigateToNotchView(NotchView.Media);
        await WpfFrameWaiter.UntilAsync(() => !coordinator.IsTransitionActive &&
            coordinator.CurrentView == NotchView.Media && Math.Abs(window.SettingsRotate.Angle - 45) < 1e-6,
            "expanded status icons settled", ct);

        double CenterY(FrameworkElement element)
        {
            var bounds = element.TransformToAncestor(window.NotchContent).TransformBounds(new Rect(element.RenderSize));
            return bounds.Top + bounds.Height / 2;
        }

        foreach (string version in new[] { "9.8.0", "9.8.1" })
        {
            // Exercise both a newly arriving update and refreshing a visible one.
            window.SetAvailableUpdate(NewRelease(version));
            await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.Opacity > .99 &&
                Field<UiScheduledTimer?>(window, "_updatePulseTimer")?.IsEnabled == true,
                "update icon appeared", ct);
            window.UpdateLayout();
            double offset = CenterY(window.UpdateNotificationButton) - CenterY(window.SettingsButton);
            Assert.True(Math.Abs(offset) <= .5,
                $"Update icon is offset by {offset:F2} DIPs (island={island}, version={version}).");
        }
    });

    private static UpdateInfo NewRelease(string version) => new() { Version = version, IsNewerVersion = true };

    [Fact]
    public void OptingOutIgnoresLateBetaEventsAndClearsBetaNotification() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var service = new PendingUpdateService();
        await using var fixture = CreateFixture(service);
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        settings.IncludePrereleaseUpdates = true;
        var beta = new UpdateInfo { Version = "99.1.0-beta.1", IsNewerVersion = true, IsPrerelease = true };
        window.SetAvailableUpdate(beta);
        Assert.True(Field<bool>(window, "_isUpdateAvailable"));
        settings.IncludePrereleaseUpdates = false;
        window.SetAvailableUpdate(beta);
        Assert.False(Field<bool>(window, "_isUpdateAvailable"));
        Assert.Null(Field<UpdateInfo?>(window, "_availableUpdate"));
        service.RaiseUpdateCheckCompleted(beta);
        await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.Visibility == Visibility.Collapsed, "beta notification dismissed", ct);
        Assert.False(Field<bool>(window, "_isUpdateAvailable"));
        window.SetAvailableUpdate(NewRelease("99.0.0"));
        window.SetAvailableUpdate(beta);
        Assert.Equal("99.0.0", Field<UpdateInfo>(window, "_availableUpdate").Version);
        Assert.True(Field<bool>(window, "_isUpdateAvailable"));
    });
    private static GreetingAcceptanceTests.MainWindowFixture CreateFixture(IUpdateService updates) => new("en", greeting: false,
        configureServices: services => { services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()); services.AddSingleton(updates); });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void StablePromotionReplacesBetaNotificationRegardlessOfBetaPreference(bool includePrereleases) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(new PendingUpdateService());
        var window = fixture.Window;
        ExpandForUpdateBadge(window);
        var settings = Field<NotchSettings>(window, "_settings");
        settings.IncludePrereleaseUpdates = true;
        window.SetAvailableUpdate(new() { Version = "99.0.0-beta.65534.65534", IsNewerVersion = true, IsPrerelease = true });
        settings.IncludePrereleaseUpdates = includePrereleases;
        window.SetAvailableUpdate(NewRelease("99.0.0"));
        await WpfFrameWaiter.UntilAsync(() => window.UpdateNotificationButton.Visibility == Visibility.Visible, "stable promotion notification shown", ct);
        var available = Field<UpdateInfo>(window, "_availableUpdate");
        Assert.Equal("99.0.0", available.Version);
        Assert.False(available.IsPrerelease);
        Assert.True(Field<bool>(window, "_isUpdateAvailable"));
        Assert.Contains("99.0.0", window.UpdateNotificationButton.Tag.ToString());
    });
    private static T Field<T>(MainWindow window, string name) => (T)typeof(MainWindow).GetField(name, Private)!.GetValue(window)!;
    private static void Set(MainWindow window, string name, object value) => typeof(MainWindow).GetField(name, Private)!.SetValue(window, value);
    private static object? Invoke(MainWindow window, string name, params object?[] args) => typeof(MainWindow).GetMethod(name, Private)!.Invoke(window, args);
    private sealed class PendingUpdateService : IUpdateService
    {
        public List<TaskCompletionSource<UpdateInfo?>> Requests { get; } = new();
        public List<bool> Channels { get; } = new();
        public int InstallCalls { get; private set; }
        public string CurrentVersion => "9.5.0";
        public event EventHandler<UpdateInfo?>? UpdateCheckCompleted;
        public UpdateInfo? LatestUpdateInfo => null;
        public void RaiseUpdateCheckCompleted(UpdateInfo? info) => UpdateCheckCompleted?.Invoke(this, info);
        public Task<UpdateInfo?> CheckForUpdatesAsync(bool includePrereleases = false, bool forceRefresh = false)
        {
            Channels.Add(includePrereleases);
            var request = new TaskCompletionSource<UpdateInfo?>(TaskCreationOptions.RunContinuationsAsynchronously);
            Requests.Add(request);
            return request.Task;
        }
        public Task<IReadOnlyList<UpdateInfo>> GetAllReleasesAsync() => Task.FromResult<IReadOnlyList<UpdateInfo>>(Array.Empty<UpdateInfo>());
        public Task<bool> DownloadAndInstallUpdateAsync(UpdateInfo updateInfo, IProgress<double>? progress = null, CancellationToken cancellationToken = default)
        {
            InstallCalls++;
            throw new InvalidOperationException("Notification tests must never install an update.");
        }
    }

    [Fact]
    public void BackgroundCheckUsesBetaPreferenceAndDropsResultAfterOptOut() => SharedStaTestRunner.RunAsync(async ct =>
    {
        var service = new PendingUpdateService();
        await using var fixture = CreateFixture(service);
        var settings = Field<NotchSettings>(fixture.Window, "_settings");
        settings.AutoCheckUpdates = true;
        settings.IncludePrereleaseUpdates = true;
        var pending = (Task)Invoke(fixture.Window, "CheckForUpdatesAsync")!;
        Assert.True(Assert.Single(service.Channels));
        settings.IncludePrereleaseUpdates = false;
        service.RaiseUpdateCheckCompleted(NewRelease("99.1.0"));
        await fixture.Window.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.ApplicationIdle, ct);
        Assert.False(Field<bool>(fixture.Window, "_isUpdateAvailable"));
        service.Requests[0].SetResult(new() { Version = "99.1.0-beta.1", IsNewerVersion = true, IsPrerelease = true });
        await pending;
        Assert.False(Field<bool>(fixture.Window, "_isUpdateAvailable"));
    });

    [Fact]
    public void UpdateHandlersAvoidAsyncVoid()
    {
        foreach (string name in new[] { "UpdateCheckTimer_Tick", "UpdateNotification_Click" })
        {
            var method = typeof(MainWindow).GetMethod(name, Private)!;
            Assert.Null(method.GetCustomAttribute<System.Runtime.CompilerServices.AsyncStateMachineAttribute>());
        }
    }

    private static void ExpandForUpdateBadge(MainWindow window) =>
        Field<VNotch.Controllers.NotchTransitionCoordinator>(window, "_transitionCoordinator")
            .ForceState(NotchView.Media, NotchShapeState.Expanded, "update notification test");

    private static async Task ShowExpandedForPulseAsync(MainWindow window, CancellationToken ct)
    {
        window.ShowActivated = false;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() => window.IsLoaded, "window loaded", ct);
        ExpandForUpdateBadge(window);
        Invoke(window, "AnimateStatusBarReveal", true);
    }
}
