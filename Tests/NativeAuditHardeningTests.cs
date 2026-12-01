using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Services;
using Xunit;

namespace VNotch.Tests;

public sealed partial class NativeAuditHardeningTests
{
    private const int VnOk = (int)NativeStatus.Ok;
    private const int VnErrInvalidArg = (int)NativeStatus.InvalidArgument;

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSmoothScrollStepRequest
    {
        public double CurrentOffset, TargetOffset, Velocity, MaxScroll, Friction, MinVelocity, DtSeconds;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSmoothScrollStepOut
    {
        public double NextOffset, NextVelocity;
        public byte Settled;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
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

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_glass_build_refraction_map_v2(
        M12Native.VnGlassMapParamsV2* mapParams,
        double* lut,
        int lutLen,
        int* outMap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_visualizer_bar_frame_v2(
        M07Native.VnVisualizerBarFrameReq* req,
        float* levels,
        M07Native.VnVisualizerBarsPod* outBars,
        M07Native.VnVisualizerFrameMetaPod* outMeta);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ui_smooth_scroll_step_v2(
        in VnSmoothScrollStepRequest req,
        out VnSmoothScrollStepOut outStep);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ui_scheduled_timer_compute_due_timestamp(
        long nowTimestamp,
        double intervalSeconds,
        long stopwatchFrequency,
        out long outDueTimestamp);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_progress_spring_step_v2(
        ref VnProgressSpringStateV2 state,
        double targetRatio,
        double dt,
        out byte active);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_animation_compute_category_pill_motion_v2(
        in VnCategoryPillMotionRequest req,
        out VnCategoryPillMotionOut outMotion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_animation_compute_volume_hud_state_v2(
        in VnVolumeHudStateRequest req,
        out VnVolumeHudLayoutOut outLayout,
        byte* outTickStates,
        int tickCap);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_animation_compute_volume_hud_transition_v2(
        in VnVolumeHudTransitionRequest req,
        out VnVolumeHudTransitionParamsOut outParams);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_animation_compute_settings_switch_motion_v2(
        in VnSettingsSwitchRequest req,
        out VnSettingsSwitchMotionOut outMotion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_animation_compute_elastic_slider_overscroll_v2(
        in VnElasticSliderOverscrollRequest req,
        out VnElasticSliderOverscrollOut outScale);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_animation_compute_spotlight_quick_actions_motion_v2(
        in VnSpotlightQuickActionsRequest req,
        out VnQuickActionsSlideMotionOut outMotion);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_process_image_path_equals_utf8(
        uint processId,
        ReadOnlySpan<byte> expectedUtf8,
        uint expectedLen,
        out byte equal);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_file_create_delete_on_close_utf8(
        ReadOnlySpan<byte> pathUtf8,
        uint pathLen,
        out long handle,
        out int lastError);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_update_verify_authenticode_utf8(
        ReadOnlySpan<byte> pathUtf8,
        uint pathLen,
        out byte trusted);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_win32_find_window_utf8(
        ReadOnlySpan<byte> classUtf8,
        uint classLen,
        out long hwnd);

    [Fact]
    public unsafe void Finding01_GlassAnalyzeBackdropSamples_OverflowingDimensions_ReturnsDefaultOpticsWithoutCrash()
    {
        Span<int> samples = stackalloc int[4] { 0x112233, 0x445566, 0x778899, 0xAABBCC };
        fixed (int* pSamples = samples)
        {
            bool ok = M12Native.TryAnalyzeBackdropSamples(
                pSamples,
                sampleLen: 4,
                columns: 4,
                rows: 0x40000001,
                out M12Native.VnGlassBackdropOpticsOutV2 optics);

            Assert.True(ok);
            Assert.Equal(128, optics.Red);
            Assert.Equal(128, optics.Green);
            Assert.Equal(128, optics.Blue);
            Assert.Equal(0.0, optics.Contrast);
        }
    }

    [Fact]
    public void Finding02_ClipboardStoreExportAndPathOverlap_EnforcesDirectoryBoundary()
    {
        string tempRoot = SearchFixtureDirectory.Create();
        try
        {
            Assert.False(SecurityNative.PathsOverlap(@"C:\Temp\dir", @"C:\Temp\dir2\file.txt"));
            Assert.True(SecurityNative.PathsOverlap(@"C:\Temp\dir", @"C:\Temp\dir\file.txt"));

            using var store = ClipboardStoreSafeHandle.Open(tempRoot, M08Native.VnClipboardPolicyPod.CreateDefault());
            string outsidePath = Path.Combine(Path.GetDirectoryName(tempRoot)!, "dir2", "escape.txt");
            Assert.Empty(store.Export(1, ReadOnlySpan<Guid>.Empty, [outsidePath]));
            Assert.False(File.Exists(outsidePath));
            Assert.Throws<IOException>(() => store.Export(99, ReadOnlySpan<Guid>.Empty, [outsidePath]));
        }
        finally
        {
            if (Directory.Exists(tempRoot))
            {
                try { Directory.Delete(tempRoot, recursive: true); } catch { }
            }
        }
    }

    [Fact]
    public unsafe void Finding03_GlassBuildRefractionMap_NonFiniteFloatingPointParams_ReturnsInvalidArg()
    {
        Span<double> lut = stackalloc double[64];
        for (int i = 0; i < lut.Length; i++)
        {
            lut[i] = i / 63.0;
        }

        Span<int> outMap = stackalloc int[16 * 16];
        var baseParams = new M12Native.VnGlassMapParamsV2
        {
            OutW = 16,
            OutH = 16,
            SrcW = 32,
            SrcH = 32,
            Margin = 2,
            NotchW = 16,
            NotchH = 16,
            OutScale = 1.0,
            TopCornerRadius = 4.0,
            BottomCornerRadius = 4.0,
            EdgeBend = 0.25,
            Distortion = 0.1,
            FPower = 2.0,
            RefractionA = 0.1,
            RefractionB = 0.1,
            RefractionC = 0.1,
            RefractionD = 1.0,
            Refraction = 1.0,
            ZRadius = 4.0,
        };

        fixed (double* pLut = lut)
        fixed (int* pMap = outMap)
        {
            var nanScale = baseParams with { OutScale = double.NaN };
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&nanScale, pLut, lut.Length, pMap));

            var nanRadius = baseParams with { TopCornerRadius = double.NaN };
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&nanRadius, pLut, lut.Length, pMap));

            var infEdgeBend = baseParams with { EdgeBend = double.PositiveInfinity };
            Assert.Equal(VnErrInvalidArg, vn_glass_build_refraction_map_v2(&infEdgeBend, pLut, lut.Length, pMap));
        }
    }

    [Fact]
    public unsafe void Finding04_VisualizerBarFrame_InvalidLengthAndNonFiniteInputs_HandledSafely()
    {
        const int barCount = 5;
        Span<float> levels = stackalloc float[barCount];
        M07Native.VnVisualizerBarsPod bars = default;
        M07Native.VnVisualizerFrameMetaPod meta = default;

        fixed (float* pLevels = levels)
        {
            var oobLen = new M07Native.VnVisualizerBarFrameReq
            {
                Dt = 0.016,
                TotalSec = 1.0,
                BeatAccent = 0.5,
                State = 1,
                LevelsLen = 64,
                HasFreshAudio = 1,
            };
            Assert.Equal(VnErrInvalidArg, vn_visualizer_bar_frame_v2(&oobLen, pLevels, &bars, &meta));

            var nanReq = new M07Native.VnVisualizerBarFrameReq
            {
                Dt = double.NaN,
                TotalSec = 1.0,
                BeatAccent = 0.5,
                State = 1,
                LevelsLen = barCount,
                HasFreshAudio = 1,
            };
            Assert.Equal(VnErrInvalidArg, vn_visualizer_bar_frame_v2(&nanReq, pLevels, &bars, &meta));
        }

        Span<uint> noAudio = stackalloc uint[barCount];
        Span<uint> floor = stackalloc uint[barCount];
        M07Native.ComputeVisualizerHashes("test-sid", noAudio, floor);
        Span<double> cur = stackalloc double[barCount];
        Span<double> smooth = stackalloc double[barCount];
        Span<double> sorted = stackalloc double[barCount];
        Span<double> draw = stackalloc double[barCount];
        levels.Fill(10.0f);
        double opacity = 0.5;
        _ = M07Native.StepVisualizerBarFrame(1, 0.016, 1.0, true, 0.5, levels, noAudio, floor, ref opacity, cur, smooth, sorted, draw);
        Assert.True(double.IsFinite(opacity));
        for (int i = 0; i < barCount; i++)
        {
            Assert.True(double.IsFinite(draw[i]));
        }
    }

    [Fact]
    public void Finding05_SettingsStoreNormalize_OutOfRangeNumeric_ClampedSafely()
    {
        const string json = """{"Width":300,"Height":40,"CornerRadius":14,"DynamicIslandWidth":340,"DynamicIslandHeight":40,"NotificationDuration":4000,"AnimationFps":60,"MinFps":30,"MaxFps":120,"Opacity":-5.0,"SpotifyCanvasBrightness":99.0}""";
        byte[] payload = Encoding.UTF8.GetBytes(json);

        int status = SettingsStoreSafeHandle.TryExecuteStatelessCommand(
            SettingsStoreSafeHandle.OpNormalize,
            payload,
            out string responseJson);

        Assert.Equal(VnOk, status);
        using var doc = JsonDocument.Parse(responseJson);
        Assert.True(doc.RootElement.GetProperty("changed").GetBoolean());
        var normalized = doc.RootElement.GetProperty("settings");
        double opacity = normalized.GetProperty("Opacity").GetDouble();
        double brightness = normalized.GetProperty("SpotifyCanvasBrightness").GetDouble();
        Assert.InRange(opacity, 0.05, 1.0);
        Assert.InRange(brightness, 0.0, 1.0);
    }

    [Fact]
    public void Finding06_WebcamConvertNv12ToBgra8_OddDimensions_ReturnsInvalidArg()
    {
        Span<byte> src = stackalloc byte[64];
        Span<byte> dst = stackalloc byte[128];

        Assert.Equal(VnErrInvalidArg, M13Native.ConvertNv12ToBgra8(src, width: 3, height: 2, dst));
        Assert.Equal(VnErrInvalidArg, M13Native.ConvertNv12ToBgra8(src, width: 2, height: 3, dst));
    }

    [Fact]
    public void Finding07_SpotlightEngine_SequentialQueries_DoNotAccumulateStaleState()
    {
        using var session = SpotlightEventSessionHandle.Create();
        using var engine = SpotlightEngineHandle.Create(session.SessionId);

        ulong g1 = engine.SubmitQuery("alpha_only_item", 10);
        ulong g2 = engine.SubmitQuery("bravo_only_item", 10);
        ulong g3 = engine.SubmitQuery("nonexistent_zzzz_token_999", 10);
        engine.CancelQuery();

        Assert.True(g1 > 0 && g2 > g1 && g3 > g2);
        _ = session.PollEventsJson(64);
    }

    [Fact]
    public void Finding08_GlassFrameHash128_128ByteBuffer_ProducesDeterministicNonZeroOutput()
    {
        Span<byte> buffer = stackalloc byte[128];
        for (int i = 0; i < buffer.Length; i++)
        {
            buffer[i] = (byte)((i * 37) + 13);
        }

        UInt128 first = M12Native.ComputeFrameHash128(buffer);
        UInt128 second = M12Native.ComputeFrameHash128(buffer);

        Assert.NotEqual(UInt128.Zero, first);
        Assert.Equal(first, second);
    }

    [Fact]
    public void Finding09_SettingsSearchMatch_MultiWordStrings_MatchesCorrectly()
    {
        const string candidate = "liquid glass refraction quality";
        Assert.True(SettingsSearchNative.MatchUtf8(1, candidate, null, null, "glass refraction", false) > 0);
        Assert.Equal(0, SettingsSearchNative.MatchUtf8(1, candidate, null, null, "glass bluetooth", false));
    }

    [Fact]
    public void Finding10_PipWindowAndVolumeLookup_CompletesSafely()
    {
        Assert.Equal(IntPtr.Zero, Win32Interop.FindWindow("nonexistent_vnotch_pip_test_class"));
        Assert.Empty(MediaSessionVolumeService.GetProcessIds("nonexistent_vnotch_pip_test_proc"));
        Assert.False(PlatformShellNative.IsBlockedWindowClass("VNotchNonexistentWindowClass"));
    }

    [Fact]
    public void Finding11_SensitiveDataScrub_50000CharRepeatedEscapedQuoteColon_FinishesUnder100Ms()
    {
        const int pairCount = 25_000;
        string pathological = string.Create(pairCount * 2, pairCount, static (span, count) =>
        {
            for (int i = 0; i < count; i++)
            {
                span[i * 2] = '\\';
                span[(i * 2) + 1] = ':';
            }
        });

        _ = SecurityNative.ScrubSensitiveText("warmup");

        var sw = Stopwatch.StartNew();
        string scrubbed = SecurityNative.ScrubSensitiveText(pathological);
        sw.Stop();

        Assert.Equal(pathological, scrubbed);
        Assert.True(sw.Elapsed.TotalMilliseconds < 100.0, $"Scrubber took {sw.Elapsed.TotalMilliseconds:F2} ms (expected < 100 ms)");
    }

    [Fact]
    public unsafe void Finding12_SmartCropAndImaging_InvalidDimensions_ReturnsInvalidArg()
    {
        Span<byte> pixels = stackalloc byte[4 * 4 * 4];
        fixed (byte* p = pixels)
        {
            var req = new ImagingNative.VnColorRequest
            {
                Width = -1,
                Height = 4,
                Stride = 16,
                ByteLen = pixels.Length,
                Pixels = (nint)p,
                LeftOrH = 0,
                TopOrS = 0,
                RightOrL = 1,
                BottomOrRatio = 1,
            };
            ImagingNative.VnCoreRect rect = default;
            byte valid = 1;
            Assert.Equal(VnOk, ImagingNative.vn_dicolor_clamp_crop_v2(&req, &rect, &valid));
            Assert.Equal(0, valid);

            var frameReq = new ImagingNative.VnArtworkDetectRequest
            {
                Pixels = (nint)p,
                ByteLen = pixels.Length,
                Width = 0,
                Height = 4,
                Stride = 16,
            };
            byte found = 0;
            Assert.Equal(VnErrInvalidArg, ImagingNative.vn_artwork_frame_detect_v2(&frameReq, &rect, &found));
        }
    }

    [Fact]
    public void Finding13_SpotlightEngine_NestedDivideByZero_HandledSafely()
    {
        using var session = SpotlightEventSessionHandle.Create();
        using var engine = SpotlightEngineHandle.Create(session.SessionId);
        ulong gen = engine.SubmitQuery("1/(1/0)", 5);
        Assert.True(gen > 0);
        _ = session.PollEventsJson(64);
    }

    [Fact]
    public void Finding14_M09FormatAndPruneContext_BoundedInputs_ValidOutput()
    {
        string formatted = M09Native.FormatModelName("gpt-4o", "OpenAI");
        Assert.False(string.IsNullOrWhiteSpace(formatted));

        var messages = Enumerable.Range(0, 64)
            .Select(i => new Services.Spotlight.SpotlightAiMessage("user", new string('a', 512) + i))
            .ToArray();
        var pruned = M09Native.PruneAiContext(messages);
        Assert.NotEmpty(pruned);
        Assert.True(pruned.Count <= messages.Length);
    }

    [Fact]
    public unsafe void Finding15_SelectionReader_InvalidOrEmptyReplacement_HandledSafely()
    {
        using var channel = new SpotlightSessionChannel();
        using var reader = SelectionReaderSafeHandle.Create(channel.SessionId, "{}", 0);
        Assert.Throws<InvalidOperationException>(() => reader.Replace(0, string.Empty));
        Assert.Equal(VnErrInvalidArg, M11Native.vn_selection_reader_replace(0, null, null));
    }

    [Fact]
    public void Finding16_SpotlightUsageCommand_InitialStats_ZeroAndValidJson()
    {
        using var session = SpotlightEventSessionHandle.Create();
        using var engine = SpotlightEngineHandle.Create(session.SessionId);
        string statsJson = engine.UsageCommand(M09Native.UsageOpGetStats);
        Assert.False(string.IsNullOrWhiteSpace(statsJson));
        using var doc = JsonDocument.Parse(statsJson);
        Assert.Equal(JsonValueKind.Object, doc.RootElement.ValueKind);
    }

    [Fact]
    public void Finding17_FastBlurBgra32_InvalidDimensions_ReturnsInvalidArg()
    {
        Span<byte> pixels = stackalloc byte[16];
        Span<byte> scratch = stackalloc byte[16];

        Assert.Equal(VnErrInvalidArg, ImagingNative.FastBlurBgra32(pixels, scratch, width: -1, height: 4, radius: 2, passes: 1, darkenFactor: 0.5f));
        Assert.Equal(VnErrInvalidArg, ImagingNative.FastBlurBgra32(pixels, scratch, width: 2, height: 0, radius: 2, passes: 1, darkenFactor: 0.5f));
    }

    [Fact]
    public void Finding19_UiSmoothScrollStepAndComputeDueTimestamp_NonFiniteInputs_SettlesAndAvoidsOverflow()
    {
        var scrollReq = new VnSmoothScrollStepRequest
        {
            CurrentOffset = double.NaN,
            TargetOffset = 100.0,
            Velocity = 5.0,
            MaxScroll = 400.0,
            Friction = 0.85,
            MinVelocity = 0.5,
            DtSeconds = 0.016
        };
        int scrollStatus = vn_ui_smooth_scroll_step_v2(in scrollReq, out VnSmoothScrollStepOut scrollOut);
        Assert.Equal(VnOk, scrollStatus);
        Assert.Equal(1, scrollOut.Settled);
        Assert.True(double.IsFinite(scrollOut.NextOffset));
        Assert.True(double.IsFinite(scrollOut.NextVelocity));

        int dueInfStatus = vn_ui_scheduled_timer_compute_due_timestamp(1_000_000L, double.PositiveInfinity, 10_000_000L, out long dueInf);
        Assert.Equal(VnOk, dueInfStatus);
        Assert.True(dueInf >= 1_000_000L);

        int dueNanStatus = vn_ui_scheduled_timer_compute_due_timestamp(1_000_000L, double.NaN, 10_000_000L, out long dueNan);
        Assert.Equal(VnOk, dueNanStatus);
        Assert.True(dueNan >= 1_000_000L);
    }

    [Fact]
    public unsafe void Finding20_AnimationMath_NonFiniteAndZeroNegativeDimensions_HandledSafely()
    {
        var badPill0 = new VnCategoryPillMotionRequest { CurrentX = 0.0, CurrentWidth = 64.0, TargetX = 120.0, TargetWidth = 0.0 };
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_category_pill_motion_v2(in badPill0, out _));

        var badPillNan = new VnCategoryPillMotionRequest { CurrentX = 0.0, CurrentWidth = 64.0, TargetX = 120.0, TargetWidth = double.NaN };
        Assert.Equal(VnErrInvalidArg, vn_animation_compute_category_pill_motion_v2(in badPillNan, out _));

        var okPill = new VnCategoryPillMotionRequest { CurrentX = double.NaN, CurrentWidth = -10.0, TargetX = double.PositiveInfinity, TargetWidth = 80.0 };
        Assert.Equal(VnOk, vn_animation_compute_category_pill_motion_v2(in okPill, out VnCategoryPillMotionOut pillMotion));
        Assert.True(double.IsFinite(pillMotion.PeakScaleX));

        var springState = new VnProgressSpringStateV2
        {
            DisplayRatio = double.NaN,
            TargetRatio = double.NaN,
            SpringTargetRatio = double.PositiveInfinity,
            Velocity = double.NaN,
            PlaybackRate = double.NaN,
            SettleFrames = -5,
        };
        Assert.Equal(VnOk, vn_progress_spring_step_v2(ref springState, double.NaN, double.NaN, out byte springActive));
        Assert.Equal(0, springActive);
        Assert.True(double.IsFinite(springState.DisplayRatio));

        Span<byte> ticks = stackalloc byte[16];
        fixed (byte* pTicks = ticks)
        {
            var zeroTicks = new VnVolumeHudStateRequest { Volume = 0.5, TrackWidth = 160.0, LabelWidth = 28.0, MinLeftX = 30.0, TickCount = 0 };
            Assert.Equal(VnErrInvalidArg, vn_animation_compute_volume_hud_state_v2(in zeroTicks, out _, pTicks, ticks.Length));

            var nanHud = new VnVolumeHudStateRequest
            {
                Volume = double.NaN,
                TrackWidth = double.NaN,
                LabelWidth = -10.0,
                MinLeftX = double.PositiveInfinity,
                TickCount = 16,
            };
            Assert.Equal(VnOk, vn_animation_compute_volume_hud_state_v2(in nanHud, out VnVolumeHudLayoutOut hudLayout, pTicks, ticks.Length));
            Assert.True(double.IsFinite(hudLayout.LabelOffsetX));
        }

        var transReq = new VnVolumeHudTransitionRequest
        {
            CollapsedWidth = double.NaN,
            CollapsedHeight = -20.0,
            CollapsedRadius = double.PositiveInfinity,
            Entering = 1,
            IslandMode = 1,
            EnableBlur = 1,
        };
        Assert.Equal(VnOk, vn_animation_compute_volume_hud_transition_v2(in transReq, out VnVolumeHudTransitionParamsOut hudTrans));
        Assert.True(double.IsFinite(hudTrans.TargetWidth) && hudTrans.TargetWidth > 0.0);

        var switchReq = new VnSettingsSwitchRequest
        {
            TrackWidth = double.NaN,
            ThumbWidth = double.PositiveInfinity,
            MarginX = double.NaN,
            IsChecked = 1,
            IsPressed = 1,
        };
        Assert.Equal(VnOk, vn_animation_compute_settings_switch_motion_v2(in switchReq, out VnSettingsSwitchMotionOut switchMotion));
        Assert.True(double.IsFinite(switchMotion.TargetX) && double.IsFinite(switchMotion.PeakScaleX));

        var overscrollReq = new VnElasticSliderOverscrollRequest { OverflowPx = double.NaN, UsableWidth = double.PositiveInfinity };
        Assert.Equal(VnOk, vn_animation_compute_elastic_slider_overscroll_v2(in overscrollReq, out VnElasticSliderOverscrollOut overScale));
        Assert.True(double.IsFinite(overScale.ScaleX) && double.IsFinite(overScale.ScaleY));

        var qaReq = new VnSpotlightQuickActionsRequest { ViewportWidth = double.NaN, Entering = 1 };
        Assert.Equal(VnOk, vn_animation_compute_spotlight_quick_actions_motion_v2(in qaReq, out VnQuickActionsSlideMotionOut qaMotion));
        Assert.True(double.IsFinite(qaMotion.ResultsToX) && double.IsFinite(qaMotion.ActionsFromX));
    }

