using System.Collections.Concurrent;
using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Xml;
using VNotch.Interop;

namespace VNotch.Services;

internal static class FileIconProvider
{
    private const int MaxCacheSize = 256;
    private const long NegativeCacheTtlMs = 15_000;
    private const int MaxMscFileBytes = 1024 * 1024;
    private const int DirectDecodeMaxPixels = 48;
    private const int ThumbnailSize = 64;
    private const int FolderThumbnailSize = 128;

    private const uint KindFileInfo = 0;
    private const uint KindBaseIcon = 1;
    private const uint KindExtractIcon = 2;
    private const uint KindThumbnail = 3;

    private const uint ShgfiLargeIcon = 0x0000_0000;
    private const uint ShgfiSmallIcon = 0x0000_0001;
    private const uint ShgfiUseFileAttributes = 0x0000_0010;

    private sealed class CacheEntry
    {
        public ImageSource? Icon;
        public long LastAccess;
        public long NegativeUntilTick;
    }

    private static readonly ConcurrentDictionary<string, CacheEntry> _iconCache = new(StringComparer.OrdinalIgnoreCase);
    private static readonly object _evictLock = new();
    private static long _accessCounter;

    public static void Invalidate(string filePath)
    {
        if (string.IsNullOrEmpty(filePath))
        {
            return;
        }

        _iconCache.TryRemove(filePath, out _);
        _iconCache.TryRemove($"app:s:{filePath}", out _);
        _iconCache.TryRemove($"app:l:{filePath}", out _);
    }

    public static void ClearCache() => _iconCache.Clear();

    internal static void TrimCache(int maxEntries)
    {
        if (maxEntries <= 0)
        {
            _iconCache.Clear();
            return;
        }

        if (_iconCache.Count <= maxEntries)
        {
            return;
        }

        EvictToCount(maxEntries);
    }

    internal static bool TryGetCachedAppIcon(string exePath, bool small, out ImageSource? icon)
    {
        if (string.IsNullOrEmpty(exePath))
        {
            icon = null;
            return true;
        }

        return TryGetCached($"app:{(small ? "s" : "l")}:{exePath}", out icon);
    }

    internal static bool TryGetCachedExtensionIcon(string extension, bool small, out ImageSource? icon)
    {
        if (string.IsNullOrWhiteSpace(extension))
        {
            icon = null;
            return true;
        }

        string normalized = extension.StartsWith('.') ? extension : "." + extension;
        return TryGetCached($"ext:{(small ? "s" : "l")}:{normalized}", out icon);
    }

    public static ImageSource? GetAppIcon(string exePath, bool small = true)
    {
        if (string.IsNullOrEmpty(exePath))
        {
            return null;
        }

        string key = $"app:{(small ? "s" : "l")}:{exePath}";
        if (TryGetCached(key, out var cached))
        {
            return cached;
        }

        try
        {
            if (!File.Exists(exePath))
            {
                return CacheNegativeMiss(key);
            }

            var icon = TryGetMscIcon(exePath, small) ?? TryGetShellFileIcon(exePath, small) ?? TryGetAssociatedIcon(exePath);
            return icon != null ? CacheAndReturn(key, icon) : CacheNegativeMiss(key);
        }
        catch (Exception)
        {
            return null;
        }
    }

    public static ImageSource? GetExtensionIcon(string extension, bool small = false)
    {
        if (string.IsNullOrWhiteSpace(extension))
        {
            return null;
        }

        if (!extension.StartsWith('.'))
        {
            extension = "." + extension;
        }

        string key = $"ext:{(small ? "s" : "l")}:{extension}";
        if (TryGetCached(key, out var cached))
        {
            return cached;
        }

        try
        {
            var icon = TryGetShellFileIcon(extension, small);
            return icon != null ? CacheAndReturn(key, icon) : CacheNegativeMiss(key);
        }
        catch (Exception)
        {
            return null;
        }
    }

    public static ImageSource? GetFileIcon(string filePath)
    {
        if (TryGetCached(filePath, out var cached))
        {
            return cached;
        }

        try
        {
            if (!File.Exists(filePath) && !Directory.Exists(filePath))
            {
                return null;
            }

            var flags = PlatformShellNative.ClassifyFileIconExtension(Path.GetExtension(filePath));
            var result = ResolveFileIcon(filePath, flags);
            return CacheAndReturn(filePath, result);
        }
        catch (Exception)
        {
            return null;
        }
    }

    internal static bool CanProbeLocalFilesystemPath(string? path) =>
        PlatformShellNative.CanProbeLocalPath(path);

