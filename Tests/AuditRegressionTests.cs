using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class AuditRegressionTests
{
    [Fact]
    public void BluetoothController_TryShowAndMarkDismissedTrackVisibilityAndSafeDispose()
    {
        using var controller = new BluetoothNotificationController { AutoDismissMs = 160 };
        int shows = 0;
        int dismisses = 0;
        controller.ShowRequested += (_, _) => shows++;
        controller.DismissRequested += () => dismisses++;

        var first = new BluetoothDeviceInfo { Name = "Mouse", DeviceType = BluetoothDeviceType.Mouse };
        var second = new BluetoothDeviceInfo { Name = "Buds", DeviceType = BluetoothDeviceType.Headphones };

        Assert.True(controller.TryShow(first, connected: true, isNotchVisible: true, isAnimating: false, isExpanded: false, isMusicExpanded: false));
        Assert.True(controller.IsVisible);
        Assert.True(controller.TryShow(second, connected: true, isNotchVisible: true, isAnimating: false, isExpanded: false, isMusicExpanded: false));
        Assert.True(controller.IsVisible);

        controller.MarkDismissed();
        Assert.False(controller.IsVisible);
    }

    [Fact]
    public void UpdateService_IsApprovedUpdate_AcceptsCaseInsensitiveInstallerName()
    {
        var update = new UpdateInfo
        {
            Version = "2.1.0",
            InstallerName = "v-notch-setup-selfcontained.exe",
            DownloadUrl = "https://github.com/w0otdev/V-Notch/releases/download/v2.1.0/v-notch-setup-selfcontained.exe",
            ManifestUrl = "https://github.com/w0otdev/V-Notch/releases/download/v2.1.0/v-notch-setup-selfcontained.exe.manifest.json",
            ManifestSignatureUrl = "https://github.com/w0otdev/V-Notch/releases/download/v2.1.0/v-notch-setup-selfcontained.exe.manifest.json.sig"
        };

        Assert.True(UpdateService.IsApprovedUpdate(update));
    }
}
