using System;
using System.IO;
using System.Linq;
using System.Text;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using VNotch.Models;

namespace VNotch.Services.Clipboard;

internal static class ClipboardDropReader
{
    internal const int MaxDropImageBytes = 20 * 1024 * 1024;
    internal const long MaxDropImagePixels = 32_000_000;

    internal sealed class Payload
    {
        public Payload() { }

        public Payload(ClipboardCapture capture)
        {
            Text = capture.Text;
            Html = capture.Html;
            FilePaths = capture.FilePaths;
            RawImageBytes = capture.ImagePng ?? [];
        }

        public string[]? FilePaths { get; init; }
        public string? Text { get; init; }
        public string? Html { get; init; }
        public string? DownloadUrl { get; init; }
        public string? UriList { get; init; }
        public string? ImageUrl { get; init; }
        public byte[] RawImageBytes { get; init; } = [];
        public int RawWidth { get; init; }
        public int RawHeight { get; init; }
        public int RawStride { get; init; }

        public bool HasContent =>
            (FilePaths is { Length: > 0 })
            || !string.IsNullOrWhiteSpace(Text)
            || !string.IsNullOrWhiteSpace(Html)
            || !string.IsNullOrWhiteSpace(DownloadUrl)
            || !string.IsNullOrWhiteSpace(UriList)
            || !string.IsNullOrWhiteSpace(ImageUrl)
            || RawImageBytes.Length > 0;

        public long EstimatedBytes =>
            RawImageBytes.Length
            + (Text?.Length ?? 0) * 2L
            + (Html?.Length ?? 0) * 2L
            + (DownloadUrl?.Length ?? 0) * 2L
            + (UriList?.Length ?? 0) * 2L
            + (ImageUrl?.Length ?? 0) * 2L;
    }

    private static readonly string[] SupportedFormats =
    [
        DataFormats.FileDrop,
        "DownloadURL",
        "text/uri-list",
        "UniformResourceLocatorW",
        "UniformResourceLocator",
        "text/x-moz-url",
        DataFormats.Html,
        "text/html",
        "image/png",
        "PNG",
        DataFormats.Bitmap,
        DataFormats.UnicodeText,
        DataFormats.Text,
    ];

    internal static bool Supports(IDataObject? data)
    {
        if (data == null) return false;
        foreach (string format in SupportedFormats)
        {
            if (SafeHasFormat(data, format)) return true;
        }
        return false;
    }

    internal static Payload? Read(IDataObject? data)
    {
        if (data == null) return null;

        string[]? files = ReadFileDrop(data);
        string? downloadUrl = ReadStringFormat(data, "DownloadURL");
        string? uriList = ReadStringFormat(data, "text/uri-list")
            ?? ReadStringFormat(data, "UniformResourceLocatorW")
            ?? ReadStringFormat(data, "UniformResourceLocator")
            ?? ReadMozUrlFirstLine(data);
        string? html = ReadStringFormat(data, DataFormats.Html) ?? ReadStringFormat(data, "text/html");
        string? text = ReadStringFormat(data, DataFormats.UnicodeText) ?? ReadStringFormat(data, DataFormats.Text);
        var (rawBytes, rawW, rawH, rawStride) = ReadImage(data);

        var payload = new Payload
        {
            FilePaths = files,
            DownloadUrl = downloadUrl,
            UriList = uriList,
            Html = html,
            Text = text,
            RawImageBytes = rawBytes,
            RawWidth = rawW,
            RawHeight = rawH,
            RawStride = rawStride,
        };
        return payload.HasContent ? payload : null;
    }

    private static bool SafeHasFormat(IDataObject data, string format)
    {
        try { return data.GetDataPresent(format); }
        catch (Exception) { return false; }
    }

    private static string[]? ReadFileDrop(IDataObject data)
    {
        if (!SafeHasFormat(data, DataFormats.FileDrop)) return null;
        try
        {
            if (data.GetData(DataFormats.FileDrop) is string[] raw)
            {
                var filtered = raw.Where(p => !string.IsNullOrWhiteSpace(p)).ToArray();
                return filtered.Length > 0 ? filtered : null;
            }
        }
        catch (Exception)
        {
            // Ignore unreadable drag format.
        }
        return null;
    }

    private static string? ReadMozUrlFirstLine(IDataObject data)
    {
        string? raw = ReadStringFormat(data, "text/x-moz-url");
        if (string.IsNullOrWhiteSpace(raw)) return null;
        int nl = raw.IndexOfAny(['\r', '\n']);
        return nl >= 0 ? raw[..nl] : raw;
    }

    private static string? ReadStringFormat(IDataObject data, string format)
    {
        if (!SafeHasFormat(data, format)) return null;
        try
        {
            object? value = data.GetData(format);
            return value switch
            {
                string s => s.TrimEnd('\0'),
                MemoryStream ms => DecodeStreamString(ms.ToArray(), format),
                byte[] bytes => DecodeStreamString(bytes, format),
                _ => null,
            };
        }
        catch (Exception)
        {
            return null;
        }
    }

    private static string DecodeStreamString(byte[] bytes, string format)
    {
        if (bytes.Length == 0) return string.Empty;
        Encoding enc = format is "UniformResourceLocatorW" or "text/x-moz-url"
            ? Encoding.Unicode
            : Encoding.UTF8;
        return enc.GetString(bytes).TrimEnd('\0');
    }

    internal static (byte[] Bytes, int Width, int Height, int Stride) ReadImage(IDataObject data)
    {
        byte[]? png = ReadBinaryFormat(data, "image/png") ?? ReadBinaryFormat(data, "PNG");
        if (png is { Length: > 0 }) return (png, 0, 0, 0);
        if (!SafeHasFormat(data, DataFormats.Bitmap)) return ([], 0, 0, 0);

        try
        {
            if (data.GetData(DataFormats.Bitmap) is not BitmapSource src || src.PixelWidth <= 0 || src.PixelHeight <= 0)
            {
                return ([], 0, 0, 0);
            }

            long sourcePixels = (long)src.PixelWidth * src.PixelHeight;
            if (sourcePixels <= 0 || sourcePixels > MaxDropImagePixels)
            {
                return ([], 0, 0, 0);
            }

            var bgra = src.Format == PixelFormats.Bgra32 ? src : new FormatConvertedBitmap(src, PixelFormats.Bgra32, null, 0);
            int width = bgra.PixelWidth;
            int height = bgra.PixelHeight;
            long pixelCount = (long)width * height;
            if (width <= 0 || height <= 0 || pixelCount > MaxDropImagePixels)
            {
                return ([], 0, 0, 0);
            }

            int stride = checked(width * 4);
            var pixels = new byte[checked(stride * height)];
            bgra.CopyPixels(pixels, stride, 0);
            return (pixels, width, height, stride);
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("CLIPBOARD", $"ReadImage failed: {ex.GetType().Name} (0x{ex.HResult:X8})");
            return ([], 0, 0, 0);
        }
    }

    internal static byte[]? ReadBinaryFormat(IDataObject data, string format)
    {
        if (!SafeHasFormat(data, format)) return null;
        try
        {
            return data.GetData(format) switch
            {
                MemoryStream ms when ms.Length is > 0 and <= MaxDropImageBytes => ms.ToArray(),
                byte[] bytes when bytes.Length is > 0 and <= MaxDropImageBytes => bytes,
                _ => null,
            };
        }
        catch (Exception ex)
        {
            RuntimeLog.Warn("CLIPBOARD", $"ReadBinaryFormat('{format}') failed: {ex.GetType().Name} (0x{ex.HResult:X8})");
            return null;
        }
    }
}
