using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.WindowsRuntime;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Models;
using Windows.Storage.Streams;

namespace VNotch.Services;

public interface IMediaArtworkService
{
    Task<BitmapImage?> DownloadImageAsync(string url, CancellationToken ct = default);
    BitmapSource? CropToSquare(BitmapSource source, string mediaSource, bool forceCenterCrop = false);
    Task<BitmapImage?> ConvertToWpfBitmapAsync(IRandomAccessStreamWithContentType stream, CancellationToken ct = default);
    void ConfigureSmartCrop(bool enabled);

    SubjectBounds? GetDominantSubjectBounds(BitmapSource source);
    void TrimMemory(bool compactWorkingSet = true) { }
}

public sealed partial class MediaArtworkService : IMediaArtworkService, IDisposable
{

    private const string ArtworkLogTag = "ARTWORK";
    private const string CropPathLogTag = "CROP-PATH";
    private const long MaxArtworkDownloadSizeBytes = 8 * 1024 * 1024; // 8 MiB
    private const int MaxDecodePixelDimension = 512;
    private static readonly object DecodeCacheLock = new();
    private static readonly Dictionary<string, WeakReference<BitmapImage>> DecodedImages = new();
    // Keep the current artwork warm. History can be reclaimed while images still
    // owned by a media session or transition remain reusable through weak entries.
    private static BitmapImage? _recentDecodedImage;

    private readonly Func<string, CancellationToken, Task<byte[]>> _download;
    private readonly SmartThumbnailCropService _smartCrop;
    private bool _smartCropAvailable;
    private bool _disposed;

    public MediaArtworkService() : this(DownloadArtworkAsync)
    {
    }

    internal MediaArtworkService(Func<string, CancellationToken, Task<byte[]>> download)
    {
        _download = download;
        _smartCrop = new SmartThumbnailCropService();
        _smartCropAvailable = false;
    }
    public bool EnableSmartCrop { get; set; } = false;
    public void ConfigureSmartCrop(bool enabled)
    {
        EnableSmartCrop = enabled;
    }

    public SubjectBounds? GetDominantSubjectBounds(BitmapSource source)
    {
        return _smartCrop.GetDominantSubjectBounds(source);
    }

    public void TrimMemory(bool compactWorkingSet = true)
    {
        _smartCrop.ClearCaches();
        TrimGlobalMemory(compactWorkingSet);
    }

    public static void TrimGlobalMemory(bool compactWorkingSet = true)
    {
        lock (DecodeCacheLock)
        {
            DecodedImages.Clear();
            _recentDecodedImage = null;
        }
        lock (_cropCacheLock)
        {
            _cropCache.Clear();
            _recentCropImage = null;
        }
        ArtworkAnalysisSource.ClearCache();
        LyricsBackgroundBrightness.ClearCache();
        DynamicIslandColorExtractor.ClearCache();
        AppNotificationService.ClearIconCache();

        if (compactWorkingSet)
        {
            System.Runtime.GCSettings.LargeObjectHeapCompactionMode = System.Runtime.GCLargeObjectHeapCompactionMode.CompactOnce;
            GC.Collect(2, GCCollectionMode.Forced, blocking: false, compacting: true);
            _ = ImagingNative.TrimWorkingSet();
        }
    }

    private static async Task<byte[]> DownloadArtworkAsync(string url, CancellationToken ct)
    {
        using var permitted = CancellationTokenSource.CreateLinkedTokenSource(ct,
            NetworkPrivacy.Current.Acquire(NetworkFeature.Artwork));
        return await DownloadSafeHandle.DownloadAsync(url, 4000, (int)MaxArtworkDownloadSizeBytes, permitted.Token).ConfigureAwait(false);
    }

    public async Task<BitmapImage?> DownloadImageAsync(string url, CancellationToken ct = default)
    {
        try
        {
            byte[] bytes = await _download(url, ct).ConfigureAwait(false);
            return await DecodeImageAsync(bytes, ct).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Log(ArtworkLogTag, $"DownloadImageAsync failed for {url}: {ex.Message}");
            return null;
        }
    }

