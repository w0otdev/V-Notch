using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace VNotch.Interop;

/// <summary>
/// Thin ABI 2.2 P/Invoke wrapper for <c>vn_network_*</c> exports in <c>vnotch_rust.dll</c>.
/// </summary>
internal static unsafe partial class NetworkNative
{
    internal const byte KindDisconnected = 0;
    internal const byte KindWifi = 1;
    internal const byte KindEthernet = 2;

    internal const byte DnsPresetCustom = 0;
    internal const byte DnsPresetDhcp = 1;
    internal const byte DnsPresetCloudflare = 2;
    internal const byte DnsPresetGoogle = 3;
    internal const byte DnsPresetQuad9 = 4;
    internal const byte DnsPresetAdGuard = 5;

    internal const uint QueryFlagHeaderOnly = 0;
    internal const uint QueryFlagFullJson = 1;

    internal const uint ActionOpenTarget = 1;
    internal const uint ActionConnectWifi = 2;
    internal const uint ActionDisconnectWifi = 3;
    internal const uint ActionToggleProxy = 4;
    internal const uint ActionFlushDns = 5;
    internal const uint ActionRenewDhcp = 6;
    internal const uint ActionPingTest = 7;
    internal const uint ActionApplyDnsPreset = 8;
    internal const uint ActionResetStack = 9;
    internal const uint ActionFetchPublicIp = 10;
    internal const uint ActionSetWifiEnabled = 11;
    internal const uint ActionSetAdapterEnabled = 12;
    internal const uint ActionSwitchToEthernet = 13;
    internal const uint ActionSwitchToWifi = 14;

    [StructLayout(LayoutKind.Sequential)]
    internal struct VnNetworkHeaderPod
    {
        internal byte Kind;
        internal byte HasInternet;
        internal byte SignalBars;
        internal byte WifiSignalPercent;
        internal uint IfIndex;
    }

    internal sealed class WifiNetworkDto
    {
        [JsonPropertyName("ssid")]
        public string Ssid { get; set; } = string.Empty;

        [JsonPropertyName("profile_name")]
        public string ProfileName { get; set; } = string.Empty;

        [JsonPropertyName("signal_percent")]
        public byte SignalPercent { get; set; }

        [JsonPropertyName("signal_bars")]
        public byte SignalBars { get; set; }

        [JsonPropertyName("secured")]
        public bool Secured { get; set; }

        [JsonPropertyName("connected")]
        public bool Connected { get; set; }

        [JsonPropertyName("has_profile")]
        public bool HasProfile { get; set; }
    }

    internal sealed class NetworkAdapterDto
    {
        [JsonPropertyName("if_index")]
        public uint IfIndex { get; set; }

        [JsonPropertyName("friendly_name")]
        public string FriendlyName { get; set; } = string.Empty;

        [JsonPropertyName("description")]
        public string Description { get; set; } = string.Empty;

        [JsonPropertyName("kind")]
        public byte Kind { get; set; }

        [JsonPropertyName("admin_enabled")]
        public bool AdminEnabled { get; set; } = true;

        [JsonPropertyName("is_up")]
        public bool IsUp { get; set; }

        [JsonPropertyName("media_connected")]
        public bool MediaConnected { get; set; }

        [JsonPropertyName("is_physical")]
        public bool IsPhysical { get; set; }

        [JsonPropertyName("is_primary")]
        public bool IsPrimary { get; set; }

        [JsonPropertyName("ipv4")]
        public string Ipv4 { get; set; } = string.Empty;

        [JsonPropertyName("link_speed_label")]
        public string LinkSpeedLabel { get; set; } = string.Empty;
    }

    internal sealed class NetworkStatusSnapshotDto
    {
        [JsonIgnore]
        public bool? AirplaneModeEnabled { get; set; }

        [JsonPropertyName("kind")]
        public byte Kind { get; set; }

        [JsonPropertyName("has_internet")]
        public bool HasInternet { get; set; }

        [JsonPropertyName("signal_bars")]
        public byte SignalBars { get; set; }

        [JsonPropertyName("wifi_signal_percent")]
        public byte WifiSignalPercent { get; set; }

        [JsonPropertyName("primary_title")]
        public string PrimaryTitle { get; set; } = string.Empty;

        [JsonPropertyName("adapter_friendly_name")]
        public string AdapterFriendlyName { get; set; } = string.Empty;

        [JsonPropertyName("adapter_description")]
        public string AdapterDescription { get; set; } = string.Empty;

        [JsonPropertyName("if_index")]
        public uint IfIndex { get; set; }

