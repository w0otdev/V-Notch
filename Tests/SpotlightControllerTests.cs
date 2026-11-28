using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class SpotlightControllerTests
{
    [Fact]
    public void ShellEventsAndSpotlightConfig_RoundTripCleanly()
    {
        using var events = ShellEventsSafeHandle.Create(IntPtr.Zero);
        Assert.False(events.IsInvalid);
        Assert.Empty(events.PollEvents());

        if (InputHookSafeHandle.TryCreateKeyboard((long)events.DangerousGetHandle(), captureSpotlight: true, out var hook, out _)
            && hook != null)
        {
            using (hook)
            {
                hook.SetSpotlightConfig(0b111);
                hook.SetSpotlightConfig(0b001);
            }
        }
    }

    [Fact]
    public void ClosingHostDropsQueuedNativeHotkeyBeforeAnotherHostAttaches() => SharedStaTestRunner.RunAsync(async () =>
    {
        int creations = 0;
        using var controller = new SpotlightController(() =>
        {
            creations++;
            throw new InvalidOperationException("The old host must not activate Spotlight");
        });
        var firstHost = new BackgroundWindow();
        var secondHost = new BackgroundWindow();
        try
        {
            controller.Initialize(firstHost, new NotchSettings { EnableSpotlight = true });
            object[] message = [IntPtr.Zero, Win32Interop.WM_HOTKEY, new IntPtr(0x564E), IntPtr.Zero, false];
            typeof(SpotlightController).GetMethod(
                "WndProc",
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.Invoke(controller, message);
            Assert.True((bool)message[4]);
            firstHost.Close();
            controller.Initialize(secondHost, new NotchSettings { EnableSpotlight = true });
            await secondHost.Dispatcher.InvokeAsync(() => { }, System.Windows.Threading.DispatcherPriority.Input);
            Assert.Equal(0, creations);
        }
        finally
        {
            firstHost.Close();
            secondHost.Close();
        }
    });

    [Fact]
    public void ClosingHostLeavesControllerAvailableForAnotherHost() => SharedStaTestRunner.Run(() =>
    {
        using var controller = new SpotlightController(() => throw new InvalidOperationException("Spotlight is disabled"));
        var firstHost = new BackgroundWindow();
        var secondHost = new BackgroundWindow();
        try
        {
            controller.Initialize(firstHost, new NotchSettings { EnableSpotlight = false });
            firstHost.Close();
            controller.Initialize(secondHost, new NotchSettings { EnableSpotlight = false });
            Assert.False(controller.IsHotkeyRegistered);
            secondHost.Close();
            controller.ApplySettings(new NotchSettings { EnableSpotlight = false });
            controller.Dispose();
            Assert.Throws<ObjectDisposedException>(() =>
                controller.Initialize(secondHost, new NotchSettings { EnableSpotlight = false }));
        }
        finally
        {
            firstHost.Close();
            secondHost.Close();
        }
    });

    [Fact]
    public void ApplySettingsAfterDispose_IsNoOp() => SharedStaTestRunner.Run(() =>
    {
        var controller = new SpotlightController(() => throw new InvalidOperationException("Disposed controller must not create windows"));
        var host = new BackgroundWindow();
        try
        {
            controller.Initialize(host, new NotchSettings { EnableSpotlight = false });
            controller.Dispose();
            controller.ApplySettings(new NotchSettings { EnableSpotlight = true });
            Assert.False(controller.IsHotkeyRegistered);
        }
        finally
        {
            host.Close();
        }
    });

    [Fact]
    public void SpotlightWindow_ShutdownUnsubscribesViewModelEvents() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = new SpotlightWindowFixture(new NotchSettings { NotchStyle = "default" });
        var window = fixture.Window;
        var vm = (VNotch.ViewModels.SpotlightViewModel)window.DataContext;

        window.Shutdown();

        vm.Results.Add(new VNotch.Models.SpotlightSearchItem("app:x", VNotch.Models.SpotlightResultKind.Application, "X", "App", @"C:\x.exe"));
        vm.SelectedResult = vm.Results[0];
    });
}
