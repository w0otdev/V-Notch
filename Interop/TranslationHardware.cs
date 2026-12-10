using VNotch.Interop;

namespace VNotch.Services.Translation;

internal sealed unsafe record TranslationHardware(double RamGiB, double VramGiB, int LogicalProcessors, string GpuName)
{
    private const double BytesPerGiB = 1073741824d;

    internal static TranslationHardware Detect()
    {
        double ram = 0;
        _ = M11Native.vn_transhardware_detect_ram_gib_v2(&ram);
        var gpu = GpuMonitorService.Instance.GetGpuInfo();
        return new(ram, gpu.DedicatedVramBytes / BytesPerGiB, Environment.ProcessorCount, gpu.GpuName);
    }

    internal bool Fits(TranslationModelProfile model)
    {
        byte fits = 0;
        return M11Native.vn_transhardware_fits_v2(RamGiB, model.MinimumRamGiB, &fits) == 0 && fits != 0;
    }

    internal TranslationModelProfile? Recommended()
    {
        var req = new M11Native.VnHardwareRecommendReq
        {
            RamGiB = RamGiB,
            VramGiB = VramGiB,
            LogicalProcessors = LogicalProcessors,
            Reserved = 0,
        };
        VnOwnedBytes owned = default;
        if (M11Native.vn_transhardware_recommended_id_v2(&req, &owned) != 0)
        {
            owned.Free();
            return null;
        }

        string id = M11Native.CopyOwnedUtf8AndFree(ref owned);
        return string.IsNullOrEmpty(id) ? null : TranslationModelCatalog.Find(id);
    }
}
