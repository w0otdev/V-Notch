using System;
using System.Windows;
using System.Windows.Media;
using VNotch.Controllers;
using VNotch.Services;

namespace VNotch;

public partial class MainWindow
{
    private LiquidGlassController? _liquidGlass;

    private const string LiquidGlassStyleId = "liquidglass";

    private LiquidGlassRefractionEffect? _glassRefractionEffect;
    private LiquidGlassInteractionController? _glassInteractionController;
    private bool _gpuRefractionConfigured;
    private bool _gpuUltimateConfigured;
    private bool _gpuRefractionFailed;
    private long _lastGlassFrameUpdateTick;
    private UiScheduledTimer? _glassGpuRetryTimer;
    private int _glassGpuRetrySeconds = 5;
    private bool _glassRendererRebuildQueued;
    private bool _glassInitialFramePending;
    private double _glassConfiguredOpacity = 1.0;

    private bool UseGpuRefraction =>
        !_gpuRefractionFailed && (_settings.LiquidGlass?.UseGpuRefraction ?? true) &&
        LiquidGlassRefractionEffect.IsAvailable;

    private bool IsLiquidGlassEnabled =>
        string.Equals(_settings.NotchStyle, LiquidGlassStyleId, StringComparison.OrdinalIgnoreCase);

    private void ApplyLiquidGlassSkin()
    {
        if (_cleanedUp) return;
        if (GlassBackdropHost == null) return;

        if (IsLiquidGlassEnabled)
        {
            // Keep material transparent until first complete frame presents, avoiding
            // transient black notch feedback while DWM applies exclusion.
            bool needsInitialFrame = _liquidGlass?.HasPresentedFrame != true;
            _glassInitialFramePending = needsInitialFrame;
            NotchBackground.Opacity = 0;

            // Opaque dark base behind the live glass image. The refraction image is
            GlassBackdropHost.Background = _glassBaseFill;

            if (needsInitialFrame)
            {
                GlassBackdropHost.Opacity = 0;
                if (NotchShadowWrapper != null)
                {
                    NotchShadowWrapper.BeginAnimation(OpacityProperty, null);
                    NotchShadowWrapper.Opacity = 0;
                }
            }
            EnsureGlassShadowClipHook();
            GlassMaterialClipHost.Visibility = Visibility.Visible;
            GlassBackdropHost.Visibility = Visibility.Visible;
            GlassTintOverlay.Visibility = Visibility.Visible;
            SetOpticalRimVisibility(Visibility.Visible);
            if (GlassDarkOverlay != null)
            {
                GlassDarkOverlay.Visibility = Visibility.Collapsed;
                GlassDarkOverlay.Opacity = 0;
            }
            if (GlassGrainOverlay != null) GlassGrainOverlay.Background = GlassGrainBrush.GetForDpiScale(GetGlassDpiScale());

            CompositionTarget.Rendering -= OnLiquidGlassFrameUpdate;
            CompositionTarget.Rendering += OnLiquidGlassFrameUpdate;

            int targetFps = _settings.LiquidGlass?.TargetFps ?? 0;
            if (targetFps <= 0) targetFps = VNotch.Services.AnimationConfig.TargetFps;

            _liquidGlass ??= new LiquidGlassController(
                GlassBackdropImage,
                () => _hwnd,
                GetGlassCaptureRegion,
                // Motion uses the configured cadence; a static collapsed backdrop can idle.
                activeFps: Math.Clamp(targetFps, 30, LiquidGlassController.MaxTargetFps),
                logTag: "ISLAND",
                maxRegionWidth: (int)Math.Ceiling(1600 * GetGlassDpiScale()),
                maxRegionHeight: (int)Math.Ceiling(600 * GetGlassDpiScale()));

            _liquidGlass.HideFromScreenCapture = _settings.LiquidGlass?.HideFromScreenCapture ?? false;
            _liquidGlass.CropGpuPresentationToCapture = true;

            // Match the controller to the notch's current motion state so it starts
            UpdateGlassMotionState();

            bool hadFailedBefore = _gpuRefractionFailed;
            ConfigureGpuRefraction();

            // If ConfigureGpuRefraction just failed synchronously, OnGpuRefractionFailure
            // already called ApplyLiquidGlassConfig() and ScheduleGlassGpuRetry().
            if (!_gpuRefractionFailed || hadFailedBefore)
            {
                ApplyLiquidGlassConfig();
                if (_gpuRefractionFailed) ScheduleGlassGpuRetry();
            }
            _liquidGlass.Start();
            ApplyGlassContentShadow(true);
            ApplyGlassToTimerBar(true);
            ApplyGlassToTimerFinishedView(true);
            ApplyGlassPanelMaterial(true);
            UpdateMediaBackground(_currentMediaInfo, forceRefresh: true);
            HideLyricsBlurBackground();
            UpdateEarVisibility();
        }
        else
        {
            GlassMaterialClipHost.Visibility = Visibility.Collapsed;
            _glassInitialFramePending = false;
            StopLiquidGlass();

            ApplyGlassContentShadow(false);
            ApplyGlassToTimerBar(false);
            ApplyGlassToTimerFinishedView(false);
            ApplyGlassPanelMaterial(false);

            GlassBackdropHost.Visibility = Visibility.Collapsed;
            GlassBackdropHost.Background = null;
            GlassTintOverlay.Visibility = Visibility.Collapsed;
            if (GlassGrainOverlay != null)
            {
                GlassGrainOverlay.Visibility = Visibility.Collapsed;
                GlassGrainOverlay.Opacity = 0;
            }
            SetOpticalRimVisibility(Visibility.Collapsed);
            if (GlassDarkOverlay != null)
            {
                GlassDarkOverlay.Visibility = Visibility.Collapsed;
                GlassDarkOverlay.Opacity = 0;
            }

            NotchBackground.Opacity = 1;
            RestoreNotchShadowDefaults();
            if (NotchShadowWrapper != null)
            {
                NotchShadowWrapper.BeginAnimation(OpacityProperty, null);
                NotchShadowWrapper.Opacity = 1.0;
                NotchShadowWrapper.Clip = null;
                NotchShadowWrapper.SetValue(VNotch.Controls.GlassContourBorder.PowerFactorProperty, 2.0);
            }
            _shadowGlassSilhouette = null;
            _shadowGlassBlurPad = -1;
            UpdateEarVisibility();
        }
    }

