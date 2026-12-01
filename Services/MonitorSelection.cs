using System.Windows.Forms;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

internal static class MonitorSelection
{
    internal sealed record Choice(string Id, string Name, int Index, Screen? Screen)
    {
        public override string ToString() => Name;
    }

    public static Choice[] GetChoices() => Screen.AllScreens.Select((screen, index) =>
        new Choice(
            GetId(screen),
            Loc.Get("settings.display.name", index + 1)
                + (screen.Primary ? Loc.Get("settings.display.primary") : string.Empty)
                + $" ({screen.Bounds.Width} × {screen.Bounds.Height})",
            index,
            screen)).ToArray();

    public static Screen Resolve(NotchSettings settings)
    {
        var screens = Screen.AllScreens;
        if (screens.Length == 0)
        {
            return Screen.PrimaryScreen!;
        }

        if (string.IsNullOrEmpty(settings.MonitorDeviceId))
        {
            if ((uint)settings.MonitorIndex < (uint)screens.Length)
            {
                return screens[settings.MonitorIndex];
            }

            return Screen.PrimaryScreen ?? screens[0];
        }

        foreach (var screen in screens)
        {
            if (string.Equals(GetId(screen), settings.MonitorDeviceId, StringComparison.OrdinalIgnoreCase))
            {
                return screen;
            }
        }

        return Screen.PrimaryScreen ?? screens[0];
    }

    public static double GetScale(Screen screen)
    {
        var bounds = screen.Bounds;
        NativeResult.RequireSuccess(
            PlatformShellNative.vn_monitor_get_scale(
                bounds.Left + bounds.Width / 2,
                bounds.Top + bounds.Height / 2,
                out double scale),
            nameof(PlatformShellNative.vn_monitor_get_scale));
        return scale;
    }

    private static string GetId(Screen screen)
    {
        string devName = screen.DeviceName ?? string.Empty;
        return PlatformShellNative.GetMonitorDeviceId(devName) ?? devName;
    }
}
