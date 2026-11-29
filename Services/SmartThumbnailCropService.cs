using System;
using System.Buffers;
using System.IO;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

public sealed class SmartThumbnailCropService : IDisposable
{
    private const int MinImageDimension = 64;
    private const int MinAspectDelta = 10;
    private const int ObjectDetectionMinSize = 96;
    private const uint IdleTimeoutMs = 5000;
    private const uint MaxCacheEntries = 24;

    private readonly object _lock = new();
    private readonly ConditionalWeakTable<BitmapSource, FingerprintHolder> _fingerprintCache = new();

    private SmartCropEngineSafeHandle? _engine;
    private int _disposed;
    private bool _modelExists;
    private bool _modelExistsChecked;

    [StructLayout(LayoutKind.Sequential)]
    internal struct Detection
    {
        public float X1;
        public float Y1;
        public float X2;
        public float Y2;
        public float Confidence;
        public int ClassId;
    }

    private sealed class FingerprintHolder(ArtworkFingerprint value)
    {
        public ArtworkFingerprint Value { get; } = value;
    }

    private bool IsDisposed => Volatile.Read(ref _disposed) != 0;

    public bool IsLoaded => _modelExists;

    public bool TryInitialize()
    {
        if (IsDisposed)
        {
            return false;
        }

        if (_modelExistsChecked)
        {
            return _modelExists;
        }

        _modelExists = File.Exists(GetModelPath());
        _modelExistsChecked = true;
        if (!_modelExists)
        {
            System.Diagnostics.Debug.WriteLine($"[SmartCrop] Model not found at: {GetModelPath()}");
        }

        return _modelExists;
    }

    public void Unload()
    {
        lock (_lock)
        {
            _engine?.Unload(clearCaches: false);
        }
    }

    public void ClearCaches()
    {
        lock (_lock)
        {
            _fingerprintCache.Clear();
            _engine?.Unload(clearCaches: true);
        }
    }