    private void ApplyLiquidGlassConfig()
    {
        if (GlassBackdropHost == null) return;
        _lastGpuGeometry = null;
        _lastAppliedGpuOptics = null;
        if (_liquidGlass?.HasPresentedFrame != true)
        {
            _lastGpuGeometry = null;
            _lastAppliedGpuOptics = null;

        }
        _lastDynamicTopCornerR = -1;
        _lastDynamicBottomCornerR = -1;

        var cfg = _settings.LiquidGlass ?? new Models.LiquidGlassConfig();
        _glassMaterialPresenter.PowerFactor = cfg.PowerFactor;
        GlassMaterialClipHost?.SetValue(VNotch.Controls.GlassContourBorder.PowerFactorProperty, cfg.PowerFactor);
        NotchShadowWrapper?.SetValue(VNotch.Controls.GlassContourBorder.PowerFactorProperty, cfg.PowerFactor);
        UpdateNotchClip();
        UpdateGlassShadowClip();

        double dpiScale = GetGlassDpiScale();
        double gaussianSigma = LiquidGlassController.BlurAmountToSigma(cfg.BlurAmount, dpiScale);
        if (_liquidGlass != null)
        {
            _liquidGlass.SetBlur(gaussianSigma);

            int targetFps = cfg.TargetFps;
            if (targetFps <= 0) targetFps = VNotch.Services.AnimationConfig.TargetFps;

            _liquidGlass.UpdateFps(Math.Clamp(targetFps, 30, LiquidGlassController.MaxTargetFps));
            if (UseGpuRefraction)
            {
                GlassBackdropImage.HorizontalAlignment = HorizontalAlignment.Left;
                GlassBackdropImage.VerticalAlignment = VerticalAlignment.Top;
                UpdateShaderGeometryPerFrame();
            }
        }

        // Native GPU mode blurs the captured texture before refraction.
        ApplyGpuBlur(cfg.BlurAmount);

        _glassConfiguredOpacity = Math.Clamp(cfg.Opacity, 0, 1);
        if (GlassTintOverlay != null)
        {
            GlassTintOverlay.Opacity = cfg.Variant == 1
                ? 0.16
                : Math.Clamp(0.42 + cfg.BlurAmount * 0.42 - cfg.Brightness * 0.85, 0.14, 0.96);
        }
        if (!_glassInitialFramePending)
            GlassBackdropHost.Opacity = _glassConfiguredOpacity;

        if (GlassGrainOverlay != null)
        {
            if (UseGpuRefraction && _liquidGlass?.UsesNativeRefraction == true)
            {
                GlassGrainOverlay.Opacity = 0;
                GlassGrainOverlay.Visibility = Visibility.Collapsed;
            }
            else
            {
                double grainOpacity = Math.Clamp(cfg.Noise * 1.5, 0.0, 1.0);
                GlassGrainOverlay.Opacity = grainOpacity;
                GlassGrainOverlay.Visibility = grainOpacity > 0.005 ? Visibility.Visible : Visibility.Collapsed;
                GlassGrainOverlay.Background = GlassGrainBrush.GetForDpiScale(dpiScale);
            }
        }

        ApplyOpticalRimLevels(cfg.EdgeHighlight, cfg.Specular, cfg.Fresnel, cfg.ChromaticAberration);

        if (_glassRefractionEffect != null)
        {
            _glassRefractionEffect.HighlightStrength = cfg.TouchLight;
        }

        _glassMaterialPresenter.SyncCornerRadius(NotchBorder.CornerRadius);

        if (NotchShadowWrapper?.Effect is System.Windows.Media.Effects.DropShadowEffect dse)
        {
            if (!_notchShadowDefaultsCaptured)
            {
                _notchShadowDefaultOpacity = dse.Opacity;
                _notchShadowDefaultBlur = dse.BlurRadius;
                _notchShadowDefaultsCaptured = true;
            }
            dse.Opacity = Math.Clamp(cfg.ShadowOpacity, 0, 1);
            dse.BlurRadius = Math.Clamp(cfg.ShadowSpread, 0, 60);
        }
        UpdateGlassShadowClip();

        _lastDynamicTopCornerR = NotchBorder.CornerRadius.TopLeft;
        _lastDynamicBottomCornerR = NotchBorder.CornerRadius.BottomLeft;
        _liquidGlass?.SetParams(new LiquidGlassController.GlassParams
        {
            PowerFactor = cfg.PowerFactor,
            RefractionA = cfg.RefractionA,
            RefractionB = cfg.RefractionB,
            RefractionC = cfg.RefractionC,
            RefractionD = cfg.RefractionD,
            FPower = cfg.FPower,
            Noise = cfg.Noise,
            GlowWeight = cfg.GlowWeight,
            GlowBias = cfg.GlowBias,
            GlowEdge0 = cfg.GlowEdge0,
            GlowEdge1 = cfg.GlowEdge1,
            Refraction = cfg.Refraction,
            EdgeBend = cfg.EdgeBend,
            ChromaticAberration = cfg.ChromaticAberration,
            Distortion = VNotch.Services.AnimationConfig.ReduceMotion ? 0.0 : cfg.Distortion,
            ZRadius = cfg.ZRadius,
            Saturation = cfg.Saturation,
            Brightness = cfg.Brightness,
            BevelMode = cfg.BevelMode,
            EdgeHighlight = cfg.EdgeHighlight,
            Specular = cfg.Specular,
            Fresnel = cfg.Fresnel,
            Variant = cfg.Variant,
            TopCornerRadius = _lastDynamicTopCornerR,
            BottomCornerRadius = _lastDynamicBottomCornerR
        });
    }

    private System.Windows.Media.Effects.BlurEffect? _glassHostBlur;

    private void ConfigureGpuRefraction()
    {
        if (_liquidGlass == null) return;

        if (!UseGpuRefraction)
        {
            if (_gpuRefractionConfigured || GlassBackdropImage.Effect != null)
            {
                DetachGpuRefraction();
                _liquidGlass.SetGpuMode(false, null);
            }
            return;
        }

        // Settings live preview calls ApplyLiquidGlassSkin repeatedly. Reattaching
        bool useUltimateGpu = _settings.LiquidGlass?.UseUltimateGpu ?? false;
        if (_gpuRefractionConfigured &&
            _gpuUltimateConfigured == useUltimateGpu &&
            _liquidGlass.UsesNativeRefraction)
            return;

        try
        {
            _glassRefractionEffect ??= new LiquidGlassRefractionEffect();
            GlassBackdropImage.Effect = null;

            _glassInteractionController ??= new LiquidGlassInteractionController(NotchContainer, NotchBorder, _glassRefractionEffect);

            if (!_liquidGlass.SetGpuMode(true, ApplyGpuGeometry, OnGpuRefractionFailure, ultimateGpu: useUltimateGpu))
            {
                OnGpuRefractionFailure(new InvalidOperationException("GPU presenter unavailable."));
                return;
            }

            _liquidGlass.EnableNativeRefraction();
            // This window shifts presented frames back (AlignGpuBackdropToLiveNotch),
            // so it can take the animation edge bleed that hides late-frame gaps.
            _liquidGlass.GpuEdgeBleedPx = GpuEdgeBleedPx;
            _liquidGlass.GpuFramePresented -= AlignGpuBackdropToLiveNotch;
            _liquidGlass.GpuFramePresented += AlignGpuBackdropToLiveNotch;
            VNotch.Services.RuntimeLog.Log("LIQUIDGLASS",
                $"GPU refraction enabled; target={Math.Clamp(_settings.LiquidGlass?.TargetFps ?? 60, 30, LiquidGlassController.MaxTargetFps)} FPS; ultimateGpu={useUltimateGpu}");
            _gpuRefractionConfigured = true;
            _gpuUltimateConfigured = useUltimateGpu;
            _glassGpuRetryTimer?.Stop();
        }
        catch (Exception ex)
        {
            OnGpuRefractionFailure(ex);
        }
    }

    private void OnGpuRefractionFailure(Exception ex)
    {
        if (_cleanedUp) return;
        _gpuRefractionFailed = true;
        VNotch.Services.RuntimeLog.Log("LIQUIDGLASS", $"GPU render failed; switched to CPU fallback: {ex.Message}");
        DetachGpuRefraction();
        _liquidGlass?.SetGpuMode(false, null);
        ApplyLiquidGlassConfig();
        ScheduleGlassGpuRetry();
    }

    private void ScheduleGlassGpuRetry()
    {
        if (_cleanedUp || !IsLiquidGlassEnabled ||
            !(_settings.LiquidGlass?.UseGpuRefraction ?? true) || !LiquidGlassRefractionEffect.IsAvailable) return;
        if (_glassGpuRetryTimer == null)
        {
            _glassGpuRetryTimer = new UiScheduledTimer(
                System.Windows.Threading.DispatcherPriority.Background, Dispatcher);
            _glassGpuRetryTimer.Tick += OnGlassGpuRetry;
        }
        if (_glassGpuRetryTimer.IsEnabled) return;
        _glassGpuRetryTimer.Interval = TimeSpan.FromSeconds(_glassGpuRetrySeconds);
        _glassGpuRetrySeconds = Math.Min(60, _glassGpuRetrySeconds * 2);
        _glassGpuRetryTimer.Start();
    }

