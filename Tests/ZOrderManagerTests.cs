using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows.Interop;
using VNotch.Services;
using Xunit;
using static VNotch.Services.Win32Interop;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed partial class ZOrderManagerTests
{
    [Theory]
    [InlineData("Shell_TrayWnd", true)]
    [InlineData("Shell_SecondaryTrayWnd", true)]
    [InlineData("MyFinderApp", true)]
    [InlineData("VNotch_NormalWindow", false)]
    public void OnlyOverlappingShellBarsAreKeptBehindPromotedNotchWithoutAForegroundChange(
        string className, bool shouldRaise) => SharedStaTestRunner.Run(() =>
    {
        var notch = new BackgroundWindow { Width = 240, Height = 60, Left = -32000, Top = -32000 };
        using var bar = new ShellBar(className);
        bool suspended = false, visible = true;
        using var manager = new ZOrderManager(() => new WindowInteropHelper(notch).Handle,
            () => visible, () => suspended, () => false, _ => { });
        try
        {
            notch.Show();
            IntPtr hwnd = new WindowInteropHelper(notch).Handle;
            Assert.True(GetWindowRect(hwnd, out var bounds));
            uint flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            Assert.True(SetWindowPos(hwnd, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, bounds.Bottom - bounds.Top, flags));
            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, bounds.Bottom - bounds.Top, flags));
            Assert.True(IsAbove(bar.Handle, hwnd));

            suspended = true;
            CheckShellLayer(manager);
            Assert.True(IsAbove(bar.Handle, hwnd));
            suspended = false;
            visible = false;
            CheckShellLayer(manager);
            Assert.True(IsAbove(bar.Handle, hwnd));
            visible = true;

            for (int raise = 0; raise < 2; raise++)
            {
                Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                    bounds.Right - bounds.Left, bounds.Bottom - bounds.Top, flags));
                CheckShellLayer(manager);
                Assert.Equal(shouldRaise, IsAbove(hwnd, bar.Handle));
            }
            Assert.True(GetWindowRect(hwnd, out var after));
            Assert.Equal((bounds.Left, bounds.Top, bounds.Right, bounds.Bottom),
                (after.Left, after.Top, after.Right, after.Bottom));

            // A taskbar at the bottom or on a different monitor must not raise the notch.
            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Bottom,
                bounds.Right - bounds.Left, 40, flags));
            CheckShellLayer(manager);
            Assert.True(IsAbove(bar.Handle, hwnd));

            // Auto-hidden bars do not occlude the notch, even with stale overlapping bounds.
            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, 40, SWP_NOACTIVATE | 0x0080 /* SWP_HIDEWINDOW */));
            CheckShellLayer(manager);
            Assert.True(IsAbove(bar.Handle, hwnd));
        }
        finally { manager.Dispose(); notch.Close(); }
    });

    [Theory]
    [InlineData("Shell_TrayWnd")]
    [InlineData("Shell_SecondaryTrayWnd")]
    public void IdleDesktopNotchTreatsOverlappingTaskbarAsDesktop(string className)
    {
        // Other headless interop tests can populate the native cache on the runner's desktop.
        _ = GetDesktopLayerInsertAfter(IntPtr.Zero);
        CheckIdleDesktopNotchTreatsOverlappingTaskbarAsDesktop(className);
    }

    private static void CheckIdleDesktopNotchTreatsOverlappingTaskbarAsDesktop(string className) => SharedStaTestRunner.Run(() =>
    {
        // HWNDs cached on another desktop cannot be used as insertion anchors here.
        InvalidateDesktopHostCache();
        var notch = new BackgroundWindow { Width = 240, Height = 60, Left = -32000, Top = -32000 };
        using var bar = new ShellBar(className);
        using var manager = new ZOrderManager(() => new WindowInteropHelper(notch).Handle,
            () => true, () => false, () => true, _ => { });
        try
        {
            notch.Show();
            IntPtr hwnd = new WindowInteropHelper(notch).Handle;
            Assert.True(GetWindowRect(hwnd, out var bounds));
            uint flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, 40, flags));

            // Use the same desktop anchor as OverlayWindowController, even before hovering.
            Assert.Equal(HWND_TOPMOST, GetDesktopLayerInsertAfter(hwnd));
            manager.EnsureTopmost(force: true);
            Assert.True(IsAbove(hwnd, bar.Handle));
            Assert.True(IsWindowDirectlyAboveDesktop(hwnd, out _));

            // Shell reassertions must also be handled after the notch has been demoted.
            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, 40, flags));
            CheckShellLayer(manager);
            Assert.True(IsAbove(hwnd, bar.Handle));

            // Moving the taskbar away restores ordinary desktop placement without a focus change.
            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Bottom,
                bounds.Right - bounds.Left, 40, flags));
            CheckShellLayer(manager);
            Assert.Equal(0, GetWindowLong(hwnd, GWL_EXSTYLE) & 0x00000008 /* WS_EX_TOPMOST */);

            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, 40, flags));
            CheckShellLayer(manager);
            Assert.True(IsAbove(hwnd, bar.Handle));

            Assert.True(SetWindowPos(bar.Handle, HWND_TOPMOST, bounds.Left, bounds.Top,
                bounds.Right - bounds.Left, 40, SWP_NOACTIVATE | 0x0080 /* SWP_HIDEWINDOW */));
            CheckShellLayer(manager);
            Assert.Equal(0, GetWindowLong(hwnd, GWL_EXSTYLE) & 0x00000008);
        }
        finally { manager.Dispose(); notch.Close(); InvalidateDesktopHostCache(); }
    });

    private static void CheckShellLayer(ZOrderManager manager) =>
        typeof(ZOrderManager).GetMethod("CheckShellLayer", BindingFlags.Instance | BindingFlags.NonPublic)!
            .Invoke(manager, [null, EventArgs.Empty]);

    private static bool IsAbove(IntPtr above, IntPtr below)
    {
        for (IntPtr current = GetWindow(below, GW_HWNDPREV); current != IntPtr.Zero; current = GetWindow(current, GW_HWNDPREV))
            if (current == above) return true;
        return false;
    }

    private sealed class ShellBar : IDisposable
    {
        private readonly string _className;
        private readonly IntPtr _classNamePointer;
        private readonly IntPtr _instance;
        public IntPtr Handle { get; }

        public ShellBar(string className)
        {
            _className = className;
            _instance = GetModuleHandle(null);
            _classNamePointer = Marshal.StringToHGlobalUni(className);
            var windowClass = new WindowClass
            {
                Style = 0,
                WindowProcedure = Marshal.GetFunctionPointerForDelegate(ShellWindowProcedure),
                ClassExtraBytes = 0,
                WindowExtraBytes = 0,
                Instance = _instance,
                Icon = IntPtr.Zero,
                Cursor = IntPtr.Zero,
                Background = IntPtr.Zero,
                MenuName = IntPtr.Zero,
                ClassName = _classNamePointer
            };
            if (RegisterClass(in windowClass) == 0)
            {
                int error = Marshal.GetLastWin32Error();
                Marshal.FreeHGlobal(_classNamePointer);
                throw new System.ComponentModel.Win32Exception(error, $"Registering {className}");
            }
            Handle = CreateWindowEx(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, className, "V-Notch shell regression",
                0x80000000 /* WS_POPUP */, -32000, -32000, 240, 40,
                IntPtr.Zero, IntPtr.Zero, _instance, IntPtr.Zero);
            if (Handle == IntPtr.Zero)
            {
                int error = Marshal.GetLastWin32Error();
                Dispose();
                throw new System.ComponentModel.Win32Exception(error, $"Creating {className}");
            }
        }

        public void Dispose()
        {
            if (Handle != IntPtr.Zero) DestroyWindow(Handle);
            UnregisterClass(_className, _instance);
            Marshal.FreeHGlobal(_classNamePointer);
        }
    }

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate IntPtr WindowProcedure(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);
    private static readonly WindowProcedure ShellWindowProcedure = DefWindowProc;

    [StructLayout(LayoutKind.Sequential)]
    private struct WindowClass
    {
        public uint Style;
        public IntPtr WindowProcedure;
        public int ClassExtraBytes;
        public int WindowExtraBytes;
        public IntPtr Instance;
        public IntPtr Icon;
        public IntPtr Cursor;
        public IntPtr Background;
        public IntPtr MenuName;
        public IntPtr ClassName;
    }

    [LibraryImport("kernel32.dll", EntryPoint = "GetModuleHandleW", StringMarshalling = StringMarshalling.Utf16)]
    private static partial IntPtr GetModuleHandle(string? moduleName);

    [LibraryImport("user32.dll", EntryPoint = "RegisterClassW", SetLastError = true)]
    private static partial ushort RegisterClass(in WindowClass windowClass);

    [LibraryImport("user32.dll", EntryPoint = "UnregisterClassW", StringMarshalling = StringMarshalling.Utf16)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool UnregisterClass(string className, IntPtr instance);

    [LibraryImport("user32.dll", EntryPoint = "CreateWindowExW", StringMarshalling = StringMarshalling.Utf16, SetLastError = true)]
    private static partial IntPtr CreateWindowEx(uint extendedStyle, string className, string title, uint style,
        int x, int y, int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr parameter);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool DestroyWindow(IntPtr hwnd);

    [LibraryImport("user32.dll", EntryPoint = "DefWindowProcW")]
    private static partial IntPtr DefWindowProc(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);
}
