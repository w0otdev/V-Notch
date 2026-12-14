using System.Diagnostics;
using System.Windows;
using System.Windows.Threading;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class FirstOpenLatencyTests(ITestOutputHelper output)
{
    [Theory]
    [InlineData(120)]
    [InlineData(144)]
    public void SettingsEntranceContentHonorsConfiguredFrameRate(int fps) => SharedStaTestRunner.Run(() =>
    {
        const System.Reflection.BindingFlags flags = System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic;
        int configured = (int)typeof(AnimationConfig).GetField("_configuredFps", flags)!.GetValue(null)!;
        bool automatic = (bool)typeof(AnimationConfig).GetField("_autoFps", flags)!.GetValue(null)!;
        try
        {
            AnimationConfig.Configure(fps, autoFps: false);
            var animation = Assert.IsType<System.Windows.Media.Animation.DoubleAnimation>(
                typeof(SettingsWindow).GetMethod("CreateAnimation", flags)!.Invoke(null,
                    [0d, 1d, 280, new System.Windows.Media.Animation.ExponentialEase()]));
            Assert.Equal(fps, System.Windows.Media.Animation.Timeline.GetDesiredFrameRate(animation));
        }
        finally { AnimationConfig.Configure(configured, automatic); }
    });

    [Fact]
    [Trait("Category", "Performance")]
    public void FirstSettingsOpenKeepsTheUiDispatcherResponsive() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        window.SettingsPreparation.Schedule();
        await WpfFrameWaiter.UntilAsync(() =>
            window.SettingsPreparation.Prepared is SettingsWindow { IsLoaded: true, IsVisible: false },
            "post-entrance settings preparation finishes", ct);

        var pauses = new List<double>();
        for (int attempt = 0; attempt < 2; attempt++)
        {
            var watch = Stopwatch.StartNew();
            double lastTick = 0, longestPause = 0;
            bool closed = false;
            bool measuring = false;
            var timerReady = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var timer = new DispatcherTimer(DispatcherPriority.Input) { Interval = TimeSpan.FromMilliseconds(10) };
            timer.Tick += (_, _) =>
            {
                if (!measuring) { timerReady.TrySetResult(); return; }
                double now = watch.Elapsed.TotalMilliseconds;
                // Only time beyond the timer's requested interval is dispatcher delay.
                longestPause = Math.Max(longestPause, now - lastTick - timer.Interval.TotalMilliseconds);
                lastTick = now;
                if (now >= 500 && Application.Current.Windows.OfType<SettingsWindow>().LastOrDefault() is { } settings)
                {
                    settings.Closed += (_, _) => closed = true;
                    settings.Close();
                }
            };
            timer.Start();
            try
            {
                await timerReady.Task.WaitAsync(ct);
                watch.Restart();
                measuring = true;
                window.OpenAppSettings(false);
                await WpfFrameWaiter.UntilAsync(() => closed, "settings close completes", ct);
            }
            finally { timer.Stop(); }
            pauses.Add(longestPause);
            output.WriteLine($"Settings open {attempt + 1}: longest input timer delay {longestPause:F1} ms");
            await WpfFrameWaiter.UntilAsync(() => !Animating(window), "settings return settles", ct);
        }
        Assert.True(pauses[0] < 100, $"First Settings click delayed the input timer by {pauses[0]:F1} ms (second: {pauses[1]:F1} ms).");
    });

    [Fact]
    [Trait("Category", "Performance")]
    public void FirstNotchExpansionKeepsTheUiDispatcherResponsive() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        // Compact startup prepares the notch, without constructing Settings.
        await WpfFrameWaiter.UntilAsync(() => !Animating(window) &&
            window.CoreModulesStarted,
            "notch startup and services finish", ct);
        var coordinator = window.TransitionCoordinator;
        var pauses = new List<double>();
        for (int attempt = 0; attempt < 2; attempt++)
        {
            var watch = Stopwatch.StartNew();
            double lastTick = 0, longestPause = 0;
            bool measuring = false;
            var timerReady = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var timer = new DispatcherTimer(DispatcherPriority.Input) { Interval = TimeSpan.FromMilliseconds(10) };
            timer.Tick += (_, _) =>
            {
                if (!measuring) { timerReady.TrySetResult(); return; }
                double now = watch.Elapsed.TotalMilliseconds;
                longestPause = Math.Max(longestPause, now - lastTick - timer.Interval.TotalMilliseconds);
                lastTick = now;
            };
            timer.Start();
            try
            {
                await timerReady.Task.WaitAsync(ct);
                watch.Restart();
                measuring = true;
                coordinator.RequestView(NotchView.Media, "first-open-latency");
                await WpfFrameWaiter.UntilAsync(() => !Animating(window) && coordinator.CurrentView == NotchView.Media, "notch expansion completes", ct);
            }
            finally { timer.Stop(); }
            pauses.Add(longestPause);
            output.WriteLine($"Notch open {attempt + 1}: longest input timer delay {longestPause:F1} ms");
            coordinator.RequestView(NotchView.Compact, "first-open-latency");
            await WpfFrameWaiter.UntilAsync(() => !Animating(window) && coordinator.CurrentView == NotchView.Compact, "notch collapse completes", ct);
        }
        Assert.True(pauses[0] < 100, $"First notch click delayed the input timer by {pauses[0]:F1} ms (second: {pauses[1]:F1} ms).");
    });

    [Fact]
    public void SettingsPreparationWaitsForAnOwnerWindow() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.SettingsPreparation.Schedule();
        Assert.False(window.SettingsPreparation.HasPendingPreparation);
        Assert.Null(window.SettingsPreparation.Prepared);

        window.Show();
        window.SettingsPreparation.Schedule();
        await WpfFrameWaiter.UntilAsync(() => window.SettingsPreparation.Prepared?.Owner == window,
            "the prepared window belongs to the shown notch", ct);
    });

    [Fact]
    public void ClosingSettingsDoesNotPrepareAnotherWindowUntilTargetedAgain() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        await WpfFrameWaiter.UntilAsync(() => !Animating(window) && window.CoreModulesStarted,
            "notch startup finishes", ct);

        window.OpenAppSettings(false);
        var settings = Assert.IsType<SettingsWindow>(window.SettingsPreparation.Active);
        settings.Close();
        Assert.False(window.SettingsPreparation.HasPendingPreparation);
        await WpfFrameWaiter.UntilAsync(() => !Animating(window), "settings return settles", ct);
        await window.Dispatcher.InvokeAsync(static () => { }, DispatcherPriority.ApplicationIdle, ct);

        Assert.Null(window.SettingsPreparation.Active);
        Assert.Null(window.SettingsPreparation.Prepared);
        Assert.False(window.SettingsPreparation.HasSnapshot);
        Assert.False(window.SettingsPreparation.HasExpiry);
        Assert.Empty(Application.Current.Windows.OfType<SettingsWindow>());

        window.SettingsPreparation.Schedule();
        await WpfFrameWaiter.UntilAsync(() =>
            window.SettingsPreparation.Prepared is SettingsWindow { IsLoaded: true, IsVisible: false },
            "targeting settings still prepares the next open", ct);
        Assert.NotSame(settings, window.SettingsPreparation.Prepared);
        window.OpenAppSettings(false);
        Assert.True(window.SettingsPreparation.Active?.IsVisible);
    });

    [Fact]
    public void ExpiredSettingsPreparationReleasesTheWindowAndCanBePreparedAgain() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        for (int attempt = 0; attempt < 2; attempt++)
        {
            window.SettingsPreparation.Schedule();
            await WpfFrameWaiter.UntilAsync(() => window.SettingsPreparation.Prepared is SettingsWindow { IsLoaded: true, IsVisible: false },
                "intent prepares settings", ct);
            var standby = (SettingsWindow)window.SettingsPreparation.Prepared!;
            window.SettingsPreparation.Release();
            Assert.Null(window.SettingsPreparation.Prepared);
            Assert.False(window.SettingsPreparation.HasSnapshot);
            Assert.False(window.SettingsPreparation.HasExpiry);
            await WpfFrameWaiter.UntilAsync(() => !Application.Current.Windows.Cast<Window>().Contains(standby),
                "standby settings closes", ct);
        }
    });

    [Fact]
    public void ExpiredSettingsWindowCanBeCollected() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        window.SettingsPreparation.Schedule();
        await WpfFrameWaiter.UntilAsync(() => window.SettingsPreparation.Prepared is SettingsWindow { IsLoaded: true, IsVisible: false },
            "standby settings is ready", ct);
        var reference = ReferenceAndReleasePreparedSettings(window);
        // WPF releases composition/native-window callbacks over subsequent frames.
        for (int attempt = 0; attempt < 20 && reference.IsAlive; attempt++)
        {
            await WpfFrameWaiter.NextAsync(ct);
            await window.Dispatcher.InvokeAsync(static () => { }, DispatcherPriority.ApplicationIdle);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
        }
        Assert.False(reference.IsAlive, "Expired Settings must not remain rooted by its owner, timer or event subscriptions.");
    });

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference ReferenceAndReleasePreparedSettings(MainWindow window)
    {
        var reference = new WeakReference(window.SettingsPreparation.Prepared!);
        window.SettingsPreparation.Release();
        return reference;
    }

    [Fact]
    public void TakingPreparedSettingsCancelsExpiryWithoutClosingTheActiveWindow() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        window.SettingsPreparation.Schedule();
        await WpfFrameWaiter.UntilAsync(() => window.SettingsPreparation.Prepared is SettingsWindow { IsLoaded: true, IsVisible: false },
            "settings preparation finishes", ct);
        var standby = (SettingsWindow)window.SettingsPreparation.Prepared!;
        window.OpenAppSettings(false);
        Assert.Same(standby, window.SettingsPreparation.Active);
        Assert.False(window.SettingsPreparation.HasExpiry);
        window.SettingsPreparation.Release();
        Assert.True(standby.IsVisible);
    });

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public void RepeatedSettingsOpenCloseDoesNotRetainClosedWindows(bool prepare, bool animated) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = Create();
        var window = fixture.Window;
        window.Show();
        var closedWindows = new List<WeakReference>();
        for (int cycle = 0; cycle < 8; cycle++)
        {
            if (prepare)
            {
                window.SettingsPreparation.Schedule();
                await WpfFrameWaiter.UntilAsync(() =>
                    window.SettingsPreparation.Prepared is SettingsWindow { IsLoaded: true, IsVisible: false },
                    "settings preparation completes", ct);
            }
            closedWindows.Add(OpenAndCloseSettings(window, animated));
            await WpfFrameWaiter.UntilAsync(() => window.SettingsPreparation.Active == null,
                "settings close completes", ct);
            await WpfFrameWaiter.NextAsync(ct);
            Assert.Null(window.SettingsPreparation.Active);
            Assert.Null(window.SettingsPreparation.Prepared);
            Assert.False(window.SettingsPreparation.HasPendingPreparation);
        }

        for (int frame = 0; frame < 30 && closedWindows.Any(reference => reference.IsAlive); frame++)
        {
            await WpfFrameWaiter.NextAsync(ct);
            await window.Dispatcher.InvokeAsync(static () => { }, DispatcherPriority.ApplicationIdle, ct);
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
        }
        Assert.Empty(Application.Current.Windows.OfType<SettingsWindow>());
        Assert.All(closedWindows, reference => Assert.False(reference.IsAlive,
            "Repeated Settings use must not retain earlier windows."));
    });

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference OpenAndCloseSettings(MainWindow window, bool animated)
    {
        window.OpenAppSettings(false);
        var settings = Assert.IsType<SettingsWindow>(window.SettingsPreparation.Active);
        var reference = new WeakReference(settings);
        if (animated)
            settings.CloseWithAnimation();
        else
            settings.Close();
        return reference;
    }

    private static bool Animating(MainWindow window) =>
        window.IsAnimating;

    private static GreetingAcceptanceTests.MainWindowFixture Create() => new("en", false,
        settings => { settings.EnableLocalOnlyMode = true; settings.EnableDiagnosticLogging = false; },
        services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
}