    private void OnGlassGpuRetry(object? sender, EventArgs e)
    {
        _glassGpuRetryTimer?.Stop();
        if (_cleanedUp || _liquidGlass?.IsActive != true || !IsLiquidGlassEnabled ||
            !(_settings.LiquidGlass?.UseGpuRefraction ?? true)) return;
        _gpuRefractionFailed = false;
        ConfigureGpuRefraction();
        if (!_gpuRefractionFailed)
        {
            ApplyLiquidGlassConfig();
            _liquidGlass.ForceRefresh();
        }
    }

    private void StopLiquidGlass()
    {
        _glassGpuRetryTimer?.Stop();
        ++_glassHoverGen;
        _glassHoverMotion = false;
        StopGlassHoverTimer();
        ++_glassGestureSnapBackGen;
        _glassGestureSnapBackMotion = false;
        StopGlassSnapBackTimer();
        CompositionTarget.Rendering -= OnLiquidGlassFrameUpdate;
        SetGlassRegionPush(false);
        _liquidGlass?.Stop();
        DetachGpuRefraction();
        if (_cleanedUp)
        {
            if (_glassShadowClipHooked && GlassMaterialClipHost != null)
            {
                GlassMaterialClipHost.SizeChanged -= OnGlassMaterialClipHostSizeChangedForShadow;
                _glassShadowClipHooked = false;
            }
            if (_glassGpuRetryTimer != null)
            {
                _glassGpuRetryTimer.Tick -= OnGlassGpuRetry;
                _glassGpuRetryTimer = null;
            }
            _liquidGlass?.Dispose();
            _liquidGlass = null;
        }
    }

    private void DetachGpuRefraction()
    {
        _gpuRefractionConfigured = false;
        _lastGpuGeometry = null;
        _lastAppliedGpuOptics = null;

        _glassInteractionController?.Dispose();
        _glassInteractionController = null;

        if (_liquidGlass != null)
        {
            _liquidGlass.GpuFramePresented -= AlignGpuBackdropToLiveNotch;
            _liquidGlass.GpuEdgeBleedPx = 0;
        }
        ResetGpuBackdropAlignment();

        if (GlassBackdropImage != null)
        {
            GlassBackdropImage.Effect = null;
            // Restore CPU-present layout defaults (GPU mode set explicit size).
            GlassBackdropImage.Width = double.NaN;
            GlassBackdropImage.Height = double.NaN;
        }
        if (GlassBackdropHost != null)
            GlassBackdropHost.Effect = null;
        _glassHostBlur = null;
    }

    private LiquidGlassController.GpuGeometry? _lastGpuGeometry;
    private LiquidGlassController.GpuGeometry? _lastAppliedGpuOptics;

    private void ApplyGpuGeometry(LiquidGlassController.GpuGeometry g)
    {
        _glassGpuRetrySeconds = 5;
        _lastGpuGeometry = g;
        UpdateShaderGeometryPerFrame();
    }

    private bool _hasCachedFrameMetrics;
    private double _cachedFrameNotchW;
    private double _cachedFrameNotchH;
    private double _cachedFrameDpiScale = 1.0;
    private double _cachedFrameScreenLeft;
    private double _cachedFrameScreenTop;

    private (double NotchW, double NotchH, double DpiScale, double ScreenLeft, double ScreenTop) GetOrComputeFrameMetrics()
    {
        if (_hasCachedFrameMetrics)
        {
            return (_cachedFrameNotchW, _cachedFrameNotchH, _cachedFrameDpiScale, _cachedFrameScreenLeft, _cachedFrameScreenTop);
        }

        double dpiScale = GetGlassDpiScale();
        if (!double.IsFinite(dpiScale) || dpiScale <= 0) dpiScale = 1.0;
        var (notchW, notchH) = GetCurrentInstantaneousNotchSize();
        double exactW = notchW * dpiScale;
        var (screenLeft, screenTop) = GetNotchScreenPosition(exactW, dpiScale);

        _cachedFrameNotchW = notchW;
        _cachedFrameNotchH = notchH;
        _cachedFrameDpiScale = dpiScale;
        _cachedFrameScreenLeft = screenLeft;
        _cachedFrameScreenTop = screenTop;

        return (notchW, notchH, dpiScale, screenLeft, screenTop);
    }

    private (double Width, double Height) GetCurrentInstantaneousNotchSize()
    {
        double w = double.NaN;
        double h = double.NaN;

        if (NotchBorder != null)
        {
            double scaleX = NotchScale?.ScaleX ?? 1.0;
            double scaleY = NotchScale?.ScaleY ?? 1.0;
            if (!double.IsFinite(scaleX) || scaleX <= 0) scaleX = 1.0;
            if (!double.IsFinite(scaleY) || scaleY <= 0) scaleY = 1.0;

            object valW = NotchBorder.GetValue(FrameworkElement.WidthProperty);
            if (valW is double dW && !double.IsNaN(dW) && dW > 0)
                w = dW * scaleX;
            else if (NotchBorder.ActualWidth > 0)
                w = NotchBorder.ActualWidth * scaleX;

            object valH = NotchBorder.GetValue(FrameworkElement.HeightProperty);
            if (valH is double dH && !double.IsNaN(dH) && dH > 0)
                h = dH * scaleY;
            else if (NotchBorder.ActualHeight > 0)
                h = NotchBorder.ActualHeight * scaleY;
        }

        if (double.IsNaN(w) || w <= 0) w = _collapsedWidth;
        if (double.IsNaN(h) || h <= 0) h = _collapsedHeight;

        return (w, h);
    }

    private double _lastAppliedTouchLight = -1;

    private (double ScreenLeft, double ScreenTop) GetNotchScreenPosition(double exactW, double dpiScale)
    {
        try
        {
            if (_windowWidth > 0)
                return (_fixedX + (_windowWidth - exactW) / 2.0, _fixedY + (NotchContainerTranslate?.Y ?? 0) * dpiScale);
            if (NotchBorder != null &&
                (_glassScreenGeometry ??= new(this)).TryGetPosition(NotchBorder, out var pt))
            {
                return (pt.X, pt.Y);
            }
        }
        catch
        {
            // Visual tree might be detached during transition; fallback to geometric calculation
        }

        double fallbackLeft = _fixedX + (_windowWidth - exactW) / 2.0;
        double fallbackTop = _fixedY + (NotchContainerTranslate?.Y ?? 0) * dpiScale;
        return (fallbackLeft, fallbackTop);
    }

