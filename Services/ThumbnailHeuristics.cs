using System;
using System.Buffers;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Interop;

namespace VNotch.Services;

internal static class ThumbnailHeuristics
{
    private const int SampleSize = 24;
    private const int SmallSquareThreshold = 320;
    private const int MinArtworkCandidateDimension = 120;

    public static bool IsLikelyPlaceholderThumbnail(BitmapSource? thumbnail)
    {
        if (thumbnail == null || thumbnail.PixelWidth <= 0 || thumbnail.PixelHeight <= 0)
        {
            return true;
        }

        double aspect = (double)thumbnail.PixelWidth / thumbnail.PixelHeight;
        bool isSquare = Math.Abs(aspect - 1.0) < 0.06;
        if (!isSquare)
        {
            return false;
        }

        if (thumbnail.PixelWidth <= SmallSquareThreshold || thumbnail.PixelHeight <= SmallSquareThreshold)
        {
            return !IsLikelyArtworkCandidate(thumbnail);
        }

        return HasLowEntropyMonochromeProfile(thumbnail);
    }

    public static bool IsLikelyArtworkCandidate(BitmapSource? thumbnail)
    {
        if (thumbnail == null || thumbnail.PixelWidth <= 0 || thumbnail.PixelHeight <= 0)
        {
            return false;
        }

        double aspect = (double)thumbnail.PixelWidth / thumbnail.PixelHeight;
        bool isSquare = Math.Abs(aspect - 1.0) < 0.08;
        if (!isSquare)
        {
            return false;
        }

        return thumbnail.PixelWidth >= MinArtworkCandidateDimension &&
               thumbnail.PixelHeight >= MinArtworkCandidateDimension &&
               !HasPlaceholderProfile(
                   thumbnail,
                   rejectSimpleColorIcons: thumbnail.PixelWidth <= SmallSquareThreshold || thumbnail.PixelHeight <= SmallSquareThreshold);
    }

    public static bool HasLowEntropyMonochromeProfile(BitmapSource thumbnail) =>
        HasPlaceholderProfile(thumbnail, rejectSimpleColorIcons: false);

    private static bool HasPlaceholderProfile(BitmapSource thumbnail, bool rejectSimpleColorIcons)
    {
        try
        {
            double scale = Math.Min(
                1.0,
                (double)SampleSize / Math.Max(thumbnail.PixelWidth, thumbnail.PixelHeight));

            BitmapSource source = thumbnail;
            if (scale < 1.0)
            {
                var transformed = new TransformedBitmap(thumbnail, new ScaleTransform(scale, scale));
                transformed.Freeze();
                source = transformed;
            }

            var formatted = new FormatConvertedBitmap(source, PixelFormats.Bgra32, null, 0);
            formatted.Freeze();

            int width = Math.Max(1, formatted.PixelWidth);
            int height = Math.Max(1, formatted.PixelHeight);
            int stride = width * 4;
            int bufLen = stride * height;
            byte[] pixels = ArrayPool<byte>.Shared.Rent(bufLen);
            try
            {
                formatted.CopyPixels(pixels, stride, 0);
                return ImagingNative.HasPlaceholderProfile(pixels.AsSpan(0, bufLen), width * height, rejectSimpleColorIcons);
            }
            finally
            {
                ArrayPool<byte>.Shared.Return(pixels);
            }
        }
        catch (Exception)
        {
            return false;
        }
    }

    public enum SmtcThumbnailDecision
    {
        Reject,
        Accept,
        Skip,
    }

    public readonly struct SmtcThumbnailInputs
    {
        public bool IsYouTubeLikeSource { get; init; }
        public bool IsSoundCloudSource { get; init; }
        public bool IsBrowserOrYouTubePlatform { get; init; }
        public bool IsBrowserSession { get; init; }
        public bool TrackChanged { get; init; }
        public bool BrowserSessionChanged { get; init; }
        public bool HasVerifiedYouTubeThumb { get; init; }
        public bool HasVerifiedSoundCloudThumb { get; init; }
        public bool LikelySoundCloudArtwork { get; init; }
        public bool RecentTrackChange { get; init; }
        public bool CachedThumbnailIsNull { get; init; }
        public int PixelWidth { get; init; }
        public int PixelHeight { get; init; }
    }

    public static SmtcThumbnailDecision DecideSmtcThumbnail(in SmtcThumbnailInputs x)
    {
        ImagingNative.VnSmtcThumbnailInputs nInputs = new()
        {
            IsYouTubeLikeSource = x.IsYouTubeLikeSource ? (byte)1 : (byte)0,
            IsSoundCloudSource = x.IsSoundCloudSource ? (byte)1 : (byte)0,
            IsBrowserOrYouTubePlatform = x.IsBrowserOrYouTubePlatform ? (byte)1 : (byte)0,
            IsBrowserSession = x.IsBrowserSession ? (byte)1 : (byte)0,
            TrackChanged = x.TrackChanged ? (byte)1 : (byte)0,
            BrowserSessionChanged = x.BrowserSessionChanged ? (byte)1 : (byte)0,
            HasVerifiedYouTubeThumb = x.HasVerifiedYouTubeThumb ? (byte)1 : (byte)0,
            HasVerifiedSoundCloudThumb = x.HasVerifiedSoundCloudThumb ? (byte)1 : (byte)0,
            LikelySoundCloudArtwork = x.LikelySoundCloudArtwork ? (byte)1 : (byte)0,
            RecentTrackChange = x.RecentTrackChange ? (byte)1 : (byte)0,
            CachedThumbnailIsNull = x.CachedThumbnailIsNull ? (byte)1 : (byte)0,
            PixelWidth = x.PixelWidth,
            PixelHeight = x.PixelHeight,
        };
        return (SmtcThumbnailDecision)ImagingNative.DecideSmtcThumbnail(in nInputs);
    }
}
