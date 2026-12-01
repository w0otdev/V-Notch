using System.ComponentModel;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class StartupManagerFailureTests
{
    [Theory]
    [InlineData(0, 5)]
    [InlineData(-3, 5)]
    [InlineData(0, 2)]
    public void RegistryErrorsPropagateToTheSettingsCaller(int status, int error)
    {
        var failure = Assert.Throws<Win32Exception>(() => WindowsStartupManager.EnsureChangeSucceeded(status, error));
        Assert.Equal(error, failure.NativeErrorCode);
    }

    [Fact]
    public void NativeFailureWithoutAWin32CodeStillFailsTheOperation() =>
        Assert.Throws<InvalidOperationException>(() => WindowsStartupManager.EnsureChangeSucceeded(-3, 0));

    [Theory]
    [InlineData(1, 0u)]
    [InlineData(1, 1u)]
    [InlineData(2, 0u)]
    public unsafe void InvalidRustStartupRequestsSetWin32Error87(byte enable, uint length)
    {
        int rc = VNotch.Interop.PlatformShellNative.vn_startup_set_enabled_utf8(
            enable,
            null,
            length,
            out int error);
        Assert.NotEqual(0, rc);
        Assert.Equal(87, error);
    }
}
