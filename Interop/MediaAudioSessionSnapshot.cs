using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using VNotch.Interop;

namespace VNotch.Services;

internal interface IMediaAudioVolume : IDisposable
{
    float Volume { get; set; }
    bool Mute { get; set; }
    bool IsActive => true;
}

internal sealed record MediaAudioSessionSnapshot(
    uint GetProcessID, string? DisplayName, string? GetSessionIdentifier,
    string? GetSessionInstanceIdentifier, bool IsSystemSoundsSession,
    Func<float> ReadPeak, Func<IMediaAudioVolume> OpenVolume, int State = 1)
{
    internal IMediaAudioVolume SimpleAudioVolume => OpenVolume();
}

internal sealed class MediaAudioSessions(IReadOnlyList<MediaAudioSessionSnapshot> sessions, Action? dispose = null) : IDisposable
{
    internal IReadOnlyList<MediaAudioSessionSnapshot> Sessions { get; } = sessions;
    public void Dispose() => dispose?.Invoke();
}

// Session enumeration, peak meters and per-session volume live in Rust vnotch-ffi (m07/abi_v2.rs).
internal static unsafe partial class WindowsMediaAudioSessions
{
    private const int EFail = unchecked((int)0x80004005);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_sessions_open")]
    internal static partial int NativeOpen(out long snapshot, out int count, out int hresult);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_sessions_open_all")]
    private static partial int NativeOpenAll(out long snapshot, out int count, out int hresult);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_session_get_state")]
    private static partial int NativeGetState(long snapshot, int index, out int state);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_sessions_close")]
    internal static partial int NativeClose(long snapshot);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_session_get_info")]
    internal static partial int NativeGetInfo(long snapshot, int index, out uint processId, out byte isSystemSounds);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_session_get_string_v2")]
    private static partial int NativeGetStringV2(long snapshot, int index, int kind, out VnOwnedBytes outUtf8);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_session_read_peak")]
    private static partial int NativeReadPeak(SnapshotOwner snapshot, int index, out float peak);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_session_open_volume")]
    private static partial int NativeOpenOwnedVolume(SnapshotOwner snapshot, int index, out long volume);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_volume_get")]
    internal static partial int NativeVolumeGet(long volume, out float scalar, out byte muted, out int hresult);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_volume_set_volume")]
    private static partial int NativeVolumeSet(long volume, float scalar, out int hresult);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_volume_set_mute")]
    private static partial int NativeVolumeSetMute(long volume, byte muted, out int hresult);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_volume_close")]
    internal static partial int NativeVolumeClose(long volume);

    [LibraryImport(NativeAbi.RustLibraryName, EntryPoint = "vn_audio_volume_get_state")]
    private static partial int NativeVolumeGetState(long volume, out int state);

    private sealed class SnapshotOwner() : Microsoft.Win32.SafeHandles.SafeHandleZeroOrMinusOneIsInvalid(true)
    {
        internal static SnapshotOwner Create(long value)
        {
            var owner = new SnapshotOwner();
            owner.SetHandle((nint)value);
            return owner;
        }
        protected override bool ReleaseHandle() => NativeClose(handle.ToInt64()) == 0;
    }

    internal static MediaAudioSessions Read() => Read(false);

    internal static MediaAudioSessions ReadAllEndpoints() => Read(true);

    private static MediaAudioSessions Read(bool allEndpoints)
    {
        long snapshot;
        int count, hresult;
        int status = allEndpoints ? NativeOpenAll(out snapshot, out count, out hresult) : NativeOpen(out snapshot, out count, out hresult);
        if (status != 0)
            Marshal.ThrowExceptionForHR(hresult < 0 ? hresult : EFail);

        var owner = SnapshotOwner.Create(snapshot);
        try
        {
            var snapshots = new List<MediaAudioSessionSnapshot>(count);
            for (int i = 0; i < count; i++)
            {
                int index = i;
                if (NativeGetInfo(snapshot, index, out uint processId, out byte isSystemSounds) != 0) continue;
                if (NativeGetState(snapshot, index, out int state) != 0) continue;
                snapshots.Add(new(processId, ReadString(snapshot, index, 0), ReadString(snapshot, index, 1),
                    ReadString(snapshot, index, 2), isSystemSounds != 0,
                    () => NativeReadPeak(owner, index, out float peak) == 0 ? peak : 0f,
                    () => OpenVolume(owner, index), state));
            }

            return new MediaAudioSessions(snapshots, owner.Dispose);
        }
        catch
        {
            owner.Dispose();
            throw;
        }
    }

    internal static string ReadString(long snapshot, int index, int kind)
    {
        VnOwnedBytes owned = default;
        try
        {
            return NativeGetStringV2(snapshot, index, kind, out owned) == 0
                ? Encoding.UTF8.GetString(owned.AsSpan())
                : string.Empty;
        }
        finally
        {
            owned.Free();
        }
    }

    private static IMediaAudioVolume OpenVolume(SnapshotOwner snapshot, int index)
    {
        if (NativeOpenOwnedVolume(snapshot, index, out long volume) != 0) throw new InvalidOperationException("The audio session has no volume control.");
        return new VolumeLease(volume);
    }

    private sealed class VolumeLease(long handle) : IMediaAudioVolume
    {
        private long _handle = handle;

        ~VolumeLease() => Release();

        public bool IsActive => NativeVolumeGetState(Volatile.Read(ref _handle), out int state) == 0 && state == 1;

        public float Volume
        {
            get
            {
                if (NativeVolumeGet(Volatile.Read(ref _handle), out float scalar, out _, out int hr) != 0) Marshal.ThrowExceptionForHR(hr);
                return scalar;
            }
            set
            {
                if (NativeVolumeSet(Volatile.Read(ref _handle), value, out int hr) != 0) Marshal.ThrowExceptionForHR(hr);
            }
        }

        public bool Mute
        {
            get
            {
                if (NativeVolumeGet(Volatile.Read(ref _handle), out _, out byte muted, out int hr) != 0) Marshal.ThrowExceptionForHR(hr);
                return muted != 0;
            }
            set
            {
                if (NativeVolumeSetMute(Volatile.Read(ref _handle), value ? (byte)1 : (byte)0, out int hr) != 0) Marshal.ThrowExceptionForHR(hr);
            }
        }

        public void Dispose()
        {
            Release();
            GC.SuppressFinalize(this);
        }

        private void Release()
        {
            long h = Interlocked.Exchange(ref _handle, 0);
            if (h != 0) NativeVolumeClose(h);
        }
    }
}
