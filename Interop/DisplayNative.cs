using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;
using VNotch.Services;

namespace VNotch.Interop;

internal static unsafe partial class DisplayNative
{
    internal sealed class BrightnessTarget
    {
        [JsonPropertyName("monitor")] public long Monitor { get; set; }
        [JsonPropertyName("physical_index")] public uint PhysicalIndex { get; set; }
        [JsonPropertyName("wmi_instance")] public string? WmiInstance { get; set; }
        [JsonPropertyName("percent")] public int Percent { get; set; }
    }

    internal sealed class NightLightOptions
    {
        [JsonPropertyName("enabled")] public bool? Enabled { get; set; }
        [JsonPropertyName("strength")] public int Strength { get; set; }
        [JsonPropertyName("schedule_enabled")] public bool ScheduleEnabled { get; set; }
        [JsonPropertyName("sunset_to_sunrise")] public bool SunsetToSunrise { get; set; }
        [JsonPropertyName("start_minutes")] public int StartMinutes { get; set; }
        [JsonPropertyName("end_minutes")] public int EndMinutes { get; set; }
        [JsonPropertyName("sun_available")] public bool SunAvailable { get; set; }
    }

    internal sealed class NightLightPatch
    {
        [JsonPropertyName("strength")] public int? Strength { get; set; }
        [JsonPropertyName("schedule_enabled")] public bool? ScheduleEnabled { get; set; }
        [JsonPropertyName("sunset_to_sunrise")] public bool? SunsetToSunrise { get; set; }
        [JsonPropertyName("start_minutes")] public int? StartMinutes { get; set; }
        [JsonPropertyName("end_minutes")] public int? EndMinutes { get; set; }
    }

    private static readonly JsonSerializerOptions NightLightJson = new() { DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull };

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_display_query_brightness(nint window, out VnOwnedBytes payload);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_display_set_brightness(byte* target, uint length, uint percent);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_display_control(uint kind, uint operation, out byte enabled);
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_display_night_light_options(byte* patch, uint length, out VnOwnedBytes payload);

    internal static NightLightOptions? QueryNightLightOptions() => NightLightOptionsCall(null);
    internal static NightLightOptions? SetNightLightOptions(NightLightPatch patch) => NightLightOptionsCall(JsonSerializer.Serialize(patch, NightLightJson));
    private static NightLightOptions? NightLightOptionsCall(string? patch) => Call<NightLightOptions?>(() =>
        M05Native.WithUtf8(patch, bytes =>
        {
            VnOwnedBytes payload;
            int status;
            fixed (byte* pointer = bytes)
                status = vn_display_night_light_options(pointer, (uint)bytes.Length, out payload);
            if (status != (int)NativeStatus.Ok) return null;
            string json = M05Native.CopyOwnedUtf8AndFree(ref payload);
            return JsonSerializer.Deserialize<NightLightOptions>(json);
        }), null);

    internal static BrightnessTarget? QueryBrightness(nint window) => Call<BrightnessTarget?>(() =>
    {
        int status = vn_display_query_brightness(window, out var payload);
        if (status != (int)NativeStatus.Ok) return null;
        string json = M05Native.CopyOwnedUtf8AndFree(ref payload);
        return !string.IsNullOrWhiteSpace(json)
            ? JsonSerializer.Deserialize<BrightnessTarget>(json) : null;
    }, null);

    internal static bool SetBrightness(BrightnessTarget target, int percent) => Call(() =>
        M05Native.WithUtf8(JsonSerializer.Serialize(target), utf8 =>
        {
            fixed (byte* pointer = utf8)
                return vn_display_set_brightness(pointer, (uint)utf8.Length, (uint)Math.Clamp(percent, 0, 100)) == (int)NativeStatus.Ok;
        }), false);

    internal static bool? GetAirplaneModeEnabled() => Control(0, 0);
    internal static bool SetAirplaneModeEnabled(bool enabled) => Control(0, enabled ? 2u : 1u).HasValue;
    internal static bool? GetNightLightEnabled() => Control(1, 0);
    internal static bool ToggleNightLight() => Control(1, 1).HasValue;
    internal static bool? GetLightThemeEnabled() => Control(2, 0);
    internal static bool SetLightThemeEnabled(bool enabled) => Control(2, enabled ? 2u : 1u).HasValue;

    private static bool? Control(uint kind, uint operation) => Call<bool?>(() =>
        vn_display_control(kind, operation, out byte enabled) == (int)NativeStatus.Ok ? enabled != 0 : null, null);

    private static T Call<T>(Func<T> action, T unavailable)
    {
        try { return action(); }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException or JsonException)
        {
            RuntimeLog.Warn("DISPLAY-NATIVE", ex.Message);
            return unavailable;
        }
    }
}