    internal static ImageSource? TryGetMscIcon(string mscPath, bool small = false)
    {
        if (!CanProbeLocalFilesystemPath(mscPath))
        {
            return null;
        }

        var extFlags = PlatformShellNative.ClassifyFileIconExtension(Path.GetExtension(mscPath));
        if (extFlags.IsMsc == 0)
        {
            return null;
        }

        try
        {
            if (!TryResolveMscTarget(mscPath, out string? file, out int index))
            {
                return null;
            }

            if (file == null || !File.Exists(file))
            {
                file = Path.Combine(Environment.SystemDirectory, "mmc.exe");
                index = 0;
                if (!CanProbeLocalFilesystemPath(file) || !File.Exists(file))
                {
                    return null;
                }
            }

            return TryExtractNativeIcon(file, KindExtractIcon, index, small ? 1u : 0u);
        }
        catch (Exception)
        {
            return null;
        }
    }

    private static bool TryResolveMscTarget(string mscPath, out string? file, out int index)
    {
        file = null;
        index = 0;
        var mscInfo = new FileInfo(mscPath);
        if (!mscInfo.Exists || mscInfo.Length <= 0 || mscInfo.Length > MaxMscFileBytes)
        {
            return false;
        }

        string xml = File.ReadAllText(mscPath);
        if (!IsSafeMscXml(xml))
        {
            return false;
        }

        if (!PlatformShellNative.TryParseMscIconXml(xml, out int parsedIdx, out string rawFile))
        {
            return true;
        }

        index = parsedIdx;
        file = Environment.ExpandEnvironmentVariables(rawFile.Trim());
        if (!CanProbeLocalFilesystemPath(file))
        {
            return false;
        }

        if (File.Exists(file))
        {
            return true;
        }

        string sysPath = Path.Combine(Environment.SystemDirectory, Path.GetFileName(file));
        if (!CanProbeLocalFilesystemPath(sysPath))
        {
            return false;
        }

        file = sysPath;
        return true;
    }

    private static bool IsSafeMscXml(string xml)
    {
        try
        {
            var settings = new XmlReaderSettings
            {
                DtdProcessing = DtdProcessing.Prohibit,
                XmlResolver = null,
                MaxCharactersInDocument = MaxMscFileBytes,
            };
            using var stringReader = new StringReader(xml);
            using var xmlReader = XmlReader.Create(stringReader, settings);
            while (xmlReader.Read()) { }
            return true;
        }
        catch (XmlException)
        {
            return false;
        }
    }

    private static ImageSource? ResolveFileIcon(string filePath, PlatformShellNative.VnFileIconExtensionFlagsV2 flags)
    {
        bool isImage = flags.IsImage != 0;
        bool isVideo = flags.IsVideo != 0;
        ImageSource? result = null;

        if (isImage || isVideo)
        {
            result ??= TryGetShellThumbnail(filePath, ThumbnailSize);
            if (result == null && isImage && flags.IsSvg == 0)
            {
                result = TryGetDirectImage(filePath);
            }
        }

        if (flags.IsExeOrLnk != 0)
        {
            result ??= TryGetShellFileIcon(filePath, small: false);
        }

        result ??= TryGetMscIcon(filePath, small: false);
        result ??= TryGetAssociatedIcon(filePath);
        return result ?? TryGetShellFileIcon(filePath, small: false);
    }

    private static ImageSource? TryGetShellThumbnail(string filePath, int size) =>
        TryExtractNativeIcon(filePath, KindThumbnail, size, 0);

    private static ImageSource? TryGetDirectImage(string filePath)
    {
        try
        {
            using var stream = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            var decoder = BitmapDecoder.Create(stream, BitmapCreateOptions.DelayCreation, BitmapCacheOption.None);
            var frame = decoder.Frames[0];
            int width = frame.PixelWidth;
            int height = frame.PixelHeight;
            stream.Position = 0;

            var bitmap = new BitmapImage();
            bitmap.BeginInit();
            bitmap.StreamSource = stream;
            if (height > width)
            {
                bitmap.DecodePixelHeight = Math.Min(DirectDecodeMaxPixels, height);
            }
            else
            {
                bitmap.DecodePixelWidth = Math.Min(DirectDecodeMaxPixels, width);
            }

            bitmap.CacheOption = BitmapCacheOption.OnLoad;
            bitmap.EndInit();
            bitmap.Freeze();
            return bitmap;
        }
        catch (Exception)
        {
            return null;
        }
    }

