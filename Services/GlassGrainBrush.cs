using System;
using System.Collections.Generic;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace VNotch.Services;

public static class GlassGrainBrush
{
    private const int TileSize = 256;
    private static readonly Dictionary<int, ImageBrush> _dpiBrushes = new();
    private static int[]? _grainPixels;
    private static readonly object _sync = new();

    public static ImageBrush Instance => GetForDpiScale(1.0);

    public static ImageBrush GetForDpiScale(double dpiScale)
    {
        double clamped = double.IsFinite(dpiScale) ? Math.Clamp(dpiScale, 1.0, 4.0) : 1.0;
        int key = (int)Math.Round(clamped * 100.0);
        lock (_sync)
        {
            if (_dpiBrushes.TryGetValue(key, out var cached))
                return cached;
            var brush = CreateBrush(key / 100.0);
            _dpiBrushes[key] = brush;
            return brush;
        }
    }

    private static int[] GetOrCreatePixels()
    {
        if (_grainPixels != null) return _grainPixels;
        int[] pixels = new int[TileSize * TileSize];

#pragma warning disable S2245 // Pseudo-random generator is used solely for deterministic visual noise texture generation, not security or cryptography
        var rng = new Random(1337);
#pragma warning restore S2245
        for (int i = 0; i < pixels.Length; i++)
        {
            // Triangular zero-mean micro-grain distribution (avoids harsh binary clumping)
            double u1 = rng.NextDouble();
            double t = u1 - rng.NextDouble();
            byte alpha = (byte)(Math.Abs(t) * 55.0);
            // Premultiplied Pbgra32: white highlight grain uses (a, a, a, a), dark shadow grain uses (a, 0, 0, 0)
            pixels[i] = t >= 0
                ? (alpha << 24) | (alpha << 16) | (alpha << 8) | alpha
                : alpha << 24;
        }
        _grainPixels = pixels;
        return pixels;
    }

    private static ImageBrush CreateBrush(double dpiScale)
    {
        double dpi = 96.0 * dpiScale;
        var wb = new WriteableBitmap(TileSize, TileSize, dpi, dpi, PixelFormats.Pbgra32, null);
        wb.WritePixels(new Int32Rect(0, 0, TileSize, TileSize), GetOrCreatePixels(), TileSize * 4, 0);
        wb.Freeze();

        double tileDip = TileSize / dpiScale;
        var brush = new ImageBrush(wb)
        {
            TileMode = TileMode.Tile,
            Viewport = new Rect(0, 0, tileDip, tileDip),
            ViewportUnits = BrushMappingMode.Absolute,
            Stretch = Stretch.None
        };
        RenderOptions.SetBitmapScalingMode(brush, BitmapScalingMode.NearestNeighbor);
        brush.Freeze();
        return brush;
    }
}
