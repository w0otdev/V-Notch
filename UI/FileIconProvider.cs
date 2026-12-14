using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Thin WPF <see cref="ImageSource"/> materializer backed by native Rust M04 256-slot icon cache and shell extractors.
/// </summary>
internal static class FileIconProvider
{
    private const int MaxCacheSlots = 256;
    private const int DirectDecodeMaxPixels = 48;
    private const long MaxDirectImageBytes = 32L * 1024 * 1024;
    private const int ThumbnailSize = 64;
    private const int FolderThumbnailSize = 128;

    private const uint KindFileInfo = 0;
    private const uint KindBaseIcon = 1;
    private const uint KindExtractIcon = 2;
    private const uint KindThumbnail = 3;
    private const uint SiigbfIconOnly = 0x0000_0004;

    private const uint CacheKeyFile = 0;
    private const uint CacheKeyAppSmall = 1;
    private const uint CacheKeyAppLarge = 2;
    private const uint CacheKeyExtSmall = 3;
    private const uint CacheKeyExtLarge = 4;

    private const uint ShgfiLargeIcon = 0x0000_0000;
    private const uint ShgfiSmallIcon = 0x0000_0001;
    private const uint ShgfiUseFileAttributes = 0x0000_0010;

    private static readonly object SlotGate = new();
    private static readonly ImageSource?[] Slots = new ImageSource?[MaxCacheSlots];

    public static void Invalidate(string filePath)
    {
        if (string.IsNullOrEmpty(filePath))
        {
            return;
        }

        Span<int> cleared = stackalloc int[3] { -1, -1, -1 };
        lock (SlotGate)
        {
            PlatformShellNative.IconCacheInvalidate(filePath, cleared);
            foreach (int slot in cleared)
            {
                if ((uint)slot < MaxCacheSlots)
                {
                    Slots[slot] = null;
                }
            }
        }
    }

    public static void ClearCache() => TrimCache(0);

    internal static void TrimCache(int maxEntries)
    {
        Span<ulong> mask = stackalloc ulong[4];
        lock (SlotGate)
        {
            PlatformShellNative.IconCacheTrim(Math.Max(0, maxEntries), mask);
            for (int i = 0; i < MaxCacheSlots; i++)
            {
                if ((mask[i >> 6] & (1UL << (i & 63))) == 0)
                {
                    Slots[i] = null;
                }
            }
        }
    }

    internal static bool TryGetCachedAppIcon(string exePath, bool small, out ImageSource? icon)
    {
        if (string.IsNullOrEmpty(exePath))
        {
            icon = null;
            return true;
        }

        return TryLookupSlot(small ? CacheKeyAppSmall : CacheKeyAppLarge, exePath, out icon);
    }

    internal static bool TryGetCachedExtensionIcon(string extension, bool small, out ImageSource? icon)
    {
        if (string.IsNullOrWhiteSpace(extension))
        {
            icon = null;
            return true;
        }

        return TryLookupSlot(small ? CacheKeyExtSmall : CacheKeyExtLarge, extension, out icon);
    }

    public static ImageSource? GetAppIcon(string exePath, bool small = true)
    {
        if (string.IsNullOrEmpty(exePath) || !PlatformShellNative.CanProbeLocalPath(exePath))
        {
            return null;
        }

        uint keyKind = small ? CacheKeyAppSmall : CacheKeyAppLarge;
        if (TryLookupSlot(keyKind, exePath, out ImageSource? cached))
        {
            return cached;
        }

        try
        {
            if (!File.Exists(exePath))
            {
                return StoreSlot(keyKind, exePath, null, cacheNegative: true);
            }

            ImageSource? icon = TryGetMscIcon(exePath, small)
                ?? TryGetShellFileIcon(exePath, small)
                ?? TryGetAssociatedIcon(exePath);
            return StoreSlot(keyKind, exePath, icon, cacheNegative: true);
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

        uint keyKind = small ? CacheKeyExtSmall : CacheKeyExtLarge;
        if (TryLookupSlot(keyKind, extension, out ImageSource? cached))
        {
            return cached;
        }

        try
        {
            string normalized = extension.StartsWith('.') ? extension : "." + extension;
            if (normalized.Length < 2
                || normalized.IndexOfAny(['\\', '/', ':', '\0']) >= 0
                || normalized.Contains("..", StringComparison.Ordinal))
            {
                return null;
            }

            uint flags = (small ? ShgfiSmallIcon : ShgfiLargeIcon) | ShgfiUseFileAttributes;
            ImageSource? icon = TryExtractNativeIcon(normalized, KindFileInfo, 0, flags);
            return StoreSlot(keyKind, extension, icon, cacheNegative: true);
        }
        catch (Exception)
        {
            return null;
        }
    }

    public static ImageSource? GetFileIcon(string filePath)
    {
        if (string.IsNullOrEmpty(filePath) || !PlatformShellNative.CanProbeLocalPath(filePath))
        {
            return null;
        }

        if (TryLookupSlot(CacheKeyFile, filePath, out ImageSource? cached))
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
            ImageSource? result = ResolveFileIcon(filePath, flags);
            return StoreSlot(CacheKeyFile, filePath, result, cacheNegative: false);
        }
        catch (Exception)
        {
            return null;
        }
    }

