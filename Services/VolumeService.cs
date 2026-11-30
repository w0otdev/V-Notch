using System.Runtime.InteropServices;
using VNotch.Interop;

namespace VNotch.Services;

internal interface IVolumeEndpoint : IDisposable
{
    float Volume { get; set; }
    bool IsMuted { get; set; }
}

internal interface IVolumeEndpointSource : IDisposable
{
    event Action? DefaultDeviceChanged;
    IVolumeEndpoint OpenDefault();
}

public sealed class VolumeService : IVolumeService
{
    private const string LogCategory = "VOLUME";
    private const float FallbackVolume = 0.5f;

    private readonly object _sync = new();
    private readonly IVolumeEndpointSource _source;
    private IVolumeEndpoint? _endpoint;
    private int _deviceVersion;
    private int _endpointVersion;
    private bool _disposed;

    public VolumeService()
        : this(new CoreAudioVolumeEndpointSource())
    {
    }

    internal VolumeService(IVolumeEndpointSource source)
    {
        _source = source;
        _source.DefaultDeviceChanged += OnDefaultDeviceChanged;
        RefreshDefaultDevice();
    }

    public bool IsAvailable
    {
        get
        {
            lock (_sync)
            {
                return EnsureInitializedLocked();
            }
        }
    }

    public bool RefreshDefaultDevice()
    {
        lock (_sync)
        {
            return InitializeLocked();
        }
    }

    public float GetVolume()
    {
        lock (_sync)
        {
            if (!EnsureInitializedLocked())
            {
                return FallbackVolume;
            }

            try
            {
                return _endpoint!.Volume;
            }
            catch (Exception ex)
            {
                RuntimeLog.Log(LogCategory, $"GetVolume error: {ex.Message}");
                ReleaseEndpointLocked();
                return FallbackVolume;
            }
        }
    }

    public bool SetVolume(float volume)
    {
        lock (_sync)
        {
            if (!EnsureInitializedLocked())
            {
                return false;
            }

            try
            {
                _endpoint!.Volume = float.IsFinite(volume) ? Math.Clamp(volume, 0f, 1f) : 0f;
                return true;
            }
            catch (Exception ex)
            {
                RuntimeLog.Log(LogCategory, $"SetVolume error: {ex.Message}");
                ReleaseEndpointLocked();
                return false;
            }
        }
    }

    public bool GetMute()
    {
        lock (_sync)
        {
            if (!EnsureInitializedLocked())
            {
                return false;
            }

            try
            {
                return _endpoint!.IsMuted;
            }
            catch (Exception ex)
            {
                RuntimeLog.Error("VOLUME-GETMUTE", ex.ToString());
                ReleaseEndpointLocked();
                return false;
            }
        }
    }

    public void SetMute(bool mute)
    {
        lock (_sync)
        {
            if (!EnsureInitializedLocked())
            {
                return;
            }

            try
            {
                _endpoint!.IsMuted = mute;
            }
            catch (Exception ex)
            {
                RuntimeLog.Error("VOLUME-SETMUTE", ex.ToString());
                ReleaseEndpointLocked();
            }
        }
    }

    public void ToggleMute()
    {
        lock (_sync)
        {
            SetMute(!GetMute());
        }
    }

