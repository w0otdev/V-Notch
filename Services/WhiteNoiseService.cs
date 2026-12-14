using System.IO;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin facade over the native procedural noise generator (<see cref="NoisePlayerHandle"/>).
/// Preferences, state machine, and waveOut streaming run in <c>vnotch_rust.dll</c>.
/// </summary>
internal static class WhiteNoiseService
{
    internal sealed record Sound(int Kind, string LocKey);

    internal static readonly IReadOnlyList<Sound> Catalog =
    [
        new(0, "whitenoise.white"),
        new(1, "whitenoise.pink"),
        new(2, "whitenoise.brown"),
        new(3, "whitenoise.fan"),
        new(4, "whitenoise.rain"),
        new(5, "whitenoise.ocean"),
        new(6, "whitenoise.wind"),
        new(7, "whitenoise.brook"),
    ];

    internal const float DefaultVolume = 0.3f;
    private const int NoneKind = -1;
    private const int FailurePollIntervalMs = 500;
    private const string NoiseFailedEventKind = "audioNoisePlaybackFailed";

    private static readonly object Sync = new();
    private static ShellEventsSafeHandle? _events;
    private static NoisePlayerHandle? _handle;
    private static M07Native.VnNoiseStatePod _state;
    private static int _testPlayingKind = int.MinValue;
    private static CancellationTokenSource? _watcherCts;

    static WhiteNoiseService()
    {
        lock (Sync)
        {
            _state = new M07Native.VnNoiseStatePod
            {
                PlayingKind = NoneKind,
                FailedKind = NoneKind,
                Volume = DefaultVolume,
            };
        }
    }

    internal static event Action? StateChanged;

    internal static Action<Action>? CallbackMarshaler { get; set; }

    internal static int PlayingKind
    {
        get
        {
            int testKind = Volatile.Read(ref _testPlayingKind);
            return testKind != int.MinValue ? testKind : Volatile.Read(ref _state.PlayingKind);
        }
    }

    internal static bool IsPlaying => PlayingKind >= 0;

    internal static Sound? CurrentKind =>
        PlayingKind is int kind and >= 0 && kind < Catalog.Count
            ? Catalog[kind]
            : null;

    internal static float Volume
    {
        get
        {
            lock (Sync)
            {
                _ = EnsureSessionLocked();
                return _state.Volume;
            }
        }
        set
        {
            lock (Sync)
            {
                NoisePlayerHandle handle = EnsureSessionLocked();
                _state = handle.SendCommand(M07Native.NoiseOpSetVolume, value: value);
            }

            StateChanged?.Invoke();
        }
    }

    internal static bool Muted
    {
        get
        {
            lock (Sync)
            {
                _ = EnsureSessionLocked();
                return _state.Muted != 0;
            }
        }
        set
        {
            lock (Sync)
            {
                NoisePlayerHandle handle = EnsureSessionLocked();
                if ((_state.Muted != 0) == value)
                {
                    return;
                }

                _state = handle.SendCommand(M07Native.NoiseOpSetMuted, flag: value);
            }

            StateChanged?.Invoke();
        }
    }

    /// <summary>When enabled, noise fades out by itself once the countdown timer finishes.</summary>
    internal static bool SyncWithTimer
    {
        get
        {
            lock (Sync)
            {
                _ = EnsureSessionLocked();
                return _state.SyncWithTimer != 0;
            }
        }
        set
        {
            lock (Sync)
            {
                NoisePlayerHandle handle = EnsureSessionLocked();
                if ((_state.SyncWithTimer != 0) == value)
                {
                    return;
                }

                _state = handle.SendCommand(M07Native.NoiseOpSetSyncWithTimer, flag: value);
            }

            StateChanged?.Invoke();
        }
    }

    internal static void Play(int kind)
    {
        if (kind < 0 || kind >= Catalog.Count)
        {
            return;
        }

        lock (Sync)
        {
            Volatile.Write(ref _testPlayingKind, int.MinValue);
            NoisePlayerHandle handle = EnsureSessionLocked();
            _state = handle.SendCommand(M07Native.NoiseOpPlay, kind: kind);
            DrainFailureEventsLocked();
            if (_state.PlayingKind >= 0)
            {
                StartFailureWatcherLocked();
            }
        }

        StateChanged?.Invoke();
    }

    internal static void Toggle(Sound sound)
    {
        if (sound.Kind < 0 || sound.Kind >= Catalog.Count)
        {
            return;
        }

        bool isPlayingThis;
        lock (Sync)
        {
            Volatile.Write(ref _testPlayingKind, int.MinValue);
            NoisePlayerHandle handle = EnsureSessionLocked();
            _state = handle.SendCommand(M07Native.NoiseOpToggle, kind: sound.Kind);
            DrainFailureEventsLocked();
            isPlayingThis = _state.PlayingKind >= 0;
            if (isPlayingThis)
            {
                StartFailureWatcherLocked();
            }
            else
            {
                StopFailureWatcherLocked();
            }
        }

        StateChanged?.Invoke();
    }

    internal static void Pause()
    {
        bool changed;
        lock (Sync)
        {
            Volatile.Write(ref _testPlayingKind, int.MinValue);
            if (_state.PlayingKind < 0)
            {
                return;
            }

            NoisePlayerHandle handle = EnsureSessionLocked();
            _state = handle.SendCommand(M07Native.NoiseOpPause);
            StopFailureWatcherLocked();
            changed = true;
        }

        if (changed)
        {
            StateChanged?.Invoke();
        }
    }

