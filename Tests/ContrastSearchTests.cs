using System.Windows.Media;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed class ContrastSearchTests
{
    [Fact]
    public void SaturatedChannelsStayAt255WhenLightnessIncreases()
    {
        for (int step = 50; step <= 100; step++)
        {
            var color = HslToColor(5.0 / 6, 1, step / 100.0);
            Assert.Equal(255, color.R);
            Assert.Equal(255, color.B);
        }
    }

    [Fact]
    public void SearchesPreserveTheOriginalDiscreteColorsAcrossBothSidesOfTheBackground()
    {
        var random = new Random(1042026);
        double[] ratios = [1, 1.01, 2, 3, 4.5, 7, 21, 22];
        Color[] boundaries = [Colors.Black, Colors.White, Colors.Gray, Colors.Red,
            Colors.Blue, Colors.Lime, Colors.Yellow, Colors.Cyan, Colors.Magenta];
        foreach (var color in boundaries)
            foreach (var background in boundaries)
                foreach (double ratio in ratios)
                    Verify(color, background, ratio);

        for (int i = 0; i < 20000; i++)
        {
            Color color = Color.FromRgb((byte)random.Next(256), (byte)random.Next(256), (byte)random.Next(256));
            Color background = Color.FromRgb((byte)random.Next(256), (byte)random.Next(256), (byte)random.Next(256));
            Verify(color, background, ratios[i % ratios.Length]);
        }
    }

    private static void Verify(Color color, Color background, double ratio)
    {
        Assert.Equal(ScanText(color, background, ratio),
            DynamicIslandColorExtractor.EnsureTextOnDarkBackground(color, background, ratio));
        Assert.Equal(ScanContrast(color, background, ratio),
            EnsureContrast(color, background, ratio));
    }

    private static Color ScanText(Color color, Color background, double minRatio)
    {
        var hsl = ToHsl(color);
        Color best = color;
        if (GetRelativeLuminance(best) < 0.18 || hsl.L < 0.40)
            best = HslToColor(hsl.H, Math.Max(0.18, hsl.S), Math.Clamp(Math.Max(hsl.L, 0.60), 0.55, 0.65));
        if (GetContrastRatio(best, background) >= minRatio &&
            GetRelativeLuminance(best) >= 0.18) return best;
        for (int step = 0; step <= 100; step++)
        {
            double l = hsl.L + (1.0 - hsl.L) * (step / 100.0);
            var candidate = HslToColor(hsl.H, Math.Max(0.18, hsl.S), Math.Clamp(l, 0.55, 0.72));
            if (GetContrastRatio(candidate, background) >= minRatio &&
                GetRelativeLuminance(candidate) >= 0.18) return candidate;
        }
        return Colors.White;
    }

    private static Color ScanContrast(Color sub, Color main, double minRatio)
    {
        var hsl = ToHsl(sub);
        bool lighten = GetRelativeLuminance(main) < 0.45;
        Color best = sub;
        double bestRatio = GetContrastRatio(best, main);
        for (int step = 0; step <= 100 && bestRatio < minRatio; step++)
        {
            double t = step / 100.0;
            double l = lighten ? hsl.L + (1.0 - hsl.L) * t : hsl.L * (1.0 - t);
            var candidate = HslToColor(hsl.H, Math.Max(0.18, hsl.S), Math.Clamp(l, 0, 1));
            double ratio = GetContrastRatio(candidate, main);
            if (ratio > bestRatio) { best = candidate; bestRatio = ratio; }
        }
        if (bestRatio < minRatio)
            best = GetContrastRatio(Colors.White, main) >=
                GetContrastRatio(Colors.Black, main) ? Colors.White : Colors.Black;
        return best;
    }

    internal static unsafe (double H, double S, double L) ToHsl(Color c)
    {
        ImagingNative.VnColorRequest req = new()
        {
            Op = ImagingNative.ColorOpRgbToHsl,
            Color1Rgba = ImagingNative.PackRgba(c.R, c.G, c.B),
        };
        ImagingNative.VnColorResult res = default;
        NativeResult.RequireSuccess(ImagingNative.vn_dicolor_eval_v2(&req, &res), nameof(ImagingNative.vn_dicolor_eval_v2));
        return (res.F0, res.F1, res.F2);
    }

    internal static unsafe Color HslToColor(double h, double s, double l)
    {
        ImagingNative.VnColorRequest req = new()
        {
            Op = ImagingNative.ColorOpHslToRgb,
            LeftOrH = h,
            TopOrS = s,
            RightOrL = l,
        };
        ImagingNative.VnColorResult res = default;
        NativeResult.RequireSuccess(ImagingNative.vn_dicolor_eval_v2(&req, &res), nameof(ImagingNative.vn_dicolor_eval_v2));
        return Color.FromRgb(res.R, res.G, res.B);
    }

    internal static unsafe double GetRelativeLuminance(Color c)
    {
        ImagingNative.VnColorRequest req = new()
        {
            Op = ImagingNative.ColorOpRelativeLuminance,
            Color1Rgba = ImagingNative.PackRgba(c.R, c.G, c.B),
        };
        ImagingNative.VnColorResult res = default;
        NativeResult.RequireSuccess(ImagingNative.vn_dicolor_eval_v2(&req, &res), nameof(ImagingNative.vn_dicolor_eval_v2));
        return res.F0;
    }

    internal static unsafe double GetContrastRatio(Color a, Color b)
    {
        ImagingNative.VnColorRequest req = new()
        {
            Op = ImagingNative.ColorOpContrastRatio,
            Color1Rgba = ImagingNative.PackRgba(a.R, a.G, a.B),
            Color2Rgba = ImagingNative.PackRgba(b.R, b.G, b.B),
        };
        ImagingNative.VnColorResult res = default;
        NativeResult.RequireSuccess(ImagingNative.vn_dicolor_eval_v2(&req, &res), nameof(ImagingNative.vn_dicolor_eval_v2));
        return res.F0;
    }

    internal static unsafe Color EnsureContrast(Color sub, Color main, double minRatio)
    {
        ImagingNative.VnColorRequest req = new()
        {
            Op = ImagingNative.ColorOpEnsureContrast,
            Color1Rgba = ImagingNative.PackRgba(sub.R, sub.G, sub.B),
            Color2Rgba = ImagingNative.PackRgba(main.R, main.G, main.B),
            BottomOrRatio = minRatio,
        };
        ImagingNative.VnColorResult res = default;
        NativeResult.RequireSuccess(ImagingNative.vn_dicolor_ensure_contrast_v2(&req, &res), nameof(ImagingNative.vn_dicolor_ensure_contrast_v2));
        return Color.FromRgb(res.R, res.G, res.B);
    }
}