    private readonly struct CropCacheKey : IEquatable<CropCacheKey>
    {
        public readonly ArtworkFingerprint Fingerprint;
        public readonly bool ForceCenterCrop;
        public readonly bool SmartCropEnabled;
        public readonly bool IsSpotify;

        public CropCacheKey(ArtworkFingerprint fingerprint, bool forceCenterCrop, bool smartCropEnabled, bool isSpotify)
        {
            Fingerprint = fingerprint;
            ForceCenterCrop = forceCenterCrop;
            SmartCropEnabled = smartCropEnabled;
            IsSpotify = isSpotify;
        }

        public bool Equals(CropCacheKey other) =>
            Fingerprint.Equals(other.Fingerprint) &&
            ForceCenterCrop == other.ForceCenterCrop &&
            SmartCropEnabled == other.SmartCropEnabled &&
            IsSpotify == other.IsSpotify;

        public override bool Equals(object? obj) => obj is CropCacheKey other && Equals(other);

        public override int GetHashCode() =>
            HashCode.Combine(Fingerprint, ForceCenterCrop, SmartCropEnabled, IsSpotify);
    }

    private static readonly Dictionary<CropCacheKey, (WeakReference<BitmapSource> Image, long Bytes, DateTime LastAccessedUtc)> _cropCache = new();
    private static readonly object _cropCacheLock = new();
    private static BitmapSource? _recentCropImage;
    private const int MaxCropCacheSize = 24;
    private const long MaxCropCacheBytes = 8 * 1024 * 1024;

    public BitmapSource? CropToSquare(BitmapSource source, string mediaSource, bool forceCenterCrop = false)
    {
        try
        {
            // SoundCloud supplies finished cover art; preserve its framing and bypass crop analysis/cache.
            if (MediaPlatformExtensions.ParsePlatform(mediaSource) == MediaPlatform.SoundCloud)
                return source;

            int width = source.PixelWidth;
            int height = source.PixelHeight;

            bool isSpotify = MediaPlatformExtensions.ParsePlatform(mediaSource) == MediaPlatform.Spotify;
            bool smartCropEnabled = EnableSmartCrop;
            var cacheKey = new CropCacheKey(ArtworkFingerprint.Create(source), forceCenterCrop, smartCropEnabled, isSpotify);
            lock (_cropCacheLock)
            {
                if (_cropCache.TryGetValue(cacheKey, out var cached) && cached.Image.TryGetTarget(out var image))
                {
                    _cropCache[cacheKey] = (cached.Image, cached.Bytes, DateTime.UtcNow);
                    _recentCropImage = image;
                    return image;
                }
            }

            RuntimeLog.Log("CROP-START",
                $"src={width}x{height} aspect={(double)width / height:F2} mediaSource='{mediaSource}' forceCenterCrop={forceCenterCrop} smartEnabled={EnableSmartCrop} smartAvail={_smartCropAvailable}");

            double srcAspect = (double)width / height;
            if (isSpotify && Math.Abs(srcAspect - 1.0) < 0.05 &&
                DetectSpotifyCoverBounds(source, width, height) is { } spotifyRect &&
                spotifyRect.Width > 0 && spotifyRect.Height > 0 &&
                (spotifyRect.Width < width || spotifyRect.Height < height))
            {
                RuntimeLog.Log(CropPathLogTag,
                    $"spotify-smtc-cover ({spotifyRect.X},{spotifyRect.Y},{spotifyRect.Width}x{spotifyRect.Height}) from {width}x{height}");
                var spotifyCropped = new CroppedBitmap(source, spotifyRect);
                spotifyCropped.Freeze();
                return CacheCropResult(cacheKey, spotifyCropped);
            }

            var artworkFrame = ArtworkFrameDetector.DetectFrame(source);
            if (artworkFrame == null && Math.Abs(srcAspect - 1.0) < 0.02 && !forceCenterCrop)
            {
                RuntimeLog.Log(CropPathLogTag, $"already square ({width}x{height}) — skip crop");
                return CacheCropResult(cacheKey, source);
            }

            var contentRect = artworkFrame ?? DetectContentBounds(source, width, height);
            BitmapSource workingSource = source;

            if (contentRect.Width < width * 0.95 || contentRect.Height < height * 0.95)
            {
                var trimmed = new CroppedBitmap(source, contentRect);
                trimmed.Freeze();
                workingSource = trimmed;
                width = trimmed.PixelWidth;
                height = trimmed.PixelHeight;
            }

            double aspect = (double)width / height;
            double zoom = aspect is >= 0.9 and <= 1.1 ? 1.0 : 0.97;
            int squareSize = (int)(Math.Min(width, height) * zoom);

            Int32Rect rect = DetermineCropRect(workingSource, width, height, squareSize, forceCenterCrop, smartCropEnabled);

            if (ReferenceEquals(workingSource, source) && rect.X == 0 && rect.Y == 0 && rect.Width == width && rect.Height == height)
            {
                return CacheCropResult(cacheKey, source);
            }

            var cropped = new CroppedBitmap(workingSource, rect);
            cropped.Freeze();

            return CacheCropResult(cacheKey, cropped);
        }
        catch (Exception ex)
        {
            RuntimeLog.Log(ArtworkLogTag, $"CropToSquare failed: {ex.Message}");
            return null;
        }
    }