    private void UpdateShaderGeometryPerFrame()
    {
        if (!UseGpuRefraction) return;
        var fx = _glassRefractionEffect;
        var lg = _liquidGlass;
        if (fx == null || lg == null || GlassBackdropHost == null) return;

        var (notchW, notchH, dpiScale, screenLeft, screenTop) = GetOrComputeFrameMetrics();
        double exactW = notchW * dpiScale;
        double exactH = notchH * dpiScale;

        double sourceW = _lastGpuGeometry?.SrcW ?? lg.SurfaceWidth;
        double sourceH = _lastGpuGeometry?.SrcH ?? lg.SurfaceHeight;
        // The shader works in physical screen pixels. Compensate the ancestor's
        // hover scale so WPF does not magnify the captured desktop a second time.
        double scaleX = NotchScale?.ScaleX ?? 1.0;
        double scaleY = NotchScale?.ScaleY ?? 1.0;
        if (!double.IsFinite(scaleX) || scaleX <= 0) scaleX = 1.0;
        if (!double.IsFinite(scaleY) || scaleY <= 0) scaleY = 1.0;
        double imageWidth = sourceW / (dpiScale * scaleX);
        double imageHeight = sourceH / (dpiScale * scaleY);
        if (!double.IsFinite(GlassBackdropImage.Width) || Math.Abs(GlassBackdropImage.Width - imageWidth) > 0.01)
            GlassBackdropImage.Width = imageWidth;
        if (!double.IsFinite(GlassBackdropImage.Height) || Math.Abs(GlassBackdropImage.Height - imageHeight) > 0.01)
            GlassBackdropImage.Height = imageHeight;

        var origin = lg.LastPresentedCaptureOrigin;
        fx.UpdateFrameGeometry(new(sourceW, sourceH), new(exactW, exactH), new(screenLeft, screenTop),
            origin.X, origin.Y, _lastGpuGeometry,
            NotchBorder.CornerRadius, dpiScale);

        var cfg = _settings.LiquidGlass ?? new Models.LiquidGlassConfig();
        if (_lastGpuGeometry is { } g)
        {
            if (_lastAppliedGpuOptics == null || !_lastAppliedGpuOptics.Value.Equals(g))
            {
                _lastAppliedGpuOptics = g;
                if (Math.Abs(fx.PowerFactor - g.PowerFactor) > 1e-4) fx.PowerFactor = g.PowerFactor;
                if (Math.Abs(fx.A - g.A) > 1e-4) fx.A = g.A;
                if (Math.Abs(fx.B - g.B) > 1e-4) fx.B = g.B;
                if (Math.Abs(fx.C - g.C) > 1e-4) fx.C = g.C;
                if (Math.Abs(fx.D - g.D) > 1e-4) fx.D = g.D;
                if (Math.Abs(fx.FPower - g.FPower) > 1e-4) fx.FPower = g.FPower;
                if (Math.Abs(fx.Noise - g.Noise) > 1e-4) fx.Noise = g.Noise;
                if (Math.Abs(fx.GlowWeight - g.GlowWeight) > 1e-4) fx.GlowWeight = g.GlowWeight;
                if (Math.Abs(fx.GlowBias - g.GlowBias) > 1e-4) fx.GlowBias = g.GlowBias;
                if (Math.Abs(fx.GlowEdge0 - g.GlowEdge0) > 1e-4) fx.GlowEdge0 = g.GlowEdge0;
                if (Math.Abs(fx.Chroma - g.Chroma) > 1e-4) fx.Chroma = g.Chroma;
                if (Math.Abs(fx.EdgeBend - g.EdgeBend) > 1e-4) fx.EdgeBend = g.EdgeBend;
                if (Math.Abs(fx.BevelMode - g.BevelMode) > 1e-4) fx.BevelMode = g.BevelMode;
                if (Math.Abs(fx.SatFactor - g.SatFactor) > 1e-4) fx.SatFactor = g.SatFactor;
                if (Math.Abs(fx.BrightAdd - g.BrightAdd) > 1e-4) fx.BrightAdd = g.BrightAdd;
            }
        }
        else
        {
            if (Math.Abs(fx.PowerFactor - cfg.PowerFactor) > 1e-4) fx.PowerFactor = cfg.PowerFactor;
            if (Math.Abs(fx.A - cfg.RefractionA) > 1e-4) fx.A = cfg.RefractionA;
            if (Math.Abs(fx.B - cfg.RefractionB) > 1e-4) fx.B = cfg.RefractionB;
            if (Math.Abs(fx.C - cfg.RefractionC) > 1e-4) fx.C = cfg.RefractionC;
            if (Math.Abs(fx.D - cfg.RefractionD) > 1e-4) fx.D = cfg.RefractionD;
            if (Math.Abs(fx.FPower - cfg.FPower) > 1e-4) fx.FPower = cfg.FPower;
            if (Math.Abs(fx.Noise - cfg.Noise) > 1e-4) fx.Noise = cfg.Noise;
            if (Math.Abs(fx.GlowWeight - cfg.GlowWeight) > 1e-4) fx.GlowWeight = cfg.GlowWeight;
            if (Math.Abs(fx.GlowBias - cfg.GlowBias) > 1e-4) fx.GlowBias = cfg.GlowBias;
            if (Math.Abs(fx.GlowEdge0 - cfg.GlowEdge0) > 1e-4) fx.GlowEdge0 = cfg.GlowEdge0;
            if (Math.Abs(fx.Chroma - cfg.ChromaticAberration) > 1e-4) fx.Chroma = cfg.ChromaticAberration;
            if (Math.Abs(fx.SatFactor - (1.0 + cfg.Saturation)) > 1e-4) fx.SatFactor = 1.0 + cfg.Saturation;
            if (Math.Abs(fx.BrightAdd - cfg.Brightness) > 1e-4) fx.BrightAdd = cfg.Brightness;
            if (Math.Abs(fx.EdgeBend - cfg.EdgeBend) > 1e-4) fx.EdgeBend = cfg.EdgeBend;
            if (Math.Abs(fx.BevelMode - cfg.BevelMode) > 1e-4) fx.BevelMode = cfg.BevelMode;
        }
        if (Math.Abs(_lastAppliedTouchLight - cfg.TouchLight) > 1e-4)
        {
            _lastAppliedTouchLight = cfg.TouchLight;
            fx.HighlightStrength = cfg.TouchLight;
        }
        lg.UpdateGpuLens(fx, screenLeft, screenTop);
        lg.AlignPresentedFrame(screenLeft, screenTop, exactW, exactH, dpiScale * scaleX, dpiScale * scaleY);
    }

    // Physical px of plain backdrop drawn around the lens while animating. Covers
    // the gap between a late frame's shape and the live notch clip.
    private const int GpuEdgeBleedPx = 64;

    // Screen-lock the presented native frame to the live notch (see
    // LiquidGlassController.AlignPresentedFrame).
    private void AlignGpuBackdropToLiveNotch()
    {
        var lg = _liquidGlass;
        if (lg == null) return;
        if (!UseGpuRefraction)
        {
            lg.ResetPresentedFrameAlignment();
            return;
        }
        var (notchW, notchH, dpiScale, screenLeft, screenTop) = GetOrComputeFrameMetrics();
        double scaleX = NotchScale?.ScaleX ?? 1.0;
        double scaleY = NotchScale?.ScaleY ?? 1.0;
        if (!double.IsFinite(scaleX) || scaleX <= 0) scaleX = 1.0;
        if (!double.IsFinite(scaleY) || scaleY <= 0) scaleY = 1.0;
        // Same units as the lens snapshot (UpdateShaderGeometryPerFrame: notch * dpi).
        lg.AlignPresentedFrame(screenLeft, screenTop, notchW * dpiScale, notchH * dpiScale,
            dpiScale * scaleX, dpiScale * scaleY);
    }

    private void ResetGpuBackdropAlignment() => _liquidGlass?.ResetPresentedFrameAlignment();

    private void ApplyGpuBlur(double blurAmount)
    {
        if (UseGpuRefraction)
            _glassRefractionEffect ??= new LiquidGlassRefractionEffect();
        LiquidGlassSurfaceBinder.ApplyGpuBlur(GlassBackdropHost, ref _glassHostBlur, blurAmount, UseGpuRefraction, _glassRefractionEffect);
    }

    // Dark base shown behind the live glass image if a frame is unavailable
    private static readonly SolidColorBrush _glassBaseFill = Frozen(0x18, 0x0B, 0x0E, 0x12);

    private LiquidGlassSurfaceBinder? _glassSurface;

    // Rim and Fresnel presentation shared with SpotlightWindow. Created lazily because
    // the XAML elements only exist after InitializeComponent.
    private LiquidGlassSurfaceBinder GlassSurface => _glassSurface ??= new LiquidGlassSurfaceBinder(
        GlassDepthRimBorder, GlassCoolRimBorder, GlassWarmRimBorder, GlassFresnelBloomBorder,
        GlassFresnelBorder, GlassInnerFresnelBorder, GlassSpecularBorder, GlassRimBorder);

    private void SetOpticalRimVisibility(Visibility visibility) =>
        GlassSurface.SetOpticalRimVisibility(visibility, UseGpuRefraction);

