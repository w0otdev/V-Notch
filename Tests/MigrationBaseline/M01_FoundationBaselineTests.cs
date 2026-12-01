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

    private const int VnOk = (int)NativeStatus.Ok;
    private const int VnErrInvalidArg = (int)NativeStatus.InvalidArgument;
    private const int VnErrBufferTooSmall = (int)NativeStatus.BufferTooSmall;
    private const int VnErrFail = (int)NativeStatus.Failure;

    [StructLayout(LayoutKind.Sequential)]
    private struct VnBezierSamplesRequest
    {
        public double P1, P2;
        public int Intervals, Cap;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnKaraokeProgressRequest
    {
        public double Pos;
        public double* Starts;
        public double* Ends;
        public int Count, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDampedSpringRequest
    {
        public double DampingRatio;
        public int CoefficientCount, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnProgressSpringStateV2
    {
        public double DisplayRatio, TargetRatio, SpringTargetRatio, Velocity, PlaybackRate, ElapsedMs;
        public int SettleFrames, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVolumeHudStateRequest
    {
        public double Volume, TrackWidth, LabelWidth, MinLeftX;
        public int TickCount;
        public byte Muted;
        private byte _pad0, _pad1, _pad2;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVolumeHudLayoutOut
    {
        public int Percentage, ActiveTicks, HighlightStartTick, IconCodepoint;
        public double LabelOffsetX;
        private long _pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVolumeHudPaletteRequest
    {
        public int TickCount, ActiveTicks, HighlightStartTick;
        public byte MediaR, MediaG, MediaB, HasMediaTint;
        private long _pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVolumeHudOverscrollOut
    {
        public double ScaleX, ScaleY, TranslateX, OriginX;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVolumeHudTransitionRequest
    {
        public double CollapsedWidth, CollapsedHeight, CollapsedRadius;
        public byte Entering, IslandMode, EnableBlur;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVolumeHudTransitionParamsOut
    {
        public double HudFromScaleX, HudFromScaleY, HudToScaleX, HudToScaleY;
        public double HudFromTranslateY, HudToTranslateY, HudFromBlur, HudToBlur;
        public double MediaToScale, MediaToBlur, TargetWidth, TargetHeight, TargetCornerRadius;
        public int MorphDurationMs, FadeDurationMs;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnCategoryPillMotionRequest
    {
        public double CurrentX, CurrentWidth, TargetX, TargetWidth;
        public byte ReducedMotion;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnCategoryPillMotionOut
    {
        public double StartScaleX, PeakScaleX, SettleOvershootScaleX;
        public double DipScaleY, ReboundScaleY, ContentPopScale, GlowPeakOpacity;
        public int PeakTimeMs, SettleOvershootTimeMs, DurationMs, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSettingsSwitchRequest
    {
        public double TrackWidth, ThumbWidth, MarginX;
        public byte IsChecked, IsPressed, ReducedMotion;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSettingsSwitchMotionOut
    {
        public double TargetX, PeakScaleX, DipScaleY, ReboundScaleX, ReboundScaleY;
        public double PressScaleX, PressScaleY, PressShiftX;
        public int PeakTimeMs, ReboundTimeMs, DurationMs, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderOverscrollRequest
    {
        public double OverflowPx, UsableWidth;
        public byte ReducedMotion;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderOverscrollOut
    {
        public double ScaleX, ScaleY;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSpotlightQuickActionsRequest
    {
        public double ViewportWidth;
        public byte Entering, ReducedMotion;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnQuickActionsSlideMotionOut
    {
        public double ResultsFromX, ResultsToX, ActionsFromX, ActionsToX, ItemSlideX;
        public int ExitDurationMs, EnterDurationMs, StaggerStepMs, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustParticleV2
    {
        public float X, Y, Vx, Vy, BaseRadius, Radius, PeakAlpha, Alpha, Life, LifeSpeed, TwinklePhase;
        public byte TintIndex;
        private byte _pad0, _pad1, _pad2;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustInitRequest
    {
        public double Width, Height;
        public uint RngState;
        public int R2Sequence;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustStepRequest
    {
        public double Width, Height, Dt, Speed, Opacity, BurstX, BurstY;
        public float BurstStrength;
        public uint RngState;
        public int R2Sequence;
        public ushort Flags;
        public byte IsDissolving;
        private byte _reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMorphSampleContourRequest
    {
        public double* RawXy, Matrix6;
        public int RawPointCount, SampleCount;
        public byte IsClosed;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSampledContourStatsOut
    {
        public double CenterX, CenterY, MinX, BboxArea;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMorphComputePointsRequest
    {
        public double* FromXy, ToXy;
        public double CenterX, CenterY, Progress;
        public int FromPointCount, ToPointCount, SampleCount, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnVisualizerStepRequest
    {
        public double* CurrentHeights, SmoothedHeights, DrawHeights;
        public double Width, Height, DpiScaleX, DpiScaleY, CurrentOpacity, IconMix;
        public int BarCount, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVisualizerStepOut
    {
        public double CornerRadius, FrameOpacity, MorphOpacity, BarsOpacity;
        public byte DrawSettled;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnVisualizerMorphRequest
    {
        public double Width, Height, PlayMix, CheckMix, IconMix;
        public int BarCount, OutCapDoubles;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnWordClockFormatRequest
    {
        public byte* LangUtf8, PrefixUtf8, OclockUtf8;
        public uint LangLen, PrefixLen, OclockLen;
        public int Hour24, Minute;
        public uint Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnProgressInterpolateRequest
    {
        public long LastPositionTicks, DurationTicks, ElapsedTicks;
        public double PlaybackRate;
        public byte IsPlaying, IsThrottled, IsWebOrYoutube;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnProgressInterpolateOut
    {
        public long DisplayTicks;
        public double Ratio;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnClockHandAnglesRequest
    {
        public int Hour, Minute, Second, Millisecond;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnClockHandAnglesOut
    {
        public double HourAngle, MinuteAngle, SecondAngle;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnAnalogClockTicksRequest
    {
        public double CenterX, CenterY, Radius;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnClockTickSegmentV2
    {
        public double X1, Y1, X2, Y2;
        public byte IsMajor;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderMetricsRequest
    {
        public double Value, MinVal, MaxVal, TickFreq;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderMetricsOut
    {
        public double Fraction, EffectiveStep, SnappedValue;
        public int TickCount, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderLayoutRequest
    {
        public double Value, MinVal, MaxVal, Width, TrackEdgePad, IndicatorWidth;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderLayoutOut
    {
        public double TargetLeft, FillWidth;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderEvalRequest
    {
        public double MouseX, Width, TrackEdgePad, MinVal, MaxVal, TickFreq;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnElasticSliderEvalOut
    {
        public double DragOverflow, ClampedFraction, SnappedValue;
        public int OverscrollDir, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnHighlightMaskRequest
    {
        public byte* Text, Query;
        public uint TextLen, QueryLen, MaskCap, Pad0;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMarkdownWordSpansOutV2
    {
        public AiMarkdown.VnMarkdownWordSlice* Spans;
        public uint Cap, Written;
    }

    [StructLayout(LayoutKind.Sequential)]
    private unsafe struct VnMarkdownCloseSpansRequest
    {
        public char* Md;
        public int Len;
        public AiMarkdown.VnMarkdownBoundarySummaryV2 Summary;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnMarkdownCloseSpansOut
    {
        public int InsertPos, WrittenLen;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_abi_query(uint capacity, NativeAbi.Info* info);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_foundation_bezier_samples(in VnBezierSamplesRequest req, double* values);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_foundation_karaoke_progress(in VnKaraokeProgressRequest req, double* progress);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_damped_spring_build_segments_v2(in VnDampedSpringRequest req, double* outCoefficients);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_progress_spring_step_v2(VnProgressSpringStateV2* state, double targetRatio, double dt, byte* outActive);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_volume_fill_width_v2(double width, double level, double* outFillWidth);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_update_pulse_rgb(double elapsedMs, byte* outR, byte* outG, byte* outB);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_state_v2(in VnVolumeHudStateRequest req, VnVolumeHudLayoutOut* outLayout, byte* outTickStates, int tickCap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_palette_v2(in VnVolumeHudPaletteRequest req, uint* outArgb, double* outScaleY, int tickCap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_volume_overscroll_spring_v2(double currentVolume, double stepDelta, VnVolumeHudOverscrollOut* outOverscroll);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_transition_v2(in VnVolumeHudTransitionRequest req, VnVolumeHudTransitionParamsOut* outParams);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_category_pill_motion_v2(in VnCategoryPillMotionRequest req, VnCategoryPillMotionOut* outMotion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_settings_switch_motion_v2(in VnSettingsSwitchRequest req, VnSettingsSwitchMotionOut* outMotion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_elastic_slider_overscroll_v2(in VnElasticSliderOverscrollRequest req, VnElasticSliderOverscrollOut* outScale);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_spotlight_quick_actions_motion_v2(in VnSpotlightQuickActionsRequest req, VnQuickActionsSlideMotionOut* outMotion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_dust_init_v2(VnDustInitRequest* ioReq, VnDustParticleV2* particles, int count, int* outActive);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_dust_step_frame_v2(VnDustStepRequest* ioReq, VnDustParticleV2* particles, int count, int* outActive);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_morph_settings_icon_sample_contour_v2(in VnMorphSampleContourRequest req, double* outSampledXy, int capDoubles, VnSampledContourStatsOut* outStats);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_morph_settings_icon_compute_points_v2(in VnMorphComputePointsRequest req, double* outXy, int capDoubles, int* outPointCount);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_visualizer_step_v2(in VnVisualizerStepRequest req, double* outBarRectsXywh, int capDoubles, VnVisualizerStepOut* outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_visualizer_morph_quads_v2(in VnVisualizerMorphRequest req, double* barRectsXywh, double* outQuadPointsXy);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_word_clock_format_v2(in VnWordClockFormatRequest req, byte* outUtf8, uint cap, uint* outLen);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_progress_interpolate_ticks_v2(in VnProgressInterpolateRequest req, VnProgressInterpolateOut* outProgress);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_analog_clock_calculate_face_radius(double width, double height, double facePadding, double* outRadius);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_analog_clock_compute_hand_angles_v2(in VnClockHandAnglesRequest req, VnClockHandAnglesOut* outAngles);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_analog_clock_compute_ticks_v2(in VnAnalogClockTicksRequest req, VnClockTickSegmentV2* outSegments, int segmentCap, int* outWritten);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_elastic_slider_compute_metrics_v2(in VnElasticSliderMetricsRequest req, VnElasticSliderMetricsOut* outMetrics);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_elastic_slider_compute_indicator_layout_v2(in VnElasticSliderLayoutRequest req, VnElasticSliderLayoutOut* outLayout);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_elastic_slider_eval_mouse_v2(in VnElasticSliderEvalRequest req, VnElasticSliderEvalOut* outEval);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_highlighted_text_fill_mask_utf8(in VnHighlightMaskRequest req, byte* outMask, byte* outMatched, uint* outWritten);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_markdown_scan_word_spans_utf8_v2(byte* md, uint mdLen, VnMarkdownWordSpansOutV2* ioOut);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static unsafe partial int vn_markdown_reveal_prefix(ReadOnlySpan<char> text, int length, int words, int* end);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_markdown_scan_span_boundaries_utf8_v2(byte* md, uint mdLen, AiMarkdown.VnMarkdownBoundarySummaryV2* outSummary);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_ai_markdown_close_stream_spans_v2(VnMarkdownCloseSpansRequest* req, char* outCloser, int cap, VnMarkdownCloseSpansOut* outRes);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_foundation_catalog_select_utf8(byte* reqJson, uint reqLen, VnOwnedBytes* outResultJson);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_create(byte hasSeed, int seed, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_clone(long handle, out long outHandle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_next(long handle, out uint outState);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_orb_sequence_destroy(long handle);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_markdown_parse_ir_utf8(byte* md, uint mdLen, uint flags, VnOwnedBytes* outPostcardIr);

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

        double canary = 123.456;
        var badB0 = new VnBezierSamplesRequest { P1 = 0.25, P2 = 0.1, Intervals = 4, Cap = 8 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_bezier_samples(in badB0, null));
        var badB1 = new VnBezierSamplesRequest { P1 = 0.25, P2 = 0.1, Intervals = 0, Cap = 8 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_bezier_samples(in badB1, &canary));
        var badB2 = new VnBezierSamplesRequest { P1 = 0.25, P2 = 0.1, Intervals = -1, Cap = 8 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_bezier_samples(in badB2, &canary));
        var badB3 = new VnBezierSamplesRequest { P1 = 0.25, P2 = 0.1, Intervals = 4, Cap = 4 };
        Assert.Equal(VnErrBufferTooSmall, vn_foundation_bezier_samples(in badB3, &canary));
        Assert.Equal(123.456, canary);

        foreach (var item in doc.RootElement.GetProperty("bezierSamples").EnumerateArray())
        {
            double p1 = item.GetProperty("p1").GetDouble();
            double p2 = item.GetProperty("p2").GetDouble();
            int intervals = item.GetProperty("intervals").GetInt32();
            double[] values = new double[intervals + 1];
            fixed (double* ptr = values)
            {
                var req = new VnBezierSamplesRequest { P1 = p1, P2 = p2, Intervals = intervals, Cap = values.Length };
                Assert.Equal(VnOk, vn_foundation_bezier_samples(in req, ptr));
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

        const int hugeIntervals = 4099;
        double[] hugeBezier = new double[hugeIntervals + 1];
        fixed (double* ptr = hugeBezier)
        {
            var hugeReq = new VnBezierSamplesRequest { P1 = 0.22, P2 = 0.88, Intervals = hugeIntervals, Cap = hugeBezier.Length };
            Assert.Equal(VnOk, vn_foundation_bezier_samples(in hugeReq, ptr));
        }
        Assert.Equal(0.0, hugeBezier[0], 12);
        Assert.Equal(1.0, hugeBezier[hugeIntervals], 12);

        double kStart = 0, kEnd = 100, kProg = 999.0;
        var badK0 = new VnKaraokeProgressRequest { Pos = 50.0, Starts = null, Ends = &kEnd, Count = 1 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_karaoke_progress(in badK0, &kProg));
        var badK1 = new VnKaraokeProgressRequest { Pos = 50.0, Starts = &kStart, Ends = null, Count = 1 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_karaoke_progress(in badK1, &kProg));
        var badK2 = new VnKaraokeProgressRequest { Pos = 50.0, Starts = &kStart, Ends = &kEnd, Count = 1 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_karaoke_progress(in badK2, null));
        var badK3 = new VnKaraokeProgressRequest { Pos = 50.0, Starts = &kStart, Ends = &kEnd, Count = 0 };
        Assert.Equal(VnErrInvalidArg, vn_foundation_karaoke_progress(in badK3, &kProg));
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
                var req = new VnKaraokeProgressRequest { Pos = pos, Starts = ps, Ends = pe, Count = starts.Length };
                Assert.Equal(VnOk, vn_foundation_karaoke_progress(in req, pp));
            }
            for (int i = 0; i < expected.Length; i++)
            {
                Assert.InRange(Math.Abs(actual[i] - expected[i]), 0.0, 1e-12);
            }
        }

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
            var req = new VnKaraokeProgressRequest { Pos = 204950.0, Starts = ps, Ends = pe, Count = hugeStarts.Length };
            Assert.Equal(VnOk, vn_foundation_karaoke_progress(in req, pp));
        }
        Assert.Equal(-2.0, hugeProg[0]);
        Assert.InRange(Math.Abs(hugeProg[2049] - 0.5), 0.0, 1e-12);
        Assert.Equal(-1.0, hugeProg[4098]);
    }

    [Fact]
    public unsafe void AnimationMath_SpringsAndMotions_CharacterizeAllCasesAndCycles()
    {
        using var doc = LoadGolden("abi-and-math-cases.json");

        double[] segBuf = new double[32];
        fixed (double* pSeg = segBuf)
        {
            var rNull = new VnDampedSpringRequest { DampingRatio = 0.8, CoefficientCount = 8 };
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(in rNull, null));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = 0.8, CoefficientCount = 3 }, pSeg));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = 0.8, CoefficientCount = 6 }, pSeg));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = 0.0, CoefficientCount = 8 }, pSeg));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = -0.5, CoefficientCount = 8 }, pSeg));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = 1.01, CoefficientCount = 8 }, pSeg));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = double.NaN, CoefficientCount = 8 }, pSeg));
            Assert.Equal(VnErrInvalidArg, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = double.PositiveInfinity, CoefficientCount = 8 }, pSeg));
        }

        foreach (var item in doc.RootElement.GetProperty("dampedSpringSegments").EnumerateArray())
        {
            double ratio = item.GetProperty("dampingRatio").GetDouble();
            int coeffCount = item.GetProperty("coefficientCount").GetInt32();
            double[] coeffs = new double[coeffCount];
            fixed (double* pCoeffs = coeffs)
            {
                Assert.Equal(VnOk, vn_damped_spring_build_segments_v2(new VnDampedSpringRequest { DampingRatio = ratio, CoefficientCount = coeffCount }, pCoeffs));
            }
            Assert.Equal(0.0, coeffs[0], 12);
            double lastEnd = coeffs[coeffCount - 4] + coeffs[coeffCount - 3] + coeffs[coeffCount - 2] + coeffs[coeffCount - 1];
            Assert.InRange(Math.Abs(lastEnd - 1.0), 0.0, 1e-12);
        }

        VnProgressSpringStateV2 spring = default;
        byte active = 1;
        Assert.Equal(VnErrInvalidArg, vn_progress_spring_step_v2(null, 1.0, 0.016, &active));
        Assert.Equal(VnErrInvalidArg, vn_progress_spring_step_v2(&spring, 1.0, 0.016, null));

        spring = new VnProgressSpringStateV2
        {
            DisplayRatio = double.NaN,
            TargetRatio = 1.5,
            SpringTargetRatio = 0.0,
            Velocity = double.PositiveInfinity,
            PlaybackRate = 1.0,
            ElapsedMs = 16.0,
            SettleFrames = -3,
        };
        Assert.Equal(VnOk, vn_progress_spring_step_v2(&spring, 1.5, 0.016, &active));
        Assert.Equal(0, active);
        Assert.Equal(1.0, spring.DisplayRatio);
        Assert.Equal(0.0, spring.Velocity);

        spring = new VnProgressSpringStateV2 { DisplayRatio = 0.0, TargetRatio = 0.8, SpringTargetRatio = 0.0, Velocity = 0.0, PlaybackRate = 1.0 };
        int steps = 0;
        do
        {
            spring.ElapsedMs += 16.6667;
            Assert.Equal(VnOk, vn_progress_spring_step_v2(&spring, 0.8, 0.0166667, &active));
            Assert.InRange(spring.DisplayRatio, 0.0, 1.0);
            steps++;
        } while (active != 0 && steps < 200);
        Assert.Equal(0, active);
        Assert.Equal(0.8, spring.DisplayRatio, 6);
        Assert.True(steps > 5 && steps < 100);

        double fill = -1;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_fill_width_v2(100, 0.5, null));
        foreach (var item in doc.RootElement.GetProperty("volumeFillWidth").EnumerateArray())
        {
            double level = item.GetProperty("level").ValueKind == JsonValueKind.Null ? double.NaN : item.GetProperty("level").GetDouble();
            Assert.Equal(VnOk, vn_animation_compute_volume_fill_width_v2(item.GetProperty("width").GetDouble(), level, &fill));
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

        VnVolumeHudLayoutOut hudLayout = default;
        byte[] tickStates = new byte[16];
        fixed (byte* pTicks = tickStates)
        {
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_state_v2(
                new VnVolumeHudStateRequest { Volume = 0.5, TickCount = 0, TrackWidth = 160, LabelWidth = 28, MinLeftX = 30 }, &hudLayout, pTicks, 16));
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_state_v2(
                new VnVolumeHudStateRequest { Volume = 0.5, TickCount = 16, TrackWidth = 160, LabelWidth = 28, MinLeftX = 30 }, null, pTicks, 16));
            Assert.Equal(VnErrBufferTooSmall, vn_animation_compute_volume_hud_state_v2(
                new VnVolumeHudStateRequest { Volume = 0.5, TickCount = 16, TrackWidth = 160, LabelWidth = 28, MinLeftX = 30 }, &hudLayout, pTicks, 15));

            foreach (var item in doc.RootElement.GetProperty("volumeHudState").EnumerateArray())
            {
                var req = new VnVolumeHudStateRequest
                {
                    Volume = item.GetProperty("volume").GetDouble(),
                    Muted = item.GetProperty("muted").GetByte(),
                    TickCount = item.GetProperty("tickCount").GetInt32(),
                    TrackWidth = item.GetProperty("trackWidth").GetDouble(),
                    LabelWidth = item.GetProperty("labelWidth").GetDouble(),
                    MinLeftX = item.GetProperty("minLeftX").GetDouble(),
                };
                Assert.Equal(VnOk, vn_animation_compute_volume_hud_state_v2(in req, &hudLayout, pTicks, tickStates.Length));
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
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_palette_v2(default, pArgb, pScaleY, 16));
            Assert.Equal(VnErrBufferTooSmall, vn_animation_compute_volume_hud_palette_v2(
                new VnVolumeHudPaletteRequest { TickCount = 16, ActiveTicks = 8, HighlightStartTick = 3, MediaR = 255, HasMediaTint = 1 }, pArgb, pScaleY, 8));
            Assert.Equal(VnOk, vn_animation_compute_volume_hud_palette_v2(
                new VnVolumeHudPaletteRequest { TickCount = 16, ActiveTicks = 8, HighlightStartTick = 3, MediaR = 200, MediaG = 100, MediaB = 50, HasMediaTint = 1 }, pArgb, pScaleY, 16));
            Assert.Equal(0xFF000000u | (200u << 16) | (100u << 8) | 50u, argb[0]);
            Assert.Equal(1.18, scaleY[7], 6);
            Assert.Equal(1.12, scaleY[6], 6);
            Assert.Equal(1.06, scaleY[5], 6);
            Assert.Equal(1.0, scaleY[4], 6);
            Assert.Equal(0x38FFFFFFu, argb[8]);
            Assert.Equal(0.86, scaleY[8], 6);
        }

        VnVolumeHudOverscrollOut overscroll = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_overscroll_spring_v2(0.5, 0.1, null));
        Assert.Equal(VnOk, vn_animation_compute_volume_overscroll_spring_v2(1.0, 0.15, &overscroll));
        Assert.Equal(0.0, overscroll.OriginX);
        Assert.True(overscroll.ScaleX > 1.0 && overscroll.TranslateX > 0.0);
        Assert.Equal(VnOk, vn_animation_compute_volume_overscroll_spring_v2(0.0, -0.15, &overscroll));
        Assert.Equal(1.0, overscroll.OriginX);
        Assert.True(overscroll.ScaleX < 1.0 && overscroll.TranslateX < 0.0);
        Assert.Equal(VnOk, vn_animation_compute_volume_overscroll_spring_v2(0.5, 0.05, &overscroll));
        Assert.Equal(0.5, overscroll.OriginX);
        Assert.Equal(1.0, overscroll.ScaleX);

        VnVolumeHudTransitionParamsOut trans = default;
        var validTrans = new VnVolumeHudTransitionRequest { Entering = 1, IslandMode = 1, EnableBlur = 1, CollapsedWidth = 196, CollapsedHeight = 32, CollapsedRadius = 14 };
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_transition_v2(in validTrans, null));
        Assert.Equal(VnOk, vn_animation_compute_volume_hud_transition_v2(in validTrans, &trans));
        Assert.Equal(240.0, trans.TargetWidth);
        Assert.Equal(52.0, trans.TargetHeight);
        Assert.Equal(26.0, trans.TargetCornerRadius);
        Assert.Equal(10.0, trans.HudFromBlur);
        var nanTrans = new VnVolumeHudTransitionRequest { CollapsedWidth = double.NaN, CollapsedHeight = -1, CollapsedRadius = double.NaN };
        Assert.Equal(VnOk, vn_animation_compute_volume_hud_transition_v2(in nanTrans, &trans));
        Assert.Equal(196.0, trans.TargetWidth);
        Assert.Equal(0.0, trans.HudToBlur);

        VnCategoryPillMotionOut pill = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_category_pill_motion_v2(new VnCategoryPillMotionRequest { CurrentWidth = 50, TargetX = 100 }, &pill));
        Assert.Equal(VnOk, vn_animation_compute_category_pill_motion_v2(new VnCategoryPillMotionRequest { CurrentWidth = 50, TargetX = 100, TargetWidth = 80, ReducedMotion = 1 }, &pill));
        Assert.Equal(0, pill.DurationMs);
        Assert.Equal(1.0, pill.PeakScaleX);
        Assert.Equal(VnOk, vn_animation_compute_category_pill_motion_v2(new VnCategoryPillMotionRequest { CurrentWidth = 50, TargetX = 100, TargetWidth = 80, ReducedMotion = 0 }, &pill));
        Assert.Equal(280, pill.DurationMs);

        VnSettingsSwitchMotionOut sw = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_settings_switch_motion_v2(new VnSettingsSwitchRequest { TrackWidth = 40, ThumbWidth = 18, MarginX = 2, IsChecked = 1 }, null));
        Assert.Equal(VnOk, vn_animation_compute_settings_switch_motion_v2(new VnSettingsSwitchRequest { TrackWidth = 40, ThumbWidth = 18, MarginX = 2, IsChecked = 1, IsPressed = 1 }, &sw));
        Assert.Equal(18.0, sw.TargetX);
        Assert.Equal(1.15, sw.PressScaleX);
        Assert.Equal(-1.8, sw.PressShiftX);

        VnElasticSliderOverscrollOut overOut = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_elastic_slider_overscroll_v2(new VnElasticSliderOverscrollRequest { OverflowPx = 10, UsableWidth = 100 }, null));
        Assert.Equal(VnOk, vn_animation_compute_elastic_slider_overscroll_v2(new VnElasticSliderOverscrollRequest { OverflowPx = 0.2, UsableWidth = 100 }, &overOut));
        Assert.Equal(1.0, overOut.ScaleX);
        Assert.Equal(VnOk, vn_animation_compute_elastic_slider_overscroll_v2(new VnElasticSliderOverscrollRequest { OverflowPx = 25.0, UsableWidth = 100 }, &overOut));
        Assert.True(overOut.ScaleX > 1.0 && overOut.ScaleY < 1.0);

        VnQuickActionsSlideMotionOut qa = default;
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_spotlight_quick_actions_motion_v2(new VnSpotlightQuickActionsRequest { Entering = 1, ViewportWidth = 720 }, null));
        Assert.Equal(VnOk, vn_animation_compute_spotlight_quick_actions_motion_v2(new VnSpotlightQuickActionsRequest { Entering = 1, ViewportWidth = 720 }, &qa));
        Assert.Equal(-57.6, qa.ResultsToX, 6);
        Assert.Equal(57.6, qa.ActionsFromX, 6);
        Assert.Equal(VnOk, vn_animation_compute_spotlight_quick_actions_motion_v2(new VnSpotlightQuickActionsRequest { Entering = 0, ViewportWidth = 720, ReducedMotion = 1 }, &qa));
        Assert.Equal(0, qa.EnterDurationMs);
    }

    [Fact]
    public unsafe void UiMotionAndParticles_CharacterizeLifecycleStaggerMorphAndVisualizer()
    {
        int active = 0;
        VnDustParticleV2[] particles = new VnDustParticleV2[180];
        fixed (VnDustParticleV2* p = particles)
        {
            var badInit0 = new VnDustInitRequest { Width = 100, Height = 40, RngState = 12345u };
            Assert.Equal(VnErrInvalidArg, vn_dust_init_v2(&badInit0, null, 180, &active));
            Assert.Equal(VnErrInvalidArg, vn_dust_init_v2(&badInit0, p, 0, &active));

            var badStep = new VnDustStepRequest { Width = 100, Height = 40, Dt = 0.016, Speed = 1.0, Opacity = 1.0, RngState = 12345u };
            Assert.Equal(VnErrInvalidArg, vn_dust_step_frame_v2(&badStep, p, -1, &active));
            Assert.Equal(VnOk, vn_dust_step_frame_v2(&badStep, p, 0, &active));

            for (int cycle = 0; cycle < 10; cycle++)
            {
                var initReq = new VnDustInitRequest { Width = 200, Height = 36, RngState = 0u, R2Sequence = 0 };
                Assert.Equal(VnOk, vn_dust_init_v2(&initReq, p, particles.Length, &active));
                Assert.InRange(active, 24, 180);

                var stepReq = new VnDustStepRequest
                {
                    Width = 200,
                    Height = 36,
                    Dt = 0.016,
                    Speed = 1.0,
                    Opacity = 1.0,
                    RngState = initReq.RngState,
                    R2Sequence = initReq.R2Sequence,
                };
                for (int step = 0; step < 5; step++)
                {
                    Assert.Equal(VnOk, vn_dust_step_frame_v2(&stepReq, p, active, &active));
                }

                stepReq.Flags = 1;
                stepReq.BurstX = 100.0;
                stepReq.BurstY = 18.0;
                stepReq.BurstStrength = 1.0f;
                stepReq.IsDissolving = 1;
                Assert.Equal(VnOk, vn_dust_step_frame_v2(&stepReq, p, active, &active));
            }

            var reqA = new VnDustInitRequest { Width = 120, Height = 32, RngState = 42u };
            var reqB = new VnDustInitRequest { Width = 120, Height = 32, RngState = 42u };
            int actA = 0, actB = 0;
            VnDustParticleV2[] bufA = new VnDustParticleV2[64];
            VnDustParticleV2[] bufB = new VnDustParticleV2[64];
            fixed (VnDustParticleV2* pa = bufA, pb = bufB)
            {
                Assert.Equal(VnOk, vn_dust_init_v2(&reqA, pa, 64, &actA));
                Assert.Equal(VnOk, vn_dust_init_v2(&reqB, pb, 64, &actB));
                Assert.Equal(actA, actB);
                Assert.Equal(bufA[0].X, bufB[0].X);
                Assert.Equal(bufA[0].Vx, bufB[0].Vx);
            }
        }

        double[] rawSquare = [0, 0, 10, 0, 10, 10, 0, 10];
        double[] degenerate = [1, 1, 1, 1];
        double[] identity = [1, 0, 0, 1, 0, 0];
        double[] sampled = new double[32];
        double[] morphed = new double[32];
        VnSampledContourStatsOut stats = default;
        int pointCount = 0;
        fixed (double* pRaw = rawSquare, pDeg = degenerate, pMat = identity, pSamp = sampled, pMorph = morphed)
        {
            var badRaw = new VnMorphSampleContourRequest { RawXy = pRaw, Matrix6 = pMat, RawPointCount = 1, SampleCount = 16, IsClosed = 1 };
            Assert.Equal(VnErrInvalidArg, vn_morph_settings_icon_sample_contour_v2(in badRaw, pSamp, 32, &stats));
            var okSquare = new VnMorphSampleContourRequest { RawXy = pRaw, Matrix6 = pMat, RawPointCount = 4, SampleCount = 16, IsClosed = 1 };
            Assert.Equal(VnErrBufferTooSmall, vn_morph_settings_icon_sample_contour_v2(in okSquare, pSamp, 31, &stats));
            var degReq = new VnMorphSampleContourRequest { RawXy = pDeg, Matrix6 = pMat, RawPointCount = 2, SampleCount = 16, IsClosed = 1 };
            Assert.Equal(VnErrFail, vn_morph_settings_icon_sample_contour_v2(in degReq, pSamp, 32, &stats));
            Assert.Equal(VnOk, vn_morph_settings_icon_sample_contour_v2(in okSquare, pSamp, 32, &stats));
            Assert.Equal(5.0, stats.CenterX, 6);
            Assert.Equal(5.0, stats.CenterY, 6);
            Assert.Equal(0.0, stats.MinX, 6);
            Assert.Equal(100.0, stats.BboxArea, 6);

            Assert.Equal(VnErrInvalidArg, vn_morph_settings_icon_compute_points_v2(
                new VnMorphComputePointsRequest { CenterX = 20, CenterY = 20, Progress = 0.5, SampleCount = 0 }, pMorph, 32, &pointCount));
            Assert.Equal(VnErrBufferTooSmall, vn_morph_settings_icon_compute_points_v2(
                new VnMorphComputePointsRequest { CenterX = 20, CenterY = 20, Progress = 0.5, SampleCount = 16 }, pMorph, 30, &pointCount));
            Assert.Equal(VnOk, vn_morph_settings_icon_compute_points_v2(
                new VnMorphComputePointsRequest { CenterX = 20, CenterY = 20, Progress = 1.0, SampleCount = 16 }, pMorph, 32, &pointCount));
            Assert.Equal(16, pointCount);
        }

        int[] indices = [30, 10, 20, 10];
        int[] sortedPos = new int[4];
        int[] delays = new int[4];
        M08Native.EvalMotionStagger(indices, 25, sortedPos, delays);
        Assert.Equal([1, 3, 2, 0], sortedPos);
        Assert.Equal([25, 65, 105, 145], delays);
        Assert.Equal(7 * 40 + 20, M08Native.EvalMotionCardDelay(12, 15, 20));
        Assert.Equal(2 * 40 + 20, M08Native.EvalMotionCardDelay(-1, 3, 20));

        var reflowReq = new M08Native.VnClipboardReflowRequest
        {
            OriginX = 100,
            RenderedOffsetX = 10,
            ScrollOffset = 5,
            PreviousX = 90,
            HasPreviousLayout = 1,
            PreviousLayoutX = 95,
            SameTransform = 1,
        };
        var reflow = M08Native.EvalMotionReflow(ref reflowReq);
        Assert.Equal(95.0, reflow.LayoutX, 6);
        Assert.Equal(-5.0, reflow.OffsetX, 6);
        Assert.Equal((byte)0, reflow.ShouldAnimate);

        double[] curH = [0.5, 0.5, 0.5, 0.5, 0.5];
        double[] smoothH = [0.5, 0.5, 0.5, 0.5, 0.5];
        double[] drawH = [0.4, 0.8, 0.6, 0.2, 1.0];
        double[] rects = new double[20];
        double[] quads = new double[40];
        VnVisualizerStepOut visOut = default;
        fixed (double* pc = curH, ps = smoothH, pd = drawH, pr = rects, pq = quads)
        {
            Assert.Equal(VnErrInvalidArg, vn_visualizer_step_v2(
                new VnVisualizerStepRequest { CurrentHeights = pc, SmoothedHeights = ps, DrawHeights = pd, Width = 24, Height = 24, DpiScaleX = 1, DpiScaleY = 1, CurrentOpacity = 1, BarCount = 0 }, pr, 20, &visOut));
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_step_v2(
                new VnVisualizerStepRequest { CurrentHeights = pc, SmoothedHeights = ps, DrawHeights = pd, Width = 24, Height = 24, DpiScaleX = 1, DpiScaleY = 1, CurrentOpacity = 1, BarCount = 5 }, pr, 19, &visOut));
            Assert.Equal(VnOk, vn_visualizer_step_v2(
                new VnVisualizerStepRequest { CurrentHeights = pc, SmoothedHeights = ps, DrawHeights = pd, Width = 24, Height = 24, DpiScaleX = 1, DpiScaleY = 1, CurrentOpacity = 0.5, IconMix = 0.09, BarCount = 5 }, pr, 20, &visOut));
            Assert.Equal(1, visOut.DrawSettled);
            Assert.Equal(0.5, visOut.MorphOpacity, 6);
            Assert.Equal(0.5, visOut.BarsOpacity, 6);

            Assert.Equal(VnErrInvalidArg, vn_visualizer_morph_quads_v2(
                new VnVisualizerMorphRequest { Width = 24, Height = 24, IconMix = 1, BarCount = 5, OutCapDoubles = 40 }, null, pq));
            Assert.Equal(VnErrBufferTooSmall, vn_visualizer_morph_quads_v2(
                new VnVisualizerMorphRequest { Width = 24, Height = 24, IconMix = 1, BarCount = 5, OutCapDoubles = 39 }, pr, pq));
            Assert.Equal(VnOk, vn_visualizer_morph_quads_v2(
                new VnVisualizerMorphRequest { Width = 24, Height = 24, PlayMix = 1.0, IconMix = 1.0, BarCount = 5, OutCapDoubles = 40 }, pr, pq));
            Assert.All(quads, v => Assert.True(double.IsFinite(v)));
        }
    }

    [Fact]
    public unsafe void FormattingAndGeometryControls_CharacterizeNormalInvalidEmptyAndBoundary()
    {
        using var doc = LoadGolden("formatting-and-controls-cases.json");

        Span<byte> wcBuf = stackalloc byte[256];
        uint wcLen = 0;
        fixed (byte* pOut = wcBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_word_clock_format_v2(new VnWordClockFormatRequest { Hour24 = 12 }, null, 256, &wcLen));
            Assert.Equal(VnErrBufferTooSmall, vn_word_clock_format_v2(new VnWordClockFormatRequest { Hour24 = 12 }, pOut, 3, &wcLen));
        }

        foreach (var item in doc.RootElement.GetProperty("wordClock").EnumerateArray())
        {
            string actual = WordClock.FormatTime(
                item.GetProperty("lang").GetString()!,
                item.GetProperty("prefix").GetString()!,
                item.GetProperty("oclock").GetString()!,
                item.GetProperty("hour24").GetInt32(),
                item.GetProperty("minute").GetInt32());
            Assert.Equal(item.GetProperty("expected").GetString(), actual);
        }

        VnProgressInterpolateOut interpOut = default;
        var badInterp = new VnProgressInterpolateRequest { DurationTicks = 100, ElapsedTicks = 10, PlaybackRate = 1.0, IsPlaying = 1 };
        Assert.Equal(VnErrInvalidArg, vn_progress_interpolate_ticks_v2(in badInterp, null));
        foreach (var item in doc.RootElement.GetProperty("progressInterpolate").EnumerateArray())
        {
            var req = new VnProgressInterpolateRequest
            {
                LastPositionTicks = item.GetProperty("lastPos").GetInt64(),
                DurationTicks = item.GetProperty("duration").GetInt64(),
                ElapsedTicks = item.GetProperty("elapsed").GetInt64(),
                PlaybackRate = item.GetProperty("rate").GetDouble(),
                IsPlaying = item.GetProperty("playing").GetByte(),
                IsThrottled = item.GetProperty("throttled").GetByte(),
                IsWebOrYoutube = item.GetProperty("web").GetByte(),
            };
            Assert.Equal(VnOk, vn_progress_interpolate_ticks_v2(in req, &interpOut));
            Assert.Equal(item.GetProperty("expectedTicks").GetInt64(), interpOut.DisplayTicks);
            Assert.Equal(item.GetProperty("expectedRatio").GetDouble(), interpOut.Ratio, 9);
        }

        foreach (var item in doc.RootElement.GetProperty("progressFormatTime").EnumerateArray())
        {
            long ticks = item.GetProperty("ticks").GetInt64();
            string expected = item.GetProperty("expected").GetString()!;
            Assert.Equal(expected, M10Native.FormatProgressTime(TimeSpan.FromTicks(ticks)));
        }

        Assert.False(M05Native.TryParseCountdownDuration(string.Empty, out _));
        foreach (var item in doc.RootElement.GetProperty("timerParse").EnumerateArray())
        {
            string input = item.GetProperty("input").GetString()!;
            bool valid = M05Native.TryParseCountdownDuration(input, out long parsedTicks);
            Assert.Equal(item.GetProperty("expectedValid").GetBoolean(), valid);
            Assert.Equal(item.GetProperty("expectedTicks").GetInt64(), parsedTicks);
        }

        foreach (var item in doc.RootElement.GetProperty("timerFormatRemaining").EnumerateArray())
        {
            long ticks = item.GetProperty("ticks").GetInt64();
            Assert.Equal(item.GetProperty("expected").GetString(), M05Native.FormatCountdownRemaining(ticks));
        }

        const long oneMin = 600_000_000L;
        const long oneHour = 36_000_000_000L;
        const long oneDay = 24L * oneHour;
        Assert.False(M05Native.TryAdjustCountdownTicks(oneMin, 0, out _));
        Assert.False(M05Native.TryAdjustCountdownTicks(oneMin, -1, out long nextTicks));
        Assert.Equal(oneMin, nextTicks);
        Assert.True(M05Native.TryAdjustCountdownTicks(oneHour, 1, out nextTicks));
        Assert.Equal(oneHour + 5 * oneMin, nextTicks);
        _ = M05Native.TryAdjustCountdownTicks(oneDay, 1, out nextTicks);
        Assert.Equal(oneDay + oneHour, nextTicks);

        Assert.Equal(0.0, M05Native.ComputeCountdownProgress(0, 50));
        Assert.Equal(0.75, M05Native.ComputeCountdownProgress(100, 25), 9);

        var geom = M05Native.GetCalendarGeometry();
        Assert.Equal(11, geom.TotalDays);
        Assert.Equal(30.0, geom.CellWidth);
        Assert.Equal(24.0, geom.HighlightDiameter);
        Assert.Equal(0, M05Native.ClampCalendarIndex(-5));
        Assert.Equal(10, M05Native.ClampCalendarIndex(99));

        double stripX = M05Native.GetCalendarStripX(4);
        Assert.Equal(4, M05Native.GetCalendarCenterIndexFromStripX(stripX));
        Assert.Equal(123.0, M05Native.GetCalendarHighlightX(4), 6);
        Assert.Equal(1, M05Native.GetCalendarCenterIndexFromStripX(double.NaN));

        foreach (var item in doc.RootElement.GetProperty("calendarScroll").EnumerateArray())
        {
            var res = M05Native.ComputeCalendarScrollStep(new M05Native.VnCalendarScrollRequest
            {
                Accumulator = item.GetProperty("acc").GetDouble(),
                Delta = item.GetProperty("delta").GetInt32(),
                CurrentCenterIdx = item.GetProperty("curIdx").GetInt32(),
            });
            Assert.Equal(item.GetProperty("expectedRemaining").GetDouble(), res.Remaining, 6);
            Assert.Equal(item.GetProperty("expectedNewIdx").GetInt32(), res.NewIdx);
            Assert.Equal(item.GetProperty("expectedStepCount").GetInt32(), res.StepCount);
        }

        double faceR = 0;
        Assert.Equal(VnErrInvalidArg, vn_analog_clock_calculate_face_radius(100, 100, 4, null));
        Assert.Equal(VnOk, vn_analog_clock_calculate_face_radius(10, 20, 12, &faceR));
        Assert.Equal(0.0, faceR);
        Assert.Equal(VnOk, vn_analog_clock_calculate_face_radius(100, 80, 5, &faceR));
        Assert.Equal(35.0, faceR);

        VnClockHandAnglesOut handAngles = default;
        Assert.Equal(VnErrInvalidArg, vn_analog_clock_compute_hand_angles_v2(new VnClockHandAnglesRequest { Hour = 12 }, null));
        Assert.Equal(VnOk, vn_analog_clock_compute_hand_angles_v2(new VnClockHandAnglesRequest { Hour = 15, Minute = 30, Second = 30, Millisecond = 500 }, &handAngles));
        Assert.Equal(183.0, handAngles.SecondAngle, 6);
        Assert.Equal(183.05, handAngles.MinuteAngle, 6);
        Assert.Equal(105.25416666666666, handAngles.HourAngle, 6);

        VnClockTickSegmentV2[] segments = new VnClockTickSegmentV2[60];
        int writtenSegs = 0;
        var tickReq = new VnAnalogClockTicksRequest { CenterX = 50, CenterY = 50, Radius = 40 };
        fixed (VnClockTickSegmentV2* pSegs = segments)
        {
            Assert.Equal(VnErrInvalidArg, vn_analog_clock_compute_ticks_v2(in tickReq, null, 60, &writtenSegs));
            Assert.Equal(VnErrBufferTooSmall, vn_analog_clock_compute_ticks_v2(in tickReq, pSegs, 59, &writtenSegs));
            Assert.Equal(0, writtenSegs);
            Assert.Equal(VnOk, vn_analog_clock_compute_ticks_v2(in tickReq, pSegs, 60, &writtenSegs));
            Assert.Equal(60, writtenSegs);
            Assert.Equal(12, segments.Count(s => s.IsMajor == 1));
            Assert.Equal(50.0, segments[0].X1, 9);
            Assert.Equal(50.0 - 40.0 * 0.86, segments[0].Y1, 9);
        }

        VnElasticSliderMetricsOut metrics = default;
        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_compute_metrics_v2(new VnElasticSliderMetricsRequest { Value = 5, MinVal = 0, MaxVal = 10, TickFreq = 1 }, null));
        Assert.Equal(VnOk, vn_elastic_slider_compute_metrics_v2(new VnElasticSliderMetricsRequest { Value = 5.4, MinVal = 0, MaxVal = 10, TickFreq = 1 }, &metrics));
        Assert.Equal(0.54, metrics.Fraction, 6);
        Assert.Equal(10, metrics.TickCount);
        Assert.Equal(5.0, metrics.SnappedValue, 6);
        Assert.Equal(VnOk, vn_elastic_slider_compute_metrics_v2(new VnElasticSliderMetricsRequest { Value = 1e12, MinVal = 0, MaxVal = 1e12, TickFreq = 1e-6 }, &metrics));
        Assert.Equal(int.MaxValue, metrics.TickCount);

        VnElasticSliderLayoutOut sliderLayout = default;
        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_compute_indicator_layout_v2(new VnElasticSliderLayoutRequest { Value = 5, MaxVal = 10, Width = 0, TrackEdgePad = 8, IndicatorWidth = 12 }, &sliderLayout));
        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_compute_indicator_layout_v2(new VnElasticSliderLayoutRequest { Value = 5, MaxVal = 10, Width = 10, TrackEdgePad = 6, IndicatorWidth = 4 }, &sliderLayout));
        Assert.Equal(VnOk, vn_elastic_slider_compute_indicator_layout_v2(new VnElasticSliderLayoutRequest { Value = 5, MaxVal = 10, Width = 100, TrackEdgePad = 10, IndicatorWidth = 8 }, &sliderLayout));
        Assert.Equal(50.0, sliderLayout.FillWidth, 6);
        Assert.Equal(46.0, sliderLayout.TargetLeft, 6);

        VnElasticSliderEvalOut sliderEval = default;
        Assert.Equal(VnErrInvalidArg, vn_elastic_slider_eval_mouse_v2(new VnElasticSliderEvalRequest { MouseX = 50, Width = 0, TrackEdgePad = 10, MaxVal = 10, TickFreq = 1 }, &sliderEval));
        Assert.Equal(VnOk, vn_elastic_slider_eval_mouse_v2(new VnElasticSliderEvalRequest { MouseX = 0, Width = 100, TrackEdgePad = 10, MaxVal = 10, TickFreq = 1 }, &sliderEval));
        Assert.Equal(-1, sliderEval.OverscrollDir);
        Assert.Equal(-10.0, sliderEval.DragOverflow, 6);
        Assert.Equal(0.0, sliderEval.ClampedFraction, 6);
        Assert.Equal(VnOk, vn_elastic_slider_eval_mouse_v2(new VnElasticSliderEvalRequest { MouseX = 110, Width = 100, TrackEdgePad = 10, MaxVal = 10, TickFreq = 1 }, &sliderEval));
        Assert.Equal(1, sliderEval.OverscrollDir);
        Assert.Equal(20.0, sliderEval.DragOverflow, 6);
        Assert.Equal(1.0, sliderEval.ClampedFraction, 6);

        byte matched = 0;
        uint hlWritten = 0;
        byte[] maskBuf = new byte[64];
        fixed (byte* pMask = maskBuf)
        {
            Assert.Equal(VnErrInvalidArg, vn_highlighted_text_fill_mask_utf8(new VnHighlightMaskRequest { TextLen = 3, MaskCap = 64 }, pMask, &matched, &hlWritten));
            Assert.Equal(VnErrBufferTooSmall, vn_highlighted_text_fill_mask_utf8(new VnHighlightMaskRequest { Text = pMask, TextLen = 5, MaskCap = 4 }, pMask, &matched, &hlWritten));
            Assert.Equal(VnOk, vn_highlighted_text_fill_mask_utf8(new VnHighlightMaskRequest { MaskCap = 64 }, pMask, &matched, &hlWritten));
            Assert.Equal(0, matched);
        }

        foreach (var item in doc.RootElement.GetProperty("highlightedText").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            string query = item.GetProperty("query").GetString()!;
            bool[] expectedMask = item.GetProperty("expectedMask").EnumerateArray().Select(e => e.GetByte() != 0).ToArray();
            Assert.Equal(expectedMask, HighlightedText.BuildMatchMask(text, query));
        }
    }

    [Fact]
    public unsafe void MarkdownNativeAndManaged_CharacterizeSpansBoundariesPlainTextAndStream()
    {
        using var doc = LoadGolden("markdown-and-numberflow-cases.json");

        AiMarkdown.VnMarkdownWordSlice[] smallSpans = new AiMarkdown.VnMarkdownWordSlice[1];
        fixed (AiMarkdown.VnMarkdownWordSlice* pSmall = smallSpans)
        {
            var badOut = new VnMarkdownWordSpansOutV2 { Spans = pSmall, Cap = 1 };
            Assert.Equal(VnErrInvalidArg, vn_markdown_scan_word_spans_utf8_v2(null, 3, &badOut));
            Assert.Equal(VnErrInvalidArg, vn_markdown_scan_word_spans_utf8_v2(null, 0, null));

            byte[] twoWords = "one two"u8.ToArray();
            fixed (byte* pTwo = twoWords)
            {
                var countQuery = new VnMarkdownWordSpansOutV2 { Spans = null, Cap = 0 };
                Assert.Equal(VnOk, vn_markdown_scan_word_spans_utf8_v2(pTwo, (uint)twoWords.Length, &countQuery));
                Assert.Equal(2u, countQuery.Written);

                var smallQuery = new VnMarkdownWordSpansOutV2 { Spans = pSmall, Cap = 1 };
                Assert.Equal(VnErrBufferTooSmall, vn_markdown_scan_word_spans_utf8_v2(pTwo, (uint)twoWords.Length, &smallQuery));
                Assert.Equal(2u, smallQuery.Written);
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

        int revealEnd = 0;
        Assert.Equal(VnErrInvalidArg, vn_markdown_reveal_prefix(ReadOnlySpan<char>.Empty, 0, 0, &revealEnd));
        Assert.Equal(VnErrInvalidArg, vn_markdown_reveal_prefix(ReadOnlySpan<char>.Empty, 1, 1, &revealEnd));
        foreach (var item in doc.RootElement.GetProperty("revealPrefix").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            int words = item.GetProperty("words").GetInt32();
            Assert.Equal(item.GetProperty("expectedEnd").GetInt32(), AiMarkdown.RevealPrefixLength(text, words));
        }

        AiMarkdown.VnMarkdownBoundarySummaryV2 sum = default;
        Assert.Equal(VnErrInvalidArg, vn_markdown_scan_span_boundaries_utf8_v2(null, 2, &sum));

        Span<char> closerBuf = stackalloc char[16];
        VnMarkdownCloseSpansOut closeRes = default;
        fixed (char* pCloser = closerBuf)
        {
            var emptyCloseReq = new VnMarkdownCloseSpansRequest();
            var nullMdCloseReq = new VnMarkdownCloseSpansRequest { Summary = sum };
            Assert.Equal(VnErrInvalidArg, vn_ai_markdown_close_stream_spans_v2(&emptyCloseReq, pCloser, 16, &closeRes));
            Assert.Equal(VnErrInvalidArg, vn_ai_markdown_close_stream_spans_v2(&nullMdCloseReq, pCloser, 0, &closeRes));

            string fence = "````py\nx";
            byte[] fenceUtf8 = Encoding.UTF8.GetBytes(fence);
            fixed (byte* pFenceUtf8 = fenceUtf8)
            fixed (char* pFence = fence)
            {
                Assert.Equal(VnOk, vn_markdown_scan_span_boundaries_utf8_v2(pFenceUtf8, (uint)fenceUtf8.Length, &sum));
                var closeReq = new VnMarkdownCloseSpansRequest { Md = pFence, Len = fence.Length, Summary = sum };
                Assert.Equal(VnErrBufferTooSmall, vn_ai_markdown_close_stream_spans_v2(&closeReq, pCloser, 3, &closeRes));
            }
        }

        foreach (var item in doc.RootElement.GetProperty("closeSpans").EnumerateArray())
        {
            string md = item.GetProperty("markdown").GetString()!;
            Assert.Equal(item.GetProperty("expected").GetString(), AiMarkdown.CloseSpans(md));
        }

        Assert.Equal(string.Empty, AiMarkdown.ToPlainTextPreview(null!));
        foreach (var item in doc.RootElement.GetProperty("plainTextPreview").EnumerateArray())
        {
            string md = item.GetProperty("markdown").GetString()!;
            Assert.Equal(item.GetProperty("expected").GetString(), AiMarkdown.ToPlainTextPreview(md));
        }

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
    public unsafe void CatalogParser_CharacterizesAllKindsInvalidArgs()
    {
        using var doc = LoadGolden("orb-and-catalog-cases.json");

        VnOwnedBytes outOwned = default;
        Assert.Equal(VnErrInvalidArg, vn_foundation_catalog_select_utf8(null, 0, &outOwned));
        Assert.Equal(VnErrInvalidArg, vn_foundation_catalog_select_utf8(null, 10, &outOwned));
        byte[] unknownKindJson = "{\"kind\":8,\"json\":\"{}\"}"u8.ToArray();
        fixed (byte* pUnknown = unknownKindJson)
        {
            Assert.Equal(VnErrInvalidArg, vn_foundation_catalog_select_utf8(pUnknown, (uint)unknownKindJson.Length, &outOwned));
        }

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

        byte[] reqBytes = JsonSerializer.SerializeToUtf8Bytes(new
        {
            kind,
            json = Encoding.UTF8.GetString(bytes),
            title,
            artist,
            album = album ?? string.Empty,
            target_ms = targetMs,
        });
        if (reqBytes.Length > 2 * 1024 * 1024)
            return default;

        VnOwnedBytes owned = default;
        fixed (byte* pReq = reqBytes)
        {
            int status = vn_foundation_catalog_select_utf8(pReq, (uint)reqBytes.Length, &owned);
            if (status != VnOk)
            {
                owned.Free();
                return default;
            }
        }

        try
        {
            using var resDoc = JsonDocument.Parse(owned.AsSpan().ToArray());
            var root = resDoc.RootElement;
            string? text = root.GetProperty("text").GetString();
            string? key = root.GetProperty("key").GetString();
            return new NativeCatalogSelection(
                string.IsNullOrEmpty(text) ? null : text,
                string.IsNullOrEmpty(key) ? null : key,
                root.GetProperty("id").GetInt64(),
                root.GetProperty("api_code").GetInt32());
        }
        finally
        {
            owned.Free();
        }
    }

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
                    var req = new VnBezierSamplesRequest { P1 = 0.25, P2 = 0.75, Intervals = 16, Cap = bezier.Length };
                    Assert.Equal(VnOk, vn_foundation_bezier_samples(in req, pb));
                }
                Assert.Equal(1.0, bezier[16], 12);

                double[] starts = [0, 100, 200, 300, 400];
                double[] ends = [100, 200, 300, 400, 500];
                double[] prog = new double[5];
                fixed (double* ps = starts, pe = ends, pp = prog)
                {
                    var req = new VnKaraokeProgressRequest { Pos = 250.0, Starts = ps, Ends = pe, Count = 5 };
                    Assert.Equal(VnOk, vn_foundation_karaoke_progress(in req, pp));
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
    public unsafe void RustMarkdownIr_MixedGfm4KiBAnd64KiB_ReportsLatencyAndGc()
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

        byte[] utf8_4k = Encoding.UTF8.GetBytes(BuildMixedMarkdown(4096));
        byte[] utf8_64k = Encoding.UTF8.GetBytes(BuildMixedMarkdown(64 * 1024));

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

        var r4 = MeasureRustIr(utf8_4k);
        var r64 = MeasureRustIr(utf8_64k);

        _output.WriteLine($"Rust IR 4 KiB  : median={r4.MedianUs:F2} us, p95={r4.P95Us:F2} us, managed_gc={r4.BytesPerOp} B/op");
        _output.WriteLine($"Rust IR 64 KiB : median={r64.MedianUs:F2} us, p95={r64.P95Us:F2} us, managed_gc={r64.BytesPerOp} B/op");
    }
}