    private static BitmapSource CacheCropResult(CropCacheKey cacheKey, BitmapSource image)
    {
        // A no-op crop can return a mutable caller-owned source. Never share it.
        if (!image.IsFrozen) return image;

        // CroppedBitmap keeps the complete source graph alive. Materialize only
        // the cropped pixels before retaining it across tracks.
        if (image is CroppedBitmap) image = DetachCrop(image);
        long imageBytes = CropImageBytes(image);
        if (imageBytes > MaxCropCacheBytes) return image;

        lock (_cropCacheLock)
        {
            _cropCache.Remove(cacheKey);
            long retainedBytes = _cropCache.Values.Sum(entry => entry.Bytes);
            while (_cropCache.Count >= MaxCropCacheSize || retainedBytes + imageBytes > MaxCropCacheBytes)
            {
                CropCacheKey oldestKey = default;
                DateTime oldestTime = DateTime.MaxValue;
                foreach (var kvp in _cropCache)
                {
                    if (kvp.Value.LastAccessedUtc < oldestTime)
                    {
                        oldestTime = kvp.Value.LastAccessedUtc;
                        oldestKey = kvp.Key;
                    }
                }
                if (oldestTime != DateTime.MaxValue)
                {
                    retainedBytes -= _cropCache[oldestKey].Bytes;
                    _cropCache.Remove(oldestKey);
                }
                else break;
            }
            _cropCache[cacheKey] = (new(image), imageBytes, DateTime.UtcNow);
            _recentCropImage = image;
        }

        return image;
    }

    private static long CropImageBytes(BitmapSource image) =>
        ((long)image.PixelWidth * image.Format.BitsPerPixel + 7) / 8 * image.PixelHeight;

    internal static BitmapSource DetachCrop(BitmapSource source)
    {
        var detached = new WriteableBitmap(source);
        detached.Freeze();
        return detached;
    }

    private Int32Rect DetermineCropRect(BitmapSource workingSource, int width, int height, int squareSize, bool forceCenterCrop, bool smartCropEnabled)
    {
        if (smartCropEnabled && !forceCenterCrop)
        {
            if (!_smartCropAvailable)
            {
                _smartCropAvailable = _smartCrop.TryInitialize();
            }
            var smartRect = _smartCrop.GetSmartCropRect(workingSource, squareSize, useObjectDetection: true);
            if (smartRect.HasValue)
            {
                RuntimeLog.Log(CropPathLogTag, $"smart-crop OK rect=({smartRect.Value.X},{smartRect.Value.Y},{smartRect.Value.Width}x{smartRect.Value.Height})");
                return smartRect.Value;
            }
            RuntimeLog.Log(CropPathLogTag, "smart-crop returned null -> fallback");
        }
        else if (forceCenterCrop)
        {
            var centerRect = GetFallbackCropRect(width, height, squareSize);
            RuntimeLog.Log(CropPathLogTag, $"force-center rect=({centerRect.X},{centerRect.Y},{centerRect.Width}x{centerRect.Height})");
            return centerRect;
        }

        var fallbackRect = GetFallbackCropRect(width, height, squareSize);
        RuntimeLog.Log(CropPathLogTag, $"fallback rect=({fallbackRect.X},{fallbackRect.Y},{fallbackRect.Width}x{fallbackRect.Height})");
        return fallbackRect;
    }

