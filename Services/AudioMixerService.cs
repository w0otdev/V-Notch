#pragma warning disable S2325 // Public service methods are invoked on the injected AudioMixerService instance
using System.Windows.Media;
using VNotch.Interop;
using VNotch.ViewModels;

namespace VNotch.Services;

public sealed class AudioSessionInfo
{
    public uint ProcessId { get; init; }
    public string DisplayName { get; init; } = "";
    public float Volume { get; set; }
    public bool IsMuted { get; set; }
    public bool IsSystemSounds { get; init; }
    public ImageSource? Icon { get; init; }
}

public sealed class AudioDeviceInfo
{
    public string Id { get; init; } = "";
    public string FriendlyName { get; init; } = "";
    public bool IsDefault { get; set; }
}

internal readonly record struct CachedSessionMetadata(
    string DisplayName,
    string? ExePath,
    ImageSource? Icon,
    bool IconResolved = false);

public sealed class AudioMixerService : IDisposable
{
    private const int MaxMetadataCacheSize = 128;
    private const float FallbackVolume = 0.5f;

    private readonly object _mixerGate = new();
    private readonly object _enumLock = new();
    private readonly object _metadataCacheLock = new();
    private readonly Dictionary<(uint Pid, string RawIdentifier), CachedSessionMetadata> _metadataCache = new();
    private AudioMixerHandle? _mixer;
    private int _disposed;

    private AudioMixerHandle Mixer
    {
        get
        {
            AudioMixerHandle? existing = Volatile.Read(ref _mixer);
            if (existing is not null)
            {
                return existing;
            }

            lock (_mixerGate)
            {
                ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
                return _mixer ??= AudioMixerHandle.Create(0);
            }
        }
    }

    internal int MetadataCacheCount
    {
        get
        {
            lock (_metadataCacheLock)
            {
                return _metadataCache.Count;
            }
        }
    }

    public static List<AudioDeviceInfo> EnumerateOutputDevices()
    {
        using AudioMixerHandle mixer = AudioMixerHandle.Create(0);
        return EnumerateDevicesCore(mixer, M07Native.FlowRender, "AUDIOMIXER-DEVICES");
    }

    public List<AudioSessionInfo> GetSessions(bool includeIcons) => ReadSessions(includeIcons);

