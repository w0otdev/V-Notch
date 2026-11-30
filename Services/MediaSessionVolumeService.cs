using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;

namespace VNotch.Services;

public sealed partial class MediaSessionVolumeService : IDisposable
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
        double score = ComputeVolumeSessionScore(
            matchedByProcess,
            matchedByMetadata,
            sourceMatchesLast,
            processId,
            lastMatchedProcessId,
            sessionIdMatchesLast,
            session.State);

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

    private static readonly (string Token, string ProcessName)[] ProcessAliases =
    [
        ("spotify", "Spotify"),
        ("msedge", "msedge"),
        ("edge", "msedge"),
        ("chrome", "chrome"),
        ("chromium", "chromium"),
        ("firefox", "firefox"),
        ("opera", "opera"),
        ("brave", "brave"),
        ("vivaldi", "vivaldi"),
        ("coccoc", "browser"),
        ("arc", "arc"),
        ("sidekick", "sidekick"),
        ("zen", "zen"),
        ("floorp", "floorp"),
        ("librewolf", "librewolf"),
        ("waterfox", "waterfox"),
        ("mullvad", "mullvadbrowser"),
        ("thorium", "thorium"),
        ("applemusic", "AppleMusic"),
        ("apple music", "AppleMusic"),
    ];

    private static double ComputeVolumeSessionScore(
        bool processMatch,
        bool metadataMatch,
        bool sameSource,
        uint pid,
        uint lastPid,
        bool sameSession,
        int state)
    {
        if (state == 2 || (!processMatch && !metadataMatch))
        {
            return -1e300;
        }

        double score = 0;
        if (processMatch) score += 1000.0;
        if (metadataMatch) score += 200.0;
        if (sameSource)
        {
            if (pid != 0 && pid == lastPid) score += 300.0;
            if (sameSession) score += 400.0;
        }

        if (state == 1) score += 10_000.0;
        return score;
    }

    internal static HashSet<string> GetProcessNameCandidates(string sourceAppId)
    {
        var candidates = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        if (string.IsNullOrWhiteSpace(sourceAppId))
        {
            return candidates;
        }

        ExtractExeStemCandidates(sourceAppId, candidates);
        foreach ((string token, string procName) in ProcessAliases)
        {
            if (sourceAppId.Contains(token, StringComparison.OrdinalIgnoreCase))
            {
                candidates.Add(procName);
            }
        }

        if (candidates.Count == 0 && sourceAppId.All(IsExeNameChar))
        {
            candidates.Add(sourceAppId);
        }

        return candidates;
    }

    private static void ExtractExeStemCandidates(string sourceAppId, HashSet<string> candidates)
    {
        int searchFrom = 0;
        while (searchFrom < sourceAppId.Length)
        {
            int idx = sourceAppId.IndexOf(".exe", searchFrom, StringComparison.OrdinalIgnoreCase);
            if (idx < 0)
            {
                break;
            }

            int start = idx;
            while (start > 0 && IsExeNameChar(sourceAppId[start - 1]))
            {
                start--;
            }

            if (start < idx)
            {
                string stem = sourceAppId[start..idx].Trim();
                if (stem.Length > 0)
                {
                    candidates.Add(stem);
                }
            }

            searchFrom = idx + 4;
        }
    }

    private static bool IsExeNameChar(char c) =>
        char.IsAsciiLetterOrDigit(c) || c == '_' || c == '-';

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

    private const ushort VtLpwstr = 31;
    private const uint AppUserModelIdPropertyId = 5;
    private static readonly Guid AppUserModelPropertyFormat = new("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3");
    private static readonly Guid PropertyStoreInterfaceGuid = new("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99");

    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    private struct PropertyKey
    {
        public Guid Format;
        public uint Id;
    }

    [StructLayout(LayoutKind.Explicit, Size = 24)]
    private struct PropVariant
    {
        [FieldOffset(0)] public ushort Type;
        [FieldOffset(8)] public nint Pointer;
    }

    [LibraryImport("shell32.dll")]
    private static unsafe partial int SHGetPropertyStoreForWindow(nint hwnd, Guid* riid, nint* ppv);

    [LibraryImport("ole32.dll")]
    private static unsafe partial int PropVariantClear(PropVariant* pvar);

    internal static HashSet<uint> GetProcessIds(string sourceAppId)
    {
        var pids = new HashSet<uint>();
        if (string.IsNullOrWhiteSpace(sourceAppId))
        {
            return pids;
        }

        AddNamedCandidateProcessIds(sourceAppId, pids);
        AddWindowAumidProcessIds(sourceAppId.Trim(), pids);
        return pids;
    }

    private static void AddNamedCandidateProcessIds(string sourceAppId, HashSet<uint> pids)
    {
        foreach (string name in GetProcessNameCandidates(sourceAppId))
        {
            Process[] procs = [];
            try
            {
                procs = Process.GetProcessesByName(name);
                foreach (Process p in procs)
                {
                    if (p.Id > 0)
                    {
                        pids.Add((uint)p.Id);
                    }
                }
            }
            catch
            {
            }
            finally
            {
                foreach (Process p in procs)
                {
                    p.Dispose();
                }
            }
        }
    }

    private static void AddWindowAumidProcessIds(string appId, HashSet<uint> pids)
    {
        var ownerImages = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        Win32Interop.EnumWindows((hwnd, _) =>
        {
            if (!WindowMatchesAumid(hwnd, appId))
            {
                return true;
            }

            Win32Interop.GetWindowThreadProcessId(hwnd, out uint pid);
            if (pid == 0)
            {
                return true;
            }

            pids.Add(pid);
            string? path = TryGetProcessPath(pid);
            if (!string.IsNullOrEmpty(path))
            {
                ownerImages.Add(path);
            }

            return true;
        }, IntPtr.Zero);

        AddSiblingImageProcessIds(ownerImages, pids);
    }

    private static unsafe bool WindowMatchesAumid(nint hwnd, string expectedAppId)
    {
        Guid iid = PropertyStoreInterfaceGuid;
        nint storePtr = 0;
        if (SHGetPropertyStoreForWindow(hwnd, &iid, &storePtr) != 0 || storePtr == 0)
        {
            return false;
        }

        PropVariant value = default;
        try
        {
            void** vtable = *(void***)storePtr;
            var getValue = (delegate* unmanaged[Stdcall]<nint, PropertyKey*, PropVariant*, int>)vtable[5];
            var key = new PropertyKey { Format = AppUserModelPropertyFormat, Id = AppUserModelIdPropertyId };
            if (getValue(storePtr, &key, &value) != 0 || value.Type != VtLpwstr || value.Pointer == 0)
            {
                return false;
            }

            string? actual = Marshal.PtrToStringUni(value.Pointer);
            return string.Equals(actual, expectedAppId, StringComparison.OrdinalIgnoreCase);
        }
        finally
        {
            _ = PropVariantClear(&value);
            void** vtable = *(void***)storePtr;
            var release = (delegate* unmanaged[Stdcall]<nint, uint>)vtable[2];
            _ = release(storePtr);
        }
    }

    private static string? TryGetProcessPath(uint pid)
    {
        try
        {
            using Process p = Process.GetProcessById(checked((int)pid));
            return p.MainModule?.FileName;
        }
        catch
        {
            return null;
        }
    }

    private static void AddSiblingImageProcessIds(HashSet<string> ownerImages, HashSet<uint> pids)
    {
        foreach (string imagePath in ownerImages)
        {
            string exeName = Path.GetFileNameWithoutExtension(imagePath);
            if (string.IsNullOrEmpty(exeName))
            {
                continue;
            }

            Process[] procs = [];
            try
            {
                procs = Process.GetProcessesByName(exeName);
                foreach (Process p in procs)
                {
                    if (p.Id > 0 && string.Equals(p.MainModule?.FileName, imagePath, StringComparison.OrdinalIgnoreCase))
                    {
                        pids.Add((uint)p.Id);
                    }
                }
            }
            catch
            {
            }
            finally
            {
                foreach (Process p in procs)
                {
                    p.Dispose();
                }
            }
        }
    }

    private static bool SessionMatchesSourceAppId(MediaAudioSessionSnapshot session, string sourceAppId)
    {
        if (string.IsNullOrWhiteSpace(sourceAppId))
        {
            return false;
        }

        HashSet<string> candidates = GetProcessNameCandidates(sourceAppId);
        string disp = session.DisplayName ?? string.Empty;
        string sid = session.GetSessionIdentifier ?? string.Empty;
        string iid = session.GetSessionInstanceIdentifier ?? string.Empty;

        return ContainsSourceToken(disp, sourceAppId) ||
               candidates.Any(c => ContainsSourceToken(disp, c)) ||
               ContainsSourceToken(sid, sourceAppId) ||
               ContainsSourceToken(iid, sourceAppId) ||
               MatchesExecutable(sid, candidates) ||
               MatchesExecutable(iid, candidates);
    }

    private static bool ContainsSourceToken(string left, string right)
    {
        string l = left.Trim();
        string r = right.Trim();
        if (l.Length == 0 || r.Length == 0 || l.Length < r.Length)
        {
            return false;
        }

        for (int pos = 0; pos <= l.Length - r.Length; pos++)
        {
            if (pos > 0 && IsExeNameChar(l[pos - 1])) continue;
            int after = pos + r.Length;
            if (after < l.Length && (IsExeNameChar(l[after]) || l[after] == '.')) continue;
            if (string.Compare(l, pos, r, 0, r.Length, StringComparison.OrdinalIgnoreCase) == 0)
            {
                return true;
            }
        }

        return false;
    }

    private static bool MatchesExecutable(string metadata, HashSet<string> candidates)
    {
        foreach (string name in candidates)
        {
            if (name.Length == 0 || metadata.Length < name.Length + 4)
            {
                continue;
            }

            string target = name + ".exe";
            for (int pos = 0; pos <= metadata.Length - target.Length; pos++)
            {
                if (pos > 0 && IsExeNameChar(metadata[pos - 1])) continue;
                int after = pos + target.Length;
                if (after < metadata.Length && IsExeNameChar(metadata[after])) continue;
                if (string.Compare(metadata, pos, target, 0, target.Length, StringComparison.OrdinalIgnoreCase) == 0)
                {
                    return true;
                }
            }
        }

        return false;
    }
}