    private void ApplyOpticalRimLevels(double edgeHighlight, double specular, double fresnel, double chroma)
    {
        var surface = GlassSurface;
        if (UseGpuRefraction)
        {
            // MainWindow only touches the CPU rim visibility when it actually changes and
            // leaves GlassRimBorder visibility to SetOpticalRimVisibility.
            if (!surface.CpuRimsCollapsed)
                surface.SetCpuRimVisibility(Visibility.Collapsed);
            surface.ApplyGpuRimOpacities(edgeHighlight);
            return;
        }

        if (IsLiquidGlassEnabled && !surface.CpuRimsVisible)
            surface.SetCpuRimVisibility(Visibility.Visible);

        surface.ApplyCpuRimOpacities(edgeHighlight, specular, fresnel, chroma);
    }

    private void UpdateDynamicFresnel(LiquidGlassController.BackdropOptics optics) =>
        GlassSurface.UpdateDynamicFresnel(optics, UseGpuRefraction);

    // Liquid-glass "material" matching the audio redirect frame.
    private static readonly SolidColorBrush _glassPanelBg = Frozen(0x33, 0, 0, 0);
    private static readonly SolidColorBrush _glassPanelBorder = Frozen(0x26, 255, 255, 255);
    private static readonly SolidColorBrush _defaultPanelBg = Frozen(0xFF, 0x1A, 0x1A, 0x1A);
    // The idle camera box should read the same as the file tray (both #1A1A1A)
    private static readonly SolidColorBrush _cameraOverlayDefault = Frozen(0x00, 0, 0, 0);

    private static SolidColorBrush Frozen(byte a, byte r, byte g, byte b)
    {
        var brush = new SolidColorBrush(Color.FromArgb(a, r, g, b));
        brush.Freeze();
        return brush;
    }

    private void ApplyGlassPanelMaterial(bool glass)
    {
        ApplyGlassToProgressBar(glass);

        if (CompactThumbnailBorder != null)
        {
            CompactThumbnailBorder.Background = System.Windows.Media.Brushes.Transparent;
            CompactThumbnailBorder.BorderBrush = System.Windows.Media.Brushes.Transparent;
            CompactThumbnailBorder.BorderThickness = new Thickness(0);
        }

        if (CompactThumbnailRim != null)
        {
            CompactThumbnailRim.BorderBrush = glass ? _glassPanelBorder : System.Windows.Media.Brushes.Transparent;
            CompactThumbnailRim.BorderThickness = glass ? new Thickness(0.5) : new Thickness(0);
        }

        if (AnimationThumbnailBorder != null)
        {
            AnimationThumbnailBorder.Background = System.Windows.Media.Brushes.Transparent;
            AnimationThumbnailBorder.BorderBrush = System.Windows.Media.Brushes.Transparent;
            AnimationThumbnailBorder.BorderThickness = new Thickness(0);
            AnimationThumbnailBorder.Effect = glass ? GetOrCreateGlassAnimThumbnailShadow() : null;
        }

        if (AnimationThumbnailRim != null)
        {
            AnimationThumbnailRim.BorderBrush = glass ? _glassPanelBorder : System.Windows.Media.Brushes.Transparent;
            AnimationThumbnailRim.BorderThickness = glass ? new Thickness(0.5) : new Thickness(0);
            if (ThumbnailRim != null) { ThumbnailRim.BorderBrush = AnimationThumbnailRim.BorderBrush; ThumbnailRim.BorderThickness = AnimationThumbnailRim.BorderThickness; }
        }

        if (glass)
        {
            if (CameraSection != null)
            {
                CameraSection.Background = _glassPanelBg;
                CameraSection.BorderBrush = _glassPanelBorder;
                CameraSection.BorderThickness = new Thickness(1);
                // The camera icon overlay adds an extra dark wash on top of the glass
                if (CameraOverlay != null)
                    CameraOverlay.Background = System.Windows.Media.Brushes.Transparent;
            }
        }
        else
        {
            if (CameraSection != null)
            {
                CameraSection.Background = _defaultPanelBg;
                CameraSection.BorderBrush = null;
                CameraSection.BorderThickness = new Thickness(0);
                if (CameraOverlay != null)
                    CameraOverlay.Background = _cameraOverlayDefault;
            }
        }
    }

    // Frosted translucent track for the media progress bar while the Liquid Glass
    private static readonly SolidColorBrush _glassProgressTrack = Frozen(0x59, 255, 255, 255);
    private Brush? _progressTrackDefaultBg;
    private bool _progressTrackDefaultCaptured;

    private void ApplyGlassToProgressBar(bool glass)
    {
        if (MediaPlayback.ProgressBarBg == null) return;

        if (!_progressTrackDefaultCaptured)
        {
            _progressTrackDefaultBg = MediaPlayback.ProgressBarBg.Background;
            _progressTrackDefaultCaptured = true;
        }

        MediaPlayback.ProgressBarBg.Background = glass ? _glassProgressTrack : _progressTrackDefaultBg;
    }

    private bool _notchShadowDefaultsCaptured;
    private double _notchShadowDefaultOpacity = 0.6;
    private double _notchShadowDefaultBlur = 20;
    private bool _glassShadowClipHooked;
    private Geometry? _shadowGlassSilhouette;
    private double _shadowGlassBlurPad = -1;
    private Point _shadowGlassOffset;

    private void EnsureGlassShadowClipHook()
    {
        if (_glassShadowClipHooked || GlassMaterialClipHost == null) return;
        GlassMaterialClipHost.SizeChanged += OnGlassMaterialClipHostSizeChangedForShadow;
        _glassShadowClipHooked = true;
    }

    private void OnGlassMaterialClipHostSizeChangedForShadow(object sender, SizeChangedEventArgs e)
    {
        if (IsLiquidGlassEnabled)
            UpdateGlassShadowClip();
    }

    private void UpdateGlassShadowClip()
    {
        if (NotchShadowWrapper == null) return;
        if (!IsLiquidGlassEnabled)
        {
            if (NotchShadowWrapper.Clip != null)
                NotchShadowWrapper.Clip = null;
            _shadowGlassSilhouette = null;
            _shadowGlassBlurPad = -1;
            return;
        }

        Geometry? silhouette = GlassMaterialClipHost?.Clip;
        if (silhouette == null || silhouette.Bounds.IsEmpty)
            return;

        double blurPad = 60.0;
        if (NotchShadowWrapper.Effect is System.Windows.Media.Effects.DropShadowEffect dse)
            blurPad = Math.Max(24.0, dse.BlurRadius + dse.ShadowDepth + 16.0);

        Point offset = default;
        if (NotchBorderShadow != null && NotchShadowWrapper.IsAncestorOf(NotchBorderShadow) &&
            NotchBorderShadow.ActualWidth > 0 && NotchShadowWrapper.ActualWidth > 0)
        {
            try { offset = NotchBorderShadow.TranslatePoint(new Point(0, 0), NotchShadowWrapper); }
            catch { offset = default; }
        }

        if (ReferenceEquals(_shadowGlassSilhouette, silhouette) &&
            Math.Abs(_shadowGlassBlurPad - blurPad) < 0.5 &&
            Math.Abs(_shadowGlassOffset.X - offset.X) < 0.1 &&
            Math.Abs(_shadowGlassOffset.Y - offset.Y) < 0.1)
            return;

        Geometry hole = silhouette;
        if (Math.Abs(offset.X) > 0.05 || Math.Abs(offset.Y) > 0.05)
        {
            var shifted = silhouette.Clone();
            shifted.Transform = new TranslateTransform(offset.X, offset.Y);
            shifted.Freeze();
            hole = shifted;
        }

        Rect outer = hole.Bounds;
        outer.Inflate(blurPad, blurPad);
        var clip = new CombinedGeometry(
            GeometryCombineMode.Exclude,
            new RectangleGeometry(outer),
            hole);
        clip.Freeze();
        NotchShadowWrapper.Clip = clip;
        _shadowGlassSilhouette = silhouette;
        _shadowGlassBlurPad = blurPad;
        _shadowGlassOffset = offset;
    }

    private void RestoreNotchShadowDefaults()
    {
        if (!_notchShadowDefaultsCaptured) return;
        if (NotchShadowWrapper?.Effect is System.Windows.Media.Effects.DropShadowEffect dse)
        {
            dse.Opacity = _notchShadowDefaultOpacity;
            dse.BlurRadius = _notchShadowDefaultBlur;
        }
    }

