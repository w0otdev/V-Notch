using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Windows.Documents;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Services;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests.MigrationBaseline;

public sealed partial class M01_FoundationBaselineTests
{
    private readonly ITestOutputHelper _output;

    public M01_FoundationBaselineTests(ITestOutputHelper output) => _output = output;

    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnProgressSpringState
    {
        public double DisplayRatio;
        public double TargetRatio;
        public double SpringTargetRatio;
        public double Velocity;
        public int SettleFrames;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnVolumeHudLayoutOut
    {
        public int Percentage;
        public int ActiveTicks;
        public int HighlightStartTick;
        public int IconCodepoint;
        public double LabelOffsetX;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnVolumeHudOverscrollOut
    {
        public double ScaleX;
        public double ScaleY;
        public double TranslateX;
        public double OriginX;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnVolumeHudTransitionParamsOut
    {
        public double HudFromScaleX;
        public double HudFromScaleY;
        public double HudToScaleX;
        public double HudToScaleY;
        public double HudFromTranslateY;
        public double HudToTranslateY;
        public double HudFromBlur;
        public double HudToBlur;
        public double MediaToScale;
        public double MediaToBlur;
        public double TargetWidth;
        public double TargetHeight;
        public double TargetCornerRadius;
        public int MorphDurationMs;
        public int FadeDurationMs;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnCategoryPillMotionOut
    {
        public double StartScaleX;
        public double PeakScaleX;
        public double SettleOvershootScaleX;
        public double DipScaleY;
        public double ReboundScaleY;
        public double ContentPopScale;
        public double GlowPeakOpacity;
        public int PeakTimeMs;
        public int SettleOvershootTimeMs;
        public int DurationMs;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnSettingsSwitchMotionOut
    {
        public double TargetX;
        public double PeakScaleX;
        public double DipScaleY;
        public double ReboundScaleX;
        public double ReboundScaleY;
        public double PressScaleX;
        public double PressScaleY;
        public double PressShiftX;
        public int PeakTimeMs;
        public int ReboundTimeMs;
        public int DurationMs;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnQuickActionsSlideMotionOut
    {
        public double ResultsFromX;
        public double ResultsToX;
        public double ActionsFromX;
        public double ActionsToX;
        public double ItemSlideX;
        public int ExitDurationMs;
        public int EnterDurationMs;
        public int StaggerStepMs;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnDustParticle
    {
        public float X;
        public float Y;
        public float Vx;
        public float Vy;
        public float BaseRadius;
        public float Radius;
        public float PeakAlpha;
        public float Alpha;
        public float Life;
        public float LifeSpeed;
        public float TwinklePhase;
        public byte TintIndex;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct VnClockTickSegment
    {
        public double X1;
        public double Y1;
        public double X2;
        public double Y2;
        public byte IsMajor;
    }

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_abi_query(uint capacity, NativeAbi.Info* info);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial void vn_bezier_samples(double p1, double p2, double* values, int intervals, int capacity);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial void vn_karaoke_progress(double position, double* starts, double* ends, double* progress, int count);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_damped_spring_build_segments(double dampingRatio, double* outCoefficients, int coefficientCount);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_spring_step(
        VnProgressSpringState* state, double frameSeconds, double playbackRate, double elapsedMs, byte* outFinished);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_volume_fill_width(double width, double level, double* outFillWidth);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_update_pulse_rgb(double elapsedMs, byte* outR, byte* outG, byte* outB);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_state(
        double volume, byte muted, int tickCount, double trackWidth, double labelWidth, double minLeftX,
        VnVolumeHudLayoutOut* outLayout, byte* outTickStates, int tickCap);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_palette(
        int tickCount, int activeTicks, int highlightStartTick, byte mediaR, byte mediaG, byte mediaB, byte hasMediaTint,
        uint* outArgb, double* outScaleY, int tickCap);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_volume_overscroll_spring(
        double currentVolume, double stepDelta, VnVolumeHudOverscrollOut* outOverscroll);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_transition(
        byte entering, byte islandMode, byte enableBlur, double collapsedWidth, double collapsedHeight, double collapsedRadius,
        VnVolumeHudTransitionParamsOut* outParams);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_category_pill_motion(
        double currentX, double currentWidth, double targetX, double targetWidth, byte reducedMotion,
        VnCategoryPillMotionOut* outMotion);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_settings_switch_motion(
        double trackWidth, double thumbWidth, double marginX, byte isChecked, byte isPressed, byte reducedMotion,
        VnSettingsSwitchMotionOut* outMotion);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_elastic_slider_overscroll(
        double overflowPx, double usableWidth, byte reducedMotion, double* outScaleX, double* outScaleY);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_animation_compute_spotlight_quick_actions_motion(
        byte entering, double viewportWidth, byte reducedMotion, VnQuickActionsSlideMotionOut* outMotion);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_dust_particles_init(
        VnDustParticle* particles, int capacity, double width, double height,
        uint* ioRngState, int* ioR2Sequence, int* outActiveCount);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_dust_particles_step(
        VnDustParticle* particles, int activeCount, double width, double height,
        float dt, byte isDissolving, double dissolveProgress, double reformProgress,
        uint* ioRngState, int* ioR2Sequence);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_dust_particles_dissolve_impulse(
        VnDustParticle* particles, int activeCount, double width, double height,
        float originX, float originY, uint* ioRngState);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_morph_settings_icon_sample_contour(
        double* rawXy, int rawPointCount, double* matrix6, byte isClosed, int sampleCount,
        double* outSampledXy, int outCapDoubles, double* outCenterX, double* outCenterY, double* outMinX, double* outBboxArea);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_morph_settings_icon_compute_points(
        double* fromXy, int fromPointCount, double* toXy, int toPointCount,
        double centerX, double centerY, double progress, int sampleCount,
        double* outXy, int outCapDoubles, int* outPointCount);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_clipboard_motion_compute_stagger(
        int* candidateIndices, int count, int baseDelayMs, int* outSortedPositions, int* outDelaysMs);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_clipboard_motion_card_delay(
        int itemIndex, int animatedCount, int baseDelayMs, int* outDelayMs);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_clipboard_motion_compute_reflow_offset(
        double originX, double renderedOffsetX, double scrollOffset, double previousX,
        byte hasPreviousLayout, double previousLayoutX, byte sameTransform,
        double* outLayoutX, double* outOffsetX, byte* outShouldAnimate);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_visualizer_step_bars(
        double* currentHeights, double* smoothedHeights, double* drawHeights, int barCount,
        double width, double height, double dpiScaleX, double dpiScaleY, double currentOpacity, double iconMix,
        double* outBarRectsXywh, int outRectsCapDoubles,
        double* outCornerRadius, double* outFrameOpacity, double* outMorphOpacity, double* outBarsOpacity, byte* outDrawSettled);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_visualizer_compute_morph_quads(
        double* barRectsXywh, int barCount, double width, double height,
        double playMix, double checkMix, double iconMix, double* outQuadPointsXy, int outCapDoubles);

    [LibraryImport(NativeAbi.LibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static unsafe partial int vn_word_clock_format_time(
        char* lang, int langLen, int hour24, int minute,
        char* prefix, int prefixLen, char* oclock, int oclockLen,
        char* outBuf, int cap, int* outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_interpolate_ticks(
        long lastPositionTicks, long durationTicks, long elapsedTicks, double playbackRate,
        byte isPlaying, byte isThrottled, byte isWebOrYouTube, long* outDisplayTicks, double* outRatio);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_progress_format_time(long timeTicks, char* outBuf, int bufCap, int* outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_timer_parse_custom_time(char* input, int inputLen, long* outTicks, byte* outValid);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_timer_format_remaining(long remainingTicks, char* outBuf, int bufCap, int* outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_timer_compute_adjust_ticks(long currentDurationTicks, int direction, long* outNextTicks, byte* outChanged);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_timer_compute_progress(long durationTicks, long remainingTicks, double* outProgress);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_calendar_get_geometry(int* totalDays, double* cellWidth, double* highlightDiameter);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_calendar_clamp_index(int idx, int* outClamped);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_calendar_center_index_from_strip_x(double stripX, int* outCenterIdx);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_calendar_highlight_x_for_index(int centerIdx, double* outHighlightX);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_calendar_strip_x_for_index(int centerIdx, double* outStripX);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_calendar_compute_scroll_step(
        double accumulator, int delta, int currentCenterIdx,
        double* outRemaining, int* outNewIdx, int* outOldIdx, int* outStepCount);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_analog_clock_calculate_face_radius(double width, double height, double facePadding, double* outRadius);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_analog_clock_compute_hand_angles(
        int hour, int minute, int second, int millisecond,
        double* outHourAngle, double* outMinuteAngle, double* outSecondAngle);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_analog_clock_compute_ticks(
        double centerX, double centerY, double radius,
        VnClockTickSegment* outSegments, int segmentCap, int* outWritten);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_elastic_slider_compute_metrics(
        double value, double minVal, double maxVal, double tickFreq,
        double* outFraction, double* outEffectiveStep, int* outTickCount, double* outSnappedValue);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_elastic_slider_compute_indicator_layout(
        double value, double minVal, double maxVal, double width, double trackEdgePad, double indicatorWidth,
        double* outTargetLeft, double* outFillWidth);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_elastic_slider_eval_mouse(
        double mouseX, double width, double trackEdgePad, double minVal, double maxVal, double tickFreq,
        double* outDragOverflow, double* outClampedFraction, double* outSnappedValue, int* outOverscrollDir);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_highlighted_text_fill_mask(
        char* textPtr, int textLen, char* queryPtr, int queryLen, byte* outMask, int maskCap, byte* outMatched);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_markdown_scan_word_spans(
        char* textPtr, int textLen, AiMarkdown.VnMarkdownWordSlice* outSpans, int spanCap, int* outWritten);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_markdown_reveal_prefix(char* text, int length, int words, int* end);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_markdown_scan_span_boundaries(
        char* textPtr, int textLen, AiMarkdown.VnMarkdownBoundarySummary* outSummary);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_ai_markdown_close_stream_spans(
        char* md, int len, AiMarkdown.VnMarkdownBoundarySummary* summary,
        int* outInsertPos, char* outCloser, int cap, int* outLen);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_catalog_select_utf8(
        byte* bytes, int length, int kind,
        char* title, int titleLength, char* artistPtr, int artistLength, char* album, int albumLength,
        long targetMs, byte* contextBytes, int contextLength, long contextId,
        char* output, int capacity, int* written, char* key, int keyCapacity, int* keyWritten,
        long* numericId, int* apiCode, int* bestScore);

    [LibraryImport(NativeAbi.LibraryName)]
    private static unsafe partial int vn_youtube_extract_api_key_utf8(
        byte* bytes, int length, char* output, int capacity, int* written);

    private static JsonDocument LoadGolden(string fileName)
    {
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir != null)
        {
            string candidate = Path.Combine(dir.FullName, "tests", "golden", "m01-foundation", fileName);
            if (File.Exists(candidate))
            {
                return JsonDocument.Parse(File.ReadAllText(candidate));
            }
            dir = dir.Parent;
        }
        throw new FileNotFoundException($"Could not locate tests/golden/m01-foundation/{fileName} from {AppContext.BaseDirectory}");
    }

    [Fact]
    public unsafe void AbiQuery_And_NativeAbiValidate_CharacterizeNormalAndInvalidCases()
    {
        using var doc = LoadGolden("abi-and-math-cases.json");
        var cfg = doc.RootElement.GetProperty("abiQuery");

        Assert.Equal(cfg.GetProperty("expectedStructSize").GetInt32(), sizeof(NativeAbi.Info));
        Assert.Equal(VnErrInvalidArg, vn_abi_query(24, null));

        foreach (var capElem in cfg.GetProperty("invalidCapacities").EnumerateArray())
        {
            uint cap = capElem.GetUInt32();
            NativeAbi.Info sentinel = new() { Major = 777 };
            Assert.Equal(VnErrBufferTooSmall, vn_abi_query(cap, &sentinel));
            Assert.Equal(777u, sentinel.Major);
        }

        NativeAbi.Info info = default;
        Assert.Equal(VnOk, vn_abi_query((uint)sizeof(NativeAbi.Info), &info));
        NativeAbi.Validate(info);
        Assert.Equal(cfg.GetProperty("expectedStructSize").GetUInt32(), info.Size);
        Assert.Equal(cfg.GetProperty("expectedMajor").GetUInt32(), info.Major);
        Assert.True(info.Minor >= cfg.GetProperty("minMinor").GetUInt32());
        Assert.Equal(cfg.GetProperty("expectedPointerSize").GetUInt32(), info.PointerSize);
        Assert.Equal(cfg.GetProperty("expectedRegistryHandleVersion").GetUInt32(), info.RegistryHandleVersion);
        Assert.Equal(cfg.GetProperty("expectedStatusVersion").GetUInt32(), info.StatusVersion);

        NativeAbi.Info oversize = default;
        Assert.Equal(VnOk, vn_abi_query(64, &oversize));
        Assert.Equal(info, oversize);

        Assert.Throws<BadImageFormatException>(() => NativeAbi.LoadCheckedModule(
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), "kernel32.dll")));

        NativeResult.RequireSuccess((int)NativeStatus.Ok, "ok");
        var err = Assert.Throws<InvalidOperationException>(() =>
            NativeResult.RequireSuccess((int)NativeStatus.LimitExceeded, "limit"));
        Assert.Contains("LimitExceeded", err.Message);
    }

    [Fact]
    public unsafe void SimdBezierAndKaraoke_CharacterizeNormalBoundaryAndHugeInputs()
    {
        using var doc = LoadGolden("abi-and-math-cases.json");

        // Invalid / no-op bounds do not crash or mutate caller memory
        double canary = 123.456;
        vn_bezier_samples(0.25, 0.1, null, 4, 8);
        vn_bezier_samples(0.25, 0.1, &canary, 0, 8);
        vn_bezier_samples(0.25, 0.1, &canary, -1, 8);
        vn_bezier_samples(0.25, 0.1, &canary, 4, 4); // intervals >= capacity
        Assert.Equal(123.456, canary);

        foreach (var item in doc.RootElement.GetProperty("bezierSamples").EnumerateArray())
        {
            double p1 = item.GetProperty("p1").GetDouble();
            double p2 = item.GetProperty("p2").GetDouble();
            int intervals = item.GetProperty("intervals").GetInt32();
            double[] values = new double[intervals + 1];
            fixed (double* ptr = values)
            {
                vn_bezier_samples(p1, p2, ptr, intervals, values.Length);
            }
            Assert.Equal(0.0, values[0], 12);
            Assert.Equal(1.0, values[intervals], 12);

            if (item.TryGetProperty("expected", out var expectedArr))
            {
                for (int i = 0; i <= intervals; i++)
                {
                    Assert.InRange(Math.Abs(values[i] - expectedArr[i].GetDouble()), 0.0, 1e-12);
                }
            }
            else
            {
                for (int i = 0; i < intervals; i++)
                {
                    double t = (double)i / intervals;
                    double u = 1.0 - t;
                    double expected = 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t;
                    Assert.InRange(Math.Abs(values[i] - expected), 0.0, 1e-12);
                }
            }
        }

        // Huge Bezier stress (exercises AVX2 bulk loop + tail)
        const int hugeIntervals = 4099;
        double[] hugeBezier = new double[hugeIntervals + 1];
        fixed (double* ptr = hugeBezier)
        {
            vn_bezier_samples(0.22, 0.88, ptr, hugeIntervals, hugeBezier.Length);
        }
        Assert.Equal(0.0, hugeBezier[0], 12);
        Assert.Equal(1.0, hugeBezier[hugeIntervals], 12);

        // Karaoke invalid/empty no-ops
        double kStart = 0, kEnd = 100, kProg = 999.0;
        vn_karaoke_progress(50.0, null, &kEnd, &kProg, 1);
        vn_karaoke_progress(50.0, &kStart, null, &kProg, 1);
        vn_karaoke_progress(50.0, &kStart, &kEnd, null, 1);
        vn_karaoke_progress(50.0, &kStart, &kEnd, &kProg, 0);
        vn_karaoke_progress(50.0, &kStart, &kEnd, &kProg, -4);
        Assert.Equal(999.0, kProg);

        foreach (var item in doc.RootElement.GetProperty("karaokeProgress").EnumerateArray())
        {
            double pos = item.GetProperty("position").GetDouble();
            double[] starts = item.GetProperty("starts").EnumerateArray().Select(e => e.GetDouble()).ToArray();
            double[] ends = item.GetProperty("ends").EnumerateArray().Select(e => e.GetDouble()).ToArray();
            double[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetDouble()).ToArray();
            double[] actual = new double[starts.Length];
            fixed (double* ps = starts, pe = ends, pp = actual)
            {
                vn_karaoke_progress(pos, ps, pe, pp, starts.Length);
            }
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.InRange(Math.Abs(actual[i] - expected[i]), 0.0, 1e-12);
            }
        }

        // Huge karaoke stress (4099 words)
        double[] hugeStarts = new double[4099];
        double[] hugeEnds = new double[4099];
        double[] hugeProg = new double[4099];
        for (int i = 0; i < hugeStarts.Length; i++)
        {
            hugeStarts[i] = i * 100.0;
            hugeEnds[i] = (i + 1) * 100.0;
        }
        fixed (double* ps = hugeStarts, pe = hugeEnds, pp = hugeProg)
        {
            vn_karaoke_progress(204950.0, ps, pe, pp, hugeStarts.Length);
        }
        Assert.Equal(-2.0, hugeProg[0]);
        Assert.InRange(Math.Abs(hugeProg[2049] - 0.5), 0.0, 1e-12);
        Assert.Equal(-1.0, hugeProg[4098]);
    }

    [Fact]
    public unsafe void AnimationMath_SpringsAndMotions_CharacterizeAllCasesAndCycles()
    {
        using var doc = LoadGolden("abi-and-math-cases.json");

        // Damped spring invalid arguments
        double[] segBuf = new double[32];
        fixed (double* pSeg = segBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(0.8, null, 8));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(0.8, pSeg, 3));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(0.8, pSeg, 6));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(0.0, pSeg, 8));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(-0.5, pSeg, 8));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(1.01, pSeg, 8));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(double.NaN, pSeg, 8));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments(double.PositiveInfinity, pSeg, 8));
        }

        foreach (var item in doc.RootElement.GetProperty("dampedSpringSegments").EnumerateArray())
        {
            double ratio = item.GetProperty("dampingRatio").GetDouble();
            int coeffCount = item.GetProperty("coefficientCount").GetInt32();
            double[] coeffs = new double[coeffCount];
            fixed (double* pCoeffs = coeffs)
            {
                Assert.Equal(VnOk, vn_damped_spring_build_segments(ratio, pCoeffs, coeffCount));
            }
            Assert.Equal(0.0, coeffs[0], 12);
            double lastEnd = coeffs[coeffCount - 4] + coeffs[coeffCount - 3] + coeffs[coeffCount - 2] + coeffs[coeffCount - 1];
            Assert.InRange(Math.Abs(lastEnd - 1.0), 0.0, 1e-12);
        }

        // Progress spring step: invalid args, NaN recovery, timeout, and full step-to-settle cycle
        VnProgressSpringState spring = default;
        byte finished = 0;
        Assert.Equal(VnErrInvalidArg, vn_progress_spring_step(null, 0.016, 1.0, 16.0, &finished));
        Assert.Equal(VnErrInvalidArg, vn_progress_spring_step(&spring, 0.016, 1.0, 16.0, null));

        spring = new VnProgressSpringState { DisplayRatio = double.NaN, TargetRatio = 1.5, SpringTargetRatio = 0.0, Velocity = double.PositiveInfinity, SettleFrames = -3 };
        Assert.Equal(VnOk, vn_progress_spring_step(&spring, 0.016, 1.0, 16.0, &finished));
        Assert.Equal(1, finished);
        Assert.Equal(1.0, spring.DisplayRatio);
        Assert.Equal(0.0, spring.Velocity);

        spring = new VnProgressSpringState { DisplayRatio = 0.0, TargetRatio = 0.8, SpringTargetRatio = 0.0, Velocity = 0.0, SettleFrames = 0 };
        double elapsedMs = 0.0;
        int steps = 0;
        do
        {
            elapsedMs += 16.6667;
            Assert.Equal(VnOk, vn_progress_spring_step(&spring, 0.0166667, 1.0, elapsedMs, &finished));
            Assert.InRange(spring.DisplayRatio, 0.0, 1.0);
            steps++;
        } while (finished == 0 && steps < 200);
        Assert.Equal(1, finished);
        Assert.Equal(0.8, spring.DisplayRatio, 6);
        Assert.True(steps > 5 && steps < 100);

        // Volume fill width & pulse RGB
        double fill = -1;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_fill_width(100, 0.5, null));
        foreach (var item in doc.RootElement.GetProperty("volumeFillWidth").EnumerateArray())
        {
            double level = item.GetProperty("level").ValueKind == JsonValueKind.Null ? double.NaN : item.GetProperty("level").GetDouble();
            Assert.Equal(VnOk, vn_animation_compute_volume_fill_width(item.GetProperty("width").GetDouble(), level, &fill));
            Assert.Equal(item.GetProperty("expected").GetDouble(), fill, 12);
        }

        byte r = 0, g = 0, b = 0;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_update_pulse_rgb(0.0, null, &g, &b));
        foreach (var item in doc.RootElement.GetProperty("updatePulseRgb").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_animation_compute_update_pulse_rgb(item.GetProperty("elapsedMs").GetDouble(), &r, &g, &b));
            Assert.Equal(item.GetProperty("r").GetByte(), r);
            Assert.Equal(item.GetProperty("g").GetByte(), g);
            Assert.Equal(item.GetProperty("b").GetByte(), b);
        }

        // Volume HUD state & palette
        VnVolumeHudLayoutOut hudLayout = default;
        byte[] tickStates = new byte[16];
        fixed (byte* pTicks = tickStates)
        {
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_state(0.5, 0, 0, 160, 28, 30, &hudLayout, pTicks, 16));
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_state(0.5, 0, 16, 160, 28, 30, null, pTicks, 16));
            Assert.Equal(VnErrBufferTooSmall, vn_animation_compute_volume_hud_state(0.5, 0, 16, 160, 28, 30, &hudLayout, pTicks, 15));

            foreach (var item in doc.RootElement.GetProperty("volumeHudState").EnumerateArray())
            {
                Assert.Equal(VnOk, vn_animation_compute_volume_hud_state(
                    item.GetProperty("volume").GetDouble(),
                    item.GetProperty("muted").GetByte(),
                    item.GetProperty("tickCount").GetInt32(),
                    item.GetProperty("trackWidth").GetDouble(),
                    item.GetProperty("labelWidth").GetDouble(),
                    item.GetProperty("minLeftX").GetDouble(),
                    &hudLayout, pTicks, tickStates.Length));
                Assert.Equal(item.GetProperty("expectedPct").GetInt32(), hudLayout.Percentage);
                Assert.Equal(item.GetProperty("expectedActiveTicks").GetInt32(), hudLayout.ActiveTicks);
                Assert.Equal(item.GetProperty("expectedHighlightStart").GetInt32(), hudLayout.HighlightStartTick);
                Assert.Equal(item.GetProperty("expectedIconCodepoint").GetInt32(), hudLayout.IconCodepoint);
                Assert.Equal(item.GetProperty("expectedLabelOffsetX").GetDouble(), hudLayout.LabelOffsetX, 6);
            }
        }

        uint[] argb = new uint[16];
        double[] scaleY = new double[16];
        fixed (uint* pArgb = argb)
        fixed (double* pScaleY = scaleY)
        {
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_palette(0, 0, 0, 0, 0, 0, 0, pArgb, pScaleY, 16));
            Assert.Equal(VnErrBufferTooSmall, vn_animation_compute_volume_hud_palette(16, 8, 3, 255, 0, 0, 1, pArgb, pScaleY, 8));
            Assert.Equal(VnOk, vn_animation_compute_volume_hud_palette(16, 8, 3, 200, 100, 50, 1, pArgb, pScaleY, 16));
            Assert.Equal(0xFF000000u | (200u << 16) | (100u << 8) | 50u, argb[0]);
            Assert.Equal(1.18, scaleY[7], 6);
            Assert.Equal(1.12, scaleY[6], 6);
            Assert.Equal(1.06, scaleY[5], 6);
            Assert.Equal(1.0, scaleY[4], 6);
            Assert.Equal(0x38FFFFFFu, argb[8]);
            Assert.Equal(0.86, scaleY[8], 6);
        }

        // Overscroll spring, HUD transition, category pill, switch, elastic slider overscroll, quick actions
        VnVolumeHudOverscrollOut overscroll = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_overscroll_spring(0.5, 0.1, null));
        Assert.Equal(VnOk, vn_animation_compute_volume_overscroll_spring(1.0, 0.15, &overscroll));
        Assert.Equal(0.0, overscroll.OriginX);
        Assert.True(overscroll.ScaleX > 1.0 && overscroll.TranslateX > 0.0);
        Assert.Equal(VnOk, vn_animation_compute_volume_overscroll_spring(0.0, -0.15, &overscroll));
        Assert.Equal(1.0, overscroll.OriginX);
        Assert.True(overscroll.ScaleX < 1.0 && overscroll.TranslateX < 0.0);
        Assert.Equal(VnOk, vn_animation_compute_volume_overscroll_spring(0.5, 0.05, &overscroll));
        Assert.Equal(0.5, overscroll.OriginX);
        Assert.Equal(1.0, overscroll.ScaleX);

        VnVolumeHudTransitionParamsOut trans = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_transition(1, 1, 1, 196, 32, 14, null));
        Assert.Equal(VnOk, vn_animation_compute_volume_hud_transition(1, 1, 1, 196, 32, 14, &trans));
        Assert.Equal(240.0, trans.TargetWidth);
        Assert.Equal(52.0, trans.TargetHeight);
        Assert.Equal(26.0, trans.TargetCornerRadius);
        Assert.Equal(10.0, trans.HudFromBlur);
        Assert.Equal(VnOk, vn_animation_compute_volume_hud_transition(0, 0, 0, double.NaN, -1, double.NaN, &trans));
        Assert.Equal(196.0, trans.TargetWidth);
        Assert.Equal(0.0, trans.HudToBlur);

        VnCategoryPillMotionOut pill = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_category_pill_motion(0, 50, 100, 0, 0, &pill));
        Assert.Equal(VnOk, vn_animation_compute_category_pill_motion(0, 50, 100, 80, 1, &pill));
        Assert.Equal(0, pill.DurationMs);
        Assert.Equal(1.0, pill.PeakScaleX);
        Assert.Equal(VnOk, vn_animation_compute_category_pill_motion(0, 50, 100, 80, 0, &pill));
        Assert.Equal(280, pill.DurationMs);

        VnSettingsSwitchMotionOut sw = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_settings_switch_motion(40, 18, 2, 1, 0, 0, null));
        Assert.Equal(VnOk, vn_animation_compute_settings_switch_motion(40, 18, 2, 1, 1, 0, &sw));
        Assert.Equal(18.0, sw.TargetX);
        Assert.Equal(1.15, sw.PressScaleX);
        Assert.Equal(-1.8, sw.PressShiftX);

        double sx = 0, sy = 0;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_elastic_slider_overscroll(10, 100, 0, null, &sy));
        Assert.Equal(VnOk, vn_animation_compute_elastic_slider_overscroll(0.2, 100, 0, &sx, &sy));
        Assert.Equal(1.0, sx);
        Assert.Equal(VnOk, vn_animation_compute_elastic_slider_overscroll(25.0, 100, 0, &sx, &sy));
        Assert.True(sx > 1.0 && sy < 1.0);

        VnQuickActionsSlideMotionOut qa = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_spotlight_quick_actions_motion(1, 720, 0, null));
        Assert.Equal(VnOk, vn_animation_compute_spotlight_quick_actions_motion(1, 720, 0, &qa));
        Assert.Equal(-57.6, qa.ResultsToX, 6);
        Assert.Equal(57.6, qa.ActionsFromX, 6);
        Assert.Equal(VnOk, vn_animation_compute_spotlight_quick_actions_motion(0, 720, 1, &qa));
        Assert.Equal(0, qa.EnterDurationMs);
    }

    [Fact]
    public unsafe void UiMotionAndParticles_CharacterizeLifecycleStaggerMorphAndVisualizer()
    {
        // Particles: invalid args, zero active count, and deterministic init -> step -> impulse -> dissolve cycle
        uint rng = 12345u;
        int r2 = 0;
        int active = 0;
        VnDustParticle[] particles = new VnDustParticle[180];
        fixed (VnDustParticle* p = particles)
        {
            Assert.Equal(VnErrInvalidArg, vn_dust_particles_init(null, 180, 100, 40, &rng, &r2, &active));
            Assert.Equal(VnErrInvalidArg, vn_dust_particles_init(p, 0, 100, 40, &rng, &r2, &active));
            Assert.Equal(VnErrInvalidArg, vn_dust_particles_step(p, -1, 100, 40, 0.016f, 0, 0, 1, &rng, &r2));
            Assert.Equal(VnOk, vn_dust_particles_step(p, 0, 100, 40, 0.016f, 0, 0, 1, &rng, &r2));
            Assert.Equal(VnErrInvalidArg, vn_dust_particles_dissolve_impulse(p, -1, 100, 40, 50, 20, &rng));

            for (int cycle = 0; cycle < 10; cycle++)
            {
                uint cRng = 0u; // verifies rng==0 fallback to 1
                int cR2 = 0;
                Assert.Equal(VnOk, vn_dust_particles_init(p, particles.Length, 200, 36, &cRng, &cR2, &active));
                Assert.InRange(active, 24, 180);
                for (int step = 0; step < 5; step++)
                {
                    Assert.Equal(VnOk, vn_dust_particles_step(p, active, 200, 36, 0.016f, 0, 0.0, 1.0, &cRng, &cR2));
                }
                Assert.Equal(VnOk, vn_dust_particles_dissolve_impulse(p, active, 200, 36, 100f, 18f, &cRng));
                Assert.Equal(VnOk, vn_dust_particles_step(p, active, 200, 36, 0.016f, 1, 0.5, 1.0, &cRng, &cR2));
            }

            // Determinism check with identical seed
            uint rngA = 42u, rngB = 42u;
            int r2A = 0, r2B = 0, actA = 0, actB = 0;
            VnDustParticle[] bufA = new VnDustParticle[64];
            VnDustParticle[] bufB = new VnDustParticle[64];
            fixed (VnDustParticle* pa = bufA, pb = bufB)
            {
                Assert.Equal(VnOk, vn_dust_particles_init(pa, 64, 120, 32, &rngA, &r2A, &actA));
                Assert.Equal(VnOk, vn_dust_particles_init(pb, 64, 120, 32, &rngB, &r2B, &actB));
                Assert.Equal(actA, actB);
                Assert.Equal(bufA[0].X, bufB[0].X);
                Assert.Equal(bufA[0].Vx, bufB[0].Vx);
            }
        }

        // Morph settings icon contour & points
        double[] rawSquare = [0, 0, 10, 0, 10, 10, 0, 10];
        double[] degenerate = [1, 1, 1, 1];
        double[] identity = [1, 0, 0, 1, 0, 0];
        double[] sampled = new double[32];
        double[] morphed = new double[32];
        double cx = 0, cy = 0, minX = 0, area = 0;
        int pointCount = 0;
        fixed (double* pRaw = rawSquare, pDeg = degenerate, pMat = identity, pSamp = sampled, pMorph = morphed)
        {
            Assert.Equal(VnErrInvalidArg, vn_morph_settings_icon_sample_contour(pRaw, 1, pMat, 1, 16, pSamp, 32, &cx, &cy, &minX, &area));
            Assert.Equal(VnErrBufferTooSmall, vn_morph_settings_icon_sample_contour(pRaw, 4, pMat, 1, 16, pSamp, 31, &cx, &cy, &minX, &area));
            Assert.Equal(VnErrFail, vn_morph_settings_icon_sample_contour(pDeg, 2, pMat, 1, 16, pSamp, 32, &cx, &cy, &minX, &area));
            Assert.Equal(VnOk, vn_morph_settings_icon_sample_contour(pRaw, 4, pMat, 1, 16, pSamp, 32, &cx, &cy, &minX, &area));
            Assert.Equal(5.0, cx, 6);
            Assert.Equal(5.0, cy, 6);
            Assert.Equal(0.0, minX, 6);
            Assert.Equal(100.0, area, 6);

            Assert.Equal(VnErrInvalidArg, vn_morph_settings_icon_compute_points(null, 0, null, 0, 20, 20, 0.5, 0, pMorph, 32, &pointCount));
            Assert.Equal(VnErrBufferTooSmall, vn_morph_settings_icon_compute_points(null, 0, null, 0, 20, 20, 0.5, 16, pMorph, 30, &pointCount));
            Assert.Equal(VnOk, vn_morph_settings_icon_compute_points(null, 0, null, 0, 20, 20, 1.0, 16, pMorph, 32, &pointCount));
            Assert.Equal(16, pointCount);
        }

        // Clipboard motion stagger, card delay, reflow
        int[] indices = [30, 10, 20, 10];
        int[] sortedPos = new int[4];
        int[] delays = new int[4];
        int singleDelay = 0;
        fixed (int* pIdx = indices, pPos = sortedPos, pDelays = delays)
        {
            Assert.Equal(VnErrInvalidArg, vn_clipboard_motion_compute_stagger(null, 4, 25, pPos, pDelays));
            Assert.Equal(VnOk, vn_clipboard_motion_compute_stagger(pIdx, 0, 25, null, null));
            Assert.Equal(VnOk, vn_clipboard_motion_compute_stagger(pIdx, 4, 25, pPos, pDelays));
            Assert.Equal([1, 3, 2, 0], sortedPos); // stable sort preserves 1 before 3
            Assert.Equal([25, 65, 105, 145], delays);

            Assert.Equal(VnErrInvalidArg, vn_clipboard_motion_card_delay(0, 10, 20, null));
            Assert.Equal(VnOk, vn_clipboard_motion_card_delay(12, 15, 20, &singleDelay));
            Assert.Equal(7 * 40 + 20, singleDelay);
            Assert.Equal(VnOk, vn_clipboard_motion_card_delay(-1, 3, 20, &singleDelay));
            Assert.Equal(2 * 40 + 20, singleDelay);
        }

        double layoutX = 0, offsetX = 0;
        byte shouldAnimate = 0;
        Assert.Equal(VnErrInvalidArg, vn_clipboard_motion_compute_reflow_offset(100, 10, 5, 90, 1, 95, 1, null, &offsetX, &shouldAnimate));
        Assert.Equal(VnOk, vn_clipboard_motion_compute_reflow_offset(100, 10, 5, 90, 1, 95, 1, &layoutX, &offsetX, &shouldAnimate));
        Assert.Equal(95.0, layoutX, 6);
        Assert.Equal(-5.0, offsetX, 6);
        Assert.Equal(0, shouldAnimate);

        // Visualizer step bars & morph quads
        double[] curH = [0.5, 0.5, 0.5, 0.5, 0.5];
        double[] smoothH = [0.5, 0.5, 0.5, 0.5, 0.5];
        double[] drawH = [0.4, 0.8, 0.6, 0.2, 1.0];
        double[] rects = new double[20];
        double[] quads = new double[40];
        double cr = 0, fOp = 0, mOp = 0, bOp = 0;
        byte settled = 0;
        fixed (double* pc = curH, ps = smoothH, pd = drawH, pr = rects, pq = quads)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_step_bars(pc, ps, pd, 0, 24, 24, 1, 1, 1, 0, pr, 20, &cr, &fOp, &mOp, &bOp, &settled));
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_step_bars(pc, ps, pd, 5, 24, 24, 1, 1, 1, 0, pr, 19, &cr, &fOp, &mOp, &bOp, &settled));
            Assert.Equal(VnOk, vn_visualizer_step_bars(pc, ps, pd, 5, 24, 24, 1, 1, 0.5, 0.09, pr, 20, &cr, &fOp, &mOp, &bOp, &settled));
            Assert.Equal(1, settled);
            Assert.Equal(0.5, mOp, 6);
            Assert.Equal(0.5, bOp, 6);

            Assert.Equal(VnErrInvalidArg, vn_visualizer_compute_morph_quads(null, 5, 24, 24, 0, 0, 1, pq, 40));
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_compute_morph_quads(pr, 5, 24, 24, 0, 0, 1, pq, 39));
            Assert.Equal(VnOk, vn_visualizer_compute_morph_quads(pr, 5, 24, 24, 1.0, 0.0, 1.0, pq, 40));
            Assert.All(quads, v => Assert.True(double.IsFinite(v)));
        }
    }

    [Fact]
    public unsafe void FormattingAndGeometryControls_CharacterizeNormalInvalidEmptyAndBoundary()
    {
        using var doc = LoadGolden("formatting-and-controls-cases.json");

        // WordClockFormatting
        Span<char> wcBuf = stackalloc char[128];
        int wcLen = 0;
        fixed (char* pOut = wcBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_word_clock_format_time(null, 0, 12, 0, null, 0, null, 0, null, 128, &wcLen));
            Assert.Equal(VnErrInvalidArg, vn_word_clock_format_time(null, 0, 12, 0, null, 0, null, 0, pOut, 0, &wcLen));
            Assert.Equal(VnErrInvalidArg, vn_word_clock_format_time(null, -1, 12, 0, null, 0, null, 0, pOut, 128, &wcLen));
            Assert.Equal(VnErrBufferTooSmall, vn_word_clock_format_time(null, 0, 12, 0, null, 0, null, 0, pOut, 3, &wcLen));
        }

        foreach (var item in doc.RootElement.GetProperty("wordClock").EnumerateArray())
        {
            string lang = item.GetProperty("lang").GetString()!;
            string prefix = item.GetProperty("prefix").GetString()!;
            string oclock = item.GetProperty("oclock").GetString()!;
            fixed (char* pLang = lang, pPref = prefix, pOc = oclock, pOut = wcBuf)
            {
                Assert.Equal(VnOk, vn_word_clock_format_time(
                    pLang, lang.Length,
                    item.GetProperty("hour24").GetInt32(),
                    item.GetProperty("minute").GetInt32(),
                    pPref, prefix.Length,
                    pOc, oclock.Length,
                    pOut, wcBuf.Length, &wcLen));
            }
            Assert.Equal(item.GetProperty("expected").GetString(), new string(wcBuf[..wcLen]));
        }

        // ProgressFormatting
        long dispTicks = 0;
        double ratio = 0;
        Assert.Equal(VnErrInvalidArg, vn_progress_interpolate_ticks(0, 100, 10, 1.0, 1, 0, 0, null, &ratio));
        foreach (var item in doc.RootElement.GetProperty("progressInterpolate").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_progress_interpolate_ticks(
                item.GetProperty("lastPos").GetInt64(),
                item.GetProperty("duration").GetInt64(),
                item.GetProperty("elapsed").GetInt64(),
                item.GetProperty("rate").GetDouble(),
                item.GetProperty("playing").GetByte(),
                item.GetProperty("throttled").GetByte(),
                item.GetProperty("web").GetByte(),
                &dispTicks, &ratio));
            Assert.Equal(item.GetProperty("expectedTicks").GetInt64(), dispTicks);
            Assert.Equal(item.GetProperty("expectedRatio").GetDouble(), ratio, 9);
        }

        Span<char> fmtBuf = stackalloc char[32];
        int fmtLen = 0;
        fixed (char* pFmt = fmtBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_progress_format_time(0, null, 32, &fmtLen));
            Assert.Equal(VnErrInvalidArg, vn_progress_format_time(0, pFmt, 0, &fmtLen));
            // Small cap triggers swprintf truncation -> VN_OK with outLen = 0
            Assert.Equal(VnOk, vn_progress_format_time(36610000000L, pFmt, 3, &fmtLen));
            Assert.Equal(0, fmtLen);

            foreach (var item in doc.RootElement.GetProperty("progressFormatTime").EnumerateArray())
            {
                Assert.Equal(VnOk, vn_progress_format_time(item.GetProperty("ticks").GetInt64(), pFmt, fmtBuf.Length, &fmtLen));
                Assert.Equal(item.GetProperty("expected").GetString(), new string(fmtBuf[..fmtLen]));
            }
        }

        // TimerFormatting
        long tTicks = 0;
        byte tValid = 0;
        Assert.Equal(VnErrInvalidArg, vn_timer_parse_custom_time(null, 0, null, &tValid));
        Assert.Equal(VnOk, vn_timer_parse_custom_time(null, 0, &tTicks, &tValid));
        Assert.Equal(0, tValid);
        foreach (var item in doc.RootElement.GetProperty("timerParse").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            fixed (char* pIn = input)
            {
                Assert.Equal(VnOk, vn_timer_parse_custom_time(pIn, input.Length, &tTicks, &tValid));
            }
            Assert.Equal(item.GetProperty("expectedValid").GetBoolean(), tValid != 0);
            Assert.Equal(item.GetProperty("expectedTicks").GetInt64(), tTicks);
        }

        fixed (char* pFmt = fmtBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_timer_format_remaining(0, null, 32, &fmtLen));
            foreach (var item in doc.RootElement.GetProperty("timerFormatRemaining").EnumerateArray())
            {
                Assert.Equal(VnOk, vn_timer_format_remaining(item.GetProperty("ticks").GetInt64(), pFmt, fmtBuf.Length, &fmtLen));
                Assert.Equal(item.GetProperty("expected").GetString(), new string(fmtBuf[..fmtLen]));
            }
        }

        long nextTicks = 0;
        byte changed = 0;
        const long oneMin = 600_000_000L;
        const long oneHour = 36_000_000_000L;
        const long oneDay = 24L * oneHour;
        Assert.Equal(VnErrInvalidArg, vn_timer_compute_adjust_ticks(oneMin, 1, null, &changed));
        Assert.Equal(VnOk, vn_timer_compute_adjust_ticks(oneMin, 0, &nextTicks, &changed));
        Assert.Equal(0, changed);
        Assert.Equal(VnOk, vn_timer_compute_adjust_ticks(oneMin, -1, &nextTicks, &changed));
        Assert.Equal(oneMin, nextTicks);
        Assert.Equal(0, changed);
        Assert.Equal(VnOk, vn_timer_compute_adjust_ticks(oneHour, 1, &nextTicks, &changed));
        Assert.Equal(oneHour + 5 * oneMin, nextTicks);
        Assert.Equal(1, changed);
        Assert.Equal(VnOk, vn_timer_compute_adjust_ticks(oneDay, 1, &nextTicks, &changed));
        Assert.Equal(oneDay + oneHour, nextTicks);

        double prog = 0;
        Assert.Equal(VnErrInvalidArg, vn_timer_compute_progress(100, 50, null));
        Assert.Equal(VnOk, vn_timer_compute_progress(0, 50, &prog));
        Assert.Equal(0.0, prog);
        Assert.Equal(VnOk, vn_timer_compute_progress(100, 25, &prog));
        Assert.Equal(0.75, prog, 9);

        // CalendarStripMath
        int totalDays = 0, clampedIdx = 0, centerIdx = 0, newIdx = 0, oldIdx = 0, stepCount = 0;
        double cellW = 0, hlDiam = 0, hlX = 0, stripX = 0, remaining = 0;
        Assert.Equal(VnErrInvalidArg, vn_calendar_get_geometry(null, &cellW, &hlDiam));
        Assert.Equal(VnOk, vn_calendar_get_geometry(&totalDays, &cellW, &hlDiam));
        Assert.Equal(11, totalDays);
        Assert.Equal(30.0, cellW);
        Assert.Equal(24.0, hlDiam);

        Assert.Equal(VnOk, vn_calendar_clamp_index(-5, &clampedIdx));
        Assert.Equal(0, clampedIdx);
        Assert.Equal(VnOk, vn_calendar_clamp_index(99, &clampedIdx));
        Assert.Equal(10, clampedIdx);

        Assert.Equal(VnOk, vn_calendar_strip_x_for_index(4, &stripX));
        Assert.Equal(VnOk, vn_calendar_center_index_from_strip_x(stripX, &centerIdx));
        Assert.Equal(4, centerIdx);
        Assert.Equal(VnOk, vn_calendar_highlight_x_for_index(4, &hlX));
        Assert.Equal(123.0, hlX, 6);
        Assert.Equal(VnOk, vn_calendar_center_index_from_strip_x(double.NaN, &centerIdx));
        Assert.Equal(1, centerIdx);

        Assert.Equal(VnErrInvalidArg, vn_calendar_compute_scroll_step(0, 120, 5, null, &newIdx, &oldIdx, &stepCount));
        foreach (var item in doc.RootElement.GetProperty("calendarScroll").EnumerateArray())
        {
            Assert.Equal(VnOk, vn_calendar_compute_scroll_step(
                item.GetProperty("acc").GetDouble(),
                item.GetProperty("delta").GetInt32(),
                item.GetProperty("curIdx").GetInt32(),
                &remaining, &newIdx, &oldIdx, &stepCount));
            Assert.Equal(item.GetProperty("expectedRemaining").GetDouble(), remaining, 6);
            Assert.Equal(item.GetProperty("expectedNewIdx").GetInt32(), newIdx);
            Assert.Equal(item.GetProperty("expectedStepCount").GetInt32(), stepCount);
        }

        // Analog clock
        double faceR = 0, hAng = 0, mAng = 0, sAng = 0;
        Assert.Equal(VnErrInvalidArg, vn_analog_clock_calculate_face_radius(100, 100, 4, null));
        Assert.Equal(VnOk, vn_analog_clock_calculate_face_radius(10, 20, 12, &faceR));
        Assert.Equal(0.0, faceR);
        Assert.Equal(VnOk, vn_analog_clock_calculate_face_radius(100, 80, 5, &faceR));
        Assert.Equal(35.0, faceR);

        Assert.Equal(VnErrInvalidArg, vn_analog_clock_compute_hand_angles(12, 0, 0, 0, null, &mAng, &sAng));
        Assert.Equal(VnOk, vn_analog_clock_compute_hand_angles(15, 30, 30, 500, &hAng, &mAng, &sAng));
        Assert.Equal(183.0, sAng, 6);
        Assert.Equal(183.05, mAng, 6);
        Assert.Equal(105.25416666666666, hAng, 6);

        VnClockTickSegment[] segments = new VnClockTickSegment[60];
        int writtenSegs = 0;
        fixed (VnClockTickSegment* pSegs = segments)
        {
            Assert.Equal(VnErrInvalidArg, vn_analog_clock_compute_ticks(50, 50, 40, null, 60, &writtenSegs));
            Assert.Equal(VnErrBufferTooSmall, vn_analog_clock_compute_ticks(50, 50, 40, pSegs, 59, &writtenSegs));
            Assert.Equal(0, writtenSegs);
            Assert.Equal(VnOk, vn_analog_clock_compute_ticks(50, 50, 40, pSegs, 60, &writtenSegs));
            Assert.Equal(60, writtenSegs);
            Assert.Equal(12, segments.Count(s => s.IsMajor == 1));
            Assert.Equal(50.0, segments[0].X1, 9);
            Assert.Equal(50.0 - 40.0 * 0.86, segments[0].Y1, 9);
        }

        // Elastic slider layout
        double frac = 0, stepSz = 0, snapped = 0, targetLeft = 0, fillW = 0, overflow = 0;
        int tickCnt = 0, overDir = 0;
        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_compute_metrics(5, 0, 10, 1, null, &stepSz, &tickCnt, &snapped));
        Assert.Equal(VnOk, vn_elastic_slider_compute_metrics(5.4, 0, 10, 1, &frac, &stepSz, &tickCnt, &snapped));
        Assert.Equal(0.54, frac, 6);
        Assert.Equal(10, tickCnt);
        Assert.Equal(5.0, snapped, 6);
        Assert.Equal(VnOk, vn_elastic_slider_compute_metrics(1e12, 0, 1e12, 1e-6, &frac, &stepSz, &tickCnt, &snapped));
        Assert.Equal(int.MaxValue, tickCnt);

        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_compute_indicator_layout(5, 0, 10, 0, 8, 12, &targetLeft, &fillW));
        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_compute_indicator_layout(5, 0, 10, 10, 6, 4, &targetLeft, &fillW));
        Assert.Equal(VnOk, vn_elastic_slider_compute_indicator_layout(5, 0, 10, 100, 10, 8, &targetLeft, &fillW));
        Assert.Equal(50.0, fillW, 6);
        Assert.Equal(46.0, targetLeft, 6);

        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_eval_mouse(50, 0, 10, 0, 10, 1, &overflow, &frac, &snapped, &overDir));
        Assert.Equal(VnOk, vn_elastic_slider_eval_mouse(0, 100, 10, 0, 10, 1, &overflow, &frac, &snapped, &overDir));
        Assert.Equal(-1, overDir);
        Assert.Equal(-10.0, overflow, 6);
        Assert.Equal(0.0, frac, 6);
        Assert.Equal(VnOk, vn_elastic_slider_eval_mouse(110, 100, 10, 0, 10, 1, &overflow, &frac, &snapped, &overDir));
        Assert.Equal(1, overDir);
        Assert.Equal(20.0, overflow, 6);
        Assert.Equal(1.0, frac, 6);

        // Highlighted text mask
        byte matched = 0;
        byte[] maskBuf = new byte[64];
        fixed (byte* pMask = maskBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_highlighted_text_fill_mask(null, -1, null, 0, pMask, 64, &matched));
            Assert.Equal(VnErrInvalidArg, vn_highlighted_text_fill_mask(null, 3, null, 0, pMask, 64, &matched));
            Assert.Equal(VnErrBufferTooSmall, vn_highlighted_text_fill_mask(null, 5, null, 0, pMask, 4, &matched));
            Assert.Equal(VnOk, vn_highlighted_text_fill_mask(null, 0, null, 0, pMask, 64, &matched));
            Assert.Equal(0, matched);

            foreach (var item in doc.RootElement.GetProperty("highlightedText").EnumerateArray())
            {
                string text = item.GetProperty("text").GetString()!;
                string query = item.GetProperty("query").GetString()!;
                byte[] expectedMask = item.GetProperty("expectedMask").EnumerateArray().Select(e => e.GetByte()).ToArray();
                byte[] actualMask = new byte[text.Length];
                fixed (char* pt = text, pq = query)
                fixed (byte* pm = actualMask)
                {
                    Assert.Equal(VnOk, vn_highlighted_text_fill_mask(pt, text.Length, pq, query.Length, pm, actualMask.Length, &matched));
                }
                Assert.Equal(item.GetProperty("expectedMatched").GetBoolean(), matched != 0);
                Assert.Equal(expectedMask, actualMask);
            }
        }
    }

    [Fact]
    public unsafe void MarkdownNativeAndManaged_CharacterizeSpansBoundariesPlainTextAndStream()
    {
        using var doc = LoadGolden("markdown-and-numberflow-cases.json");

        // Word spans: invalid args, length query, buffer too small, golden, huge 5000 words
        int written = 0;
        AiMarkdown.VnMarkdownWordSlice[] smallSpans = new AiMarkdown.VnMarkdownWordSlice[1];
        fixed (AiMarkdown.VnMarkdownWordSlice* pSmall = smallSpans)
        {
            Assert.Equal(VnErrInvalidArg, vn_markdown_scan_word_spans(null, -1, pSmall, 1, &written));
            Assert.Equal(VnErrInvalidArg, vn_markdown_scan_word_spans(null, 3, pSmall, 1, &written));
            Assert.Equal(VnErrInvalidArg, vn_markdown_scan_word_spans(null, 0, pSmall, 1, null));

            string twoWords = "one two";
            fixed (char* pTwo = twoWords)
            {
                // null outSpans + 0 cap queries count cleanly
                Assert.Equal(VnOk, vn_markdown_scan_word_spans(pTwo, twoWords.Length, null, 0, &written));
                Assert.Equal(2, written);
                Assert.Equal(VnErrBufferTooSmall, vn_markdown_scan_word_spans(pTwo, twoWords.Length, pSmall, 1, &written));
                Assert.Equal(2, written);
            }
        }

        foreach (var item in doc.RootElement.GetProperty("wordSpans").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            var expected = item.GetProperty("expected").EnumerateArray()
                .Select(e => (Start: e.GetProperty("start").GetInt32(), Len: e.GetProperty("len").GetInt32())).ToArray();
            AiMarkdown.VnMarkdownWordSlice[] spans = new AiMarkdown.VnMarkdownWordSlice[Math.Max(1, expected.Length + 2)];
            int count = AiMarkdown.ScanWordSpans(text, spans, out int statusWritten);
            Assert.Equal(VnOk, count);
            Assert.Equal(expected.Length, statusWritten);
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.Equal(expected[i].Start, spans[i].Start);
                Assert.Equal(expected[i].Len, spans[i].Length);
            }
        }

        string hugeMarkdown = string.Join(" ", Enumerable.Range(0, 5000).Select(i => $"w{i}"));
        AiMarkdown.VnMarkdownWordSlice[] hugeSpans = new AiMarkdown.VnMarkdownWordSlice[5000];
        Assert.Equal(VnOk, AiMarkdown.ScanWordSpans(hugeMarkdown, hugeSpans, out int hugeCount));
        Assert.Equal(5000, hugeCount);

        // Reveal prefix
        int revealEnd = 0;
        Assert.Equal(VnErrInvalidArg, vn_markdown_reveal_prefix(null, 0, 0, &revealEnd));
        Assert.Equal(VnErrInvalidArg, vn_markdown_reveal_prefix(null, 1, 1, &revealEnd));
        foreach (var item in doc.RootElement.GetProperty("revealPrefix").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            int words = item.GetProperty("words").GetInt32();
            Assert.Equal(item.GetProperty("expectedEnd").GetInt32(), AiMarkdown.RevealPrefixLength(text, words));
        }

        // Boundary summary & CloseSpans
        AiMarkdown.VnMarkdownBoundarySummary sum = default;
        Assert.Equal(VnErrInvalidArg, vn_markdown_scan_span_boundaries(null, -1, &sum));
        Assert.Equal(VnErrInvalidArg, vn_markdown_scan_span_boundaries(null, 2, &sum));

        Span<char> closerBuf = stackalloc char[16];
        int insertPos = 0, closerLen = 0;
        fixed (char* pCloser = closerBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_ai_markdown_close_stream_spans(null, 0, null, &insertPos, pCloser, 16, &closerLen));
            Assert.Equal(VnErrInvalidArg, vn_ai_markdown_close_stream_spans(null, 0, &sum, &insertPos, pCloser, 0, &closerLen));

            string fence = "````py\nx";
            fixed (char* pFence = fence)
            {
                Assert.Equal(VnOk, vn_markdown_scan_span_boundaries(pFence, fence.Length, &sum));
                Assert.Equal(VnErrBufferTooSmall, vn_ai_markdown_close_stream_spans(pFence, fence.Length, &sum, &insertPos, pCloser, 3, &closerLen));
            }
        }

        foreach (var item in doc.RootElement.GetProperty("closeSpans").EnumerateArray())
        {
            string md = item.GetProperty("markdown").GetString()!;
            Assert.Equal(item.GetProperty("expected").GetString(), AiMarkdown.CloseSpans(md));
        }

        // PlainTextPreview & Markdig pipeline fallback
        Assert.Equal(string.Empty, AiMarkdown.ToPlainTextPreview(null!));
        foreach (var item in doc.RootElement.GetProperty("plainTextPreview").EnumerateArray())
        {
            string md = item.GetProperty("markdown").GetString()!;
            Assert.Equal(item.GetProperty("expected").GetString(), AiMarkdown.ToPlainTextPreview(md));
        }

        // StreamRenderer incremental Advance on STA thread
        SharedStaTestRunner.Run(() =>
        {
            var renderer = new AiMarkdown.StreamRenderer();
            string source = "First **bold** paragraph.\n\n- item 1\n- item 2\n\n[unclosed link";
            int safety = 0;
            while (!renderer.Advance(source, words: 2, fadeMilliseconds: 0) && safety < 50)
            {
                safety++;
            }
            Assert.True(renderer.Advance(source, words: 2, fadeMilliseconds: 0));
            Assert.True(renderer.Document.Blocks.Count >= 2);
            var range = new TextRange(renderer.Document.ContentStart, renderer.Document.ContentEnd);
            Assert.Contains("First bold paragraph.", range.Text);
            Assert.Contains("item 2", range.Text);
        });
    }

    [Fact]
    public void NumberFlowValue_CharacterizesSplitDestinationClocksAndCulture()
    {
        using var doc = LoadGolden("markdown-and-numberflow-cases.json");
        var previousCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            Assert.Empty(NumberFlowValue.Split(string.Empty, string.Empty));
            var nonNumeric = NumberFlowValue.Split("abc", "def");
            Assert.Equal(["s:0:0", "s:0:1", "s:0:2"], nonNumeric.Select(p => p.Key));

            foreach (var item in doc.RootElement.GetProperty("numberFlowSplit").EnumerateArray())
            {
                var actual = NumberFlowValue.Split(item.GetProperty("text").GetString()!, item.GetProperty("previous").GetString()!);
                var expected = item.GetProperty("expectedParts");
                Assert.Equal(expected.GetArrayLength(), actual.Length);
                for (int i = 0; i < actual.Length; i++)
                {
                    var exp = expected[i];
                    Assert.Equal(exp.GetProperty("key").GetString(), actual[i].Key);
                    Assert.Equal(exp.GetProperty("char").GetString()![0], actual[i].Character);
                    Assert.Equal(exp.GetProperty("digit").GetInt32(), actual[i].Digit);
                    Assert.Equal(exp.GetProperty("trend").GetInt32(), actual[i].Trend);
                    Assert.Equal(exp.GetProperty("radix").GetInt32(), actual[i].Radix);
                }
            }

            foreach (var item in doc.RootElement.GetProperty("numberFlowDestination").EnumerateArray())
            {
                double dest = NumberFlowValue.Destination(
                    item.GetProperty("current").GetDouble(),
                    item.GetProperty("digit").GetInt32(),
                    item.GetProperty("trend").GetInt32(),
                    item.GetProperty("radix").GetInt32());
                Assert.Equal(item.GetProperty("expected").GetDouble(), dest, 12);
            }
        }
        finally
        {
            CultureInfo.CurrentCulture = previousCulture;
        }
    }

    [Fact]
    public void OrbGeometryAndSequence_CharacterizeAllStatesAndBagCycles()
    {
        using var doc = LoadGolden("orb-and-catalog-cases.json");
        var dots = new ThinkingOrbGeometry.Dot[ThinkingOrbGeometry.Capacity];

        foreach (var item in doc.RootElement.GetProperty("thinkingOrb").EnumerateArray())
        {
            var state = Enum.Parse<ThinkingOrbState>(item.GetProperty("state").GetString()!);
            double size = item.GetProperty("size").GetDouble();
            double seconds = item.GetProperty("seconds").GetDouble();
            int count = ThinkingOrbGeometry.WriteFrame(dots, state, size, seconds);
            Assert.Equal(item.GetProperty("expectedCount").GetInt32(), count);

            for (int i = 0; i < count; i++)
            {
                Assert.True(double.IsFinite(dots[i].X));
                Assert.True(double.IsFinite(dots[i].Y));
                Assert.True(double.IsFinite(dots[i].Z));
                Assert.True(dots[i].Radius >= 0.3);
                if (i > 0) Assert.True(dots[i].Z >= dots[i - 1].Z);
            }
        }

        Assert.Throws<ArgumentOutOfRangeException>(() =>
            ThinkingOrbGeometry.WriteFrame(dots, (ThinkingOrbState)999, 20.0, 0.0));

        using var sequence = new AgentOrbSequence(420);
        var expectedSeq = doc.RootElement.GetProperty("agentOrbSequenceSeed420First12")
            .EnumerateArray().Select(e => Enum.Parse<ThinkingOrbState>(e.GetString()!)).ToArray();
        var actualSeq = Enumerable.Range(0, expectedSeq.Length).Select(_ => sequence.Next()).ToArray();
        Assert.Equal(expectedSeq, actualSeq);
    }

    [Fact]
    public unsafe void CatalogParser_CharacterizesAllKindsInvalidArgsAndYouTubeApiKey()
    {
        using var doc = LoadGolden("orb-and-catalog-cases.json");

        // Direct ABI invalid arg & buffer too small checks
        int written = 0, keyWritten = 0, apiCode = 0, bestScore = 0;
        long numericId = 0;
        Span<char> smallBuf = stackalloc char[4];
        byte[] validJson = Encoding.UTF8.GetBytes("{\"candidates\":[{\"id\":\"123456789\",\"accesskey\":\"ABCDEFGHIJ\",\"song\":\"Yellow\",\"singer\":\"Coldplay\",\"duration\":200000}]}");
        fixed (byte* pBytes = validJson)
        fixed (char* pSmall = smallBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_catalog_select_utf8(pBytes, validJson.Length, 4, null, 0, null, 0, null, 0, 0, null, 0, 0, pSmall, 4, null, pSmall, 4, &keyWritten, &numericId, &apiCode, &bestScore));
            Assert.Equal(VnErrInvalidArg, vn_catalog_select_utf8(null, 10, 0, null, 0, null, 0, null, 0, 0, null, 0, 0, pSmall, 4, &written, pSmall, 4, &keyWritten, &numericId, &apiCode, &bestScore));
            Assert.Equal(VnErrInvalidArg, vn_catalog_select_utf8(pBytes, 0, 0, null, 0, null, 0, null, 0, 0, null, 0, 0, pSmall, 4, &written, pSmall, 4, &keyWritten, &numericId, &apiCode, &bestScore));
            Assert.Equal(VnErrInvalidArg, vn_catalog_select_utf8(pBytes, 2 * 1024 * 1024 + 1, 0, null, 0, null, 0, null, 0, 0, null, 0, 0, pSmall, 4, &written, pSmall, 4, &keyWritten, &numericId, &apiCode, &bestScore));
            Assert.Equal(VnErrInvalidArg, vn_catalog_select_utf8(pBytes, validJson.Length, 8, null, 0, null, 0, null, 0, 0, null, 0, 0, pSmall, 4, &written, pSmall, 4, &keyWritten, &numericId, &apiCode, &bestScore));

            string title = "Yellow", artist = "Coldplay";
            fixed (char* pt = title, pa = artist)
            {
                Assert.Equal(VnErrBufferTooSmall, vn_catalog_select_utf8(
                    pBytes, validJson.Length, 4, pt, title.Length, pa, artist.Length, null, 0, 200000, null, 0, 0,
                    pSmall, 4, &written, pSmall, 4, &keyWritten, &numericId, &apiCode, &bestScore));
                Assert.Equal(9, written);
                Assert.Equal(10, keyWritten);
            }
        }

        // Empty and >2MB bounds via vn_catalog_select_utf8
        Assert.Equal(default, SelectCatalogViaNative(ReadOnlySpan<byte>.Empty, 0, "A", "B"));
        byte[] oversized = new byte[2 * 1024 * 1024 + 1];
        Array.Fill(oversized, (byte)' ');
        Assert.Equal(default, SelectCatalogViaNative(oversized, 0, "A", "B"));

        foreach (var item in doc.RootElement.GetProperty("catalogSelect").EnumerateArray())
        {
            var sel = SelectCatalogViaNative(
                Encoding.UTF8.GetBytes(item.GetProperty("json").GetString()!),
                item.GetProperty("kind").GetInt32(),
                item.GetProperty("title").GetString()!,
                item.GetProperty("artist").GetString()!,
                item.GetProperty("milliseconds").GetInt64(),
                item.GetProperty("album").GetString());

            if (item.TryGetProperty("expectedText", out var expText))
                Assert.Equal(expText.GetString(), sel.Text);
            if (item.TryGetProperty("expectedKey", out var expKey))
                Assert.Equal(expKey.GetString(), sel.Key);
            if (item.TryGetProperty("expectedId", out var expId))
                Assert.Equal(expId.GetInt64(), sel.Id);
            if (item.TryGetProperty("expectedApiCode", out var expCode))
                Assert.Equal(expCode.GetInt32(), sel.ApiCode);
        }

        // YouTube API key extraction & persisted query check
        byte[] htmlKey = Encoding.UTF8.GetBytes("\"INNERTUBE_API_KEY\":\"AIzaSy1234567890\"");
        fixed (byte* pHtml = htmlKey)
        fixed (char* pSmall = smallBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_youtube_extract_api_key_utf8(pHtml, htmlKey.Length, pSmall, 4, null));
            Assert.Equal(VnErrInvalidArg, vn_youtube_extract_api_key_utf8(null, 5, pSmall, 4, &written));
            Assert.Equal(VnErrBufferTooSmall, vn_youtube_extract_api_key_utf8(pHtml, htmlKey.Length, pSmall, 4, &written));
            Assert.Equal(16, written);
        }

        foreach (var item in doc.RootElement.GetProperty("youtubeApiKey").EnumerateArray())
        {
            byte[] bytes = Encoding.UTF8.GetBytes(item.GetProperty("html").GetString()!);
            Assert.Equal(item.GetProperty("expected").GetString(), ExtractYouTubeApiKeyViaNative(bytes));
        }

        Assert.True(ContainsPersistedQueryNotFound("{\"error\":\"PersistedQueryNotFound\"}"u8));
        Assert.False(ContainsPersistedQueryNotFound("{}"u8));
        Assert.False(ContainsPersistedQueryNotFound(ReadOnlySpan<byte>.Empty));
    }

    private readonly record struct NativeCatalogSelection(string? Text, string? Key, long Id, int ApiCode);

    private static unsafe NativeCatalogSelection SelectCatalogViaNative(
        ReadOnlySpan<byte> bytes,
        int kind,
        string title,
        string artist,
        long targetMs = 0,
        string? album = null)
    {
        if (bytes.IsEmpty || bytes.Length > 2 * 1024 * 1024)
            return default;

        char[] outBuf = new char[1024];
        char[] keyBuf = new char[1024];
        string safeAlbum = album ?? string.Empty;
        int written = 0, keyWritten = 0, apiCode = 0, bestScore = 0;
        long numericId = 0;

        fixed (byte* pBytes = bytes)
        fixed (char* pTitle = title, pArtist = artist, pAlbum = safeAlbum, pOut = outBuf, pKey = keyBuf)
        {
            int status = vn_catalog_select_utf8(
                pBytes, bytes.Length, kind,
                pTitle, title.Length, pArtist, artist.Length, pAlbum, safeAlbum.Length,
                targetMs, null, 0, 0,
                pOut, outBuf.Length, &written, pKey, keyBuf.Length, &keyWritten,
                &numericId, &apiCode, &bestScore);
            if (status != VnOk)
                return default;
        }

        return new NativeCatalogSelection(
            written > 0 ? new string(outBuf, 0, written) : null,
            keyWritten > 0 ? new string(keyBuf, 0, keyWritten) : null,
            numericId,
            apiCode);
    }

    private static unsafe string? ExtractYouTubeApiKeyViaNative(ReadOnlySpan<byte> html)
    {
        if (html.IsEmpty) return null;
        Span<char> key = stackalloc char[128];
        int written = 0;
        fixed (byte* pHtml = html)
        fixed (char* pKey = key)
        {
            return vn_youtube_extract_api_key_utf8(pHtml, html.Length, pKey, key.Length, &written) == VnOk && written > 0
                ? new string(key[..written])
                : null;
        }
    }

    private static bool ContainsPersistedQueryNotFound(ReadOnlySpan<byte> utf8) =>
        !utf8.IsEmpty &&
        Encoding.UTF8.GetString(utf8).Contains("PERSISTEDQUERYNOTFOUND", StringComparison.OrdinalIgnoreCase);

    [Fact]
    public unsafe void ConcurrentCalls_AreThreadSafeAcrossNativeAndManagedComponents()
    {
        var previousCulture = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        try
        {
            Parallel.For(0, 32, i =>
            {
                NativeAbi.Info info = default;
                Assert.Equal(VnOk, vn_abi_query((uint)sizeof(NativeAbi.Info), &info));
                NativeAbi.Validate(info);

                double[] bezier = new double[17];
                fixed (double* pb = bezier)
                {
                    vn_bezier_samples(0.25, 0.75, pb, 16, bezier.Length);
                }
                Assert.Equal(1.0, bezier[16], 12);

                double[] starts = [0, 100, 200, 300, 400];
                double[] ends = [100, 200, 300, 400, 500];
                double[] prog = new double[5];
                fixed (double* ps = starts, pe = ends, pp = prog)
                {
                    vn_karaoke_progress(250.0, ps, pe, pp, 5);
                }
                Assert.Equal(0.5, prog[2], 12);

                string md = $"**bold {i} _nested";
                Assert.Equal($"**bold {i} _nested_**", AiMarkdown.CloseSpans(md));

                var dots = new ThinkingOrbGeometry.Dot[ThinkingOrbGeometry.Capacity];
                int count = ThinkingOrbGeometry.WriteFrame(dots, ThinkingOrbState.Solving, 32.0, 0.1 * i);
                Assert.Equal(152, count);

                var parts = NumberFlowValue.Split($"{100 + i}", $"{99 + i}");
                Assert.Equal("n:0:i:0", parts[^1].Key);

                var sel = SelectCatalogViaNative(
                    "{\"candidates\":[{\"id\":\"998877\",\"accesskey\":\"KEY\",\"song\":\"Yellow\",\"singer\":\"Coldplay\",\"duration\":266773}]}"u8,
                    4, "Yellow", "Coldplay", 266773);
                Assert.Equal("998877", sel.Text);
            });
        }
        finally
        {
            CultureInfo.CurrentCulture = previousCulture;
        }
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_create(byte hasSeed, int seed, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_clone(long handle, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_next(long handle, out uint outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_markdown_parse_ir_utf8(
        byte* md, uint mdLen, uint flags, VnOwnedBytes* outPostcardIr);

    [Fact]
    public unsafe void RustAbi22M01_SafeHandleLeakAndErrorPaths_AreClean()
    {
        const int leakIterations = 1000;
        for (int i = 0; i < leakIterations; i++)
        {
            using var handle = VnOrbSequenceSafeHandle.Create(420 + i);
            Assert.False(handle.IsInvalid);
            uint first = handle.Next();
            Assert.InRange(first, 3u, 6u);

            using var cloned = handle.Clone();
            Assert.False(cloned.IsInvalid);
            Assert.Equal(handle.Next(), cloned.Next());
        }

        Assert.Equal(VnErrInvalidArg, vn_orb_sequence_clone(0, out _));
        Assert.Equal(VnErrInvalidArg, vn_orb_sequence_next(0, out _));
        Assert.Equal(VnErrInvalidArg, vn_orb_sequence_destroy(0));
        Assert.Equal(VnErrInvalidArg, vn_orb_sequence_destroy(-1));

        // UTF-16 surrogate pair indexing parity in HighlightedText
        string surrogateText = "🪷 target";
        bool[] mask = HighlightedText.BuildMatchMask(surrogateText, "target");
        Assert.Equal(surrogateText.Length, mask.Length);
        Assert.False(mask[0]);
        Assert.False(mask[1]);
        Assert.False(mask[2]);
        for (int i = 3; i < surrogateText.Length; i++)
        {
            Assert.True(mask[i]);
        }

        Assert.Equal("hello world", AiMarkdown.ToPlainTextPreview("hello **world"));
        Assert.Equal("It's \nEleven\nForty Five", WordClock.FormatTime("en", "It's ", string.Empty, 11, 45));

        string longLang = new string('e', 40);
        string longPrefix = new string('đ', 80) + " ";
        string longOclock = " " + new string('ộ', 80);
        string formattedLong = WordClock.FormatTime(longLang, longPrefix, longOclock, 12, 0);
        Assert.StartsWith(longPrefix, formattedLong, StringComparison.Ordinal);
        Assert.EndsWith(longOclock, formattedLong, StringComparison.Ordinal);
    }

    [Fact]
    public unsafe void DualBackendRouter_M01RepresentativeExports_MatchCppAndRust()
    {
        using var router = new NativeBackendRouter();

        // 1. Bezier
        var cppBezier = (delegate* unmanaged[Stdcall]<double, double, double*, int, int, void>)router.GetExportPointer(router.CppModule, "vn_bezier_samples");
        var rustBezier = (delegate* unmanaged[Stdcall]<double, double, double*, int, int, void>)router.GetExportPointer(router.RustModule, "vn_bezier_samples");
        double[] bCpp = new double[33], bRust = new double[33];
        fixed (double* pc = bCpp, pr = bRust)
        {
            cppBezier(0.42, 0.58, pc, 32, 33);
            rustBezier(0.42, 0.58, pr, 32, 33);
        }
        AssertDoubleClose("bezier", bCpp, bRust, 1e-12);

        // 2. Karaoke
        var cppKaraoke = (delegate* unmanaged[Stdcall]<double, double*, double*, double*, int, void>)router.GetExportPointer(router.CppModule, "vn_karaoke_progress");
        var rustKaraoke = (delegate* unmanaged[Stdcall]<double, double*, double*, double*, int, void>)router.GetExportPointer(router.RustModule, "vn_karaoke_progress");
        double[] starts = [0, 100, 200, 350], ends = [90, 200, 300, 500], kCpp = new double[4], kRust = new double[4];
        fixed (double* ps = starts, pe = ends, pkc = kCpp, pkr = kRust)
        {
            cppKaraoke(250.0, ps, pe, pkc, 4);
            rustKaraoke(250.0, ps, pe, pkr, 4);
        }
        AssertDoubleClose("karaoke", kCpp, kRust, 1e-12);

        // 3. Dust init + step
        var cppDustInit = (delegate* unmanaged[Stdcall]<VnDustParticle*, int, double, double, uint*, int*, int*, int>)router.GetExportPointer(router.CppModule, "vn_dust_particles_init");
        var rustDustInit = (delegate* unmanaged[Stdcall]<VnDustParticle*, int, double, double, uint*, int*, int*, int>)router.GetExportPointer(router.RustModule, "vn_dust_particles_init");
        var cppDustStep = (delegate* unmanaged[Stdcall]<VnDustParticle*, int, double, double, float, byte, double, double, uint*, int*, int>)router.GetExportPointer(router.CppModule, "vn_dust_particles_step");
        var rustDustStep = (delegate* unmanaged[Stdcall]<VnDustParticle*, int, double, double, float, byte, double, double, uint*, int*, int>)router.GetExportPointer(router.RustModule, "vn_dust_particles_step");
        VnDustParticle[] dCpp = new VnDustParticle[180], dRust = new VnDustParticle[180];
        uint rngC = 12345u, rngR = 12345u;
        int r2C = 0, r2R = 0, actC = 0, actR = 0;
        fixed (VnDustParticle* pdc = dCpp, pdr = dRust)
        {
            NativeBackendRouter.CompareStatus("m01", "vn_dust_particles_init",
                cppDustInit(pdc, 180, 240.0, 40.0, &rngC, &r2C, &actC),
                rustDustInit(pdr, 180, 240.0, 40.0, &rngR, &r2R, &actR));
            Assert.Equal(actC, actR);
            NativeBackendRouter.CompareStatus("m01", "vn_dust_particles_step",
                cppDustStep(pdc, actC, 240.0, 40.0, 1f / 60f, 0, 0.0, 1.0, &rngC, &r2C),
                rustDustStep(pdr, actR, 240.0, 40.0, 1f / 60f, 0, 0.0, 1.0, &rngR, &r2R));
            for (int i = 0; i < actC; i++)
            {
                Assert.Equal(dCpp[i].X, dRust[i].X, 4);
                Assert.Equal(dCpp[i].Y, dRust[i].Y, 4);
                Assert.Equal(dCpp[i].Alpha, dRust[i].Alpha, 4);
                Assert.Equal(dCpp[i].TintIndex, dRust[i].TintIndex);
            }
        }

        // 4. Markdown close spans
        var cppScan = (delegate* unmanaged[Stdcall]<char*, int, AiMarkdown.VnMarkdownBoundarySummary*, int>)router.GetExportPointer(router.CppModule, "vn_markdown_scan_span_boundaries");
        var rustScan = (delegate* unmanaged[Stdcall]<char*, int, AiMarkdown.VnMarkdownBoundarySummary*, int>)router.GetExportPointer(router.RustModule, "vn_markdown_scan_span_boundaries");
        var cppClose = (delegate* unmanaged[Stdcall]<char*, int, AiMarkdown.VnMarkdownBoundarySummary*, int*, char*, int, int*, int>)router.GetExportPointer(router.CppModule, "vn_ai_markdown_close_stream_spans");
        var rustClose = (delegate* unmanaged[Stdcall]<char*, int, AiMarkdown.VnMarkdownBoundarySummary*, int*, char*, int, int*, int>)router.GetExportPointer(router.RustModule, "vn_ai_markdown_close_stream_spans");
        string mdInput = "```rust\nlet x = **bold";
        AiMarkdown.VnMarkdownBoundarySummary sumC = default, sumR = default;
        Span<char> closerC = stackalloc char[64], closerR = stackalloc char[64];
        int insC = 0, insR = 0, lenC = 0, lenR = 0;
        fixed (char* pMd = mdInput, pCc = closerC, pCr = closerR)
        {
            NativeBackendRouter.CompareStatus("m01", "vn_markdown_scan_span_boundaries",
                cppScan(pMd, mdInput.Length, &sumC),
                rustScan(pMd, mdInput.Length, &sumR));
            NativeBackendRouter.CompareStruct("m01", "vn_markdown_scan_span_boundaries", in sumC, in sumR);
            NativeBackendRouter.CompareStatus("m01", "vn_ai_markdown_close_stream_spans",
                cppClose(pMd, mdInput.Length, &sumC, &insC, pCc, 64, &lenC),
                rustClose(pMd, mdInput.Length, &sumR, &insR, pCr, 64, &lenR));
            Assert.Equal(insC, insR);
            Assert.Equal(closerC[..lenC].ToString(), closerR[..lenR].ToString());
        }

        // 5. Catalog select
        var cppCat = (delegate* unmanaged[Stdcall]<byte*, int, int, char*, int, char*, int, char*, int, long, byte*, int, long, char*, int, int*, char*, int, int*, long*, int*, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_catalog_select_utf8");
        var rustCat = (delegate* unmanaged[Stdcall]<byte*, int, int, char*, int, char*, int, char*, int, long, byte*, int, long, char*, int, int*, char*, int, int*, long*, int*, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_catalog_select_utf8");
        byte[] catJson = "{\"candidates\":[{\"id\":\"998877\",\"accesskey\":\"KEY\",\"song\":\"Yellow\",\"singer\":\"Coldplay\",\"duration\":266773}]}"u8.ToArray();
        Span<char> outC = stackalloc char[64], outR = stackalloc char[64], keyC = stackalloc char[64], keyR = stackalloc char[64];
        int wC = 0, wR = 0, kwC = 0, kwR = 0, acC = 0, acR = 0, scC = 0, scR = 0;
        long idC = 0, idR = 0;
        fixed (byte* pJson = catJson)
        fixed (char* pTitle = "Yellow", pArtist = "Coldplay", pOutC = outC, pOutR = outR, pKeyC = keyC, pKeyR = keyR)
        {
            NativeBackendRouter.CompareStatus("m01", "vn_catalog_select_utf8",
                cppCat(pJson, catJson.Length, 4, pTitle, 6, pArtist, 8, null, 0, 266773, null, 0, 0, pOutC, 64, &wC, pKeyC, 64, &kwC, &idC, &acC, &scC),
                rustCat(pJson, catJson.Length, 4, pTitle, 6, pArtist, 8, null, 0, 266773, null, 0, 0, pOutR, 64, &wR, pKeyR, 64, &kwR, &idR, &acR, &scR));
            Assert.Equal(outC[..wC].ToString(), outR[..wR].ToString());
            Assert.Equal(keyC[..kwC].ToString(), keyR[..kwR].ToString());
            Assert.Equal(scC, scR);
        }

        // 6. WordClock
        var cppWord = (delegate* unmanaged[Stdcall]<char*, int, int, int, char*, int, char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.CppModule, "vn_word_clock_format_time");
        var rustWord = (delegate* unmanaged[Stdcall]<char*, int, int, int, char*, int, char*, int, char*, int, int*, int>)
            router.GetExportPointer(router.RustModule, "vn_word_clock_format_time");
        Span<char> wcC = stackalloc char[64], wcR = stackalloc char[64];
        int wcLenC = 0, wcLenR = 0;
        fixed (char* pLang = "en", pPref = "It's ", pOc = "o'clock", pWcC = wcC, pWcR = wcR)
        {
            NativeBackendRouter.CompareStatus("m01", "vn_word_clock_format_time",
                cppWord(pLang, 2, 11, 45, pPref, 5, pOc, 7, pWcC, 64, &wcLenC),
                rustWord(pLang, 2, 11, 45, pPref, 5, pOc, 7, pWcR, 64, &wcLenR));
            Assert.Equal(wcC[..wcLenC].ToString(), wcR[..wcLenR].ToString());
        }

        // 7. Visualizer step_bars & compute_morph_quads
        var cppVisStep = (delegate* unmanaged[Stdcall]<double*, double*, double*, int, double, double, double, double, double, double, double*, int, double*, double*, double*, double*, byte*, int>)
            router.GetExportPointer(router.CppModule, "vn_visualizer_step_bars");
        var rustVisStep = (delegate* unmanaged[Stdcall]<double*, double*, double*, int, double, double, double, double, double, double, double*, int, double*, double*, double*, double*, byte*, int>)
            router.GetExportPointer(router.RustModule, "vn_visualizer_step_bars");
        var cppVisMorph = (delegate* unmanaged[Stdcall]<double*, int, double, double, double, double, double, double*, int, int>)
            router.GetExportPointer(router.CppModule, "vn_visualizer_compute_morph_quads");
        var rustVisMorph = (delegate* unmanaged[Stdcall]<double*, int, double, double, double, double, double, double*, int, int>)
            router.GetExportPointer(router.RustModule, "vn_visualizer_compute_morph_quads");
        double[] vh = [0.2, 0.5, 0.8, 0.4, 0.1], vsm = [0.2, 0.5, 0.8, 0.4, 0.1], vdr = [0.2, 0.5, 0.8, 0.4, 0.1];
        double[] rC = new double[20], rR = new double[20], qC = new double[40], qR = new double[40];
        double crC = 0, crR = 0, foC = 0, foR = 0, moC = 0, moR = 0, boC = 0, boR = 0;
        byte dsC = 0, dsR = 0;
        fixed (double* pvh = vh, pvsm = vsm, pvdr = vdr, prC = rC, prR = rR, pqC = qC, pqR = qR)
        {
            NativeBackendRouter.CompareStatus("m01", "vn_visualizer_step_bars",
                cppVisStep(pvh, pvsm, pvdr, 5, 24.0, 24.0, 1.25, 1.25, 0.85, 0.10, prC, 20, &crC, &foC, &moC, &boC, &dsC),
                rustVisStep(pvh, pvsm, pvdr, 5, 24.0, 24.0, 1.25, 1.25, 0.85, 0.10, prR, 20, &crR, &foR, &moR, &boR, &dsR));
            Assert.Equal(crC, crR, 12);
            Assert.Equal(foC, foR, 12);
            Assert.Equal(moC, moR, 12);
            Assert.Equal(boC, boR, 12);
            Assert.Equal(dsC, dsR);
            AssertDoubleClose("visualizer_rects", rC, rR, 1e-12);

            NativeBackendRouter.CompareStatus("m01", "vn_visualizer_compute_morph_quads",
                cppVisMorph(prC, 5, 24.0, 24.0, 0.5, 0.25, 0.5, pqC, 40),
                rustVisMorph(prR, 5, 24.0, 24.0, 0.5, 0.25, 0.5, pqR, 40));
            AssertDoubleClose("visualizer_quads", qC, qR, 1e-12);
        }

        // 8. Rust-native ABI 2.2 checks (orb_sequence, orb_frames, number_flow) via router.RustModule
        Assert.NotEqual(0, router.GetExportPointer(router.RustModule, "vn_orb_sequence_create"));
        Assert.NotEqual(0, router.GetExportPointer(router.RustModule, "vn_orb_write_frame"));
        Assert.NotEqual(0, router.GetExportPointer(router.RustModule, "vn_number_flow_split_utf8"));
    }

    [Fact]
    public unsafe void MarkdigBaseline_MixedGfm4KiBAnd64KiB_ReportsLatencyAndGcVsRust()
    {
        const string chunk =
            "## Stream Section\n\n" +
            "Paragraph with **bold**, *italic*, ~~strike~~, `inline_code()`, and " +
            "[link](https://example.com/path).\n\n" +
            "- [x] Completed task item\n" +
            "- [ ] Pending item with `tag`\n\n" +
            "> Quote line with **emphasis**\n\n" +
            "| ColA | ColB |\n| :--- | ---: |\n| 123 | 456 |\n\n" +
            "```rust\nlet x = 42;\n```\n\n";

        string BuildMixedMarkdown(int targetBytes)
        {
            var sb = new StringBuilder(targetBytes + chunk.Length);
            while (sb.Length < targetBytes) sb.Append(chunk);
            return sb.ToString(0, targetBytes);
        }

        string md4k = BuildMixedMarkdown(4096);
        string md64k = BuildMixedMarkdown(64 * 1024);
        byte[] utf8_4k = Encoding.UTF8.GetBytes(md4k);
        byte[] utf8_64k = Encoding.UTF8.GetBytes(md64k);

        (double MedianUs, double P95Us, long BytesPerOp) MeasureMarkdig(string md)
        {
            for (int i = 0; i < 10; i++) _ = MarkdownWpfRenderer.Parse(md);
            double[] samplesUs = new double[100];
            long gcBefore = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 100; i++)
            {
                long t0 = Stopwatch.GetTimestamp();
                var doc = MarkdownWpfRenderer.Parse(md);
                long t1 = Stopwatch.GetTimestamp();
                Assert.NotEmpty(doc);
                samplesUs[i] = (t1 - t0) * 1_000_000.0 / Stopwatch.Frequency;
            }
            long gcAfter = GC.GetAllocatedBytesForCurrentThread();
            Array.Sort(samplesUs);
            return (samplesUs[50], samplesUs[95], (gcAfter - gcBefore) / 100);
        }

        (double MedianUs, double P95Us, long BytesPerOp) MeasureRustIr(byte[] utf8)
        {
            fixed (byte* p = utf8)
            {
                for (int i = 0; i < 10; i++)
                {
                    VnOwnedBytes warm = default;
                    Assert.Equal(VnOk, vn_markdown_parse_ir_utf8(p, (uint)utf8.Length, 0, &warm));
                    warm.Free();
                }
                double[] samplesUs = new double[100];
                long gcBefore = GC.GetAllocatedBytesForCurrentThread();
                for (int i = 0; i < 100; i++)
                {
                    VnOwnedBytes owned = default;
                    long t0 = Stopwatch.GetTimestamp();
                    int rc = vn_markdown_parse_ir_utf8(p, (uint)utf8.Length, 0, &owned);
                    int irLen = (int)owned.Len;
                    owned.Free();
                    long t1 = Stopwatch.GetTimestamp();
                    Assert.Equal(VnOk, rc);
                    Assert.True(irLen > 0);
                    samplesUs[i] = (t1 - t0) * 1_000_000.0 / Stopwatch.Frequency;
                }
                long gcAfter = GC.GetAllocatedBytesForCurrentThread();
                Array.Sort(samplesUs);
                return (samplesUs[50], samplesUs[95], (gcAfter - gcBefore) / 100);
            }
        }

        var c4 = MeasureMarkdig(md4k);
        var r4 = MeasureRustIr(utf8_4k);
        var c64 = MeasureMarkdig(md64k);
        var r64 = MeasureRustIr(utf8_64k);

        _output.WriteLine($"Markdig 4 KiB  : median={c4.MedianUs:F2} us, p95={c4.P95Us:F2} us, managed_gc={c4.BytesPerOp} B/op");
        _output.WriteLine($"Rust IR 4 KiB  : median={r4.MedianUs:F2} us, p95={r4.P95Us:F2} us, managed_gc={r4.BytesPerOp} B/op");
        _output.WriteLine($"Markdig 64 KiB : median={c64.MedianUs:F2} us, p95={c64.P95Us:F2} us, managed_gc={c64.BytesPerOp} B/op");
        _output.WriteLine($"Rust IR 64 KiB : median={r64.MedianUs:F2} us, p95={r64.P95Us:F2} us, managed_gc={r64.BytesPerOp} B/op");
    }

    private static void AssertDoubleClose(string label, ReadOnlySpan<double> cpp, ReadOnlySpan<double> rust, double tol)
    {
        Assert.Equal(cpp.Length, rust.Length);
        for (int i = 0; i < cpp.Length; i++)
        {
            Assert.True(Math.Abs(cpp[i] - rust[i]) <= tol,
                $"{label}[{i}] mismatch: cpp={cpp[i]}, rust={rust[i]}");
        }
    }
}
