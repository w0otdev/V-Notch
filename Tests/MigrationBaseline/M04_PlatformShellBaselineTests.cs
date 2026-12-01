using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Interop;
using Microsoft.Win32;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using Xunit;
using DrawingPoint = System.Drawing.Point;
using WpfPoint = System.Windows.Point;
using WpfSize = System.Windows.Size;

namespace VNotch.Tests.MigrationBaseline;

[Collection("Localization")]
public sealed partial class M04_PlatformShellBaselineTests : IDisposable
{
    private const int VnOk = 0;
    private const int VnErrInvalidArg = -1;
    private const int VnErrBufferTooSmall = -2;
    private const int VnErrFail = -3;

    private readonly string _tempRoot;

    public M04_PlatformShellBaselineTests()
    {
        _tempRoot = Path.Combine(Path.GetTempPath(), $"vnotch-m04-baseline-{Guid.NewGuid():N}");
        Directory.CreateDirectory(_tempRoot);
    }

    public void Dispose()
    {
        string tempBase = Path.GetFullPath(Path.GetTempPath());
        string fullRoot = Path.GetFullPath(_tempRoot);
        if (fullRoot.StartsWith(tempBase, StringComparison.OrdinalIgnoreCase) && Directory.Exists(fullRoot))
        {
            try
            {
                Directory.Delete(fullRoot, recursive: true);
            }
            catch
            {
                // Best-effort cleanup of isolated temp directory.
            }
        }
    }

    private static string GetGoldenPath(string fileName)
    {
        string? dir = AppContext.BaseDirectory;
        while (!string.IsNullOrEmpty(dir))
        {
            string candidate = Path.Combine(dir, "tests", "golden", "m04-platform-shell", fileName);
            if (File.Exists(candidate))
            {
                return candidate;
            }

            dir = Directory.GetParent(dir)?.FullName;
        }

        throw new FileNotFoundException($"Could not locate golden dataset '{fileName}' under tests/golden/m04-platform-shell.");
    }

    private static JsonDocument LoadGolden(string fileName) =>
        JsonDocument.Parse(File.ReadAllText(GetGoldenPath(fileName), Encoding.UTF8));

    // =========================================================================
    // 1. Window Placement, Screen Geometry, Rounded Region, Notch & Overlay Math
    // =========================================================================

    [Fact]
    public unsafe void WindowPlacementAndGeometry_GoldenCasesAndInvalidArgs_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("window-placement-geometry.json");
        JsonElement root = doc.RootElement;