    private WindowScreenGeometry? _glassScreenGeometry;

    private double GetGlassDpiScale()
    {
        double scale = (_glassScreenGeometry ??= new(this)).DpiScaleX;
        return scale > 0 ? scale : 1.0;
    }

    private void InvalidateGlassDpiScale()
    {
        _glassScreenGeometry?.Invalidate();
    }

    // Hover applies a transient scale to the collapsed notch without flipping the
    private bool _glassHoverMotion;
    private int _glassHoverGen;
    private UiScheduledTimer? _glassHoverTimer;
    private EventHandler? _glassHoverTickHandler;
    private bool _glassGestureSnapBackMotion;
    private int _glassGestureSnapBackGen;
    private UiScheduledTimer? _glassSnapBackTimer;
    private EventHandler? _glassSnapBackTickHandler;

    private void StopGlassHoverTimer()
    {
        if (_glassHoverTimer == null) return;
        _glassHoverTimer.Stop();
        if (_glassHoverTickHandler != null)
        {
            _glassHoverTimer.Tick -= _glassHoverTickHandler;
            _glassHoverTickHandler = null;
        }
        _glassHoverTimer.Dispose();
        _glassHoverTimer = null;
    }

    private void StopGlassSnapBackTimer()
    {
        if (_glassSnapBackTimer == null) return;
        _glassSnapBackTimer.Stop();
        if (_glassSnapBackTickHandler != null)
        {
            _glassSnapBackTimer.Tick -= _glassSnapBackTickHandler;
            _glassSnapBackTickHandler = null;
        }
        _glassSnapBackTimer.Dispose();
        _glassSnapBackTimer = null;
    }

    private void BeginGlassHoverMotion(System.Windows.Media.Animation.AnimationTimeline completionAnim)
    {
        if (_cleanedUp || _liquidGlass == null || !IsLiquidGlassEnabled || completionAnim == null) return;

        int gen = ++_glassHoverGen;
        StopGlassHoverTimer();
        _glassHoverMotion = true;
        UpdateGlassMotionState();

        // Replacing a WPF animation does not always raise Completed on the old
        TimeSpan motionDuration = completionAnim.Duration.HasTimeSpan
            ? completionAnim.Duration.TimeSpan
            : TimeSpan.FromMilliseconds(600);
        var safetyTimer = new UiScheduledTimer(
            System.Windows.Threading.DispatcherPriority.Background,
            Dispatcher)
        {
            Interval = motionDuration + TimeSpan.FromMilliseconds(180)
        };

        void FinishHoverMotion()
        {
            if (gen != _glassHoverGen) return;
            StopGlassHoverTimer();
            _glassHoverMotion = false;
            if (_cleanedUp) return;
            UpdateGlassMotionState();
            UpdateDynamicGlassParams();
        }

        _glassHoverTickHandler = (_, _) => FinishHoverMotion();
        safetyTimer.Tick += _glassHoverTickHandler;
        _glassHoverTimer = safetyTimer;
        completionAnim.Completed += (_, _) => FinishHoverMotion();
        safetyTimer.Start();
    }

    private void BeginGlassGestureSnapBack(System.Windows.Media.Animation.AnimationTimeline completionAnim)
    {
        if (_cleanedUp || _liquidGlass == null || !IsLiquidGlassEnabled || completionAnim == null) return;

        int gen = ++_glassGestureSnapBackGen;
        StopGlassSnapBackTimer();
        _glassGestureSnapBackMotion = true;
        UpdateGlassMotionState();

        TimeSpan motionDuration = completionAnim.Duration.HasTimeSpan
            ? completionAnim.Duration.TimeSpan
            : TimeSpan.FromMilliseconds(350);
        var safetyTimer = new UiScheduledTimer(
            System.Windows.Threading.DispatcherPriority.Background,
            Dispatcher)
        {
            Interval = motionDuration + TimeSpan.FromMilliseconds(180)
        };

        void FinishSnapBackMotion()
        {
            if (gen != _glassGestureSnapBackGen) return;
            StopGlassSnapBackTimer();
            _glassGestureSnapBackMotion = false;
            if (_cleanedUp) return;
            UpdateGlassMotionState();
        }

        _glassSnapBackTickHandler = (_, _) => FinishSnapBackMotion();
        safetyTimer.Tick += _glassSnapBackTickHandler;
        _glassSnapBackTimer = safetyTimer;
        completionAnim.Completed += (_, _) => FinishSnapBackMotion();
        safetyTimer.Start();
    }

    private bool _glassRegionPushActive;

    private void UpdateGlassMotionState()
    {
        // Hover applies a ScaleTransform (NotchScale) that renders the notch — and
        bool motion = _isAnimating || _isModeTransitioning || _isGestureActive ||
                      _glassGestureSnapBackMotion || _glassHoverMotion || _isMediaWidthAnimating;

        _liquidGlass?.SetAnimating(motion);
        _liquidGlass?.SetIdle(!motion);
        if (_liquidGlass != null) _liquidGlass.CaptureFullSurface = motion;
        // We no longer pause presentation during hover, DXGI handles it smoothly.
        SetGlassRegionPush(motion && _liquidGlass != null && IsLiquidGlassEnabled);
        ApplyGlassContentShadow(IsLiquidGlassEnabled);
        if ((motion || _glassInitialFramePending) && _liquidGlass != null && IsLiquidGlassEnabled) { CompositionTarget.Rendering -= OnLiquidGlassFrameUpdate; CompositionTarget.Rendering += OnLiquidGlassFrameUpdate; }
    }

    private void SetGlassRegionPush(bool enabled)
    {
        if (enabled == _glassRegionPushActive) return;
        _glassRegionPushActive = enabled;

        if (!enabled)
        {
            if (_liquidGlass != null && IsLiquidGlassEnabled)
            {
                _liquidGlass.SetLiveRegion(GetGlassCaptureRegion());
                _liquidGlass.ClearLiveRegion();
                UpdateShaderGeometryPerFrame();
                UpdateDynamicGlassParams();
            }
            else
            {
                _liquidGlass?.ClearLiveRegion();
            }
        }
    }

    private System.Windows.Media.Effects.DropShadowEffect? _glassContentShadow;
    private System.Windows.Media.Effects.DropShadowEffect? _glassAnimThumbnailShadow;

    private System.Windows.Media.Effects.DropShadowEffect GetOrCreateGlassContentShadow()
    {
        if (_glassContentShadow == null)
        {
            _glassContentShadow = new System.Windows.Media.Effects.DropShadowEffect
            {
                Color = Colors.Black,
                BlurRadius = 8,
                ShadowDepth = 1.2,
                Direction = 270,
                Opacity = 0.5,
                RenderingBias = System.Windows.Media.Effects.RenderingBias.Performance
            };

        }
        return _glassContentShadow;
    }

    private System.Windows.Media.Effects.DropShadowEffect GetOrCreateGlassAnimThumbnailShadow()
    {
        if (_glassAnimThumbnailShadow == null)
        {
            _glassAnimThumbnailShadow = new System.Windows.Media.Effects.DropShadowEffect
            {
                Color = Colors.Black,
                BlurRadius = 8,
                ShadowDepth = 1.2,
                Direction = 270,
                Opacity = 0.5,
                RenderingBias = System.Windows.Media.Effects.RenderingBias.Performance
            };
        }
        return _glassAnimThumbnailShadow;
    }

