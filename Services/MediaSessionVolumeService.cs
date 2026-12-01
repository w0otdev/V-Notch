using VNotch.Interop;

namespace VNotch.Services;

public sealed class MediaSessionVolumeService : IDisposable
{

    private readonly Func<MediaAudioSessions> _getAudioSessions;
    private readonly Func<string, HashSet<uint>> _getProcessIds;
    private readonly Func<DateTime> _utcNow;

    public MediaSessionVolumeService() : this(WindowsMediaAudioSessions.ReadAllEndpoints, GetProcessIds, () => DateTime.UtcNow) { }

    internal MediaSessionVolumeService(Func<MediaAudioSessions> getAudioSessions,
        Func<string, HashSet<uint>> getProcessIds, Func<DateTime> utcNow)
    {
        _getAudioSessions = getAudioSessions;
        _getProcessIds = getProcessIds;
        _utcNow = utcNow;
    }

    private readonly object _volumeCacheLock = new();
    private string _lastMatchedSessionId = "";
    private uint _lastMatchedProcessId;
    private string _lastMatchedSourceAppId = "";
    private string _cachedProcessSourceAppId = "";
    private DateTime _cachedProcessIdsAtUtc = DateTime.MinValue;
    private HashSet<uint> _cachedProcessIds = [];
    private int _processCacheVersion;

    private IMediaAudioVolume? _cachedSimpleVolume;
    private string _cachedVolumeSourceAppId = "";
    private DateTime _cachedVolumeSessionAtUtc = DateTime.MinValue;
    private const double SessionCacheLifetimeMs = 3000;

    public bool TryGetVolume(string sourceAppId, out float volume, out bool isMuted)
    {
        float resolvedVolume = 0f;
        bool resolvedMuted = false;

        bool success = TryWithAudioSession(sourceAppId, session =>
        {
            using var simpleVolume = session.SimpleAudioVolume;
            resolvedVolume = Math.Clamp(simpleVolume.Volume, 0f, 1f);
            resolvedMuted = simpleVolume.Mute;
            return true;
        });

        volume = resolvedVolume;
        isMuted = resolvedMuted;
        return success;
    }

    public bool TrySetVolume(string sourceAppId, float volume)
    {
        float target = Math.Clamp(volume, 0f, 1f);

        lock (_volumeCacheLock)
        {
            if (_cachedSimpleVolume != null && !_cachedSimpleVolume.IsActive)
            {
                // Browser audio helpers can restart while the old COM volume still accepts writes.
                InvalidateVolumeSessionCacheLocked();
                _cachedProcessIdsAtUtc = DateTime.MinValue;
                _cachedProcessSourceAppId = "";
                _processCacheVersion++;
            }
            else if (_cachedSimpleVolume != null &&
                (!string.Equals(sourceAppId, _cachedVolumeSourceAppId, StringComparison.OrdinalIgnoreCase) ||
                 (_utcNow() - _cachedVolumeSessionAtUtc).TotalMilliseconds >= SessionCacheLifetimeMs))
            {
                InvalidateVolumeSessionCacheLocked();
            }

            if (_cachedSimpleVolume != null)
            {
                try
                {
                    _cachedSimpleVolume.Volume = target;
                    if (target > 0.001f && _cachedSimpleVolume.Mute)
                    {
                        _cachedSimpleVolume.Mute = false;
                    }
                    return true;
                }
                catch
                {
                    InvalidateVolumeSessionCacheLocked();
                }
            }
        }

        return TryWithAudioSession(sourceAppId, session =>
        {
            lock (_volumeCacheLock)
            {
                InvalidateVolumeSessionCacheLocked();
                var simpleVolume = session.SimpleAudioVolume;
                try
                {
                    simpleVolume.Volume = target;
                    if (target > 0.001f && simpleVolume.Mute)
                    {
                        simpleVolume.Mute = false;
                    }
                    _cachedSimpleVolume = simpleVolume;
                    _cachedVolumeSourceAppId = sourceAppId;
                    _cachedVolumeSessionAtUtc = _utcNow();
                    return true;
                }
                catch
                {
                    try { simpleVolume.Dispose(); }
                    catch (Exception disposeEx) { RuntimeLog.Debug("MEDIA-VOLUME", $"Ignored dispose failure after volume error: {disposeEx.Message}"); }
                    throw;
                }
            }
        });
    }

    public void InvalidateVolumeSessionCache()
    {
        lock (_volumeCacheLock)
        {
            InvalidateVolumeSessionCacheLocked();
        }
    }

    public void Dispose() => InvalidateVolumeSessionCache();

    private void InvalidateVolumeSessionCacheLocked()
    {
        if (_cachedSimpleVolume != null)
        {
            try
            {
                _cachedSimpleVolume.Dispose();
            }
            catch
            {
                // Ignore COM disposal errors if audio session is already invalid
            }
            _cachedSimpleVolume = null;
        }
        _cachedVolumeSourceAppId = "";
        _cachedVolumeSessionAtUtc = DateTime.MinValue;
    }

    public bool TryToggleMute(string sourceAppId)
    {
        InvalidateVolumeSessionCache();

        return TryWithAudioSession(sourceAppId, session =>
        {
            using var simpleVolume = session.SimpleAudioVolume;
            simpleVolume.Mute = !simpleVolume.Mute;
            return true;
        });
    }