    private static ImageSource? TryGetAssociatedIcon(string filePath)
    {
        try
        {
            if (Directory.Exists(filePath))
            {
                return TryGetShellThumbnail(filePath, FolderThumbnailSize);
            }

            using var icon = System.Drawing.Icon.ExtractAssociatedIcon(filePath);
            if (icon == null)
            {
                return null;
            }

            var source = System.Windows.Interop.Imaging.CreateBitmapSourceFromHIcon(
                icon.Handle,
                System.Windows.Int32Rect.Empty,
                BitmapSizeOptions.FromEmptyOptions());
            source.Freeze();
            return source;
        }
        catch (Exception)
        {
            return null;
        }
    }

    private static ImageSource? TryGetShellFileIcon(string filePath, bool small = false)
    {
        try
        {
            uint flags = small ? ShgfiSmallIcon : ShgfiLargeIcon;
            var lnkFlags = PlatformShellNative.ClassifyFileIconExtension(Path.GetExtension(filePath));
            if (lnkFlags.IsLnk != 0)
            {
                var baseSource = TryExtractNativeIcon(filePath, KindBaseIcon, small ? 1 : 0, 0);
                if (baseSource != null)
                {
                    return baseSource;
                }
            }

            var directSource = TryExtractNativeIcon(filePath, KindFileInfo, 0, flags);
            if (directSource != null)
            {
                return directSource;
            }

            string ext = Path.GetExtension(filePath);
            if (string.IsNullOrEmpty(ext))
            {
                return null;
            }

            return TryExtractNativeIcon(ext, KindFileInfo, 0, flags | ShgfiUseFileAttributes);
        }
        catch (Exception)
        {
            return null;
        }
    }

    private static ImageSource? TryExtractNativeIcon(string path, uint kind, int sizeOrIndex, uint flags) =>
        PlatformShellNative.TryCreateShellIconBitmap(path, kind, sizeOrIndex, flags);

    private static bool TryGetCached(string key, out ImageSource? icon)
    {
        if (_iconCache.TryGetValue(key, out var cached))
        {
            if (cached.Icon != null)
            {
                cached.LastAccess = Interlocked.Increment(ref _accessCounter);
                icon = cached.Icon;
                return true;
            }

            if (Environment.TickCount64 < cached.NegativeUntilTick)
            {
                icon = null;
                return true;
            }

            _iconCache.TryRemove(key, out _);
        }

        icon = null;
        return false;
    }

    private static ImageSource? CacheNegativeMiss(string key)
    {
        if (_iconCache.Count >= MaxCacheSize)
        {
            EvictOldest();
        }

        _iconCache[key] = new CacheEntry
        {
            Icon = null,
            LastAccess = Interlocked.Increment(ref _accessCounter),
            NegativeUntilTick = Environment.TickCount64 + NegativeCacheTtlMs,
        };
        return null;
    }

    private static ImageSource? CacheAndReturn(string key, ImageSource? icon)
    {
        if (icon == null)
        {
            return null;
        }

        if (_iconCache.Count >= MaxCacheSize)
        {
            EvictOldest();
        }

        _iconCache[key] = new CacheEntry
        {
            Icon = icon,
            LastAccess = Interlocked.Increment(ref _accessCounter)
        };
        return icon;
    }

    private static void EvictOldest()
    {
        int count = _iconCache.Count;
        if (PlatformShellNative.vn_file_icon_compute_evict_count_v2(count, MaxCacheSize, out int removeCount) != 0
            || removeCount <= 0)
        {
            return;
        }

        EvictToCount(Math.Max(0, count - removeCount));
    }

    private static void EvictToCount(int targetCount)
    {
        lock (_evictLock)
        {
            int current = _iconCache.Count;
            int removeCount = current - targetCount;
            if (removeCount <= 0)
            {
                return;
            }

            long nowTick = Environment.TickCount64;
            var entries = new (long Score, string Key)[current];
            int idx = 0;
            foreach (var kvp in _iconCache)
            {
                if (idx >= entries.Length) break;
                bool expiredMiss = kvp.Value.Icon == null && nowTick >= kvp.Value.NegativeUntilTick;
                entries[idx++] = (expiredMiss ? long.MinValue : kvp.Value.LastAccess, kvp.Key);
            }

            Array.Sort(entries, 0, idx, Comparer<(long Score, string Key)>.Create(static (a, b) => a.Score.CompareTo(b.Score)));
            int limit = Math.Min(removeCount, idx);
            for (int i = 0; i < limit; i++)
            {
                _iconCache.TryRemove(entries[i].Key, out _);
            }
        }
    }
}
