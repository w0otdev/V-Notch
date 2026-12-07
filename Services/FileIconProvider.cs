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
                return null;
            }

            var icon = TryGetMscIcon(exePath, small) ?? TryGetShellFileIcon(exePath, small) ?? TryGetAssociatedIcon(exePath);
            return CacheAndReturn(key, icon);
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
            return CacheAndReturn(key, TryGetShellFileIcon(extension, small));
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

    private static ImageSource? TryExtractNativeIcon(string path, uint kind, int sizeOrIndex, uint flags)
    {
        if (!PlatformShellNative.TryGetShellIconBgra8(path, kind, sizeOrIndex, flags, out var header, out byte[]? pixels)
            || pixels == null
            || header.Width == 0
            || header.Height == 0
            || header.Stride == 0)
        {
            return null;
        }

        var source = BitmapSource.Create(
            checked((int)header.Width),
            checked((int)header.Height),
            96.0,
            96.0,
            PixelFormats.Bgra32,
            null,
            pixels,
            checked((int)header.Stride));
        source.Freeze();
        return source;
    }

    private static bool TryGetCached(string key, out ImageSource? icon)
    {
        if (_iconCache.TryGetValue(key, out var cached) && cached.Icon != null)
        {
            cached.LastAccess = Interlocked.Increment(ref _accessCounter);
            icon = cached.Icon;
            return true;
        }

        icon = null;
        return false;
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
        lock (_evictLock)
        {
            int count = _iconCache.Count;
            if (PlatformShellNative.vn_file_icon_compute_evict_count_v2(count, MaxCacheSize, out int removeCount) != 0
                || removeCount <= 0)
            {
                return;
            }

            var oldest = _iconCache
                .OrderBy(kvp => kvp.Value.LastAccess)
                .Take(removeCount)
                .Select(kvp => kvp.Key)
                .ToArray();

            foreach (string key in oldest)
            {
                _iconCache.TryRemove(key, out _);
            }
        }
    }
}