    private bool TryWithAudioSession(string sourceAppId, Func<MediaAudioSessionSnapshot, bool> action)
    {
        if (string.IsNullOrWhiteSpace(sourceAppId))
            return false;

        try
        {
            using var snapshot = _getAudioSessions();
            var sessions = snapshot.Sessions;
            if (sessions == null || sessions.Count == 0)
                return false;

            var candidateProcessIds = GetCachedProcessIdsForSourceApp(sourceAppId);
            var targetSession = FindBestMatchingSession(sessions, sourceAppId, candidateProcessIds);

            if (targetSession == null)
                return false;

            uint matchedProcessId = targetSession.GetProcessID;
            string matchedSessionId = targetSession.GetSessionIdentifier ?? "";
            lock (_volumeCacheLock)
            {
                _lastMatchedSourceAppId = sourceAppId;
                _lastMatchedProcessId = matchedProcessId;
                _lastMatchedSessionId = matchedSessionId;
            }

            return action(targetSession);
        }
        catch
        {
            return false;
        }
    }

    private MediaAudioSessionSnapshot? FindBestMatchingSession(IReadOnlyList<MediaAudioSessionSnapshot> sessions, string sourceAppId, HashSet<uint> candidateProcessIds)
    {
        MediaAudioSessionSnapshot? targetSession = null;
        double bestScore = double.MinValue;

        for (int i = 0; i < sessions.Count; i++)
        {
            var session = sessions[i];
            if (session == null || session.IsSystemSoundsSession || session.State == 2)
                continue;

            double score = CalculateSessionScore(session, sourceAppId, candidateProcessIds);
            if (score > bestScore)
            {
                bestScore = score;
                targetSession = session;
            }
        }

        return targetSession;
    }

    internal double CalculateSessionScore(MediaAudioSessionSnapshot session, string sourceAppId, HashSet<uint> candidateProcessIds)
    {
        uint processId = session.GetProcessID;
        bool matchedByProcess = candidateProcessIds.Contains(processId);
        bool matchedByMetadata = SessionMatchesSourceAppId(session, sourceAppId);
        if (!matchedByProcess && !matchedByMetadata)
            return double.MinValue;

        string lastMatchedSourceAppId;
        uint lastMatchedProcessId;
        string lastMatchedSessionId;
        lock (_volumeCacheLock)
        {
            lastMatchedSourceAppId = _lastMatchedSourceAppId;
            lastMatchedProcessId = _lastMatchedProcessId;
            lastMatchedSessionId = _lastMatchedSessionId;
        }

        bool sourceMatchesLast = string.Equals(sourceAppId, lastMatchedSourceAppId, StringComparison.OrdinalIgnoreCase);
        bool sessionIdMatchesLast = string.Equals(session.GetSessionIdentifier, lastMatchedSessionId, StringComparison.OrdinalIgnoreCase);
        var req = new M10Native.VnVolumeSessionScoreReq
        {
            Pid = processId,
            LastPid = lastMatchedProcessId,
            State = session.State,
            ProcessMatch = matchedByProcess ? (byte)1 : (byte)0,
            MetadataMatch = matchedByMetadata ? (byte)1 : (byte)0,
            SameSource = sourceMatchesLast ? (byte)1 : (byte)0,
            SameSession = sessionIdMatchesLast ? (byte)1 : (byte)0,
        };
        double score = M10Native.ComputeVolumeSessionScore(in req);

        try
        {
            score += session.ReadPeak() * 100;
        }
        catch (Exception ex)
        {
            RuntimeLog.Log("VOLUME-SCORE", ex.Message);
        }

        return score;
    }

    internal static HashSet<string> GetProcessNameCandidates(string sourceAppId) =>
        M10Native.GetVolumeProcessNameCandidates(sourceAppId);

    internal HashSet<uint> GetCachedProcessIdsForSourceApp(string sourceAppId)
    {
        int versionBefore;
        lock (_volumeCacheLock)
        {
            if (string.Equals(sourceAppId, _cachedProcessSourceAppId, StringComparison.OrdinalIgnoreCase) &&
                (_utcNow() - _cachedProcessIdsAtUtc).TotalMilliseconds < 1200)
            {
                return _cachedProcessIds;
            }
            versionBefore = _processCacheVersion;
        }

        var resolved = _getProcessIds(sourceAppId);
        var snapshot = resolved is { Count: > 0 } ? new HashSet<uint>(resolved) : [];
        var fetchedAtUtc = _utcNow();

        lock (_volumeCacheLock)
        {
            if (_processCacheVersion == versionBefore)
            {
                _cachedProcessSourceAppId = sourceAppId;
                _cachedProcessIds = snapshot;
                _cachedProcessIdsAtUtc = fetchedAtUtc;
            }
            return snapshot;
        }
    }

    internal static HashSet<uint> GetProcessIds(string sourceAppId) =>
        M10Native.GetVolumeProcessIds(sourceAppId);

    private static bool SessionMatchesSourceAppId(MediaAudioSessionSnapshot session, string sourceAppId) =>
        M10Native.VolumeSessionMatchesSource(
            session.DisplayName,
            session.GetSessionIdentifier,
            session.GetSessionInstanceIdentifier,
            sourceAppId);
}