        [JsonPropertyName("ssid")]
        public string Ssid { get; set; } = string.Empty;

        [JsonPropertyName("link_speed_label")]
        public string LinkSpeedLabel { get; set; } = string.Empty;

        [JsonPropertyName("ipv4")]
        public string Ipv4 { get; set; } = string.Empty;

        [JsonPropertyName("ipv4_cidr")]
        public string Ipv4Cidr { get; set; } = string.Empty;

        [JsonPropertyName("ipv6")]
        public string Ipv6 { get; set; } = string.Empty;

        [JsonPropertyName("gateway")]
        public string Gateway { get; set; } = string.Empty;

        [JsonPropertyName("dns_summary")]
        public string DnsSummary { get; set; } = string.Empty;

        [JsonPropertyName("active_dns_preset")]
        public byte ActiveDnsPreset { get; set; }

        [JsonPropertyName("mac_address")]
        public string MacAddress { get; set; } = string.Empty;

        [JsonPropertyName("proxy_enabled")]
        public bool ProxyEnabled { get; set; }

        [JsonPropertyName("proxy_server")]
        public string ProxyServer { get; set; } = string.Empty;

        [JsonPropertyName("has_wifi_hardware")]
        public bool HasWifiHardware { get; set; }

        [JsonPropertyName("wifi_enabled")]
        public bool WifiEnabled { get; set; }

        [JsonPropertyName("has_ethernet_hardware")]
        public bool HasEthernetHardware { get; set; }

        [JsonPropertyName("adapters")]
        public List<NetworkAdapterDto> Adapters { get; set; } = [];

        [JsonPropertyName("wifi_networks")]
        public List<WifiNetworkDto> WifiNetworks { get; set; } = [];
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_network_query_status(
        uint flags,
        VnNetworkHeaderPod* outHeader,
        VnOwnedBytes* outPayload);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_network_execute_action(
        uint action,
        byte* argUtf8,
        uint argLen,
        VnOwnedBytes* outResultUtf8);

    internal static bool TryQueryHeader(out VnNetworkHeaderPod header, out string primaryTitle)
    {
        header = default;
        primaryTitle = string.Empty;
        try
        {
            VnNetworkHeaderPod pod = default;
            VnOwnedBytes owned = default;
            int rc = vn_network_query_status(QueryFlagHeaderOnly, &pod, &owned);
            if (rc != (int)NativeStatus.Ok)
            {
                return false;
            }

            header = pod;
            primaryTitle = M05Native.CopyOwnedUtf8AndFree(ref owned);
            return true;
        }
        catch (DllNotFoundException)
        {
            return false;
        }
        catch (EntryPointNotFoundException)
        {
            return false;
        }
    }

    internal static NetworkStatusSnapshotDto QueryFullSnapshot()
    {
        try
        {
            VnNetworkHeaderPod pod = default;
            VnOwnedBytes owned = default;
            int rc = vn_network_query_status(QueryFlagFullJson, &pod, &owned);
            if (rc != (int)NativeStatus.Ok)
            {
                return new NetworkStatusSnapshotDto();
            }

            string json = M05Native.CopyOwnedUtf8AndFree(ref owned);
            if (string.IsNullOrWhiteSpace(json))
            {
                return new NetworkStatusSnapshotDto();
            }

            return JsonSerializer.Deserialize<NetworkStatusSnapshotDto>(json) ?? new NetworkStatusSnapshotDto();
        }
        catch (DllNotFoundException)
        {
            return new NetworkStatusSnapshotDto();
        }
        catch (EntryPointNotFoundException)
        {
            return new NetworkStatusSnapshotDto();
        }
        catch (JsonException)
        {
            return new NetworkStatusSnapshotDto();
        }
    }

    internal static bool TryExecuteAction(uint action, string? argument, out string result)
    {
        result = string.Empty;
        try
        {
            (bool ok, string payload) = M05Native.WithUtf8(
                argument,
                utf8 =>
                {
                    VnOwnedBytes owned = default;
                    int rc;
                    fixed (byte* pArg = utf8)
                    {
                        rc = vn_network_execute_action(action, pArg, (uint)utf8.Length, &owned);
                    }

                    if (rc != (int)NativeStatus.Ok)
                    {
                        return (false, string.Empty);
                    }

                    return (true, M05Native.CopyOwnedUtf8AndFree(ref owned));
                });
            result = payload;
            return ok;
        }
        catch (DllNotFoundException)
        {
            return false;
        }
        catch (EntryPointNotFoundException)
        {
            return false;
        }
    }
}
