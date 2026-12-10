using System.Runtime.InteropServices;
using System.Text;
using VNotch.Services;

namespace VNotch.Interop;

internal static unsafe partial class PowerPlanNative
{
    private const uint AccessScheme = 16;

    [LibraryImport("powrprof.dll")]
    private static partial uint PowerGetActiveScheme(nint root, out nint activeScheme);

    [LibraryImport("powrprof.dll")]
    private static partial uint PowerSetActiveScheme(nint root, in Guid scheme);

    [LibraryImport("powrprof.dll")]
    private static partial uint PowerEnumerate(
        nint root, nint scheme, nint subgroup, uint accessor, uint index, out Guid value, ref uint size);

    [LibraryImport("powrprof.dll")]
    private static partial uint PowerReadFriendlyName(
        nint root, in Guid scheme, nint subgroup, nint setting, byte* buffer, ref uint size);

    [LibraryImport("kernel32.dll")]
    private static partial nint LocalFree(nint handle);

    internal static Guid? ReadActive()
    {
        if (PowerGetActiveScheme(0, out nint pointer) != 0 || pointer == 0) return null;
        try { return Marshal.PtrToStructure<Guid>(pointer); }
        finally { _ = LocalFree(pointer); }
    }

    internal static List<(Guid Id, string Name)> ReadPlans()
    {
        var plans = new List<(Guid, string)>();
        for (uint index = 0; ; index++)
        {
            uint size = 16;
            if (PowerEnumerate(0, 0, 0, AccessScheme, index, out Guid id, ref size) != 0) break;
            string? name = ReadName(id);
            if (!string.IsNullOrWhiteSpace(name)) plans.Add((id, name));
        }
        return plans;
    }

    private static string? ReadName(Guid id)
    {
        uint size = 0;
        _ = PowerReadFriendlyName(0, id, 0, 0, null, ref size);
        if (size is < 2 or > 4096) return null;
        var bytes = new byte[size];
        fixed (byte* buffer = bytes)
        {
            if (PowerReadFriendlyName(0, id, 0, 0, buffer, ref size) != 0 || size > bytes.Length) return null;
        }
        return Encoding.Unicode.GetString(bytes.AsSpan(0, checked((int)size))).TrimEnd('\0');
    }

    internal static bool TryActivate(Guid plan)
    {
        uint error = PowerSetActiveScheme(0, plan);
        if (error == 0) return true;
        RuntimeLog.Warn("POWER-PLAN", $"Windows rejected power plan {plan}: {error}");
        return false;
    }

    internal static int? ReadBatteryHealth()
    {
        try
        {
            var report = global::Windows.Devices.Power.Battery.AggregateBattery.GetReport();
            return report.DesignCapacityInMilliwattHours is int design && design > 0
                && report.FullChargeCapacityInMilliwattHours is int full && full > 0
                ? (int)Math.Round(Math.Min(100, 100d * full / design)) : null;
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("POWER-PLAN", $"Battery health unavailable: {ex.Message}");
            return null;
        }
    }
}