    private void ApplyGlassContentShadow(bool enable)
    {
        if (NotchContent != null)
        {
            // The tray already supplies card contrast, and morph frames already redraw continuously.
            bool isMorphing = _isAnimating || _isModeTransitioning || _isGestureActive ||
                              _glassGestureSnapBackMotion || _isMediaWidthAnimating;
            bool shouldAttach = enable && _settings.EnableShadow && _clipboardTrayView?.IsVisible != true && !isMorphing;
            bool fadeRestoredShadow = shouldAttach && NotchContent.Effect == null && _glassContentShadow != null && _isMusicCompactMode && !_isExpanded && !VNotch.Services.AnimationConfig.ReduceMotion;
            var contentShadow = shouldAttach ? GetOrCreateGlassContentShadow() : null;
            if (contentShadow != null)
            {
                contentShadow.BeginAnimation(System.Windows.Media.Effects.DropShadowEffect.OpacityProperty, null);
                contentShadow.Opacity = fadeRestoredShadow ? 0.0 : 0.5;
            }
            NotchContent.Effect = contentShadow;
            if (fadeRestoredShadow && contentShadow != null)
            {
                contentShadow.BeginAnimation(System.Windows.Media.Effects.DropShadowEffect.OpacityProperty, new System.Windows.Media.Animation.DoubleAnimation(0.0, 0.5, new Duration(TimeSpan.FromMilliseconds(250))) { EasingFunction = new System.Windows.Media.Animation.QuadraticEase { EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut } });
            }

        }

        if (AnimationThumbnailBorder != null)
        {
            AnimationThumbnailBorder.Effect = (enable && _settings.EnableShadow) ? GetOrCreateGlassAnimThumbnailShadow() : null;
        }
    }

    private Brush? _timerBarDefaultBg;
    private bool _timerBarDefaultsCaptured;
    private Brush? _glassPanelTint;
    private void ApplyGlassToTimerBar(bool glass)
    {
        if (CountdownWidget.TimerControlBar == null) return;

        if (!_timerBarDefaultsCaptured)
        {
            _timerBarDefaultBg = CountdownWidget.TimerControlBar.Background;
            _timerBarDefaultsCaptured = true;
        }

        if (glass)
        {
            if (_glassPanelTint == null)
            {
                _glassPanelTint = new SolidColorBrush(Color.FromArgb(0x40, 0, 0, 0));
                _glassPanelTint.Freeze();
            }
            CountdownWidget.TimerControlBar.Background = _glassPanelTint;
            if (CountdownWidget.TimerControlBarShadow != null) CountdownWidget.TimerControlBarShadow.Opacity = 0;
        }
        else
        {
            CountdownWidget.TimerControlBar.Background = _timerBarDefaultBg;
            if (CountdownWidget.TimerControlBarShadow != null) CountdownWidget.TimerControlBarShadow.Opacity = _settings.EnableShadow ? 0.45 : 0;
        }
    }

    // Glass material for the countdown "time's up" view: the full surface plus the
    private bool _countdownGlassDefaultsCaptured;
    private Brush? _countdownSurfaceDefaultBg;
    private Brush? _countdownRestartDefaultBg;
    private Brush? _countdownDismissDefaultBg;
    private Brush? _countdownTextDefaultFg;

    private void ApplyGlassToTimerFinishedView(bool glass)
    {
        if (CountdownCompleteSurface == null) return;

        if (!_countdownGlassDefaultsCaptured)
        {
            _countdownSurfaceDefaultBg = CountdownCompleteSurface.Background;
            _countdownRestartDefaultBg = CountdownRestartBtn?.Background;
            _countdownDismissDefaultBg = CountdownDismissBtn?.Background;
            _countdownTextDefaultFg = CountdownCompleteText?.Foreground;
            _countdownGlassDefaultsCaptured = true;
        }

        if (glass)
        {
            if (_glassPanelTint == null)
            {
                _glassPanelTint = new SolidColorBrush(Color.FromArgb(0x40, 0, 0, 0));
                _glassPanelTint.Freeze();
            }
            CountdownCompleteSurface.Background = _glassPanelTint;

            // The default alert orange (#FFFF9B3D) turns into a muddy, dim brown
            if (CountdownCompleteText != null)
                CountdownCompleteText.Foreground = VNotch.Services.UiPalette.PrimaryBrush;

            if (CountdownRestartBtn != null)
            {
                CountdownRestartBtn.Background = _glassPanelBg;
                CountdownRestartBtn.BorderBrush = _glassPanelBorder;
                CountdownRestartBtn.BorderThickness = new Thickness(1);
            }

            if (CountdownDismissBtn != null)
            {
                CountdownDismissBtn.Background = _glassPanelBg;
                CountdownDismissBtn.BorderBrush = _glassPanelBorder;
                CountdownDismissBtn.BorderThickness = new Thickness(1);
            }
        }
        else
        {
            CountdownCompleteSurface.Background = _countdownSurfaceDefaultBg;

            if (CountdownCompleteText != null && _countdownTextDefaultFg != null)
                CountdownCompleteText.Foreground = _countdownTextDefaultFg;

            if (CountdownRestartBtn != null)
            {
                CountdownRestartBtn.Background = _countdownRestartDefaultBg;
                CountdownRestartBtn.BorderBrush = null;
                CountdownRestartBtn.BorderThickness = new Thickness(0);
            }

            if (CountdownDismissBtn != null)
            {
                CountdownDismissBtn.Background = _countdownDismissDefaultBg;
                CountdownDismissBtn.BorderBrush = null;
                CountdownDismissBtn.BorderThickness = new Thickness(0);
            }
        }
    }

    private void HideLyricsBlurBackground()
    {
        if (LyricsBlurBackground == null) return;
        LyricsBlurBackground.BeginAnimation(OpacityProperty, null);
        LyricsBlurBackground.Opacity = 0;
        LyricsBlurBackground.Visibility = Visibility.Collapsed;
    }

    private double _lastAppliedDpiScale = -1;

    private LiquidGlassController.CaptureRegion? GetGlassCaptureRegion()
    {
        if (_hwnd == IntPtr.Zero || !IsEffectivelyNotchVisible) return null;

        var (notchW, notchH, dpiScale, screenLeft, screenTop) = GetOrComputeFrameMetrics();
        if (Math.Abs(dpiScale - _lastAppliedDpiScale) > 0.01)
        {
            _lastAppliedDpiScale = dpiScale;
            _liquidGlass?.SetDpi(dpiScale * 96.0);
            if (GlassGrainOverlay != null && GlassGrainOverlay.Visibility == Visibility.Visible)
                GlassGrainOverlay.Background = GlassGrainBrush.GetForDpiScale(dpiScale);
            if (_liquidGlass != null && IsLiquidGlassEnabled && UseGpuRefraction)
            {
                GlassBackdropImage.HorizontalAlignment = HorizontalAlignment.Left;
                GlassBackdropImage.VerticalAlignment = VerticalAlignment.Top;
                UpdateShaderGeometryPerFrame();
            }
        }

        if (notchW <= 0 || notchH <= 0) return null;

        double exactW = notchW * dpiScale;
        double exactH = notchH * dpiScale;
        int physW = Math.Max(1, (int)Math.Round(exactW));
        int physH = Math.Max(1, (int)Math.Round(exactH));
        QueueGlassRendererRebuildIfTooSmall(physW, physH, dpiScale);

        int physLeft = (int)Math.Round(screenLeft, MidpointRounding.AwayFromZero);
        int physTop = (int)Math.Round(screenTop, MidpointRounding.AwayFromZero);

        double subX = screenLeft - physLeft;
        double subY = screenTop - physTop;

        if (physW <= 1 || physH <= 1) return null;

        return new LiquidGlassController.CaptureRegion(
            physLeft, physTop, physW, physH,
            NotchBorder.CornerRadius.TopLeft,
            NotchBorder.CornerRadius.BottomLeft,
            subX, subY);
    }

    internal static (int Width, int Height) GetGlassCaptureCapacity(int width, int height, double dpiScale) =>
        (Math.Clamp(Math.Max(width, (int)Math.Ceiling(1600 * dpiScale)), 64, 4096),
         Math.Clamp(Math.Max(height, (int)Math.Ceiling(600 * dpiScale)), 64, 4096));