    /// <summary>Called when the countdown finishes. Fades noise out if sync is enabled.</summary>
    internal static void OnTimerCompleted()
    {
        bool wasPlaying;
        lock (Sync)
        {
            wasPlaying = _state.PlayingKind >= 0 && _state.SyncWithTimer != 0;
            if (!wasPlaying)
            {
                return;
            }

            NoisePlayerHandle handle = EnsureSessionLocked();
            _state = handle.SendCommand(M07Native.NoiseOpOnTimerCompleted);
            StopFailureWatcherLocked();
        }

        StateChanged?.Invoke();
    }

    internal static void Shutdown()
    {
        lock (Sync)
        {
            Volatile.Write(ref _testPlayingKind, int.MinValue);
            StopFailureWatcherLocked();
            _handle?.Dispose();
            _handle = null;
            _events?.Dispose();
            _events = null;
            _state.PlayingKind = NoneKind;
        }
    }

    internal static void HandleNativePlaybackFailed(int kind, int errorCode = -1)
    {
        bool shouldNotify;
        lock (Sync)
        {
            RuntimeLog.Log("WhiteNoise", $"Playback of kind {kind} stopped (native error {errorCode}).");
            _state.FailedKind = kind;
            if (Volatile.Read(ref _testPlayingKind) == kind)
            {
                Volatile.Write(ref _testPlayingKind, int.MinValue);
                _state.PlayingKind = NoneKind;
                shouldNotify = true;
            }
            else if (_state.PlayingKind == kind)
            {
                _state.PlayingKind = NoneKind;
                shouldNotify = true;
            }
            else
            {
                shouldNotify = false;
            }
        }

        if (shouldNotify)
        {
            MarshalToUi(() => StateChanged?.Invoke());
        }
    }

    internal static void HandleNativePlaybackFailed()
    {
        lock (Sync)
        {
            int testKind = Volatile.Read(ref _testPlayingKind);
            int previous = testKind != int.MinValue ? testKind : _state.PlayingKind;
            Volatile.Write(ref _testPlayingKind, int.MinValue);
            _state.PlayingKind = NoneKind;
            if (previous >= 0)
            {
                _state.FailedKind = previous;
                RuntimeLog.Log("WhiteNoise", $"Playback of kind {previous} stopped (native error -1).");
            }
        }

        MarshalToUi(() => StateChanged?.Invoke());
    }

    internal static void SetPlayingKindForTest(int kind) =>
        Volatile.Write(ref _testPlayingKind, kind >= 0 ? kind : int.MinValue);

    private static NoisePlayerHandle EnsureSessionLocked()
    {
        if (_handle is { IsClosed: false, IsInvalid: false })
        {
            return _handle;
        }

        _events?.Dispose();
        _events = ShellEventsSafeHandle.Create(0);
        string prefsDir = Path.Combine(AppPaths.LocalAppDataRoot, "WhiteNoise");
        _handle = NoisePlayerHandle.Create((long)_events.DangerousGetHandle(), prefsDir);
        _state = _handle.SendCommand(M07Native.NoiseOpGetState);
        return _handle;
    }

    private static void DrainFailureEventsLocked()
    {
        if (_events is null || _events.IsClosed || _events.IsInvalid)
        {
            return;
        }

        IReadOnlyList<ShellEventsSafeHandle.ShellEventDto> drained = _events.PollEvents();
        bool failed = false;
        for (int i = 0; i < drained.Count; i++)
        {
            if (string.Equals(drained[i].Kind, NoiseFailedEventKind, StringComparison.Ordinal))
            {
                RuntimeLog.Log("WhiteNoise", $"Playback stopped: {drained[i].Reason ?? "native error"}.");
                failed = true;
            }
        }

        if (failed && _handle is { IsClosed: false, IsInvalid: false })
        {
            _state = _handle.SendCommand(M07Native.NoiseOpGetState);
            if (_state.PlayingKind < 0)
            {
                StopFailureWatcherLocked();
            }
        }
    }

    private static void StartFailureWatcherLocked()
    {
        if (_watcherCts is not null)
        {
            return;
        }

        var cts = new CancellationTokenSource();
        _watcherCts = cts;
        _ = Task.Run(() => WatchFailureEventsAsync(cts));
    }

    private static void StopFailureWatcherLocked()
    {
        CancellationTokenSource? cts = _watcherCts;
        _watcherCts = null;
        if (cts is null)
        {
            return;
        }

        try
        {
            cts.Cancel();
        }
        catch (ObjectDisposedException)
        {
            // Already completed and disposed by WatchFailureEventsAsync.
        }
    }

    private static async Task WatchFailureEventsAsync(CancellationTokenSource cts)
    {
        CancellationToken token = cts.Token;
        try
        {
            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(FailurePollIntervalMs));
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                bool failed = false;
                lock (Sync)
                {
                    if (_handle is null || _handle.IsClosed || _handle.IsInvalid || _state.PlayingKind < 0)
                    {
                        StopFailureWatcherLocked();
                        return;
                    }

                    int prevPlaying = _state.PlayingKind;
                    DrainFailureEventsLocked();
                    failed = prevPlaying >= 0 && _state.PlayingKind < 0;
                }

                if (failed)
                {
                    MarshalToUi(() => StateChanged?.Invoke());
                    return;
                }
            }
        }
        catch (OperationCanceledException)
        {
            // Normal shutdown when playback stops or service shuts down.
        }
        catch (ObjectDisposedException)
        {
            // Normal shutdown if cancelled/disposed concurrently.
        }
        finally
        {
            cts.Dispose();
        }
    }

    private static void MarshalToUi(Action action)
    {
        if (CallbackMarshaler is { } marshaler)
        {
            marshaler(action);
            return;
        }

        if (System.Windows.Application.Current?.Dispatcher is { } dispatcher && !dispatcher.CheckAccess())
        {
            _ = dispatcher.BeginInvoke(action);
            return;
        }

        action();
    }
}