    [Fact]
    public void Finding21_VerifyAuthenticodeAndSystemInterop_PathSlicesAndEmbeddedNulls_StrictlyBounded()
    {
        string signedBinary = Path.Combine(Environment.SystemDirectory, "kernel32.dll");
        Assert.True(File.Exists(signedBinary));

        byte[] signedUtf8 = Encoding.UTF8.GetBytes(signedBinary);
        Assert.Equal(VnOk, vn_update_verify_authenticode_utf8(signedUtf8, (uint)signedUtf8.Length, out byte baselineTrusted));
        Assert.Equal(1, baselineTrusted);

        byte[] unnullTerminatedSlice = Encoding.UTF8.GetBytes(signedBinary + "TRAILING_NON_NUL_GARBAGE_SUFFIX.exe");
        Assert.Equal(VnOk, vn_update_verify_authenticode_utf8(unnullTerminatedSlice, (uint)signedUtf8.Length, out byte sliceTrusted));
        Assert.Equal(baselineTrusted, sliceTrusted);

        Assert.Equal(VnOk, vn_update_verify_authenticode_utf8(unnullTerminatedSlice, (uint)unnullTerminatedSlice.Length, out byte fullTrusted));
        Assert.Equal(0, fullTrusted);

        byte[] nulPath = "C:\\Windows\\System32\\kernel32.dll\0evil.exe"u8.ToArray();
        Assert.Equal(VnErrInvalidArg, vn_update_verify_authenticode_utf8(nulPath, (uint)nulPath.Length, out _));
        Assert.Equal(VnErrInvalidArg, vn_file_create_delete_on_close_utf8(nulPath, (uint)nulPath.Length, out _, out _));

        byte[] nulWindow = "Shell_TrayWnd\0Evil"u8.ToArray();
        Assert.Equal(VnErrInvalidArg, vn_win32_find_window_utf8(nulWindow, (uint)nulWindow.Length, out _));
        Assert.Equal(VnErrInvalidArg, vn_process_image_path_equals_utf8((uint)Environment.ProcessId, nulPath, (uint)nulPath.Length, out _));

        Assert.False(SecurityNative.IsReleaseAssetHost("objects.githubusercontent.com\0.evil.com"));
    }

    [Fact]
    public void Finding22_Normalizers_PreserveExpectedValuesAndBounds()
    {
        string normalizedThumbprint = UpdaterSafeHandle.NormalizeThumbprint("01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67");
        Assert.Equal("0123456789ABCDEF0123456789ABCDEF01234567", normalizedThumbprint);

        Assert.Equal("Ho Chi Minh City", M05Native.CleanWeatherCity("  Ho Chi Minh City  "));

        var procCandidates = MediaSessionVolumeService.GetProcessNameCandidates("Spotify.exe");
        Assert.NotEmpty(procCandidates);
    }
}
