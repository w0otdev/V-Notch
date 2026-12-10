using System.Linq;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin facade over native Rust M10 <see cref="MediaVolumeHandle"/> per-application WASAPI volume router.
/// </summary>
public sealed class MediaSessionVolumeService : IDisposable
{
    private readonly MediaVolumeHandle _handle = MediaVolumeHandle.Create();
    private readonly Func<IReadOnlyCollection<uint>>? _overridePidsProvider;
    private volatile bool _disposed;

    public MediaSessionVolumeService()
        : this(overridePidsProvider: null)
    {
    }

    internal MediaSessionVolumeService(Func<IReadOnlyCollection<uint>>? overridePidsProvider)
    {
        _overridePidsProvider = overridePidsProvider;
    }

    public bool TryGetVolume(string sourceAppId, out float volume, out bool isMuted)
    {
        volume = 0f;
        isMuted = false;
        if (_disposed || string.IsNullOrWhiteSpace(sourceAppId))
        {
            return false;
        }

        var res = _handle.Command(MediaVolumeHandle.OpGet, sourceAppId, 0f, ResolveOverridePids());
        if (res.Succeeded == 0)
        {
            return false;
        }

        volume = res.Volume;
        isMuted = res.IsMuted != 0;
        return true;
    }

    public bool TrySetVolume(string sourceAppId, float volume)
    {
        if (_disposed || string.IsNullOrWhiteSpace(sourceAppId))
        {
            return false;
        }

        var res = _handle.Command(MediaVolumeHandle.OpSetVolume, sourceAppId, volume, ResolveOverridePids());
        return res.Succeeded != 0;
    }

    public bool TryToggleMute(string sourceAppId)
    {
        if (_disposed || string.IsNullOrWhiteSpace(sourceAppId))
        {
            return false;
        }

        var res = _handle.Command(MediaVolumeHandle.OpToggleMute, sourceAppId, 0f, ResolveOverridePids());
        return res.Succeeded != 0;
    }

    public void InvalidateVolumeSessionCache()
    {
        if (_disposed || _handle.IsClosed || _handle.IsInvalid)
        {
            return;
        }

        _ = _handle.Command(MediaVolumeHandle.OpInvalidate, null);
    }

    internal static HashSet<string> GetProcessNameCandidates(string sourceAppId) =>
        M10Native.GetVolumeProcessNameCandidates(sourceAppId);

    internal static HashSet<uint> GetProcessIds(string sourceAppId) =>
        M10Native.GetVolumeProcessIds(sourceAppId);

    private uint[] ResolveOverridePids()
    {
        IReadOnlyCollection<uint>? pids = _overridePidsProvider?.Invoke();
        return pids is { Count: > 0 } ? pids.ToArray() : [];
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _handle.Dispose();
    }
}
