using System.Reflection;
using System.Runtime.InteropServices;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed partial class ServicePollingOptimizationTests
{
    [Theory]
    [InlineData("Progman", true)]
    [InlineData("Windows.UI.Core.CoreWindow", true)]
    [InlineData("MSCTFIME UI", true)]
    [InlineData("progman", false)]
    [InlineData("ProgmanGame", false)]
    [InlineData("Static", false)]
    [InlineData("", false)]
    public void BlockedClassesKeepExactAndPrefixRules(string className, bool expected)
    {
        Assert.Equal(expected, FullscreenDetector.IsBlockedClassName(className));
    }

    [Fact]
    public void BlockedClassChecksAllocateNothingAfterWarmup()
    {
        IntPtr window = CreateWindow("Untitled - Notepad");
        try
        {
            for (int i = 0; i < 100; i++)
            {
                FullscreenDetector.IsBlockedClass(window);
            }

            long before = GC.GetAllocatedBytesForCurrentThread();
            bool blocked = false;
            for (int i = 0; i < 1000; i++)
            {
                blocked |= FullscreenDetector.IsBlockedClass(window);
            }

            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.False(blocked);
            Assert.Equal(0, allocated);
        }
        finally
        {
            DestroyWindow(window);
        }
    }

    private static IntPtr CreateWindow(string title)
    {
        IntPtr window = CreateWindowEx(0, "Static", title, 0, 0, 0, 1, 1, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
        Assert.NotEqual(IntPtr.Zero, window);
        return window;
    }

    [LibraryImport("user32.dll", EntryPoint = "CreateWindowExW", StringMarshalling = StringMarshalling.Utf16)]
    private static partial IntPtr CreateWindowEx(uint extendedStyle, string className, string title, uint style,
        int x, int y, int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr parameter);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool DestroyWindow(IntPtr window);
}