    public bool SetSessionVolume(uint processId, float volume)
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return false;
        }

        M07Native.VnAudioMixerCommandResultPod res = Mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod
        {
            Op = M07Native.MixerOpSetSessionVolume,
            ProcessId = processId,
            Scalar = volume,
        });
        if (res.HResult >= 0)
        {
            return true;
        }

        RuntimeLog.Log("AUDIOMIXER-SETVOL", $"0x{res.HResult:X8}");
        return false;
    }

    public bool ToggleSessionMute(uint processId)
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return false;
        }

        M07Native.VnAudioMixerCommandResultPod res = Mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod
        {
            Op = M07Native.MixerOpToggleSessionMute,
            ProcessId = processId,
        });
        return res.HResult >= 0 && res.Muted != 0;
    }

    public List<AudioDeviceInfo> GetOutputDevices()
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return [];
        }

        lock (_enumLock)
        {
            return EnumerateDevicesCore(Mixer, M07Native.FlowRender, "AUDIOMIXER-DEVICES");
        }
    }

    public bool SetDefaultOutputDevice(string deviceId)
    {
        if (!SetDefaultEndpointInternal(deviceId))
        {
            return false;
        }

        InvalidateSessionsCache();
        return true;
    }

    public float GetCaptureVolume()
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return FallbackVolume;
        }

        M07Native.VnAudioMixerCommandResultPod res = Mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod
        {
            Op = M07Native.MixerOpGetCaptureVolume,
        });
        return res.HResult >= 0 ? Math.Clamp(res.Scalar, 0f, 1f) : FallbackVolume;
    }

    public bool SetCaptureVolume(float volume)
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return false;
        }

        M07Native.VnAudioMixerCommandResultPod res = Mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod
        {
            Op = M07Native.MixerOpSetCaptureVolume,
            Scalar = Math.Clamp(volume, 0f, 1f),
        });
        if (res.HResult >= 0)
        {
            return true;
        }

        InvalidateCaptureCache();
        return false;
    }

    public List<AudioDeviceInfo> GetInputDevices()
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return [];
        }

        lock (_enumLock)
        {
            return EnumerateDevicesCore(Mixer, M07Native.FlowCapture, "AUDIOMIXER-INDEVICES");
        }
    }

    public bool SetDefaultInputDevice(string deviceId)
    {
        if (!SetDefaultEndpointInternal(deviceId))
        {
            return false;
        }

        InvalidateCaptureCache();
        return true;
    }

    public void ReleaseSessionCache()
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return;
        }

        InvalidateSessionsCache();
        InvalidateCaptureCache();
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        AudioMixerHandle? mixer;
        lock (_mixerGate)
        {
            mixer = _mixer;
            _mixer = null;
        }

        if (mixer is { IsClosed: false, IsInvalid: false })
        {
            try
            {
                _ = mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod { Op = M07Native.MixerOpInvalidateSessions });
                _ = mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod { Op = M07Native.MixerOpInvalidateCapture });
            }
            catch (ObjectDisposedException)
            {
                // Ignore if handle was already closed concurrently.
            }
        }

        mixer?.Dispose();
        PruneMetadataCache(ReadOnlySpan<uint>.Empty);
    }

    internal AudioMixerSnapshot GetSnapshot(bool includeIcons, bool includeDevices, float? masterOverride = null)
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return new AudioMixerSnapshot { Master = masterOverride ?? FallbackVolume };
        }

        lock (_enumLock)
        {
            if (!Mixer.TryGetSnapshot(out M07Native.DecodedMixerSnapshot decoded, out int hresult))
            {
                RuntimeLog.Log("AUDIOMIXER", $"GetSessions error: 0x{hresult:X8}");
                return new AudioMixerSnapshot { Master = masterOverride ?? FallbackVolume };
            }

            List<AudioSessionInfo> sessions = MaterializeSessions(decoded.Sessions, includeIcons);
            return new AudioMixerSnapshot
            {
                Output = includeDevices ? decoded.Output : [],
                Input = includeDevices ? decoded.Input : [],
                Sessions = sessions,
                Master = masterOverride ?? decoded.Master,
                Capture = decoded.Capture,
            };
        }
    }

    internal List<AudioSessionInfo> ReadSessions(bool includeIcons = true)
    {
        if (Volatile.Read(ref _disposed) != 0)
        {
            return [];
        }

        lock (_enumLock)
        {
            if (!Mixer.TryGetSnapshot(out M07Native.DecodedMixerSnapshot decoded, out int hresult))
            {
                RuntimeLog.Log("AUDIOMIXER", $"GetSessions error: 0x{hresult:X8}");
                return [];
            }

            return MaterializeSessions(decoded.Sessions, includeIcons);
        }
    }

    internal List<AudioSessionInfo> ResolveSessionIcons(IReadOnlyList<AudioSessionInfo> sessions)
    {
        var result = new List<AudioSessionInfo>(sessions.Count);
        foreach (AudioSessionInfo session in sessions)
        {
            string? rawId = FindCachedRawIdentifier(session.ProcessId, session.DisplayName);
            ImageSource? icon = rawId == null
                ? session.Icon
                : GetOrResolveSessionMetadata(session.ProcessId, rawId, includeIcons: true).Icon;
            result.Add(new AudioSessionInfo
            {
                ProcessId = session.ProcessId,
                DisplayName = session.DisplayName,
                Volume = session.Volume,
                IsMuted = session.IsMuted,
                IsSystemSounds = session.IsSystemSounds,
                Icon = icon,
            });
        }

        return result;
    }

    internal CachedSessionMetadata GetOrResolveSessionMetadata(
        uint pid,
        string rawId,
        Func<uint, string, (string DisplayName, string? ExePath)>? nameResolver = null,
        Func<string, uint, ImageSource?>? iconResolver = null,
        bool includeIcons = true,
        CachedSessionMetadata? nativeMetadata = null)
    {
        string normalizedRawId = rawId ?? string.Empty;
        var key = (pid, normalizedRawId);

        lock (_metadataCacheLock)
        {
            bool found = _metadataCache.TryGetValue(key, out CachedSessionMetadata cached);
            if (found && (!includeIcons || cached.IconResolved))
            {
                return cached;
            }

            (string displayName, string? exePath) = ResolveMetadataTuple(
                found, cached, nativeMetadata, nameResolver, pid, normalizedRawId);
            ImageSource? icon = ResolveIcon(includeIcons, iconResolver, exePath, pid);

            if (!found && _metadataCache.Count >= MaxMetadataCacheSize)
            {
                EvictOneMetadataEntryLocked();
            }

            var resolved = new CachedSessionMetadata(displayName, exePath, icon, includeIcons);
            _metadataCache[key] = resolved;
            return resolved;
        }
    }

    internal void PruneMetadataCache(ReadOnlySpan<uint> activePids)
    {
        lock (_metadataCacheLock)
        {
            if (_metadataCache.Count == 0)
            {
                return;
            }

            if (activePids.IsEmpty)
            {
                _metadataCache.Clear();
                return;
            }

            List<(uint Pid, string RawIdentifier)>? toRemove = null;
            foreach ((uint Pid, string RawIdentifier) key in _metadataCache.Keys)
            {
                if (!ContainsPid(activePids, key.Pid))
                {
                    (toRemove ??= new List<(uint Pid, string RawIdentifier)>()).Add(key);
                }
            }

            if (toRemove is not null)
            {
                foreach ((uint Pid, string RawIdentifier) key in toRemove)
                {
                    _metadataCache.Remove(key);
                }
            }

            while (_metadataCache.Count > MaxMetadataCacheSize)
            {
                EvictOneMetadataEntryLocked();
            }
        }
    }

    private List<AudioSessionInfo> MaterializeSessions(
        List<M07Native.DecodedSessionEntry> entries,
        bool includeIcons)
    {
        var results = new List<AudioSessionInfo>(entries.Count);
        Span<uint> activePids = entries.Count <= 256 ? stackalloc uint[entries.Count] : new uint[entries.Count];

        for (int i = 0; i < entries.Count; i++)
        {
            M07Native.DecodedSessionEntry entry = entries[i];
            activePids[i] = entry.Session.ProcessId;
            if (entry.Session.IsSystemSounds || (!includeIcons && !string.IsNullOrEmpty(entry.Session.DisplayName)))
            {
                results.Add(entry.Session);
                continue;
            }

            CachedSessionMetadata metadata = GetOrResolveSessionMetadata(
                entry.Session.ProcessId,
                entry.RawIdentifier,
                includeIcons: includeIcons,
                nativeMetadata: new CachedSessionMetadata(entry.Session.DisplayName, entry.ExePath, null));

            results.Add(new AudioSessionInfo
            {
                ProcessId = entry.Session.ProcessId,
                DisplayName = metadata.DisplayName,
                Volume = entry.Session.Volume,
                IsMuted = entry.Session.IsMuted,
                IsSystemSounds = false,
                Icon = includeIcons ? metadata.Icon : null,
            });
        }

        PruneMetadataCache(activePids);
        return results;
    }

    private string? FindCachedRawIdentifier(uint processId, string displayName)
    {
        lock (_metadataCacheLock)
        {
            foreach (KeyValuePair<(uint Pid, string RawIdentifier), CachedSessionMetadata> entry in _metadataCache)
            {
                if (entry.Key.Pid == processId && entry.Value.DisplayName == displayName)
                {
                    return entry.Key.RawIdentifier;
                }
            }
        }

        return null;
    }

    private static (string DisplayName, string? ExePath) ResolveMetadataTuple(
        bool found,
        CachedSessionMetadata cached,
        CachedSessionMetadata? nativeMetadata,
        Func<uint, string, (string DisplayName, string? ExePath)>? nameResolver,
        uint pid,
        string rawId)
    {
        if (found)
        {
            return (cached.DisplayName, cached.ExePath);
        }

        if (nativeMetadata is { } native)
        {
            return (native.DisplayName, native.ExePath);
        }

        return nameResolver is not null ? nameResolver(pid, rawId) : (string.Empty, null);
    }

    private static ImageSource? ResolveIcon(
        bool includeIcons,
        Func<string, uint, ImageSource?>? iconResolver,
        string? exePath,
        uint pid)
    {
        if (!includeIcons)
        {
            return null;
        }

        if (iconResolver is not null)
        {
            try
            {
                return iconResolver(exePath ?? string.Empty, pid);
            }
            catch (Exception ex)
            {
                RuntimeLog.Debug("AUDIO-MIXER", $"Custom icon resolver failed for '{exePath}': {ex.GetType().Name}");
                return null;
            }
        }

        if (string.IsNullOrEmpty(exePath))
        {
            return null;
        }

        try
        {
            return FileIconProvider.GetAppIcon(exePath, small: true);
        }
        catch (Exception ex)
        {
            RuntimeLog.Debug("AUDIO-MIXER", $"File icon lookup failed for '{exePath}': {ex.GetType().Name}");
            return null;
        }
    }

    private void EvictOneMetadataEntryLocked()
    {
        foreach ((uint Pid, string RawIdentifier) existingKey in _metadataCache.Keys)
        {
            _metadataCache.Remove(existingKey);
            break;
        }
    }

    private static bool ContainsPid(ReadOnlySpan<uint> pids, uint target)
    {
        for (int i = 0; i < pids.Length; i++)
        {
            if (pids[i] == target)
            {
                return true;
            }
        }

        return false;
    }

    private static List<AudioDeviceInfo> EnumerateDevicesCore(AudioMixerHandle mixer, int flow, string logTag)
    {
        if (mixer.TryEnumerateDevices(flow, out List<AudioDeviceInfo> devices, out int hresult))
        {
            return devices;
        }

        RuntimeLog.Log(logTag, $"0x{hresult:X8}");
        return [];
    }

    private bool SetDefaultEndpointInternal(string deviceId)
    {
        if (Volatile.Read(ref _disposed) != 0 || string.IsNullOrWhiteSpace(deviceId))
        {
            return false;
        }

        try
        {
            bool ok = Mixer.SetDefaultEndpoint(deviceId, out M07Native.VnEndpointRolesHr rolesHr);
            if (!ok || rolesHr.MultimediaHr < 0)
            {
                RuntimeLog.Warn(
                    "AUDIOMIXER-SETDEFAULT",
                    $"SetDefaultEndpoint failed: console=0x{rolesHr.ConsoleHr:X8}, multimedia=0x{rolesHr.MultimediaHr:X8}, communications=0x{rolesHr.CommunicationsHr:X8}");
                return false;
            }

            if (rolesHr.ConsoleHr < 0 || rolesHr.CommunicationsHr < 0)
            {
                RuntimeLog.Warn(
                    "AUDIOMIXER-SETDEFAULT",
                    $"Default multimedia endpoint changed, but another role failed: console=0x{rolesHr.ConsoleHr:X8}, communications=0x{rolesHr.CommunicationsHr:X8}");
            }

            return true;
        }
        catch (Exception ex)
        {
            RuntimeLog.Log("AUDIOMIXER-SETDEFAULT", ex.Message);
            return false;
        }
    }

    private void InvalidateSessionsCache()
    {
        if (Volatile.Read(ref _mixer) is { IsClosed: false, IsInvalid: false } mixer)
        {
            try
            {
                _ = mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod { Op = M07Native.MixerOpInvalidateSessions });
            }
            catch (ObjectDisposedException)
            {
                // Ignore concurrent disposal.
            }
        }
    }

    private void InvalidateCaptureCache()
    {
        if (Volatile.Read(ref _mixer) is { IsClosed: false, IsInvalid: false } mixer)
        {
            try
            {
                _ = mixer.ExecuteCommand(new M07Native.VnAudioMixerCommandPod { Op = M07Native.MixerOpInvalidateCapture });
            }
            catch (ObjectDisposedException)
            {
                // Ignore concurrent disposal.
            }
        }
    }
}
