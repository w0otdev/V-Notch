using System.IO;
using VNotch.Interop;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightSfxPlayer
{
    private const int MinClickIntervalMs = 220;
    private const double VolumeBoost = 1.35;

    private static readonly object Sync = new();
    private static SfxEngineHandle? _sharedEngine;
    private static bool _loaded;

    private string? _clickAudioPath;
    private long _lastPlayTick;

    public void PlayClick(double interactionSoundVolume)
    {
        if (interactionSoundVolume <= 0)
        {
            return;
        }

        long now = Environment.TickCount64;
        if (now - _lastPlayTick < MinClickIntervalMs)
        {
            return;
        }

        _lastPlayTick = now;

        try
        {
            lock (Sync)
            {
                SfxEngineHandle engine = EnsureEngineLocked();
                if (!_loaded)
                {
                    _clickAudioPath ??= ResolveClickAudioPath();
                    if (_clickAudioPath == null)
                    {
                        return;
                    }

                    if (engine.LoadSpotlight(_clickAudioPath, out _) != (int)NativeStatus.Ok)
                    {
                        return;
                    }

                    _loaded = true;
                }

                float scaledVolume = (float)Math.Clamp(interactionSoundVolume * VolumeBoost, 0.0, 1.0);
                _ = engine.PlaySpotlight(scaledVolume);
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("SPOTLIGHT-SFX", $"Spotlight click sound failed: {ex.Message}");
        }
    }

    public static void Stop()
    {
        lock (Sync)
        {
            _ = _sharedEngine?.StopSpotlight();
        }
    }

    public static void Shutdown()
    {
        lock (Sync)
        {
            _sharedEngine?.Dispose();
            _sharedEngine = null;
            _loaded = false;
        }
    }

    private static SfxEngineHandle EnsureEngineLocked()
    {
        if (_sharedEngine is { IsClosed: false, IsInvalid: false })
        {
            return _sharedEngine;
        }

        _sharedEngine?.Dispose();
        _sharedEngine = SfxEngineHandle.Create();
        _loaded = false;
        return _sharedEngine;
    }

    private static string? ResolveClickAudioPath()
    {
        string? directory = AppDomain.CurrentDomain.BaseDirectory;
        for (int depth = 0; depth < 6 && !string.IsNullOrEmpty(directory); depth++)
        {
            string m4a = Path.Combine(directory, "Assets", "SPL_CLICK_SFX.m4a");
            if (File.Exists(m4a))
            {
                return m4a;
            }

            string mp3 = Path.Combine(directory, "Assets", "SPL_CLICK_SFX.mp3");
            if (File.Exists(mp3))
            {
                return mp3;
            }

            directory = Directory.GetParent(directory)?.FullName;
        }

        return null;
    }
}
