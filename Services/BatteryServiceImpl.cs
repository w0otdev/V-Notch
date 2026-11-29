using System.Runtime.InteropServices;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public sealed partial class BatteryServiceImpl : IBatteryService, IDisposable
{
    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct SystemPowerStatus
    {
        public byte ACLineStatus;
        public byte BatteryFlag;
        public byte BatteryLifePercent;
        public byte SystemStatusFlag;
        public int BatteryLifeTime;
        public int BatteryFullLifeTime;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct SystemBatteryState
    {
        [MarshalAs(UnmanagedType.U1)]
        public bool AcOnLine;
        [MarshalAs(UnmanagedType.U1)]
        public bool BatteryPresent;
        [MarshalAs(UnmanagedType.U1)]
        public bool Charging;
        [MarshalAs(UnmanagedType.U1)]
        public bool Discharging;
        public byte Spare1_0;
        public byte Spare1_1;
        public byte Spare1_2;
        public byte Spare1_3;
        public uint MaxCapacity;
        public uint RemainingCapacity;
        public int Rate;
        public uint EstimatedTime;
        public uint DefaultAlert1;
        public uint DefaultAlert2;
    }

    private readonly PowerBtMonitorHandle _handle = PowerBtMonitorHandle.Create();

    public BatteryInfo GetBatteryInfo()
    {
        M05Native.VnBatterySnapshotPod pod = _handle.QueryBattery(string.Empty, out _);
        var info = new BatteryInfo { DeviceId = NotchSettings.SystemBatteryDeviceId };
        CopyToBatteryInfo(in pod, info);
        return info;
    }

    public async Task<BatteryInfo> GetBatteryInfoAsync(string deviceId)
    {
        if (string.IsNullOrEmpty(deviceId))
        {
            return GetBatteryInfo();
        }

        if (deviceId == NotchSettings.AutoBluetoothBatteryDeviceId)
        {
            IReadOnlyList<BatteryDevice> devices = await BluetoothBatteryService.Instance.GetDevicesAsync().ConfigureAwait(false);
            return SelectSource(GetBatteryInfo(), deviceId, devices);
        }

        return await Task.Run(() =>
        {
            _ = _handle.TryRefreshDevices(forceRefresh: false, out _);
            M05Native.VnBatterySnapshotPod pod = _handle.QueryBattery(deviceId, out string deviceName);
            var info = new BatteryInfo
            {
                DeviceId = deviceId,
                DeviceName = deviceName,
            };
            CopyToBatteryInfo(in pod, info);
            return info;
        }).ConfigureAwait(false);
    }

    internal static BatteryInfo SelectSource(
        BatteryInfo system,
        string deviceId,
        IReadOnlyList<BatteryDevice> devices)
    {
        if (string.IsNullOrEmpty(deviceId))
        {
            return system;
        }

        bool automatic = deviceId == NotchSettings.AutoBluetoothBatteryDeviceId;
        BatteryDevice? device = automatic
            ? devices.FirstOrDefault(candidate => candidate.HasReading)
            : devices.FirstOrDefault(candidate => string.Equals(candidate.Id, deviceId, StringComparison.OrdinalIgnoreCase));
        if (automatic && device == null)
        {
            return system;
        }

        return new BatteryInfo
        {
            DeviceId = device?.Id ?? deviceId,
            DeviceName = device?.Name ?? deviceId,
            Percentage = device?.HasReading == true ? device.Percentage : -1,
            HasBattery = device?.HasReading == true,
            IsBatterySaver = system.IsBatterySaver,
        };
    }

    internal static void ApplySystemPowerStatus(BatteryInfo info, SystemPowerStatus status)
    {
        var podIn = new M05Native.VnSystemPowerStatusPod
        {
            AcLineStatus = status.ACLineStatus,
            BatteryFlag = status.BatteryFlag,
            BatteryLifePercent = status.BatteryLifePercent,
            SystemStatusFlag = status.SystemStatusFlag,
            BatteryLifeTime = status.BatteryLifeTime,
            BatteryFullLifeTime = status.BatteryFullLifeTime,
        };
        M05Native.VnBatterySnapshotPod snap = CopyFromBatteryInfo(info);
        M05Native.ApplySystemPowerStatus(in podIn, ref snap);
        CopyToBatteryInfo(in snap, info);
    }

    internal static void ApplyNtBatteryState(BatteryInfo info, SystemBatteryState state)
    {
        var podIn = new M05Native.VnNtBatteryStatePod
        {
            AcOnLine = state.AcOnLine ? (byte)1 : (byte)0,
            BatteryPresent = state.BatteryPresent ? (byte)1 : (byte)0,
            Charging = state.Charging ? (byte)1 : (byte)0,
            MaxCapacity = state.MaxCapacity,
            RemainingCapacity = state.RemainingCapacity,
            Rate = state.Rate,
            EstimatedTime = state.EstimatedTime,
        };
        M05Native.VnBatterySnapshotPod snap = CopyFromBatteryInfo(info);
        M05Native.ApplyNtBatteryState(in podIn, ref snap);
        CopyToBatteryInfo(in snap, info);
    }

    public void Dispose() => _handle.Dispose();

    private static M05Native.VnBatterySnapshotPod CopyFromBatteryInfo(BatteryInfo info) =>
        new()
        {
            Percentage = info.Percentage,
            IsCharging = info.IsCharging ? (byte)1 : (byte)0,
            IsPluggedIn = info.IsPluggedIn ? (byte)1 : (byte)0,
            IsBatterySaver = info.IsBatterySaver ? (byte)1 : (byte)0,
            HasBattery = info.HasBattery ? (byte)1 : (byte)0,
            RemainingMinutes = info.RemainingMinutes,
            PowerWatts = info.PowerWatts,
            HasPowerRate = info.HasPowerRate ? (byte)1 : (byte)0,
        };

    private static void CopyToBatteryInfo(in M05Native.VnBatterySnapshotPod state, BatteryInfo info)
    {
        info.Percentage = state.Percentage;
        info.IsCharging = state.IsCharging != 0;
        info.IsPluggedIn = state.IsPluggedIn != 0;
        info.IsBatterySaver = state.IsBatterySaver != 0;
        info.HasBattery = state.HasBattery != 0;
        info.RemainingMinutes = state.RemainingMinutes;
        info.PowerWatts = state.PowerWatts;
        info.HasPowerRate = state.HasPowerRate != 0;
    }
}