    public unsafe SubjectBounds? GetDominantSubjectBounds(BitmapSource source)
    {
        if (IsDisposed || source == null)
        {
            return null;
        }

        int width = source.PixelWidth;
        int height = source.PixelHeight;
        if (width < MinImageDimension || height < MinImageDimension)
        {
            return null;
        }

        int stride = checked(width * 4);
        int byteLen = checked(stride * height);
        byte[] pixels = ArrayPool<byte>.Shared.Rent(byteLen);
        try
        {
            CopyBgraPixels(source, pixels, stride);
            fixed (byte* pPixels = pixels)
            {
                ImagingNative.VnSmartCropAnalyzeReq req = BuildAnalyzeRequest(source, pPixels, byteLen, width, height, stride);
                lock (_lock)
                {
                    if (IsDisposed)
                    {
                        return null;
                    }

                    if (EnsureEngineLocked().AnalyzeBgra32(in req, out ImagingNative.VnSubjectBounds bounds))
                    {
                        return new SubjectBounds(
                            bounds.CenterX, bounds.CenterY, bounds.Width, bounds.Height, bounds.Confidence, bounds.ClassId);
                    }
                }
            }

            return null;
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("SUBJECT-BOUNDS", $"Native SmartCrop analysis failed: {ex.GetType().Name}: {ex.Message}");
            return null;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }

    internal static unsafe Int32Rect? Analyze(BitmapSource source, int targetSquareSize = 120)
    {
        if (source == null || targetSquareSize <= 0)
        {
            return null;
        }

        int width = source.PixelWidth;
        int height = source.PixelHeight;
        if (width < MinImageDimension || height < MinImageDimension)
        {
            return null;
        }

        int stride = checked(width * 4);
        int byteLen = checked(stride * height);
        byte[] pixels = ArrayPool<byte>.Shared.Rent(byteLen);
        try
        {
            CopyBgraPixels(source, pixels, stride);
            using SmartCropEngineSafeHandle engine = SmartCropEngineSafeHandle.Create(
                GetModelPath(),
                AppContext.BaseDirectory,
                IdleTimeoutMs,
                maxCacheEntries: 1,
                preferDml: false);
            fixed (byte* pPixels = pixels)
            {
                ImagingNative.VnSmartCropRequest req = new()
                {
                    Analyze = new ImagingNative.VnSmartCropAnalyzeReq
                    {
                        Pixels = (nint)pPixels,
                        ByteLen = checked((uint)byteLen),
                        Width = width,
                        Height = height,
                        Stride = stride,
                    },
                    TargetSquareSize = targetSquareSize,
                    Mode = ImagingNative.SmartCropModeAnalyze,
                };
                return engine.CropBgra32(in req, out ImagingNative.VnCoreRect rect)
                    ? new Int32Rect(rect.X, rect.Y, rect.Width, rect.Height)
                    : null;
            }
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }

    public unsafe Int32Rect? GetSmartCropRect(BitmapSource source, int targetSquareSize, bool useObjectDetection = false)
    {
        if (IsDisposed || source == null || targetSquareSize <= 0)
        {
            return null;
        }

        int width = source.PixelWidth;
        int height = source.PixelHeight;
        if (width < MinImageDimension || height < MinImageDimension || Math.Abs(width - height) < MinAspectDelta)
        {
            return null;
        }

        bool allowObjectDetection = useObjectDetection && targetSquareSize > ObjectDetectionMinSize && TryInitialize();
        int stride = checked(width * 4);
        int byteLen = checked(stride * height);
        byte[] pixels = ArrayPool<byte>.Shared.Rent(byteLen);
        try
        {
            CopyBgraPixels(source, pixels, stride);
            fixed (byte* pPixels = pixels)
            {
                ImagingNative.VnSmartCropRequest req = new()
                {
                    Analyze = BuildAnalyzeRequest(source, pPixels, byteLen, width, height, stride),
                    TargetSquareSize = targetSquareSize,
                    UseObjectDetection = allowObjectDetection ? (byte)1 : (byte)0,
                    Mode = ImagingNative.SmartCropModeCrop,
                };
                lock (_lock)
                {
                    if (IsDisposed)
                    {
                        return null;
                    }

                    return EnsureEngineLocked().CropBgra32(in req, out ImagingNative.VnCoreRect rect)
                        ? new Int32Rect(rect.X, rect.Y, rect.Width, rect.Height)
                        : null;
                }
            }
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("SMART-CROP", $"Crop failed: {ex.GetType().Name}: {ex.Message}");
            return null;
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(pixels);
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        lock (_lock)
        {
            _engine?.Dispose();
            _engine = null;
            _fingerprintCache.Clear();
        }
    }

    private SmartCropEngineSafeHandle EnsureEngineLocked() =>
        _engine ??= SmartCropEngineSafeHandle.Create(
            GetModelPath(),
            AppContext.BaseDirectory,
            IdleTimeoutMs,
            MaxCacheEntries,
            preferDml: false);

    private unsafe ImagingNative.VnSmartCropAnalyzeReq BuildAnalyzeRequest(
        BitmapSource source,
        byte* pPixels,
        int byteLen,
        int width,
        int height,
        int stride)
    {
        ulong fingerprint = GetFingerprint(source);
        ulong parentFingerprint = 0;
        int cropX = 0;
        int cropY = 0;
        int cropWidth = 0;
        int cropHeight = 0;
        byte hasParentCrop = 0;

        if (source is CroppedBitmap crop && crop.Source is BitmapSource original)
        {
            parentFingerprint = GetFingerprint(original);
            Int32Rect rect = crop.SourceRect;
            if (rect.IsEmpty)
            {
                rect = new Int32Rect(0, 0, original.PixelWidth, original.PixelHeight);
            }

            cropX = rect.X;
            cropY = rect.Y;
            cropWidth = rect.Width;
            cropHeight = rect.Height;
            hasParentCrop = 1;
        }

        return new ImagingNative.VnSmartCropAnalyzeReq
        {
            Pixels = (nint)pPixels,
            ByteLen = checked((uint)byteLen),
            Width = width,
            Height = height,
            Stride = stride,
            ArtworkFingerprint = fingerprint,
            ParentFingerprint = parentFingerprint,
            CropX = cropX,
            CropY = cropY,
            CropWidth = cropWidth,
            CropHeight = cropHeight,
            HasParentCrop = hasParentCrop,
        };
    }

    private ulong GetFingerprint(BitmapSource source) =>
        _fingerprintCache
            .GetValue(source, static bitmap => new FingerprintHolder(ArtworkFingerprint.Create(bitmap)))
            .Value
            .ContentHash;

    private static void CopyBgraPixels(BitmapSource source, byte[] pixels, int stride)
    {
        if (source.Format != PixelFormats.Bgra32)
        {
            var formatted = new FormatConvertedBitmap(source, PixelFormats.Bgra32, null, 0);
            formatted.Freeze();
            formatted.CopyPixels(pixels, stride, 0);
            return;
        }

        source.CopyPixels(pixels, stride, 0);
    }

    private static string GetModelPath() =>
        Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "Models", "yolox_nano.onnx");
}