    public void Dispose()
    {
        lock (_sync)
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _source.DefaultDeviceChanged -= OnDefaultDeviceChanged;
            ReleaseEndpointLocked();
            _source.Dispose();
        }
    }

    private void OnDefaultDeviceChanged() => Interlocked.Increment(ref _deviceVersion);

    private bool InitializeLocked()
    {
        if (_disposed)
        {
            return false;
        }

        ReleaseEndpointLocked();
        int version = Volatile.Read(ref _deviceVersion);
        try
        {
            _endpoint = _source.OpenDefault();
            _endpointVersion = version;
            return true;
        }
        catch (Exception ex)
        {
            RuntimeLog.Log(LogCategory, $"Init error: {ex.Message}");
            return false;
        }
    }

    private bool EnsureInitializedLocked()
    {
        if (_disposed)
        {
            return false;
        }

        if (_source is CoreAudioVolumeEndpointSource nativeSource)
        {
            nativeSource.PollEndpointChanges();
        }

        return (_endpoint != null && _endpointVersion == Volatile.Read(ref _deviceVersion)) || InitializeLocked();
    }

    private void ReleaseEndpointLocked()
    {
        IVolumeEndpoint? endpoint = _endpoint;
        _endpoint = null;
        if (endpoint is null)
        {
            return;
        }

        try
        {
            endpoint.Dispose();
        }
        catch (Exception ex)
        {
            RuntimeLog.Log(LogCategory, $"Endpoint cleanup error: {ex.Message}");
        }
    }

    private sealed class CoreAudioVolumeEndpointSource : IVolumeEndpointSource
    {
        private const string EndpointChangedEventKind = "audioVolumeEndpointsChanged";

        private ShellEventsSafeHandle? _events;
        private VolumeSourceSafeHandle? _sourceHandle;
        private bool _disposed;

        public event Action? DefaultDeviceChanged;

        public IVolumeEndpoint OpenDefault()
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            _sourceHandle?.Dispose();
            _sourceHandle = null;

            _events ??= ShellEventsSafeHandle.Create(0);
            if (!VolumeSourceSafeHandle.TryCreate(
                (long)_events.DangerousGetHandle(),
                out VolumeSourceSafeHandle? created,
                out int createHr) || created is null)
            {
                Marshal.ThrowExceptionForHR(createHr < 0 ? createHr : M07Native.EFail);
                throw new COMException("Failed to create volume source.", M07Native.EFail);
            }

            if (!created.TryGetState(out _, out _, out int openHr))
            {
                created.Dispose();
                Marshal.ThrowExceptionForHR(openHr < 0 ? openHr : M07Native.EFail);
            }

            _sourceHandle = created;
            return new CoreAudioVolumeEndpoint(created);
        }

        internal void PollEndpointChanges()
        {
            if (_disposed || _events is null || _events.IsClosed || _events.IsInvalid)
            {
                return;
            }

            IReadOnlyList<ShellEventsSafeHandle.ShellEventDto> events = _events.PollEvents();
            for (int i = 0; i < events.Count; i++)
            {
                if (string.Equals(events[i].Kind, EndpointChangedEventKind, StringComparison.Ordinal))
                {
                    DefaultDeviceChanged?.Invoke();
                    return;
                }
            }
        }

        public void Dispose()
        {
            if (_disposed)
            {
                return;
            }

            _disposed = true;
            _sourceHandle?.Dispose();
            _sourceHandle = null;
            _events?.Dispose();
            _events = null;
        }
    }

    private sealed class CoreAudioVolumeEndpoint(VolumeSourceSafeHandle source) : IVolumeEndpoint
    {
        public float Volume
        {
            get
            {
                if (!source.TryGetState(out float scalar, out _, out int hr))
                {
                    Marshal.ThrowExceptionForHR(hr < 0 ? hr : M07Native.EFail);
                }

                return scalar;
            }
            set
            {
                if (!source.TryGetState(out _, out bool muted, out int getHr))
                {
                    Marshal.ThrowExceptionForHR(getHr < 0 ? getHr : M07Native.EFail);
                }

                if (!source.TrySetState(value, muted, out int setHr))
                {
                    Marshal.ThrowExceptionForHR(setHr < 0 ? setHr : M07Native.EFail);
                }
            }
        }

        public bool IsMuted
        {
            get
            {
                if (!source.TryGetState(out _, out bool muted, out int hr))
                {
                    Marshal.ThrowExceptionForHR(hr < 0 ? hr : M07Native.EFail);
                }

                return muted;
            }
            set
            {
                if (!source.TryGetState(out float scalar, out _, out int getHr))
                {
                    Marshal.ThrowExceptionForHR(getHr < 0 ? getHr : M07Native.EFail);
                }

                if (!source.TrySetState(scalar, value, out int setHr))
                {
                    Marshal.ThrowExceptionForHR(setHr < 0 ? setHr : M07Native.EFail);
                }
            }
        }

        public void Dispose()
        {
            // Lifetime of the underlying VolumeSourceSafeHandle is owned by CoreAudioVolumeEndpointSource.
        }
    }
}