    private void QueueGlassRendererRebuildIfTooSmall(int width, int height, double dpiScale)
    {
        if (_liquidGlass == null || _glassRendererRebuildQueued || _cleanedUp) return;
        var (requiredW, requiredH) = GetGlassCaptureCapacity(width, height, dpiScale);
        if (_liquidGlass.MaxRegionWidth >= requiredW && _liquidGlass.MaxRegionHeight >= requiredH) return;
        _glassRendererRebuildQueued = true;
        Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Background, (Action)(() =>
        {
            _glassRendererRebuildQueued = false;
            if (_cleanedUp || !IsLiquidGlassEnabled) return;
            StopLiquidGlass();
            _liquidGlass?.Dispose();
            int targetFps = _settings.LiquidGlass?.TargetFps ?? 0;
            if (targetFps <= 0) targetFps = VNotch.Services.AnimationConfig.TargetFps;
            int activeFps = Math.Clamp(targetFps, 30, LiquidGlassController.MaxTargetFps);
            _liquidGlass = new LiquidGlassController(GlassBackdropImage, () => _hwnd, GetGlassCaptureRegion,
                activeFps: activeFps, logTag: "ISLAND", maxRegionWidth: requiredW, maxRegionHeight: requiredH);
            _lastAppliedDpiScale = -1;
            ApplyLiquidGlassSkin();
        }));
    }

    private double _lastActualHeight = -1;
    private double _lastDynamicTopCornerR = -1;
    private double _lastDynamicBottomCornerR = -1;

    internal void SyncLiquidGlassAfterSpotlightHandoff()
    {
        if (_liquidGlass == null || !IsLiquidGlassEnabled) return;
        _hasCachedFrameMetrics = false;
        UpdateNotchClip();
        UpdateGlassShadowClip();
        UpdateShaderGeometryPerFrame();
        UpdateDynamicGlassParams();
        CompositionTarget.Rendering -= OnLiquidGlassFrameUpdate;
        CompositionTarget.Rendering += OnLiquidGlassFrameUpdate;
        _liquidGlass.ForceRefresh();
    }

    private void OnLiquidGlassFrameUpdate(object? sender, EventArgs e)
    {
        if (_liquidGlass == null || !IsLiquidGlassEnabled) return;

        bool initialFrameJustArrived = false;
        if (_liquidGlass.HasPresentedFrame)
        {
            _glassGpuRetrySeconds = 5;
            if (_glassInitialFramePending)
            {
                _glassInitialFramePending = false;
                initialFrameJustArrived = true;
                GlassBackdropHost.BeginAnimation(OpacityProperty, null);
                GlassBackdropHost.Opacity = _glassConfiguredOpacity;
                if (NotchShadowWrapper != null)
                {
                    NotchShadowWrapper.BeginAnimation(OpacityProperty, null);
                    NotchShadowWrapper.Opacity = 1.0;
                }
                UpdateGlassShadowClip();
            }
        }

        // When idle and not animating, skip redundant per-frame recalculations and DependencyProperty updates
        if (!_isAnimating && !_glassRegionPushActive && !_glassInitialFramePending)
        {
            CompositionTarget.Rendering -= OnLiquidGlassFrameUpdate;
            if (!initialFrameJustArrived)
            {
                return;
            }
        }

        if (_liquidGlass.ShouldThrottleFrameUpdate(ref _lastGlassFrameUpdateTick, force: initialFrameJustArrived))
        {
            return;
        }

        _hasCachedFrameMetrics = false;
        GetOrComputeFrameMetrics();
        _hasCachedFrameMetrics = true;
        try
        {
            if (_isAnimating || _glassRegionPushActive)
            {
                _liquidGlass.SetLiveRegion(GetGlassCaptureRegion());
            }

            double curHeight = GlassBackdropHost?.ActualHeight ?? 0;
            if (Math.Abs(curHeight - _lastActualHeight) > 0.1)
            {
                _lastActualHeight = curHeight;
                UpdateDynamicGlassParams();
            }

            if (!UseGpuRefraction)
                UpdateDynamicFresnel(_liquidGlass.CurrentBackdropOptics);
            UpdateShaderGeometryPerFrame();
            UpdateGlassShadowClip();
        }
        finally
        {
            _hasCachedFrameMetrics = false;
        }
    }

    private void UpdateDynamicGlassParams()
    {
        if (GlassBackdropHost == null || !IsLiquidGlassEnabled) return;
        var cfg = _settings.LiquidGlass ?? new Models.LiquidGlassConfig();

        double height = GlassBackdropHost.ActualHeight;
        if (height <= 0) return;

        double collapsedH = _collapsedHeight > 0 ? _collapsedHeight : 32.0;

        // Accessibility: ReduceMotion locks the progress factor to 0.0 to eliminate dynamic bending/shadow motion
        double factor = VNotch.Services.AnimationConfig.ReduceMotion ? 0.0 : Math.Clamp((height - collapsedH) / 160.0, 0.0, 1.0);

        // Dynamic Shadowing (modulate opacity only; never mutate BlurRadius per frame to avoid render target reallocation)
        double activeShadowOpacity = Math.Clamp(cfg.ShadowOpacity + (1.0 - cfg.ShadowOpacity) * factor * 0.35, 0, 1);

        if (NotchShadowWrapper?.Effect is System.Windows.Media.Effects.DropShadowEffect dse &&
            Math.Abs(dse.Opacity - activeShadowOpacity) > 0.005)
        {
            dse.Opacity = activeShadowOpacity;
        }

        // Dynamic Specular & Fresnel edge highlighting
        double activeSpecular = cfg.Specular + (1.0 - cfg.Specular) * factor * 0.15;
        double activeFresnel = cfg.Fresnel + (1.0 - cfg.Fresnel) * factor * 0.2;

        double activeEdge = Math.Clamp(cfg.EdgeHighlight * (1.0 + factor * 0.5), 0, 1);
        if (UseGpuRefraction)
        {
            ApplyOpticalRimLevels(activeEdge, 0, 0, 0);
            return;
        }
        ApplyOpticalRimLevels(activeEdge, activeSpecular, activeFresnel, cfg.ChromaticAberration);

        double topR = NotchBorder.CornerRadius.TopLeft;
        double bottomR = NotchBorder.CornerRadius.BottomLeft;
        if (Math.Abs(topR - _lastDynamicTopCornerR) > 0.25 ||
            Math.Abs(bottomR - _lastDynamicBottomCornerR) > 0.25)
        {
            _lastDynamicTopCornerR = topR;
            _lastDynamicBottomCornerR = bottomR;
            double activeDistortion = VNotch.Services.AnimationConfig.ReduceMotion ? 0.0 : cfg.Distortion;

            _liquidGlass?.SetParams(new LiquidGlassController.GlassParams
            {
                PowerFactor = cfg.PowerFactor,
                RefractionA = cfg.RefractionA,
                RefractionB = cfg.RefractionB,
                RefractionC = cfg.RefractionC,
                RefractionD = cfg.RefractionD,
                FPower = cfg.FPower,
                Noise = cfg.Noise,
                GlowWeight = cfg.GlowWeight,
                GlowBias = cfg.GlowBias,
                GlowEdge0 = cfg.GlowEdge0,
                GlowEdge1 = cfg.GlowEdge1,
                Refraction = cfg.Refraction,
                EdgeBend = cfg.EdgeBend,
                ChromaticAberration = cfg.ChromaticAberration,
                Distortion = activeDistortion,
                ZRadius = cfg.ZRadius,
                Saturation = cfg.Saturation,
                Brightness = cfg.Brightness,
                BevelMode = cfg.BevelMode,
                EdgeHighlight = cfg.EdgeHighlight,
                Specular = cfg.Specular,
                Fresnel = cfg.Fresnel,
                Variant = cfg.Variant,
                TopCornerRadius = topR,
                BottomCornerRadius = bottomR
            });
        }
    }

}
#pragma warning restore S1144