    internal static bool CanProbeLocalFilesystemPath(string? path) =>
        PlatformShellNative.CanProbeLocalPath(path);

    internal static ImageSource? TryGetMscIcon(string mscPath, bool small = false) =>
        PlatformShellNative.CanProbeLocalPath(mscPath)
            && PlatformShellNative.TryResolveMscIconTarget(mscPath, out string targetFile, out int iconIndex)
            ? TryExtractNativeIcon(targetFile, KindExtractIcon, iconIndex, small ? 1u : 0u)
            : null;

    private static ImageSource? ResolveFileIcon(string filePath, PlatformShellNative.VnFileIconExtensionFlagsV2 flags)
    {
        if (!PlatformShellNative.CanProbeLocalPath(filePath))
        {
            return null;
        }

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

    internal static ImageSource? GetRegisteredAppIcon(string? appId, int size)
    {
        if (string.IsNullOrWhiteSpace(appId)
            || appId.IndexOfAny(['\\', '/', ':', '\0']) >= 0
            || appId.Contains("..", StringComparison.Ordinal))
        {
            return null;
        }

        return TryExtractNativeIcon($@"shell:AppsFolder\{appId}", KindThumbnail, size, SiigbfIconOnly);
    }

    internal static ImageSource? GetEmbeddedAppIcon(string path) =>
        PlatformShellNative.CanProbeLocalPath(path)
            ? TryExtractNativeIcon(path, KindExtractIcon, 0, 0)
            : null;

    private static ImageSource? TryGetDirectImage(string filePath)
    {
        if (!PlatformShellNative.CanProbeLocalPath(filePath))
        {
            return null;
        }

        try
        {
            var fileInfo = new FileInfo(filePath);
            if (!fileInfo.Exists || fileInfo.Length <= 0 || fileInfo.Length > MaxDirectImageBytes)
            {
                return null;
            }

            using var stream = new FileStream(filePath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            if (stream.Length <= 0 || stream.Length > MaxDirectImageBytes)
            {
                return null;
            }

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
        if (!PlatformShellNative.CanProbeLocalPath(filePath))
        {
            return null;
        }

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
        if (!PlatformShellNative.CanProbeLocalPath(filePath))
        {
            return null;
        }

        try
        {
            uint flags = small ? ShgfiSmallIcon : ShgfiLargeIcon;
            var lnkFlags = PlatformShellNative.ClassifyFileIconExtension(Path.GetExtension(filePath));
            if (lnkFlags.IsLnk != 0)
            {
                ImageSource? baseSource = TryExtractNativeIcon(filePath, KindBaseIcon, small ? 1 : 0, 0);
                if (baseSource != null)
                {
                    return baseSource;
                }
            }

            ImageSource? directSource = TryExtractNativeIcon(filePath, KindFileInfo, 0, flags);
            if (directSource != null)
            {
                return directSource;
            }

            string ext = Path.GetExtension(filePath);
            return string.IsNullOrEmpty(ext)
                ? null
                : TryExtractNativeIcon(ext, KindFileInfo, 0, flags | ShgfiUseFileAttributes);
        }
        catch (Exception)
        {
            return null;
        }
    }

    private static ImageSource? TryExtractNativeIcon(string path, uint kind, int sizeOrIndex, uint flags) =>
        PlatformShellNative.TryCreateShellIconBitmap(path, kind, sizeOrIndex, flags);

    private static bool TryLookupSlot(uint keyKind, string raw, out ImageSource? icon)
    {
        lock (SlotGate)
        {
            int slot = PlatformShellNative.IconCacheOp(0, keyKind, raw);
            if ((uint)slot < MaxCacheSlots)
            {
                icon = Slots[slot];
                if (icon != null)
                {
                    return true;
                }
            }

            icon = null;
            return slot == -2;
        }
    }

    private static ImageSource? StoreSlot(uint keyKind, string raw, ImageSource? icon, bool cacheNegative)
    {
        if (icon == null && !cacheNegative)
        {
            return null;
        }

        lock (SlotGate)
        {
            int slot = PlatformShellNative.IconCacheOp(icon != null ? 1u : 2u, keyKind, raw);
            if ((uint)slot < MaxCacheSlots)
            {
                Slots[slot] = icon;
            }
        }

        return icon;
    }
}