    private static Int32Rect GetFallbackCropRect(int width, int height, int squareSize)
    {
        int offsetX = (width - squareSize) / 2;
        int offsetY = (height - squareSize) / 2;
        return new Int32Rect(offsetX, offsetY, squareSize, squareSize);
    }

    public async Task<BitmapImage?> ConvertToWpfBitmapAsync(IRandomAccessStreamWithContentType stream, CancellationToken ct = default)
    {
        try
        {
            if (stream == null || !stream.CanRead)
            {
                return null;
            }

            ulong size = stream.Size;
            if (size == 0 || size > MaxArtworkDownloadSizeBytes)
            {
                return null;
            }

            try
            {
                if (stream.Position != 0)
                {
                    stream.Seek(0);
                }
            }
            catch
            {
                // Some WinRT stream implementations may not support Position or Seek(0).
            }

            int requestedBytes = (int)size;
            byte[] buffer = ArrayPool<byte>.Shared.Rent(requestedBytes);
            try
            {
                int offset = 0;
                using var reader = new DataReader(stream);
                try
                {
                    while (offset < requestedBytes)
                    {
                        uint loaded = await reader.LoadAsync((uint)(requestedBytes - offset)).AsTask(ct).ConfigureAwait(false);
                        // A provider can report an estimated size. Decode only the bytes it actually returned.
                        if (loaded == 0) break;
                        reader.ReadBuffer(loaded).CopyTo(0, buffer, offset, (int)loaded);
                        offset += (int)loaded;
                    }
                }
                finally { reader.DetachStream(); }
                return offset == 0 ? null : await DecodeImageAsync(buffer, ct, offset).ConfigureAwait(false);
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(buffer);
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Log(ArtworkLogTag, $"ConvertToWpfBitmapAsync failed: {ex.Message}");
            return null;
        }
    }

    private static async Task<BitmapImage?> DecodeImageAsync(byte[] bytes, CancellationToken ct = default, int? length = null)
    {
        if (bytes == null || bytes.Length == 0) return null;

        return await Task.Run(() =>
        {
            try
            {
                ct.ThrowIfCancellationRequested();
                using var hasher = Sha256SafeHandle.Create();
                hasher.Update(bytes.AsSpan(0, length ?? bytes.Length));
                string key = hasher.FinishHex();
                lock (DecodeCacheLock)
                {
                    if (DecodedImages.TryGetValue(key, out var cached) && cached.TryGetTarget(out var decoded))
                    {
                        _recentDecodedImage = decoded;
                        return decoded;
                    }
                }
                using var probeStream = new MemoryStream(bytes, 0, length ?? bytes.Length, writable: false);
                var decoder = BitmapDecoder.Create(probeStream, BitmapCreateOptions.DelayCreation, BitmapCacheOption.None);
                var frame = decoder.Frames.Count > 0 ? decoder.Frames[0] : null;
                int originalWidth = frame?.PixelWidth ?? 0;
                int originalHeight = frame?.PixelHeight ?? 0;

                // Decompression bomb protection
                if (originalWidth > 8192 || originalHeight > 8192)
                {
                    RuntimeLog.Warn(ArtworkLogTag, $"Rejected image with excessive dimensions: {originalWidth}x{originalHeight}");
                    return null;
                }

                using var stream = new ReleasingImageStream(bytes, length ?? bytes.Length);
                var image = new BitmapImage();
                image.BeginInit();
                image.CacheOption = BitmapCacheOption.OnLoad;
                if (originalWidth >= originalHeight && originalWidth > MaxDecodePixelDimension)
                {
                    image.DecodePixelWidth = MaxDecodePixelDimension;
                }
                else if (originalHeight > MaxDecodePixelDimension)
                {
                    image.DecodePixelHeight = MaxDecodePixelDimension;
                }
                image.StreamSource = stream;
                image.EndInit();
                image.Freeze();
                lock (DecodeCacheLock)
                {
                    if (!DecodedImages.ContainsKey(key) && DecodedImages.Count >= 4)
                        DecodedImages.Remove(DecodedImages.Keys.First());
                    DecodedImages[key] = new(image);
                    _recentDecodedImage = image;
                }
                return image;
            }
            catch (Exception ex)
            {
                RuntimeLog.Warn(ArtworkLogTag, $"DecodeImageAsync failed: {ex.Message}");
                return null;
            }
        }, ct);
    }

    private delegate Int32Rect? BoundsDetectorFn(
        ReadOnlySpan<byte> pixels, int stride, int sw, int sh, int width, int height, double scaleX, double scaleY);

    private static Int32Rect DetectContentBounds(BitmapSource source, int width, int height) =>
        TrySampleBounds(source, width, height, static (pixels, stride, sw, sh, w, h, sx, sy) =>
            M10Native.TryDetectArtworkBounds(pixels, stride, sw, sh, w, h, sx, sy, out M10Native.VnArtworkBoundsResult bounds)
                ? new Int32Rect(bounds.X, bounds.Y, bounds.W, bounds.H)
                : null)
        ?? new Int32Rect(0, 0, width, height);

    private static Int32Rect? DetectSpotifyCoverBounds(BitmapSource source, int width, int height) =>
        TrySampleBounds(source, width, height, static (pixels, stride, sw, sh, w, h, sx, sy) =>
            M10Native.TryDetectSpotifyCoverBounds(pixels, stride, sw, sh, w, h, sx, sy, out M10Native.VnArtworkBoundsResult bounds)
                ? new Int32Rect(bounds.X, bounds.Y, bounds.W, bounds.H)
                : null);

    private static Int32Rect? TrySampleBounds(BitmapSource source, int width, int height, BoundsDetectorFn detector)
    {
        const int sampleSize = 64;
        double scaleX = (double)sampleSize / width, scaleY = (double)sampleSize / height;
        var small = ArtworkAnalysisSource.GetSample(source, sampleSize, sampleSize);

        int sw = small.PixelWidth;
        int sh = small.PixelHeight;
        if (sw < 4 || sh < 4) return null;

        int stride = sw * 4;
        int byteLen = sh * stride;
        byte[] pixels = System.Buffers.ArrayPool<byte>.Shared.Rent(byteLen);
        try
        {
            BitmapSource src = small;
            if (small.Format != System.Windows.Media.PixelFormats.Bgra32)
            {
                var conv = new FormatConvertedBitmap(small, System.Windows.Media.PixelFormats.Bgra32, null, 0);
                conv.Freeze();
                src = conv;
            }
            src.CopyPixels(pixels, stride, 0);
            return detector(pixels.AsSpan(0, byteLen), stride, sw, sh, width, height, scaleX, scaleY);
        }
        finally
        {
            System.Buffers.ArrayPool<byte>.Shared.Return(pixels);
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _smartCrop.Dispose();
    }

    // BitmapImage retains StreamSource even with OnLoad. Release the encoded
    // array when loading finishes so a cached bitmap does not retain pooled input.
    private sealed class ReleasingImageStream(byte[] bytes, int length) : Stream
    {
        private MemoryStream? _stream = new(bytes, 0, length, writable: false);
        private MemoryStream Inner => _stream ?? throw new ObjectDisposedException(nameof(ReleasingImageStream));
        public override bool CanRead => _stream?.CanRead == true;
        public override bool CanSeek => _stream?.CanSeek == true;
        public override bool CanWrite => false;
        public override long Length => Inner.Length;
        public override long Position { get => Inner.Position; set => Inner.Position = value; }
        public override int Read(byte[] buffer, int offset, int count) => Inner.Read(buffer, offset, count);
        public override long Seek(long offset, SeekOrigin origin) => Inner.Seek(offset, origin);
        public override void Flush() { }
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
        protected override void Dispose(bool disposing) { _stream?.Dispose(); _stream = null; base.Dispose(disposing); }
    }
}