        PlatformShellNative.VnScreenPosOut posOut = default;
        var badNan = new PlatformShellNative.VnScreenPosRequest { OriginX = double.NaN, LocalX = 1, LocalY = 1, DpiScaleX = 1, DpiScaleY = 1 };
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_calc_screen_geometry_v2(&badNan, &posOut));
        Assert.Equal(0, posOut.Finite);

        foreach (JsonElement item in root.GetProperty("windowScreenGeometry").EnumerateArray())
        {
            var req = new PlatformShellNative.VnScreenPosRequest
            {
                OriginX = item.GetProperty("originX").GetDouble(),
                OriginY = item.GetProperty("originY").GetDouble(),
                LocalX = item.GetProperty("localX").GetDouble(),
                LocalY = item.GetProperty("localY").GetDouble(),
                DpiScaleX = item.GetProperty("dpiScaleX").GetDouble(),
                DpiScaleY = item.GetProperty("dpiScaleY").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_calc_screen_geometry_v2(&req, &posOut));
            Assert.Equal(item.GetProperty("expectedX").GetDouble(), posOut.X, 12);
            Assert.Equal(item.GetProperty("expectedY").GetDouble(), posOut.Y, 12);
            Assert.Equal(item.GetProperty("expectedFinite").GetBoolean(), posOut.Finite != 0);
        }

        double cx, cy;
        foreach (JsonElement item in root.GetProperty("translationClampPlacement").EnumerateArray())
        {
            var req = new PlatformShellNative.VnTranslationClampRequest
            {
                SelLeft = item.GetProperty("selLeft").GetDouble(),
                SelTop = item.GetProperty("selTop").GetDouble(),
                SelBottom = item.GetProperty("selBottom").GetDouble(),
                WorkLeft = item.GetProperty("workLeft").GetDouble(),
                WorkTop = item.GetProperty("workTop").GetDouble(),
                WorkRight = item.GetProperty("workRight").GetDouble(),
                WorkBottom = item.GetProperty("workBottom").GetDouble(),
                Width = item.GetProperty("width").GetDouble(),
                Height = item.GetProperty("height").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_translation_clamp_placement_v2(&req, out cx, out cy));
            Assert.Equal(item.GetProperty("expectedX").GetDouble(), cx, 12);
            Assert.Equal(item.GetProperty("expectedY").GetDouble(), cy, 12);
        }

        PlatformShellNative.VnRoundedWindowRegionV2 region;
        foreach (JsonElement item in root.GetProperty("roundedWindowRegion").EnumerateArray())
        {
            var req = new PlatformShellNative.VnRoundedRegionRequest
            {
                WidthDip = item.GetProperty("widthDip").GetDouble(),
                HeightDip = item.GetProperty("heightDip").GetDouble(),
                MarginDip = item.GetProperty("marginDip").GetDouble(),
                CornerRadiusDip = item.GetProperty("cornerRadiusDip").GetDouble(),
                DpiScale = item.GetProperty("dpiScale").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_calc_rounded_region_v2(&req, &region));
            Assert.Equal(item.GetProperty("left").GetInt32(), region.Left);
            Assert.Equal(item.GetProperty("top").GetInt32(), region.Top);
            Assert.Equal(item.GetProperty("right").GetInt32(), region.Right);
            Assert.Equal(item.GetProperty("bottom").GetInt32(), region.Bottom);
            Assert.Equal(item.GetProperty("cornerDiameter").GetInt32(), region.CornerDiameter);
        }
        var nanRegion = new PlatformShellNative.VnRoundedRegionRequest { WidthDip = 100, HeightDip = 100, MarginDip = 10, CornerRadiusDip = 8, DpiScale = double.NaN };
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_calc_rounded_region_v2(&nanRegion, &region));
        Assert.Equal(10, region.Left);
        Assert.Equal(16, region.CornerDiameter);

        double maxH, panelMaxH;
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_popup_limits_v2(1000, 0.0, out maxH, out panelMaxH));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_popup_limits_v2(double.NaN, 1.0, out maxH, out panelMaxH));
        foreach (JsonElement item in root.GetProperty("translationPopupLimits").EnumerateArray())
        {
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_translation_compute_popup_limits_v2(
                item.GetProperty("workHeight").GetDouble(),
                item.GetProperty("dpiScaleY").GetDouble(),
                out maxH, out panelMaxH));
            Assert.Equal(item.GetProperty("maxHeight").GetDouble(), maxH, 12);
            Assert.Equal(item.GetProperty("panelMaxHeight").GetDouble(), panelMaxH, 12);
        }

        foreach (JsonElement item in root.GetProperty("translationViewportHeight").EnumerateArray())
        {
            var req = new PlatformShellNative.VnViewportHeightRequest
            {
                PanelMaxHeight = item.GetProperty("panelMaxHeight").GetDouble(),
                ChromeHeight = item.GetProperty("chromeHeight").GetDouble(),
                CurrentMaxHeight = item.GetProperty("currentMaxHeight").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_translation_compute_viewport_height_v2(&req, out double vpH, out byte vpChanged));
            Assert.Equal(item.GetProperty("expectedHeight").GetDouble(), vpH, 12);
            Assert.Equal(item.GetProperty("expectedChanged").GetBoolean(), vpChanged != 0);
        }

        foreach (JsonElement item in root.GetProperty("translationDragPosition").EnumerateArray())
        {
            var req = new PlatformShellNative.VnDragPositionRequest
            {
                OriginX = item.GetProperty("originX").GetDouble(),
                OriginY = item.GetProperty("originY").GetDouble(),
                StartX = item.GetProperty("startX").GetDouble(),
                StartY = item.GetProperty("startY").GetDouble(),
                ScreenX = item.GetProperty("screenX").GetDouble(),
                ScreenY = item.GetProperty("screenY").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_translation_compute_drag_position_v2(&req, out int dx, out int dy));
            Assert.Equal(item.GetProperty("expectedX").GetInt32(), dx);
            Assert.Equal(item.GetProperty("expectedY").GetInt32(), dy);
        }

        // NotchPosition managed model
        foreach (JsonElement item in root.GetProperty("notchPosition").EnumerateArray())
        {
            var screen = new Rectangle(
                item.GetProperty("screenX").GetInt32(),
                item.GetProperty("screenY").GetInt32(),
                item.GetProperty("screenW").GetInt32(),
                item.GetProperty("screenH").GetInt32());
            var pos = new NotchPosition(
                item.GetProperty("xFraction").GetDouble(),
                item.GetProperty("yFraction").GetDouble());
            DrawingPoint resolved = pos.Resolve(
                screen,
                item.GetProperty("notchW").GetInt32(),
                item.GetProperty("notchH").GetInt32());
            Assert.Equal(item.GetProperty("expectedX").GetInt32(), resolved.X);
            Assert.Equal(item.GetProperty("expectedY").GetInt32(), resolved.Y);
        }

        var nanPos = new NotchPosition(double.NaN, double.NegativeInfinity);
        Assert.Equal(new DrawingPoint(960, 0), nanPos.Resolve(new Rectangle(0, 0, 1920, 1080), 200, 32));
        NotchPosition fromAnchor = NotchPosition.FromAnchor(new Rectangle(0, 0, 1920, 1080), new DrawingPoint(960, 0));
        Assert.Equal(0.5, fromAnchor.XFraction, 12);
        Assert.Equal(0.0, fromAnchor.YFraction, 12);
        NotchPosition clampedAnchor = NotchPosition.FromAnchor(new Rectangle(0, 0, 1920, 1080), new DrawingPoint(-100, 2000));
        Assert.Equal(0.0, clampedAnchor.XFraction, 12);
        Assert.Equal(1.0, clampedAnchor.YFraction, 12);

        // NotchManager native geometry
        PlatformShellNative.VnNotchGeometryV2 notchGeom;
        foreach (JsonElement item in root.GetProperty("notchManagerGeometry").EnumerateArray())
        {
            var req = new PlatformShellNative.VnNotchGeometryRequest
            {
                ScreenLeft = item.GetProperty("screenLeft").GetInt32(),
                ScreenTop = item.GetProperty("screenTop").GetInt32(),
                ScreenWidth = item.GetProperty("screenWidth").GetInt32(),
                SettingsWidth = item.GetProperty("settingsWidth").GetDouble(),
                SettingsHeight = item.GetProperty("settingsHeight").GetDouble(),
                Scale = item.GetProperty("scale").GetDouble(),
                Margin = item.GetProperty("margin").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_notch_compute_geometry_v2(&req, &notchGeom));
            Assert.Equal(item.GetProperty("notchLeft").GetDouble(), notchGeom.NotchLeft, 12);
            Assert.Equal(item.GetProperty("notchTop").GetDouble(), notchGeom.NotchTop, 12);
            Assert.Equal(item.GetProperty("notchWidth").GetDouble(), notchGeom.NotchWidth, 12);
            Assert.Equal(item.GetProperty("notchHeight").GetDouble(), notchGeom.NotchHeight, 12);
            Assert.Equal(item.GetProperty("safeLeft").GetDouble(), notchGeom.SafeLeft, 12);
            Assert.Equal(item.GetProperty("safeTop").GetDouble(), notchGeom.SafeTop, 12);
            Assert.Equal(item.GetProperty("safeWidth").GetDouble(), notchGeom.SafeWidth, 12);
            Assert.Equal(item.GetProperty("safeHeight").GetDouble(), notchGeom.SafeHeight, 12);
        }

        // OverlayWindowController.CalculateCenteredBounds & TryApplyDesktopLayerZOrder
        foreach (JsonElement item in root.GetProperty("overlayCenteredBounds").EnumerateArray())
        {
            (int X, int Width, int Height) bounds = OverlayWindowController.CalculateCenteredBounds(
                item.GetProperty("screenLeft").GetInt32(),
                item.GetProperty("screenWidth").GetInt32(),
                item.GetProperty("widthDip").GetDouble(),
                item.GetProperty("heightDip").GetDouble(),
                item.GetProperty("dpiScale").GetDouble());
            Assert.Equal(item.GetProperty("expectedX").GetInt32(), bounds.X);
            Assert.Equal(item.GetProperty("expectedWidth").GetInt32(), bounds.Width);
            Assert.Equal(item.GetProperty("expectedHeight").GetInt32(), bounds.Height);
        }

        int anchorCalls = 0;
        Assert.True(OverlayWindowController.TryApplyDesktopLayerZOrder(
            () => new IntPtr(++anchorCalls),
            anchor => anchor.ToInt64() == 2));
        Assert.Equal(2, anchorCalls);
        Assert.False(OverlayWindowController.TryApplyDesktopLayerZOrder(() => IntPtr.Zero, _ => false));
    }

    // =========================================================================
    // 2. Monitor Selection & Display Metrics
    // =========================================================================

    [Fact]
    public void MonitorSelection_NativeAndManagedResolution_HandlesEdgeCases()
    {
        Assert.Equal(VnOk, PlatformShellNative.vn_monitor_get_scale(0, 0, out double scale));
        Assert.True(double.IsFinite(scale) && scale > 0.0);
        Assert.Equal(VnOk, PlatformShellNative.vn_monitor_get_scale(int.MaxValue / 2, int.MinValue / 2, out scale));
        Assert.True(double.IsFinite(scale) && scale > 0.0);

        Assert.Null(PlatformShellNative.GetMonitorDeviceId(string.Empty));
        const string fakeDev = @"\\.\DISPLAY_NONEXISTENT_M04";
        Assert.Equal(fakeDev, PlatformShellNative.GetMonitorDeviceId(fakeDev));

        // Managed MonitorSelection.Resolve & GetChoices
        var settings = new NotchSettings { MonitorDeviceId = @"\\?\MISSING_DEVICE_ID", MonitorIndex = 9999 };
        var screens = System.Windows.Forms.Screen.AllScreens;
        if (screens.Length > 0)
        {
            var resolvedFallback = MonitorSelection.Resolve(settings);
            Assert.NotNull(resolvedFallback);
            Assert.True(MonitorSelection.GetScale(resolvedFallback) > 0.0);

            var indexSettings = new NotchSettings { MonitorDeviceId = string.Empty, MonitorIndex = 0 };
            Assert.Equal(screens[0].DeviceName, MonitorSelection.Resolve(indexSettings).DeviceName);
            var choices = MonitorSelection.GetChoices();
            Assert.Equal(screens.Length, choices.Length);
        }
    }

    // =========================================================================
    // 3. Navigation Tab Ordering
    // =========================================================================

    [Fact]
    public unsafe void NavTabOrdering_GoldenHysteresisNeighborAndTokens_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("nav-tab-ordering.json");
        JsonElement root = doc.RootElement;

        foreach (JsonElement item in root.GetProperty("hysteresisCases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnNavSlotHysteresisRequest
            {
                CurrentTarget = item.GetProperty("currentTarget").GetInt32(),
                VisualPos = item.GetProperty("visualPos").GetDouble(),
                Pitch = item.GetProperty("pitch").GetDouble(),
                TotalSlots = item.GetProperty("totalSlots").GetInt32(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_nav_tabs_target_slot_hysteresis_v2(&req, out int slot));
            Assert.Equal(item.GetProperty("expectedSlot").GetInt32(), slot);
        }

        foreach (JsonElement item in root.GetProperty("neighborOffsetCases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnNavNeighborOffsetRequest
            {
                Index = item.GetProperty("index").GetInt32(),
                InitialSlot = item.GetProperty("initialSlot").GetInt32(),
                TargetSlot = item.GetProperty("targetSlot").GetInt32(),
                Pitch = item.GetProperty("pitch").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_nav_tabs_neighbor_offset_v2(&req, out double offset));
            Assert.Equal(item.GetProperty("expectedOffset").GetDouble(), offset, 12);
        }

        foreach (JsonElement item in root.GetProperty("parseUniqueTokenCases").EnumerateArray())
        {
            string raw = item.GetProperty("raw").GetString()!;
            string[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            List<string> actual = SettingsWindow.ParseUniqueTabTokens(raw);
            Assert.Equal(expected, actual);
        }

        string hugeCsv = string.Join(',', Enumerable.Range(0, 64).Select(i => $"Tab{i}"));
        List<string> hugeParsed = SettingsWindow.ParseUniqueTabTokens(hugeCsv);
        Assert.Equal(64, hugeParsed.Count);
        Assert.Equal("Tab0", hugeParsed[0]);
        Assert.Equal("Tab63", hugeParsed[63]);

        foreach (JsonElement item in root.GetProperty("resolveFullOrderCases").EnumerateArray())
        {
            string? raw = item.GetProperty("rawOrder").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("rawOrder").GetString();
            string[] expected = item.GetProperty("expected").EnumerateArray().Select(e => e.GetString()!).ToArray();
            Assert.Equal(expected, SettingsWindow.ResolveFullNavTabOrder(raw));
        }
    }

    // =========================================================================
    // 4. CompactPillArbiter
    // =========================================================================

    [Fact]
    public void CompactPillArbiter_GoldenSequencesInvalidArgsAndConcurrency_MatchBaseline()
    {

        using JsonDocument doc = LoadGolden("compact-pill-arbiter.json");
        foreach (JsonElement seq in doc.RootElement.GetProperty("sequences").EnumerateArray())
        {
            using var arbiter = new CompactPillArbiter();
            Assert.Equal(CompactPillSlot.None, arbiter.ActiveSlot);
            Assert.Equal(0, arbiter.ActiveToken);
            Assert.Equal(0, arbiter.Revision);
            Assert.False(arbiter.CanAcquire(CompactPillSlot.None));
            Assert.False(arbiter.IsTokenCurrent(0));
            Assert.True(arbiter.CanRestoreMedia(0));

            foreach (JsonElement step in seq.GetProperty("steps").EnumerateArray())
            {
                string op = step.GetProperty("op").GetString()!;
                switch (op)
                {
                    case "tryAcquire":
                        var requested = Enum.Parse<CompactPillSlot>(step.GetProperty("slot").GetString()!);
                        var res = arbiter.TryAcquire(requested);
                        Assert.Equal(step.GetProperty("expectedWon").GetBoolean(), res.Won);
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedPreempted").GetString()!), res.Preempted);
                        Assert.Equal(step.GetProperty("expectedToken").GetInt32(), res.Token);
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedActiveSlot").GetString()!), arbiter.ActiveSlot);
                        Assert.Equal(step.GetProperty("expectedActiveToken").GetInt32(), arbiter.ActiveToken);
                        Assert.Equal(step.GetProperty("expectedRevision").GetInt64(), arbiter.Revision);
                        if (res.Won)
                        {
                            Assert.True(arbiter.IsActive(res.Won ? arbiter.ActiveSlot : CompactPillSlot.None));
                            Assert.True(arbiter.IsTokenCurrent(res.Token));
                        }
                        break;
                    case "release":
                        arbiter.Release(step.GetProperty("token").GetInt32());
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedActiveSlot").GetString()!), arbiter.ActiveSlot);
                        Assert.Equal(step.GetProperty("expectedActiveToken").GetInt32(), arbiter.ActiveToken);
                        Assert.Equal(step.GetProperty("expectedRevision").GetInt64(), arbiter.Revision);
                        break;
                    case "forceClear":
                        arbiter.ForceClear();
                        Assert.Equal(Enum.Parse<CompactPillSlot>(step.GetProperty("expectedActiveSlot").GetString()!), arbiter.ActiveSlot);
                        Assert.Equal(step.GetProperty("expectedActiveToken").GetInt32(), arbiter.ActiveToken);
                        Assert.Equal(step.GetProperty("expectedRevision").GetInt64(), arbiter.Revision);
                        break;
                    case "canRestoreMedia":
                        Assert.Equal(step.GetProperty("expectedCanRestore").GetBoolean(),
                            arbiter.CanRestoreMedia(step.GetProperty("revision").GetInt64()));
                        break;
                }
            }
        }

        // Concurrent acquisition & release invariants
        using var sharedArbiter = new CompactPillArbiter();
        Parallel.For(0, 64, i =>
        {
            var slot = (CompactPillSlot)((i % 5) + 1);
            var acquired = sharedArbiter.TryAcquire(slot);
            if (acquired.Won)
            {
                Assert.True(acquired.Token > 0);
                sharedArbiter.Release(acquired.Token);
            }
        });
        sharedArbiter.ForceClear();
        Assert.Equal(CompactPillSlot.None, sharedArbiter.ActiveSlot);
        Assert.Equal(0, sharedArbiter.ActiveToken);
    }

    // =========================================================================
    // 5. Gesture, Notification Drag, Volume Wheel, Hotkey & Hover Policies
    // =========================================================================

    [Fact]
    public unsafe void InputPolicies_GoldenGestureDragWheelHotkeyHover_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("gesture-drag-wheel-hotkey-hover.json");
        JsonElement root = doc.RootElement;

        // Gesture move & end
        PlatformShellNative.VnGestureMoveOut moveOut = default;
        foreach (JsonElement item in root.GetProperty("gestureMoveCases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnGestureMoveRequest
            {
                StartX = item.GetProperty("startX").GetDouble(),
                StartY = item.GetProperty("startY").GetDouble(),
                CurrentX = item.GetProperty("currentX").GetDouble(),
                CurrentY = item.GetProperty("currentY").GetDouble(),
                ElapsedMs = item.GetProperty("elapsedMs").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_gesture_evaluate_move_v2(&req, &moveOut));
            Assert.Equal(item.GetProperty("expectedDx").GetDouble(), moveOut.Dx, 12);
            Assert.Equal(item.GetProperty("expectedDy").GetDouble(), moveOut.Dy, 12);
            Assert.Equal(item.GetProperty("expectedKind").GetInt32(), moveOut.GestureKind);
        }

        foreach (JsonElement item in root.GetProperty("gestureEndCases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnGestureEndRequest
            {
                StartX = item.GetProperty("startX").GetDouble(),
                StartY = item.GetProperty("startY").GetDouble(),
                EndX = item.GetProperty("endX").GetDouble(),
                EndY = item.GetProperty("endY").GetDouble(),
                ElapsedTapMs = item.GetProperty("elapsedTapMs").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_gesture_evaluate_end_v2(&req, out byte isTap, out byte isDoubleTap));
            Assert.Equal(item.GetProperty("expectedIsTap").GetBoolean(), isTap != 0);
            Assert.Equal(item.GetProperty("expectedIsDoubleTap").GetBoolean(), isDoubleTap != 0);
        }

        // Managed GestureController lifecycle
        var gestureController = new GestureController();
        int swipeRightCount = 0;
        int doubleTapCount = 0;
        gestureController.SwipeRight += () => swipeRightCount++;
        gestureController.DoubleTap += () => doubleTapCount++;
        Assert.False(gestureController.UpdateTracking(new WpfPoint(100, 0)));
        Assert.False(gestureController.EndTracking(new WpfPoint(0, 0)));
        gestureController.BeginTracking(new WpfPoint(10, 10));
        Assert.True(gestureController.IsTracking);
        Assert.True(gestureController.UpdateTracking(new WpfPoint(70, 10)));
        Assert.True(gestureController.GestureTriggered);
        Assert.False(gestureController.EndTracking(new WpfPoint(70, 10)));
        Assert.Equal(1, swipeRightCount);
        gestureController.BeginTracking(new WpfPoint(20, 20));
        Assert.False(gestureController.EndTracking(new WpfPoint(21, 21)));
        gestureController.BeginTracking(new WpfPoint(20, 20));
        Assert.True(gestureController.EndTracking(new WpfPoint(21, 21)));
        Assert.Equal(1, doubleTapCount);

        // Notification drag step & release
        var dragState = new PlatformShellNative.VnAppNotifyDragStateV2 { LastX = 100, LastY = 100, LastTimestamp = 90 };
        PlatformShellNative.VnDragStepOut dragStepOut = default;
        foreach (JsonElement item in root.GetProperty("notificationDragSteps").EnumerateArray())
        {
            var req = new PlatformShellNative.VnDragStepRequest
            {
                PointX = item.GetProperty("pointX").GetDouble(),
                PointY = item.GetProperty("pointY").GetDouble(),
                OriginX = item.GetProperty("originX").GetDouble(),
                OriginY = item.GetProperty("originY").GetDouble(),
                Timestamp = item.GetProperty("timestamp").GetInt64(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_appnotify_step_drag_v2(&dragState, &req, &dragStepOut));
            Assert.Equal(item.GetProperty("expectedMoved").GetBoolean(), dragStepOut.Moved != 0);
            Assert.Equal(item.GetProperty("expectedStarted").GetBoolean(), dragStepOut.Started != 0);
            Assert.Equal(item.GetProperty("expectedTx").GetDouble(), dragStepOut.Tx, 10);
            Assert.Equal(item.GetProperty("expectedTy").GetDouble(), dragStepOut.Ty, 10);
            Assert.Equal(item.GetProperty("expectedOpacity").GetDouble(), dragStepOut.Opacity, 10);
            Assert.Equal(item.GetProperty("expectedDragging").GetBoolean(), dragState.IsDragging != 0);
        }

        PlatformShellNative.VnDragReleaseOut releaseOut = default;
        foreach (JsonElement item in root.GetProperty("notificationDragReleases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnDragReleaseRequest
            {
                PointX = item.GetProperty("pointX").GetDouble(),
                OriginX = item.GetProperty("originX").GetDouble(),
                LastTs = item.GetProperty("lastTimestamp").GetInt64(),
                Ts = item.GetProperty("timestamp").GetInt64(),
                Velocity = item.GetProperty("velocity").GetDouble(),
                IsDragging = item.GetProperty("isDragging").GetBoolean() ? (byte)1 : (byte)0,
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_appnotify_eval_release_v2(&req, &releaseOut));
            Assert.Equal(item.GetProperty("expectedDismiss").GetBoolean(), releaseOut.Dismiss != 0);
            Assert.Equal(item.GetProperty("expectedDir").GetInt32(), releaseOut.Dir);
            Assert.Equal(item.GetProperty("expectedIsClick").GetBoolean(), releaseOut.IsClick != 0);
        }

        // Volume wheel sequence
        PlatformShellNative.VnVolumeWheelStateV2 wheelState = default;
        PlatformShellNative.VnVolumeWheelStepOut wheelOut = default;
        foreach (JsonElement item in root.GetProperty("volumeWheelSequence").EnumerateArray())
        {
            wheelState.SuppressUntilUtcTicks = item.GetProperty("suppressUntilMs").GetInt64() * TimeSpan.TicksPerMillisecond;
            var req = new PlatformShellNative.VnVolumeWheelStepRequest
            {
                RawDelta = item.GetProperty("rawDelta").GetInt32(),
                NowUtcTicks = item.GetProperty("nowMs").GetInt64() * TimeSpan.TicksPerMillisecond,
                IndicatorActive = item.GetProperty("indicatorActive").GetBoolean() ? (byte)1 : (byte)0,
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_step_volume_wheel_v2(&wheelState, &req, &wheelOut));
            Assert.Equal(item.GetProperty("expectedDelta").GetInt32(), wheelOut.VolumeDelta);
            Assert.Equal(item.GetProperty("expectedAccepted").GetBoolean(), wheelOut.Accepted != 0);
            Assert.Equal(item.GetProperty("expectedSuppressed").GetBoolean(), wheelOut.Suppressed != 0);
            Assert.Equal(item.GetProperty("expectedWheelActive").GetBoolean(), wheelState.IsWheelActive != 0);
        }

        // Hotkey parsing & OS reserved checks
        Assert.False(PlatformShellNative.TryParseHotkeyModifiers(string.Empty, out _, out _));
        Assert.False(PlatformShellNative.TryParseHotkeyModifiers("Ctrl+Alt+Shift+Win+A+B+C+D+E", out _, out _));

        foreach (JsonElement item in root.GetProperty("hotkeyParseCases").EnumerateArray())
        {
            string text = item.GetProperty("text").GetString()!;
            bool ok = PlatformShellNative.TryParseHotkeyModifiers(text, out uint mods, out string keyToken);
            bool expectedValid = item.GetProperty("expectedValid").GetBoolean();
            Assert.Equal(expectedValid, ok);
            if (expectedValid)
            {
                Assert.Equal(item.GetProperty("expectedModifiers").GetUInt32(), mods);
                Assert.Equal(item.GetProperty("expectedKey").GetString(), keyToken);
            }
        }

        // Managed ClipboardHotkeyController.TryParse
        Assert.True(ClipboardHotkeyController.TryParse("Ctrl+Shift+V", out uint parsedMods, out uint parsedVk));
        Assert.Equal(6u, parsedMods);
        Assert.Equal(0x56u, parsedVk);
        Assert.False(ClipboardHotkeyController.TryParse("Ctrl+NotARealKeyName_M04", out _, out _));
        Assert.False(ClipboardHotkeyController.TryParse("   ", out _, out _));

        foreach (JsonElement item in root.GetProperty("hotkeyOsReservedCases").EnumerateArray())
        {
            Assert.Equal(VnOk, PlatformShellNative.vn_hotkey_is_os_reserved(
                item.GetProperty("modifiers").GetUInt32(),
                item.GetProperty("vk").GetUInt32(),
                out byte reserved));
            Assert.Equal(item.GetProperty("expectedReserved").GetBoolean(), reserved != 0);
        }

        // Hover top-edge reveal zone
        foreach (JsonElement item in root.GetProperty("hoverTopEdgeCases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnTopEdgeZoneRequest
            {
                NotchLeft = item.GetProperty("notchLeft").GetDouble(),
                NotchTop = item.GetProperty("notchTop").GetDouble(),
                NotchWidth = item.GetProperty("notchWidth").GetDouble(),
                NotchHeight = item.GetProperty("notchHeight").GetDouble(),
                HoverZoneMargin = item.GetProperty("margin").GetInt32(),
                Px = item.GetProperty("px").GetDouble(),
                Py = item.GetProperty("py").GetDouble(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_is_top_edge_reveal_v2(&req, out byte inZone));
            Assert.Equal(item.GetProperty("expectedInZone").GetBoolean(), inZone != 0);
        }
    }

    [Fact]
    public void SpotlightKeyboardState_InputHookHandleConfigAndInvalidArgs_MatchBaseline()
    {
        using var events = ShellEventsSafeHandle.Create(IntPtr.Zero);
        if (InputHookSafeHandle.TryCreateKeyboard((long)events.DangerousGetHandle(), captureSpotlight: true, out var hook, out _)
            && hook is not null)
        {
            using (hook)
            {
                hook.SetSpotlightConfig(0b011);
                hook.SetSpotlightConfig(0b111);
                hook.SetSpotlightConfig(0b000);
            }
        }
    }

    // =========================================================================
    // 6. StartupGreeting, NotchShellState, ZOrderManager & FullscreenDetector
    // =========================================================================

    [Fact]
    public unsafe void StartupGreetingShellStateZOrderAndFullscreen_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("startup-greeting-shell-state.json");
        JsonElement root = doc.RootElement;

        foreach (JsonElement item in root.GetProperty("greetingLanguageCases").EnumerateArray())
        {
            string? lang = item.GetProperty("language").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("language").GetString();
            Assert.Equal(item.GetProperty("usesVietnamese").GetBoolean(), StartupGreeting.UsesVietnamese(lang));
            Assert.Equal(item.GetProperty("usesEnglishHandwriting").GetBoolean(), StartupGreeting.UsesEnglishHandwriting(lang));
        }

        string hugeLang = new string('x', 8192);
        Assert.False(StartupGreeting.UsesVietnamese(hugeLang));
        Assert.True(StartupGreeting.UsesEnglishHandwriting(hugeLang));

        var shell = new NotchShellState();
        foreach (JsonElement item in root.GetProperty("notchShellVisibilityCases").EnumerateArray())
        {
            shell.IsNotchVisible = item.GetProperty("isNotchVisible").GetBoolean();
            shell.IsHiddenByFullscreen = item.GetProperty("isHiddenByFullscreen").GetBoolean();
            shell.IsHiddenByIdle = item.GetProperty("isHiddenByIdle").GetBoolean();
            Assert.Equal(item.GetProperty("expected").GetBoolean(), shell.IsEffectivelyNotchVisible);
        }

        foreach (JsonElement item in root.GetProperty("notchShellExpandedWidthCases").EnumerateArray())
        {
            double updated = shell.UpdateExpandedWidth(
                item.GetProperty("isNoWidgetMode").GetBoolean(),
                item.GetProperty("isLyricsActive").GetBoolean(),
                item.GetProperty("isMusicExpanded").GetBoolean());
            Assert.Equal(item.GetProperty("expectedWidth").GetDouble(), updated, 12);
            Assert.Equal(updated, shell.ExpandedWidth, 12);
        }

        foreach (JsonElement item in root.GetProperty("zOrderThrottleCases").EnumerateArray())
        {
            var req = new PlatformShellNative.VnZOrderThrottleRequest
            {
                Force = item.GetProperty("force").GetBoolean() ? (byte)1 : (byte)0,
                NowTick = item.GetProperty("nowTick").GetInt64(),
                LastTick = item.GetProperty("lastTick").GetInt64(),
                ThrottleMs = item.GetProperty("throttleMs").GetInt64(),
            };
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_zorder_should_throttle_topmost_v2(&req, out byte throttle));
            Assert.Equal(item.GetProperty("expectedThrottle").GetBoolean(), throttle != 0);
        }

        foreach (JsonElement item in root.GetProperty("zOrderBurstCases").EnumerateArray())
        {
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_zorder_compute_burst_delays_v2(
                item.GetProperty("durationMs").GetInt64(),
                item.GetProperty("aggressive").GetBoolean() ? (byte)1 : (byte)0,
                out long firstMs, out long remMs));
            Assert.Equal(item.GetProperty("expectedFirstMs").GetInt64(), firstMs);
            Assert.Equal(item.GetProperty("expectedRemainingMs").GetInt64(), remMs);
        }

        foreach (JsonElement item in root.GetProperty("zOrderForegroundCases").EnumerateArray())
        {
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_zorder_should_process_foreground_v2(
                item.GetProperty("eventType").GetUInt32(),
                item.GetProperty("hwnd").GetInt64(),
                item.GetProperty("selfHwnd").GetInt64(),
                out byte processFg));
            Assert.Equal(item.GetProperty("expectedProcess").GetBoolean(), processFg != 0);
        }

        Assert.Equal(FullscreenType.None, FullscreenDetector.DetectFullscreenType(IntPtr.Zero, IntPtr.Zero));
        Assert.Equal(IntPtr.Zero, FullscreenDetector.GetWindowMonitor(IntPtr.Zero));
        Assert.Equal(string.Empty, FullscreenDetector.TryGetProcessName(IntPtr.Zero));
        Assert.False(FullscreenDetector.IsBlockedClass(IntPtr.Zero));
        Assert.False(FullscreenDetector.ShouldHideForFullscreen(IntPtr.Zero, IntPtr.Zero, true, true));

        foreach (JsonElement item in root.GetProperty("fullscreenBlockedClassCases").EnumerateArray())
        {
            string className = item.GetProperty("className").GetString()!;
            Assert.Equal(item.GetProperty("expectedBlocked").GetBoolean(), FullscreenDetector.IsBlockedClassName(className));
        }

        Assert.Equal(VnOk, PlatformShellNative.vn_desktop_edge_probe_notch_obscured(0, out byte obscured));
        Assert.Equal(0, obscured);

        Parallel.For(0, 32, i =>
        {
            string cls = i % 2 == 0 ? "Progman" : "Chrome_WidgetWin_1";
            Assert.Equal(i % 2 == 0, PlatformShellNative.IsBlockedWindowClass(cls));
            Assert.Equal(VnOk, PlatformShellNative.vn_shell_compute_expanded_width_v2(i % 2 == 0 ? 1u : 5u, out double w));
            Assert.Equal(i % 2 == 0 ? 328.0 : 480.0, w, 12);
        });
    }

    // =========================================================================
    // 7. NotchTransitionCoordinator State Machine
    // =========================================================================

    [Fact]
    public void NotchTransitionCoordinator_LifecycleSpotlightCancelAndConcurrency_MatchBaseline()
    {
        using var coordinator = new NotchTransitionCoordinator();
        var snapshots = new List<NotchTransitionSnapshot>();
        var requests = new List<TransitionRequestEventArgs>();
        coordinator.StateChanged += (_, snap) => snapshots.Add(snap);
        coordinator.TransitionRequested += (_, req) => requests.Add(req);

        Assert.Equal(NotchView.Compact, coordinator.CurrentView);
        Assert.Equal(NotchView.Compact, coordinator.TargetView);
        Assert.Equal(NotchShapeState.Collapsed, coordinator.ShapeState);
        Assert.False(coordinator.IsExpanded);
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(DisplayOwnership.Notch, coordinator.Ownership);

        // Requesting already-stable view is ignored
        Assert.False(coordinator.RequestCollapse("AlreadyCompact"));

        // Predicate rejection
        coordinator.CanInitiateTransition = (_, _) => false;
        Assert.False(coordinator.RequestView(NotchView.Media, "Blocked"));
        coordinator.CanInitiateTransition = null;

        // Open Media in music mode
        Assert.True(coordinator.RequestView(NotchView.Media, "OpenMusic", isMusic: true));
        Assert.True(coordinator.IsExpanded);
        Assert.True(coordinator.IsTransitionActive);
        Assert.Equal(NotchShapeState.MusicExpanding, coordinator.ShapeState);
        long firstId = coordinator.ActiveTransitionId;

        // Duplicate in-flight request is ignored
        Assert.False(coordinator.RequestView(NotchView.Media, "DuplicateOpenMusic", isMusic: true));

        // Stale completion ignored
        coordinator.CompleteTransition(firstId + 99);
        Assert.True(coordinator.IsTransitionActive);

        // Valid completion
        coordinator.CompleteTransition(firstId);
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(NotchView.Media, coordinator.CurrentView);
        Assert.Equal(NotchShapeState.MusicExpanded, coordinator.ShapeState);

        // Switching from MusicExpanded -> non-music Media uses MusicCollapsing
        Assert.True(coordinator.RequestView(NotchView.Media, "ExitMusicMode", isMusic: false));
        Assert.Equal(NotchShapeState.MusicCollapsing, coordinator.ShapeState);
        long cancelId = coordinator.ActiveTransitionId;
        coordinator.CancelTransition(cancelId, "Aborted");
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(NotchShapeState.MusicExpanded, coordinator.ShapeState);
        Assert.Equal(NotchView.Media, coordinator.CurrentView);

        // Spotlight handoff settles active transition, defers CountdownCompletion, and restores on completion
        Assert.True(coordinator.RequestView(NotchView.Timer, "StartTimer"));
        long sessionId = coordinator.BeginSpotlightHandoff("OpenSpotlight");
        Assert.Equal(DisplayOwnership.Spotlight, coordinator.Ownership);
        Assert.False(coordinator.IsTransitionActive);
        Assert.Equal(NotchView.Timer, coordinator.CurrentView);

        coordinator.NotifyCountdownCompleted();
        Assert.True(coordinator.Snapshot.HasPendingCountdownCompletion);
        Assert.False(coordinator.RequestView(NotchView.Secondary, "DeferredBySpotlight"));

        // Stale session ignored
        coordinator.CompleteSpotlightHandoff(sessionId + 1, restorePreviousView: true);
        Assert.Equal(DisplayOwnership.Spotlight, coordinator.Ownership);

        // Completing Spotlight handoff triggers deferred CountdownCompletion to Timer
        coordinator.CompleteSpotlightHandoff(sessionId, restorePreviousView: true);
        Assert.Equal(DisplayOwnership.Notch, coordinator.Ownership);
        Assert.Equal(NotchView.Timer, coordinator.TargetView);
        coordinator.CompleteTransition(coordinator.ActiveTransitionId);

        // Visibility & ForceState
        coordinator.SetEffectivelyVisible(false, "HiddenTest");
        coordinator.SetEffectivelyVisible(false, "NoOp");
        Assert.False(coordinator.Snapshot.IsEffectivelyVisible);
        coordinator.ForceState(NotchView.Compact, NotchShapeState.Collapsed, "Reset");
        Assert.Equal(NotchView.Compact, coordinator.CurrentView);

        // Repeated create/dispose & concurrent safety
        for (int cycle = 0; cycle < 10; cycle++)
        {
            using var transient = new NotchTransitionCoordinator();
            Assert.True(transient.RequestView(NotchView.Secondary, $"Cycle{cycle}"));
            transient.Dispose();
            Assert.False(transient.RequestView(NotchView.Media, "AfterDispose"));
        }

        using var concurrentCoord = new NotchTransitionCoordinator();
        Parallel.For(0, 32, i =>
        {
            var view = (NotchView)(i % 6);
            concurrentCoord.RequestView(view, $"Parallel{i}", isMusic: i % 2 == 0);
            concurrentCoord.CompleteTransition(concurrentCoord.ActiveTransitionId);
            _ = concurrentCoord.Snapshot;
        });
    }

    // =========================================================================
    // 8. Process Resolver, Process Priority, FileIcon Policy, Startup & SingleInstance
    // =========================================================================

    [Fact]
    public void ProcessResolverPriorityAndFileIconPolicy_GoldenCases_MatchBaseline()
    {
        using JsonDocument doc = LoadGolden("path-process-priority-rules.json");
        JsonElement root = doc.RootElement;

        foreach (JsonElement item in root.GetProperty("processPriorityCases").EnumerateArray())
        {
            string? input = item.GetProperty("input").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("input").GetString();
            string expectedNorm = item.GetProperty("expectedNormalized").GetString()!;
            bool expectedHigh = item.GetProperty("expectedIsHigh").GetBoolean();

            Assert.Equal(expectedNorm, ProcessPriorityPolicy.Normalize(input));
            Assert.Equal(expectedHigh ? ProcessPriorityClass.High : ProcessPriorityClass.Normal,
                ProcessPriorityPolicy.Resolve(input));
        }

        Assert.False(PlatformShellNative.IsHighProcessPriority(new string('H', 4096)));

        Assert.Equal(("", ""), ProcessNameResolver.TryGetNameAndExecutable(0));
        Assert.Null(ProcessNameResolver.TryGetName(uint.MaxValue));

        uint currentPid = (uint)Environment.ProcessId;
        var (procName, procExec) = ProcessNameResolver.TryGetNameAndExecutable(currentPid);
        Assert.False(string.IsNullOrWhiteSpace(procName));
        Assert.False(string.IsNullOrWhiteSpace(procExec));
        Assert.True(Win32Interop.ProcessImagePathEquals(currentPid, procExec));
        Assert.False(Win32Interop.ProcessImagePathEquals(currentPid, procExec + ".missing"));

        Assert.False(PlatformShellNative.CanProbeLocalPath("C:\\test\0file.txt"));
        foreach (JsonElement item in root.GetProperty("fileIconLocalProbeCases").EnumerateArray())
        {
            string? path = item.GetProperty("path").ValueKind == JsonValueKind.Null
                ? null
                : item.GetProperty("path").GetString();
            Assert.Equal(item.GetProperty("expectedCanProbe").GetBoolean(), FileIconProvider.CanProbeLocalFilesystemPath(path));
        }

        foreach (JsonElement item in root.GetProperty("fileIconExtCases").EnumerateArray())
        {
            string ext = item.GetProperty("ext").GetString()!;
            var extFlags = PlatformShellNative.ClassifyFileIconExtension(ext);
            Assert.Equal(item.GetProperty("isImage").GetBoolean(), extFlags.IsImage != 0);
            Assert.Equal(item.GetProperty("isVideo").GetBoolean(), extFlags.IsVideo != 0);
            Assert.Equal(item.GetProperty("isSvg").GetBoolean(), extFlags.IsSvg != 0);
            Assert.Equal(item.GetProperty("isExeOrLnk").GetBoolean(), extFlags.IsExeOrLnk != 0);
            Assert.Equal(item.GetProperty("isMsc").GetBoolean(), extFlags.IsMsc != 0);
            Assert.Equal(item.GetProperty("isLnk").GetBoolean(), extFlags.IsLnk != 0);
        }

        foreach (JsonElement item in root.GetProperty("fileIconMscXmlCases").EnumerateArray())
        {
            string xml = item.GetProperty("xml").GetString()!;
            bool matched = PlatformShellNative.TryParseMscIconXml(xml, out int mscIdx, out string fileAttr);
            bool expectedMatched = item.GetProperty("matched").GetBoolean();
            Assert.Equal(expectedMatched, matched);
            if (expectedMatched)
            {
                Assert.Equal(item.GetProperty("index").GetInt32(), mscIdx);
                Assert.Equal(item.GetProperty("file").GetString(), fileAttr);
            }
        }

        foreach (JsonElement item in root.GetProperty("fileIconEvictCases").EnumerateArray())
        {
            Assert.Equal(VnOk, PlatformShellNative.vn_file_icon_compute_evict_count_v2(
                item.GetProperty("currentCount").GetInt32(),
                item.GetProperty("maxCacheSize").GetInt32(),
                out int removeCount));
            Assert.Equal(item.GetProperty("expectedRemoveCount").GetInt32(), removeCount);
        }
    }

    [Fact]
    public async Task StartupManagerGuardsAndSingleInstanceGuard_SafeReadOnlyAndIsolated_MatchBaseline()
    {
        Assert.Equal(VnOk, PlatformShellNative.vn_startup_is_enabled(out byte enabled));
        Assert.True(enabled == 0 || enabled == 1);

        AssertInvalidStartupUrl(null);
        AssertInvalidStartupUrl("   "u8);
        AssertInvalidStartupUrl("\"C:\\App\\V-Notch.exe\""u8);
        AssertInvalidStartupUrl("C:\\App\0.exe"u8);

        static unsafe void AssertInvalidStartupUrl(ReadOnlySpan<byte> exeUtf8)
        {
            if (exeUtf8.IsEmpty)
            {
                Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_startup_set_enabled_utf8(1, null, 0, out _));
                return;
            }

            fixed (byte* pExe = exeUtf8)
            {
                Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_startup_set_enabled_utf8(1, pExe, (uint)exeUtf8.Length, out _));
            }
        }

        WindowsStartupManager.EnsureChangeSucceeded(0, 0);
        Assert.Throws<System.ComponentModel.Win32Exception>(() => WindowsStartupManager.EnsureChangeSucceeded(VnErrFail, 5));
        Assert.Throws<InvalidOperationException>(() => WindowsStartupManager.EnsureChangeSucceeded(VnErrFail, 0));

        // SingleInstanceGuard: run owner on a dedicated thread and probe from a distinct OS thread
        // because Windows named Mutex ownership is reentrant per OS thread.
        string currentUserMutex = SingleInstanceGuard.GetCurrentUserMutexName();
        Assert.StartsWith(@"Local\VNotch_SingleInstance_S-1-", currentUserMutex, StringComparison.Ordinal);

        await Task.Factory.StartNew(() =>
        {
            string isolatedMutex = $@"Local\VNotch_M04_Test_{Guid.NewGuid():N}";
            for (int cycle = 0; cycle < 3; cycle++)
            {
                using var guard1 = new SingleInstanceGuard(isolatedMutex);
                Assert.Equal(isolatedMutex, guard1.MutexName);
                Assert.False(guard1.IsOwned);
                Assert.False(guard1.TryWaitForPreviousInstance(TimeSpan.Zero));
                Assert.True(guard1.TryAcquire());
                Assert.True(guard1.IsOwned);

                bool secondOwned = false;
                var secondThread = new Thread(() =>
                {
                    using var guard2 = new SingleInstanceGuard(isolatedMutex);
                    secondOwned = guard2.TryAcquire()
                        || guard2.TryWaitForPreviousInstance(TimeSpan.FromMilliseconds(20));
                })
                {
                    IsBackground = true
                };
                secondThread.Start();
                Assert.True(secondThread.Join(TimeSpan.FromSeconds(5)));
                Assert.False(secondOwned);

                guard1.Release();
                Assert.False(guard1.IsOwned);
                guard1.Dispose();
            }
        }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
    }

    // =========================================================================
    // 9. RegistryChangeMonitor & Native Watch Handles (Isolated HKCU Subkey)
    // =========================================================================

    [Fact]
    public void RegistryWatch_RepeatedCreateConsumeMutateClose_InIsolatedHkcuSubkey()
    {
        Assert.Throws<ArgumentException>(() => RegistryWatchSafeHandle.Create(0, string.Empty));

        string subkeyPath = $@"Software\VNotchTests\M04_{Guid.NewGuid():N}";
        using (RegistryKey created = Registry.CurrentUser.CreateSubKey(subkeyPath))
        {
            created.SetValue("Seed", 1);
        }

        try
        {
            for (int cycle = 0; cycle < 8; cycle++)
            {
                using var handle = RegistryWatchSafeHandle.Create(0, subkeyPath);
                Assert.False(handle.IsInvalid);
                Assert.True(handle.ConsumeChanged());
                Assert.False(handle.ConsumeChanged());
            }

            // Managed RegistryChangeMonitor end-to-end notification + retry backoff
            int callbackCount = 0;
            using var callbackEvent = new ManualResetEventSlim(false);
            long fakeTick = 1000;
            using var monitor = new RegistryChangeMonitor(
                Registry.CurrentUser,
                subkeyPath,
                () => fakeTick,
                () =>
                {
                    Interlocked.Increment(ref callbackCount);
                    callbackEvent.Set();
                });

            Assert.True(monitor.ConsumeChange());
            Assert.False(monitor.ConsumeChange());

            using (RegistryKey key = Registry.CurrentUser.OpenSubKey(subkeyPath, writable: true)!)
            {
                key.SetValue("Cycle", 42);
            }

            Assert.True(callbackEvent.Wait(TimeSpan.FromSeconds(5)));
            Assert.True(Volatile.Read(ref callbackCount) >= 1);
            Assert.True(monitor.ConsumeChange());
            Assert.False(monitor.ConsumeChange());

            monitor.Dispose();
            Assert.False(monitor.ConsumeChange());

            // Nonexistent key enters 30s retry backoff
            long missingTick = 10_000;
            using var missingMonitor = new RegistryChangeMonitor(
                Registry.CurrentUser,
                subkeyPath + "_Missing",
                () => missingTick);
            Assert.True(missingMonitor.ConsumeChange());
            missingTick = 20_000;
            Assert.False(missingMonitor.ConsumeChange());
        }
        finally
        {
            Registry.CurrentUser.DeleteSubKeyTree(subkeyPath, throwOnMissingSubKey: false);
            try
            {
                using RegistryKey? parent = Registry.CurrentUser.OpenSubKey(@"Software\VNotchTests", writable: true);
                if (parent != null && parent.SubKeyCount == 0 && parent.ValueCount == 0)
                {
                    Registry.CurrentUser.DeleteSubKey(@"Software\VNotchTests", throwOnMissingSubKey: false);
                }
            }
            catch
            {
                // Ignore if concurrent test key exists under Software\VNotchTests.
            }
        }
    }

    // =========================================================================
    // 10. Win32Interop, SystemInterop, GDI DIB, Timers & Controllers (Headless)
    // =========================================================================

    [Fact]
    public void Win32AndSystemInterop_InvalidArgsTempFilesDibAndTimers_WorkHeadlessly()
    {
        uint threadId = Win32Interop.GetCurrentThreadId();
        Assert.True(threadId > 0);
        IntPtr selfProc = Win32Interop.GetCurrentProcess();
        Assert.NotEqual(IntPtr.Zero, selfProc);
        Assert.True(Win32Interop.GetProcessMemoryInfo(selfProc, out Win32Interop.PROCESS_MEMORY_COUNTERS_EX mem));
        Assert.True(mem.WorkingSetSize > 0);
        Assert.True(Win32Interop.GetSystemTimes(out Win32Interop.FILETIME_METRICS ft1, out Win32Interop.FILETIME_METRICS ft2, out Win32Interop.FILETIME_METRICS ft3));
        Assert.True(Win32Interop.GetCurrentThreadTimes(out ft1, out ft2));
        Assert.True(Win32Interop.GetProcessTimes(selfProc, out _, out _, out ft1, out ft2));
        Assert.False(Win32Interop.GetWindowRect(IntPtr.Zero, out _));
        Assert.Throws<ArgumentException>(() => WindowAnimationPolicy.ApplyCaptureAffinity(IntPtr.Zero));
        Assert.False(Win32Interop.IsWindowDirectlyAboveDesktop(IntPtr.Zero, out _));
        Assert.NotEqual(IntPtr.Zero, Win32Interop.GetDesktopLayerInsertAfter(IntPtr.Zero));

        var snapBuf = new Win32Interop.VnProcessEntry[16];
        int snapWritten = Win32Interop.CaptureProcessSnapshot(snapBuf, out int snapTotal);
        Assert.True(snapTotal > 0);
        Assert.True(snapWritten > 0 && snapWritten <= snapBuf.Length);

        // Delete-on-close temp file + hard link inside isolated temp dir
        string deleteOnClosePath = Path.Combine(_tempRoot, "ephemeral.tmp");
        using (var handle = Win32Interop.CreateDeleteOnCloseFile(deleteOnClosePath))
        {
            Assert.NotNull(handle);
            Assert.True(File.Exists(deleteOnClosePath));
        }
        Assert.False(File.Exists(deleteOnClosePath));

        string existingFile = Path.Combine(_tempRoot, "source.txt");
        string hardLinkPath = Path.Combine(_tempRoot, "link.txt");
        File.WriteAllText(existingFile, "m04-hardlink");
        Assert.True(Win32Interop.CreateHardLink(hardLinkPath, existingFile));
        Assert.Equal("m04-hardlink", File.ReadAllText(hardLinkPath));

        // Authenticode on unsigned temp file returns false cleanly
        Assert.False(Win32Interop.HasValidAuthenticodeSignature(existingFile));

        // High-res waitable timer + WaitForAnyOfTwo
        using var timer = Win32Interop.CreateHighResolutionTimer();
        Assert.NotNull(timer);
        Assert.True(Win32Interop.SetWaitableTimerRelative(timer, 1.0));
        using var ev = new ManualResetEventSlim(false);
        int waitRes = Win32Interop.WaitForAnyOfTwo(
            timer.DangerousGetHandle(),
            ev.WaitHandle.SafeWaitHandle.DangerousGetHandle(),
            2000);
        Assert.Equal(0, waitRes);
        Assert.True(Win32Interop.CancelWaitableTimer(timer));

        // GDI DIB surface repeated create/destroy
        for (int i = 0; i < 5; i++)
        {
            Assert.True(Win32Interop.CreateDibSurface(IntPtr.Zero, 32, 24, out var surface));
            Assert.NotEqual(0, surface.MemoryDc);
            Assert.NotEqual(0, surface.Bitmap);
            Assert.NotEqual(0, surface.Bits);
            Win32Interop.DestroyDibSurface(ref surface);
            Assert.Equal(0, surface.MemoryDc);
            Assert.Equal(0, surface.Bitmap);
        }

        // LowLevelKeyboardHook disposed before install refuses installation cleanly
        var hook = new Win32Interop.LowLevelKeyboardHook((_, _) => false);
        hook.Dispose();
        Assert.False(hook.Install());
    }

    [Fact]
    public async Task StaControllers_IdleFullscreenOverlayHoverNotchManagerAndInvisibleMode_BehaveDeterministically()
    {
        // InvisibleModeController (pure async coordinator)
        var settings = new NotchSettings { InvisibleMode = false };
        int applyCount = 0;
        NotchSettings? savedClone = null;
        var invisibleShortCircuit = new InvisibleModeController(
            () => settings,
            () => applyCount++,
            s => { savedClone = s; return Task.CompletedTask; },
            () => Task.FromResult(true));
        await invisibleShortCircuit.ToggleAsync();
        Assert.False(settings.InvisibleMode);
        Assert.Equal(0, applyCount);

        var tcs = new TaskCompletionSource();
        var invisibleFallback = new InvisibleModeController(
            () => settings,
            () => applyCount++,
            async s => { savedClone = s; await tcs.Task; },
            () => Task.FromResult(false));
        Task firstToggle = invisibleFallback.ToggleAsync();
        Task reentrantToggle = invisibleFallback.ToggleAsync();
        Assert.True(settings.InvisibleMode);
        Assert.Equal(1, applyCount);
        Assert.NotNull(savedClone);
        Assert.True(savedClone!.InvisibleMode);
        tcs.SetResult();
        await Task.WhenAll(firstToggle, reentrantToggle);
        Assert.Equal(1, applyCount);

        // STA-bound controllers: IdleAutoHideController, FullscreenAutoHideController, OverlayWindowController
        SharedStaTestRunner.Run(() =>
        {
            var shellState = new NotchShellState { IsNotchVisible = true };
            var idleSettings = new NotchSettings { EnableIdleAutoHide = true, IdleAutoHideDelay = 500 };
            bool isIdle = true;
            bool frozen = false;
            int visibilityApplied = 0, hoverStopped = 0, revealed = 0;

            using var idle = new IdleAutoHideController(
                shellState,
                () => idleSettings,
                () => isIdle,
                () => visibilityApplied++,
                () => hoverStopped++,
                () => revealed++,
                () => frozen);

            idle.EvaluateIdleState(1000);
            Assert.False(shellState.IsHiddenByIdle);
            idle.EvaluateIdleState(1499);
            Assert.False(shellState.IsHiddenByIdle);
            idle.EvaluateIdleState(1500);
            Assert.True(shellState.IsHiddenByIdle);
            Assert.Equal(1, visibilityApplied);
            Assert.Equal(1, hoverStopped);

            // Wake reveals notch
            idle.Wake();
            Assert.False(shellState.IsHiddenByIdle);
            Assert.Equal(1, revealed);

            // Frozen suppresses idle hiding
            frozen = true;
            idle.EvaluateIdleState(5000);
            Assert.False(shellState.IsHiddenByIdle);

            // Disabling EnableIdleAutoHide restores visibility
            frozen = false;
            idle.EvaluateIdleState(6000);
            idle.EvaluateIdleState(7000);
            Assert.True(shellState.IsHiddenByIdle);
            idleSettings.EnableIdleAutoHide = false;
            idle.ApplySettings();
            Assert.False(shellState.IsHiddenByIdle);
            Assert.Equal(2, revealed);

            // FullscreenAutoHideController
            Assert.Throws<ArgumentNullException>(() => new FullscreenAutoHideController(null!, idleSettings));
            Assert.Throws<ArgumentNullException>(() => new FullscreenAutoHideController(() => IntPtr.Zero, null!));

            using var fs = new FullscreenAutoHideController(
                () => IntPtr.Zero,
                new NotchSettings { HideOnExclusiveFullscreen = false, HideOnWindowedFullscreen = false });
            Assert.False(fs.IsHiddenByFullscreen);
            Assert.False(fs.Evaluate(force: true));
            fs.Reset();
            Assert.False(fs.IsHiddenByFullscreen);

            // OverlayWindowController with unshown offscreen Window
            var window = new Window { ShowInTaskbar = false, ShowActivated = false, Opacity = 0 };
            try
            {
                var hwnd = new WindowInteropHelper(window).EnsureHandle();
                using var overlay = new OverlayWindowController(
                    window,
                    shellState,
                    () => false,
                    () => false,
                    () => { },
                    () => { },
                    () => { },
                    () => { });
                overlay.Initialize();
                Assert.Equal(hwnd, shellState.Hwnd);

                overlay.SetInitialSize(480, 32);
                Assert.Equal(480 + 96, window.Width, 6);
                Assert.Equal(32 + 80, window.Height, 6);

                if (System.Windows.Forms.Screen.AllScreens.Length > 0)
                {
                    overlay.TargetScreen = () => System.Windows.Forms.Screen.PrimaryScreen ?? System.Windows.Forms.Screen.AllScreens[0];
                    overlay.PositionOnScreen(480, 147, new NotchPosition(0.5, 0.0), new WpfSize(220, 32));
                    Assert.True(shellState.HasFixedBounds);
                    var notchRect = overlay.GetNotchScreenRect(220, 32, 16);
                    Assert.Equal(220, notchRect.Width, 6);
                    Assert.Equal(32, notchRect.Height, 6);
                    Assert.Equal(16, notchRect.CornerRadius, 6);

                    Assert.Throws<ArgumentOutOfRangeException>(() => overlay.ResizeHeight(0));
                    Assert.Throws<ArgumentOutOfRangeException>(() => overlay.ResizeHeight(double.NaN));

                    // Managed NotchManager with synthetic anchor
                    using var notchMgr = new NotchManager(new NotchSettings { Width = 220, Height = 32 });
                    int posUpdated = 0, safeChanged = 0;
                    notchMgr.PositionUpdated += (_, _) => posUpdated++;
                    notchMgr.SafeAreaChanged += (_, _) => safeChanged++;
                    notchMgr.GetAnchor = () => new DrawingPoint(500, 10);
                    notchMgr.UpdatePosition();
                    Assert.Equal(1, notchMgr.GeometryComputeCount);
                    Assert.Equal(1, posUpdated);
                    Assert.Equal(1, safeChanged);
                    Assert.Equal(10.0, notchMgr.SafeArea.Top, 6);
                }

                // HoverDetectionService with far-offscreen bounds for deterministic headless timing
                using var hover = new HoverDetectionService(hoverZoneMargin: 50);
                int enters = 0, leaves = 0;
                hover.HoverEnter += (_, _) => enters++;
                hover.HoverLeave += (_, _) => leaves++;
                hover.UpdateNotchBounds(100_000, 100_000, 200, 32);
                Assert.True(hover.IsPointOverNotch(new WpfPoint(100_100, 100_010)));
                Assert.True(hover.IsPointInHoverZone(new WpfPoint(99_960, 100_050)));
                Assert.True(hover.IsPointInTopEdgeRevealZone(new WpfPoint(99_950, 100_002)));
                Assert.False(hover.IsPointInTopEdgeRevealZone(new WpfPoint(99_950, 100_005)));

                hover.Start();
                long t0 = Stopwatch.GetTimestamp();
                hover.ProcessMousePosition(new WpfPoint(100_100, 100_010), t0);
                Assert.False(hover.IsHovering);
                hover.ProcessMousePosition(new WpfPoint(100_100, 100_010), t0 + Stopwatch.Frequency);
                Assert.True(hover.IsHovering);
                Assert.Equal(1, enters);
                hover.ProcessMousePosition(new WpfPoint(0, 0), t0 + 2 * Stopwatch.Frequency);
                Assert.True(hover.IsHovering);
                hover.ProcessMousePosition(new WpfPoint(0, 0), t0 + 3 * Stopwatch.Frequency);
                Assert.False(hover.IsHovering);
                Assert.Equal(1, leaves);
                hover.ResetHoverState();
                hover.Stop();
            }
            finally
            {
                window.Close();
            }
        });
    }

    [Fact]
    public void RustAbi22_M04Exports_AllPresentInRustLibrary()
    {
        nint rustModule = NativeLibrary.Load(Path.Combine(AppContext.BaseDirectory, NativeAbi.RustLibraryName));
        try
        {
            string[] abi22Exports =
            [
                "vn_shell_events_create",
                "vn_shell_events_poll",
                "vn_shell_events_destroy",
                "vn_input_hook_create_keyboard",
                "vn_input_hook_set_spotlight_config",
                "vn_input_hook_create_raw_mouse",
                "vn_input_hook_create_foreground",
                "vn_input_hook_destroy",
                "vn_registry_watch_create_utf8",
                "vn_registry_watch_consume",
                "vn_registry_watch_destroy",
                "vn_single_instance_acquire",
                "vn_single_instance_wait",
                "vn_single_instance_destroy",
                "vn_shell_coordinator_create",
                "vn_shell_coordinator_destroy",
                "vn_shell_coordinator_dispatch",
                "vn_shell_coordinator_snapshot",
                "vn_shell_compact_pill_command",
                "vn_shell_hover_configure",
                "vn_shell_step_hover",
                "vn_shell_step_idle_hide",
                "vn_shell_eval_fullscreen",
                "vn_shell_calc_centered_bounds_v2",
                "vn_shell_calc_scaled_pixels_v2",
                "vn_notch_position_from_anchor_v2",
                "vn_shell_compute_expanded_width_v2",
                "vn_shell_is_effectively_visible_v2",
                "vn_shell_zorder_should_throttle_topmost_v2",
                "vn_shell_zorder_compute_burst_delays_v2",
                "vn_shell_zorder_should_process_foreground_v2",
                "vn_win32_is_window_directly_above_desktop_v2",
                "vn_monitor_from_window_v2",
                "vn_shell_fullscreen_is_blocked_window",
                "vn_shell_fullscreen_is_blocked_class_utf8",
                "vn_file_icon_can_probe_local_path_v2",
                "vn_file_icon_compute_evict_count_v2",
                "vn_input_hook_set_raw_mouse_excluded_hwnd",
                "vn_shell_calc_screen_geometry_v2",
                "vn_shell_notch_compute_geometry_v2",
                "vn_notch_position_resolve",
                "vn_shell_calc_rounded_region_v2",
                "vn_shell_translation_clamp_placement_v2",
                "vn_shell_translation_compute_popup_limits_v2",
                "vn_shell_translation_compute_viewport_height_v2",
                "vn_shell_translation_compute_drag_position_v2",
                "vn_shell_nav_tabs_target_slot_hysteresis_v2",
                "vn_shell_nav_tabs_neighbor_offset_v2",
                "vn_shell_nav_tabs_parse_unique_tokens_v2",
                "vn_shell_gesture_evaluate_move_v2",
                "vn_shell_gesture_evaluate_end_v2",
                "vn_shell_appnotify_step_drag_v2",
                "vn_shell_appnotify_eval_release_v2",
                "vn_shell_step_volume_wheel_v2",
                "vn_shell_is_top_edge_reveal_v2",
                "vn_hotkey_parse_modifiers_utf8",
                "vn_hotkey_is_os_reserved",
                "vn_monitor_get_scale",
                "vn_monitor_get_device_id_utf8",
                "vn_shell_fullscreen_should_hide_v2",
                "vn_shell_fullscreen_detect_type_v2",
                "vn_desktop_edge_probe_notch_obscured",
                "vn_win32_get_desktop_layer_insert_after",
                "vn_win32_invalidate_desktop_host_cache",
                "vn_process_snapshot",
                "vn_process_resolver_get_name_and_exec_utf8",
                "vn_process_priority_is_high_utf8",
                "vn_startup_is_enabled",
                "vn_startup_set_enabled_utf8",
                "vn_startup_greeting_policy_utf8",
                "vn_file_icon_classify_extension_utf8",
                "vn_file_icon_parse_msc_icon_xml_utf8",
                "vn_shell_get_icon_or_thumbnail_utf8",
                "vn_win32_send_unicode_text_utf8"
            ];
            foreach (string export in abi22Exports)
            {
                Assert.True(NativeLibrary.TryGetExport(rustModule, export, out nint addr) && addr != 0, $"Missing export {export}");
            }
        }
        finally
        {
            NativeLibrary.Free(rustModule);
        }
    }

    [Fact]
    public unsafe void M04SafeHandles_RepeatedCreateDestroy1000CyclesAndErrorPaths_DoNotLeak()
    {
        // Exact layout checks matching rust/crates/vnotch-ffi/src/exports/m04/pods.rs
        Assert.Equal(528, sizeof(Win32Interop.VnProcessEntry));
        Assert.Equal(32, sizeof(PlatformShellNative.VnTransitionSnapshotPod));
        Assert.Equal(32, sizeof(PlatformShellNative.VnTransitionPlanPod));
        Assert.Equal(16, sizeof(PlatformShellNative.VnShellIconHeader));
        Assert.Equal(20, sizeof(PlatformShellNative.VnRoundedWindowRegionV2));
        Assert.Equal(8, sizeof(PlatformShellNative.VnNavTabTokenSliceV2));
        Assert.Equal(64, sizeof(PlatformShellNative.VnNotchGeometryV2));
        Assert.Equal(40, sizeof(PlatformShellNative.VnAppNotifyDragStateV2));
        Assert.Equal(32, sizeof(PlatformShellNative.VnVolumeWheelStateV2));
        Assert.Equal(8, sizeof(PlatformShellNative.VnFileIconExtensionFlagsV2));
        Assert.Equal(32, sizeof(PlatformShellNative.VnRegistryWatchCreateRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnSingleInstanceAcquireReq));
        Assert.Equal(24, sizeof(PlatformShellNative.VnShellDispatchRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnCompactPillRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnCompactPillOut));
        Assert.Equal(24, sizeof(PlatformShellNative.VnHoverStepRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnHoverStepOut));
        Assert.Equal(24, sizeof(PlatformShellNative.VnIdleHideStepRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnIdleHideStepOut));
        Assert.Equal(32, sizeof(PlatformShellNative.VnFullscreenEvalRequest));
        Assert.Equal(4, sizeof(PlatformShellNative.VnFullscreenEvalOut));
        Assert.Equal(48, sizeof(PlatformShellNative.VnScreenPosRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnScreenPosOut));
        Assert.Equal(48, sizeof(PlatformShellNative.VnNotchGeometryRequest));
        Assert.Equal(40, sizeof(PlatformShellNative.VnNotchPositionRequest));
        Assert.Equal(40, sizeof(PlatformShellNative.VnRoundedRegionRequest));
        Assert.Equal(72, sizeof(PlatformShellNative.VnTranslationClampRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnViewportHeightRequest));
        Assert.Equal(48, sizeof(PlatformShellNative.VnDragPositionRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnNavSlotHysteresisRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnNavNeighborOffsetRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnNavTokenSliceBuffer));
        Assert.Equal(40, sizeof(PlatformShellNative.VnGestureMoveRequest));
        Assert.Equal(24, sizeof(PlatformShellNative.VnGestureMoveOut));
        Assert.Equal(40, sizeof(PlatformShellNative.VnGestureEndRequest));
        Assert.Equal(40, sizeof(PlatformShellNative.VnDragStepRequest));
        Assert.Equal(32, sizeof(PlatformShellNative.VnDragStepOut));
        Assert.Equal(48, sizeof(PlatformShellNative.VnDragReleaseRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnDragReleaseOut));
        Assert.Equal(16, sizeof(PlatformShellNative.VnVolumeWheelStepRequest));
        Assert.Equal(8, sizeof(PlatformShellNative.VnVolumeWheelStepOut));
        Assert.Equal(56, sizeof(PlatformShellNative.VnTopEdgeZoneRequest));
        Assert.Equal(16, sizeof(PlatformShellNative.VnHotkeyParseOut));
        Assert.Equal(32, sizeof(PlatformShellNative.VnProcessInfoOut));
        Assert.Equal(16, sizeof(PlatformShellNative.VnMscIconParseOut));
        Assert.Equal(24, sizeof(PlatformShellNative.VnShellIconRequest));
        Assert.Equal(32, sizeof(PlatformShellNative.VnCenteredBoundsRequest));
        Assert.Equal(32, Marshal.SizeOf<PlatformShellNative.VnCenteredBoundsRequest>());
        Assert.Equal(12, sizeof(PlatformShellNative.VnCenteredBoundsOut));
        Assert.Equal(12, Marshal.SizeOf<PlatformShellNative.VnCenteredBoundsOut>());
        Assert.Equal(32, sizeof(PlatformShellNative.VnZOrderThrottleRequest));
        Assert.Equal(32, Marshal.SizeOf<PlatformShellNative.VnZOrderThrottleRequest>());
        Assert.Equal(40, sizeof(PlatformShellNative.VnHoverConfigureRequest));
        Assert.Equal(40, Marshal.SizeOf<PlatformShellNative.VnHoverConfigureRequest>());

        string mutexName = $"Local\\vnotch-m04-leak-{Guid.NewGuid():N}";
        for (int i = 0; i < 1000; i++)
        {
            using var events = ShellEventsSafeHandle.Create(IntPtr.Zero);
            Assert.False(events.IsInvalid);
            Assert.Empty(events.PollEvents());

            using var coord = ShellCoordinatorSafeHandle.Create((long)events.DangerousGetHandle());
            Assert.False(coord.IsInvalid);
            var pill = coord.ExecuteCompactPillCommand(new PlatformShellNative.VnCompactPillRequest
            {
                Op = 0,
                SlotOrToken = 2
            });
            Assert.Equal((byte)1, pill.Ok);
            _ = coord.GetSnapshot();
            coord.ConfigureHover(new PlatformShellNative.VnHoverConfigureRequest
            {
                NotchLeft = 100,
                NotchTop = 0,
                NotchWidth = 220,
                NotchHeight = 32,
                HoverZoneMargin = 50,
                Flags = 5u
            });
            _ = coord.StepHover(new PlatformShellNative.VnHoverStepRequest { Px = 10, Py = 10, NowMs = i });
            _ = coord.StepIdleHide(new PlatformShellNative.VnIdleHideStepRequest { DelayMs = 1000, NowMs = i, Flags = 5 });
            _ = coord.EvaluateFullscreen(new PlatformShellNative.VnFullscreenEvalRequest { NowMs = i, Flags = 1 });

            var (mutex, isOwner) = SingleInstanceSafeHandle.Acquire(mutexName, 0);
            using (mutex)
            {
                Assert.False(mutex.IsInvalid);
                Assert.True(isOwner);
                Assert.True(mutex.Wait(0));
            }

            using var reg = RegistryWatchSafeHandle.Create(0, "Environment", (long)events.DangerousGetHandle(), (ulong)i);
            Assert.False(reg.IsInvalid);
            Assert.True(reg.ConsumeChanged());
            Assert.False(reg.ConsumeChanged());
        }

        // Raw destroy error-path checks
        Assert.Equal(VnOk, ShellEventsSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, ShellEventsSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, ShellCoordinatorSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, ShellCoordinatorSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, InputHookSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, InputHookSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, RegistryWatchSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, RegistryWatchSafeHandle.DestroyRaw(-1));
        Assert.Equal(VnOk, SingleInstanceSafeHandle.DestroyRaw(0));
        Assert.Equal(VnOk, SingleInstanceSafeHandle.DestroyRaw(-1));

        // ObjectDisposedException checks after explicit disposal
        using (var events = ShellEventsSafeHandle.Create(IntPtr.Zero))
        {
            events.Dispose();
            Assert.Throws<ObjectDisposedException>(() => events.PollEvents());
        }

        using (var coord = ShellCoordinatorSafeHandle.Create())
        {
            coord.Dispose();
            Assert.Throws<ObjectDisposedException>(() => coord.GetSnapshot());
            Assert.Throws<ObjectDisposedException>(() => coord.ExecuteCompactPillCommand(default));
            Assert.Throws<ObjectDisposedException>(() => coord.ConfigureHover(default));
            Assert.Throws<ObjectDisposedException>(() => coord.StepHover(default));
            Assert.Throws<ObjectDisposedException>(() => coord.StepIdleHide(default));
            Assert.Throws<ObjectDisposedException>(() => coord.EvaluateFullscreen(default));
        }

        using (var reg = RegistryWatchSafeHandle.Create(0, "Environment"))
        {
            reg.Dispose();
            Assert.Throws<ObjectDisposedException>(() => reg.ConsumeChanged());
        }

        var (singleHandle, _) = SingleInstanceSafeHandle.Acquire(mutexName, 0);
        using (singleHandle)
        {
            singleHandle.Dispose();
            Assert.Throws<ObjectDisposedException>(() => singleHandle.Wait(0));
        }

        // ABI 2.2 null/invalid-arg error paths
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_screen_geometry_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_notch_compute_geometry_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_notch_position_resolve(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_rounded_region_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_clamp_placement_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_popup_limits_v2(100, 0, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_viewport_height_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_translation_compute_drag_position_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_nav_tabs_target_slot_hysteresis_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_nav_tabs_neighbor_offset_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_nav_tabs_parse_unique_tokens_v2(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_gesture_evaluate_move_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_gesture_evaluate_end_v2(null, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_appnotify_step_drag_v2(null, null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_appnotify_eval_release_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_step_volume_wheel_v2(null, null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_is_top_edge_reveal_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_hotkey_parse_modifiers_utf8(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_monitor_get_device_id_utf8(null, 1, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_win32_get_desktop_layer_insert_after(0, out long desktopAnchor));
        Assert.NotEqual(0, desktopAnchor);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_process_resolver_get_name_and_exec_utf8(0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_process_priority_is_high_utf8(null, 1, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_startup_set_enabled_utf8(2, null, 0, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_startup_greeting_policy_utf8(null, 1, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_file_icon_classify_extension_utf8(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_file_icon_parse_msc_icon_xml_utf8(null, 0, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_get_icon_or_thumbnail_utf8(null, null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_win32_send_unicode_text_utf8(null, 0, out _, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_centered_bounds_v2(null, null));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_calc_scaled_pixels_v2(double.NaN, 1.0, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_calc_scaled_pixels_v2(100.0, 1.5, out int scaledPx));
        Assert.Equal(150, scaledPx);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_notch_position_from_anchor_v2(double.NaN, 0, 1920, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_notch_position_from_anchor_v2(960.0, 0, 1920, out double anchorRatio));
        Assert.Equal(0.5, anchorRatio, 6);
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_compute_expanded_width_v2(1u, out double expandedWidth));
        Assert.Equal(328.0, expandedWidth);
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_is_effectively_visible_v2(1u, out byte visibleOk));
        Assert.Equal(1, visibleOk);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_zorder_should_throttle_topmost_v2(null, out _));
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_zorder_compute_burst_delays_v2(-1, 0, out _, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_zorder_should_process_foreground_v2(0, 0, 0, out byte shouldProcess));
        Assert.Equal(0, shouldProcess);
        Assert.Equal(VnOk, PlatformShellNative.vn_win32_is_window_directly_above_desktop_v2(0, out byte aboveDesktop, out _));
        Assert.Equal(0, aboveDesktop);
        Assert.Equal(VnOk, PlatformShellNative.vn_monitor_from_window_v2(0, out nint monZero));
        Assert.Equal(0, monZero);
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_fullscreen_is_blocked_window(0, out byte blockedZero));
        Assert.Equal(0, blockedZero);
        byte emptyClassByte = 0;
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_shell_fullscreen_is_blocked_class_utf8(null, 1, out _));
        Assert.Equal(VnOk, PlatformShellNative.vn_shell_fullscreen_is_blocked_class_utf8(&emptyClassByte, 0, out byte blockedEmpty));
        Assert.Equal(0, blockedEmpty);
        Assert.Equal(VnErrInvalidArg, PlatformShellNative.vn_file_icon_can_probe_local_path_v2(null, 1, out _));
        byte emptyPathByte = 0;
        Assert.Equal(VnOk, PlatformShellNative.vn_file_icon_can_probe_local_path_v2(&emptyPathByte, 0, out byte probeEmpty));
        Assert.Equal(0, probeEmpty);
        Assert.Equal(VnOk, PlatformShellNative.vn_file_icon_compute_evict_count_v2(63, 64, out int evictZero));
        Assert.Equal(0, evictZero);
        Assert.Equal(VnErrInvalidArg, InputHookSafeHandle.SetRawMouseExcludedHwndRaw(0, 0));
        Assert.Equal(VnErrInvalidArg, ShellCoordinatorSafeHandle.ConfigureHoverRaw(0, default));
    }

    [Fact]
    public void NavTabOrdering_ParseUniqueNavTabTokens_MoreThan64UniqueTokens_UsesArrayPoolRetry()
    {
        var expected = Enumerable.Range(0, 75).Select(i => $"tab{i:D2}").ToArray();
        string raw = string.Join(",", expected);
        IReadOnlyList<string> parsed = PlatformShellNative.ParseUniqueNavTabTokens(raw);
        Assert.Equal(expected, parsed);
    }
}
