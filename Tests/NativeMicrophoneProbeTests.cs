using VNotch.Interop;
using Xunit;

namespace VNotch.Tests;

public sealed class NativeMicrophoneProbeTests
{
    [Fact]
    public void PrivacyMonitorCreateEnableSnapshotAndDestroyCyclesAreSafe()
    {
        for (int i = 0; i < 5; i++)
        {
            using PrivacyMonitorHandle handle = PrivacyMonitorHandle.Create(session: 0, activePollMs: 500);
            Assert.False(handle.IsInvalid);
            handle.SetEnabled(true);
            string json = handle.SnapshotStateJson();
            Assert.False(string.IsNullOrWhiteSpace(json));
            handle.SetEnabled(false);
            handle.Dispose();
            handle.Dispose();
            Assert.Throws<ObjectDisposedException>(() => handle.SetEnabled(true));
            Assert.Throws<ObjectDisposedException>(() => handle.SnapshotStateJson());
        }
    }

    [Fact]
    public void InvalidPrivacyMonitorHandlesAreRejectedWithoutCrashing()
    {
        Assert.NotEqual((int)NativeStatus.Ok, PrivacyMonitorHandle.DestroyRaw(0));
        Assert.NotEqual((int)NativeStatus.Ok, PrivacyMonitorHandle.DestroyRaw(12345));
    }
}
