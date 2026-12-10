using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;
using VNotch.Interop;
using VNotch.Services;

namespace VNotch.Controls;

/// <summary>
/// Telegram-style high-density spoiler dust overlay ("bụi bay mờ").
/// Uses a zero-allocation struct particle engine, R2 quasirandom stratified spawning,
/// pre-frozen alpha brush LUTs (zero PushOpacity/Pop overhead), and a shared static
/// frame coordinator with adaptive frame pacing.
/// </summary>
public sealed partial class DustParticleOverlay : FrameworkElement
{
    public static readonly DependencyProperty IsActiveProperty = DependencyProperty.Register(
        nameof(IsActive), typeof(bool), typeof(DustParticleOverlay),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsMeasure | FrameworkPropertyMetadataOptions.AffectsRender, OnIsActiveChanged));

    public static readonly DependencyProperty IsDissolvedProperty = DependencyProperty.Register(
        nameof(IsDissolved), typeof(bool), typeof(DustParticleOverlay),
        new FrameworkPropertyMetadata(false, FrameworkPropertyMetadataOptions.AffectsRender, OnIsDissolvedChanged));

    public static readonly RoutedEvent DissolveRequestedEvent = EventManager.RegisterRoutedEvent(
        nameof(DissolveRequested), RoutingStrategy.Bubble, typeof(RoutedEventHandler), typeof(DustParticleOverlay));

    public bool IsActive { get => (bool)GetValue(IsActiveProperty); set => SetValue(IsActiveProperty, value); }
    public bool IsDissolved { get => (bool)GetValue(IsDissolvedProperty); set => SetValue(IsDissolvedProperty, value); }

    public event RoutedEventHandler DissolveRequested
    {
        add => AddHandler(DissolveRequestedEvent, value);
        remove => RemoveHandler(DissolveRequestedEvent, value);
    }

    private const int MaxParticles = 180;
    private const double MaskedBlurRadius = 12.0;
    private const double DissolveDurationMs = 360.0;
    private const double ReformDurationMs = 240.0;
    private const int IdleTargetFps = 45;

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustParticleV2
    {
        public float X;
        public float Y;
        public float Vx;
        public float Vy;
        public float BaseRadius;
        public float Radius;
        public float PeakAlpha;
        public float Alpha;
        public float Life;      // 0..1 normalized lifecycle progress
        public float LifeSpeed; // 1 / lifetimeSeconds
        public float TwinklePhase;
        public byte TintIndex;
        private byte _pad0;
        private byte _pad1;
        private byte _pad2;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustInitRequest
    {
        public double Width;
        public double Height;
        public uint RngState;
        public int R2Sequence;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustStepRequest
    {
        public double Width;
        public double Height;
        public double Dt;
        public double Speed;
        public double Opacity;
        public double BurstX;
        public double BurstY;
        public float BurstStrength;
        public uint RngState;
        public int R2Sequence;
        public ushort Flags;
        public byte IsDissolving;
        private byte _reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnDustRasterizeRequest
    {
        public nint PixelBuffer;
        public int PixelWidth;
        public int PixelHeight;
        public int StridePixels;
        public float DpiScale;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_dust_init_v2(
        ref VnDustInitRequest ioReq,
        Span<VnDustParticleV2> particles,
        int count,
        out int outActive);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_dust_step_frame_v2(
        ref VnDustStepRequest ioReq,
        Span<VnDustParticleV2> particles,
        int count,
        out int outActive);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_dust_rasterize_pbgra32_v2(
        in VnDustRasterizeRequest req,
        ReadOnlySpan<VnDustParticleV2> particles,
        int count);

    private VnDustParticleV2[] _particles = [];
    private WriteableBitmap? _surfaceBitmap;
    private int _activeCount;
    private uint _rngState;
    private int _r2SequenceIndex;
    private bool _particlesInitialized;
    private bool _isDissolving;
    private bool _isReforming;
    private long _transitionStartMs;
    private long _lastStepMs;
    private AnimationFrameClock _simulationFrameClock;

    private double _reformProgress = 1.0;
    private int _blurAnimVersion;

    public DustParticleOverlay()
    {
        Cursor = Cursors.Hand;
        IsHitTestVisible = false;
        Visibility = Visibility.Collapsed;
        _rngState = (uint)(RuntimeHelpers.GetHashCode(this) ^ Environment.TickCount) | 1u;

        Loaded += OnLifecycleStateChanged;
        Unloaded += OnUnloaded;
        IsVisibleChanged += OnIsVisibleChanged;
        DataContextChanged += OnDataContextChanged;
    }

    // Return zero desired size so the sibling TextBlock strictly dictates the container's
    // width and height when HorizontalAlignment="Left", preventing the dust cloud from
    // exceeding the exact rendered length of the secret.
    protected override Size MeasureOverride(Size availableSize)
    {
        return default;
    }

    protected override void OnVisualParentChanged(DependencyObject oldParent)
    {
        base.OnVisualParentChanged(oldParent);
        if (IsActive)
        {
            ResetSiblingBlur(IsDissolved ? 0.0 : MaskedBlurRadius);
        }
    }

    private void OnDataContextChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        _isDissolving = false;
        _isReforming = false;

        _reformProgress = 1.0;
        _particlesInitialized = false;
        if (IsActive)
        {
            if (ActualWidth > 4 && ActualHeight > 4)
            {
                InitParticles(ActualWidth, ActualHeight);
            }
            ResetSiblingBlur(IsDissolved ? 0.0 : MaskedBlurRadius);
        }
        else
        {
            ResetSiblingBlur(0.0);
        }
        IsHitTestVisible = IsActive && !IsDissolved;
        UpdateRenderingState();
        InvalidateVisual();
    }

    private void OnLifecycleStateChanged(object sender, RoutedEventArgs e)
    {
        TrackViewport();
        if (IsActive && !_isDissolving)
        {
            ResetSiblingBlur(IsDissolved ? 0.0 : MaskedBlurRadius);
        }
        UpdateRenderingState();
    }

    private void OnUnloaded(object sender, RoutedEventArgs e)
    {
        StopTrackingViewport();
        StopRendering();
        _surfaceBitmap = null;
    }

    private void OnIsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e)
    {
        UpdateRenderingState();
    }

    private static void OnIsActiveChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not DustParticleOverlay overlay) return;

        bool active = (bool)e.NewValue;
        overlay._isReforming = false;
        if (!active)
        {
            overlay._isDissolving = false;
            overlay._surfaceBitmap = null;
            overlay.ResetSiblingBlur(0.0);
        }
        else
        {
            overlay.ResetSiblingBlur(overlay.IsDissolved ? 0.0 : MaskedBlurRadius);
        }

        overlay.Visibility = active ? Visibility.Visible : Visibility.Collapsed;
        overlay.IsHitTestVisible = active && !overlay.IsDissolved;
        overlay.UpdateRenderingState();
    }

    private static void OnIsDissolvedChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
    {
        if (d is not DustParticleOverlay overlay) return;

        bool dissolved = (bool)e.NewValue;
        overlay.IsHitTestVisible = overlay.IsActive && !dissolved;
        if (!overlay.IsActive)
        {
            overlay._isDissolving = false;
            overlay._isReforming = false;
            overlay.StopRendering();
            overlay.ResetSiblingBlur(0.0);
            return;
        }

        if (dissolved && !overlay._isDissolving)
        {
            overlay.Dissolve();
        }
        else if (!dissolved)
        {
            overlay.Reform();
        }
    }

    protected override void OnRenderSizeChanged(SizeChangedInfo sizeInfo)
    {
        base.OnRenderSizeChanged(sizeInfo);
        if (!_isDissolving && sizeInfo.NewSize.Width > 4 && sizeInfo.NewSize.Height > 4)
        {
            InitParticles(sizeInfo.NewSize.Width, sizeInfo.NewSize.Height);
        }
    }

    private void InitParticles(double width, double height)
    {
        if (_particles.Length == 0)
            _particles = new VnDustParticleV2[MaxParticles];

        var req = new VnDustInitRequest
        {
            Width = width,
            Height = height,
            RngState = _rngState,
            R2Sequence = _r2SequenceIndex
        };
        if (vn_dust_init_v2(ref req, _particles, _particles.Length, out _activeCount) == (int)NativeStatus.Ok)
        {
            _rngState = req.RngState;
            _r2SequenceIndex = req.R2Sequence;
            _particlesInitialized = true;
        }
    }

    private void StepParticles(
        double width,
        double height,
        double dt,
        double opacity,
        bool isDissolving,
        bool applyBurst = false,
        double burstX = 0.0,
        double burstY = 0.0)
    {
        if (_activeCount <= 0) return;

        var req = new VnDustStepRequest
        {
            Width = width,
            Height = height,
            Dt = dt,
            Speed = 1.0,
            Opacity = opacity,
            BurstX = burstX,
            BurstY = burstY,
            BurstStrength = applyBurst ? 1.0f : 0.0f,
            RngState = _rngState,
            R2Sequence = _r2SequenceIndex,
            Flags = applyBurst ? (ushort)1 : (ushort)0,
            IsDissolving = isDissolving ? (byte)1 : (byte)0
        };
        if (vn_dust_step_frame_v2(ref req, _particles.AsSpan(0, _activeCount), _activeCount, out _) == (int)NativeStatus.Ok)
        {
            _rngState = req.RngState;
            _r2SequenceIndex = req.R2Sequence;
        }
    }

    private void UpdateRenderingState()
    {
        bool shouldAnimate = IsActive && IsLoaded && IsVisible &&
                             (_inViewport || _isDissolving || _isReforming) &&
                             (!IsDissolved || _isDissolving) &&
                             (!AnimationConfig.ReduceMotion || _isDissolving || _isReforming);

        if (shouldAnimate)
            StartRendering();
        else
            StopRendering();
    }

    private void StartRendering()
    {
        ResetFramePacing(Environment.TickCount64);
        FrameCoordinator.Register(this);
    }

    internal void ResetFramePacing(long nowMs)
    {
        _lastStepMs = nowMs;
        _simulationFrameClock.Reset(ToFrameTicks(nowMs));
    }

    private static long ToFrameTicks(long milliseconds) =>
        (long)Math.Round(milliseconds * (System.Diagnostics.Stopwatch.Frequency / 1000.0));

    internal bool TryAdvanceSimulation(long nowMs, bool isTransitioning, out float dt, TimeSpan? renderingTime = null)
    {
        int targetFps = isTransitioning ? AnimationConfig.TargetFps : Math.Min(IdleTargetFps, AnimationConfig.TargetFps);
        dt = 0;
        bool advance = renderingTime.HasValue
            ? _simulationFrameClock.TryAdvance(renderingTime.Value, targetFps, out _)
            : _simulationFrameClock.TryAdvance(ToFrameTicks(nowMs), targetFps, out _);
        if (!advance) return false;
        dt = (float)Math.Clamp((nowMs - _lastStepMs) * 0.001, 0.001, 0.050);
        _lastStepMs = nowMs;
        return true;
    }

    private void StopRendering()
    {
        FrameCoordinator.Unregister(this);
    }

    internal void OnCoordinatorTick(long nowMs, TimeSpan? renderingTime = null)
    {
        if (!IsActive || !IsLoaded || !IsVisible)
        {
            StopRendering();
            return;
        }

        bool isTransitioning = _isDissolving || _isReforming;
        if (!TryAdvanceSimulation(nowMs, isTransitioning, out float dt, renderingTime)) return;

        double w = Math.Max(12.0, ActualWidth);
        double h = Math.Max(14.0, ActualHeight);
        if (!_particlesInitialized)
        {
            InitParticles(w, h);
        }

        if (_isDissolving)
        {
            double progress = Math.Clamp((nowMs - _transitionStartMs) / DissolveDurationMs, 0.0, 1.0);
            StepParticles(w, h, dt, opacity: 1.0 - progress, isDissolving: true);

            InvalidateVisual();

            if (progress >= 1.0)
            {
                _isDissolving = false;
                _surfaceBitmap = null;
                SetCurrentValue(IsDissolvedProperty, true);
                IsHitTestVisible = false;
                StopRendering();
                InvalidateVisual();
            }
            return;
        }

        if (_isReforming)
        {
            double progress = Math.Clamp((nowMs - _transitionStartMs) / ReformDurationMs, 0.0, 1.0);
            _reformProgress = 1.0 - Math.Pow(1.0 - progress, 3.0);
            if (progress >= 1.0)
            {
                _isReforming = false;
                _reformProgress = 1.0;
                if (AnimationConfig.ReduceMotion)
                {
                    StopRendering();
                }
            }
        }

        if (!IsDissolved)
        {
            StepParticles(w, h, dt, opacity: _reformProgress, isDissolving: false);

            InvalidateVisual();
        }
        else
        {
            StopRendering();
        }
    }

    public void Dissolve(Point? clickPoint = null)
    {
        if (_isDissolving) return;
        if (!IsLoaded || AnimationConfig.ReduceMotion)
        {
            _isDissolving = false;
            _isReforming = false;
            StopRendering();
            ResetSiblingBlur(0.0);
            InvalidateVisual();
            return;
        }
        _isDissolving = true;
        _isReforming = false;
        _transitionStartMs = Environment.TickCount64;
        _lastStepMs = _transitionStartMs;

        double w = Math.Max(12.0, ActualWidth);
        double h = Math.Max(14.0, ActualHeight);
        if (!_particlesInitialized)
        {
            InitParticles(w, h);
        }

        double originX = clickPoint?.X ?? (w * 0.5);
        double originY = clickPoint?.Y ?? (h * 0.5);
        StepParticles(w, h, dt: 0.0, opacity: 1.0, isDissolving: true, applyBurst: true, burstX: originX, burstY: originY);

        AnimateBlur(fromRadius: MaskedBlurRadius, toRadius: 0.0);
        StartRendering();
    }

    public void Reform()
    {
        _isDissolving = false;

        _isReforming = true;
        _reformProgress = 0.0;
        _transitionStartMs = Environment.TickCount64;
        _lastStepMs = _transitionStartMs;

        InitParticles(ActualWidth, ActualHeight);
        if (!IsActive)
        {
            _isReforming = false;
            _reformProgress = 1.0;
            IsHitTestVisible = false;
            ResetSiblingBlur(0.0);
            UpdateRenderingState();
            InvalidateVisual();
            return;
        }

        if (!IsLoaded || AnimationConfig.ReduceMotion)
        {
            _isReforming = false;
            _reformProgress = 1.0;
            ResetSiblingBlur(MaskedBlurRadius);
        }
        else
        {
            AnimateBlur(fromRadius: 0.0, toRadius: MaskedBlurRadius);
        }

        IsHitTestVisible = !IsDissolved;
        UpdateRenderingState();
        InvalidateVisual();
    }

    private TextBlock? FindSiblingTextBlock()
    {
        if (Parent is not Grid grid) return null;
        for (int i = 0; i < grid.Children.Count; i++)
        {
            if (grid.Children[i] is TextBlock tb)
            {
                return tb;
            }
        }
        return null;
    }

    private (FrameworkElement? Target, bool HideWhenMasked, double BlurScale) FindMaskTarget()
    {
        var textBlock = FindSiblingTextBlock();
        if (textBlock != null && textBlock.Visibility == Visibility.Visible)
        {
            return (textBlock, true, 1.0);
        }

        // Sensitive Image/File cards collapse CardPreviewText; locate the card's image or file host
        // inside CardContentGrid so the underlying sensitive visual is blurred while masked.
        DependencyObject? current = this;
        while (current != null)
        {
            if (current is Grid contentGrid && contentGrid.Name == "CardContentGrid")
            {
                FrameworkElement? imageHost = null;
                FrameworkElement? fileHost = null;
                for (int i = 0; i < contentGrid.Children.Count; i++)
                {
                    if (contentGrid.Children[i] is FrameworkElement fe)
                    {
                        if (fe.Name == "CardImageHost" && fe.Visibility == Visibility.Visible) imageHost = fe;
                        else if (fe.Name == "CardFileHost" && fe.Visibility == Visibility.Visible) fileHost = fe;
                    }
                }
                if (imageHost != null) return (imageHost, false, 1.5);
                if (fileHost != null) return (fileHost, true, 1.0);
                break;
            }
            current = VisualTreeHelper.GetParent(current);
        }

        return textBlock != null ? (textBlock, true, 1.0) : (null, true, 1.0);
    }

    private void ResetSiblingBlur(double targetRadius)
    {
        ++_blurAnimVersion;
        var (target, hideWhenMasked, blurScale) = FindMaskTarget();
        if (target == null) return;

        double scaledRadius = targetRadius * blurScale;
        if (scaledRadius <= 0.01)
        {
            if (target.Effect is BlurEffect existingBlur)
            {
                existingBlur.BeginAnimation(BlurEffect.RadiusProperty, null);
                existingBlur.SetCurrentValue(BlurEffect.RadiusProperty, 0.0);
                if (BindingOperations.GetBinding(existingBlur, BlurEffect.RadiusProperty) == null)
                {
                    target.ClearValue(EffectProperty);
                }
            }
            else
            {
                target.ClearValue(EffectProperty);
            }
        }
        else
        {
            if (target.Effect is not BlurEffect blur)
            {
                target.Effect = blur = new BlurEffect { RenderingBias = RenderingBias.Performance };
            }
            blur.BeginAnimation(BlurEffect.RadiusProperty, null);
            blur.SetCurrentValue(BlurEffect.RadiusProperty, scaledRadius);
        }

        if (hideWhenMasked)
        {
            // Hide the underlying bullet mask while covered by spoiler dust so it doesn't
            // cast a bright white blurred blob on the left side under the particles.
            double targetOpacity = targetRadius > 0.01 ? 0.0 : 1.0;
            target.BeginAnimation(OpacityProperty, null);
            target.SetCurrentValue(OpacityProperty, targetOpacity);
        }
    }

    private void AnimateBlur(double fromRadius, double toRadius)
    {
        var (target, hideWhenMasked, blurScale) = FindMaskTarget();
        if (target == null) return;

        double scaledFrom = fromRadius * blurScale;
        double scaledTo = toRadius * blurScale;

        if (!IsLoaded || AnimationConfig.ReduceMotion)
        {
            ResetSiblingBlur(toRadius);
            return;
        }

        int version = ++_blurAnimVersion;
        if (target.Effect is not BlurEffect blur)
        {
            target.Effect = blur = new BlurEffect { RenderingBias = RenderingBias.Performance };
        }

        blur.BeginAnimation(BlurEffect.RadiusProperty, null);
        blur.SetCurrentValue(BlurEffect.RadiusProperty, scaledTo);

        var duration = TimeSpan.FromMilliseconds(300);
        var blurAnim = new DoubleAnimation(scaledFrom, scaledTo, duration)
        {
            EasingFunction = TrayMotion.EaseOut,
            FillBehavior = FillBehavior.Stop
        };
        if (scaledTo <= 0.01)
        {
            blurAnim.Completed += (_, _) =>
            {
                if (_blurAnimVersion == version && (!IsActive || IsDissolved) &&
                    target.Effect is BlurEffect existingBlur &&
                    BindingOperations.GetBinding(existingBlur, BlurEffect.RadiusProperty) == null)
                {
                    target.ClearValue(EffectProperty);
                }
            };
        }

        Timeline.SetDesiredFrameRate(blurAnim, AnimationConfig.TargetFps);
        blur.BeginAnimation(BlurEffect.RadiusProperty, blurAnim);

        if (hideWhenMasked)
        {
            double fromOpacity = toRadius > 0.01 ? 1.0 : 0.0;
            double toOpacity = toRadius > 0.01 ? 0.0 : 1.0;
            target.BeginAnimation(OpacityProperty, null);
            target.SetCurrentValue(OpacityProperty, toOpacity);

            var opacityAnim = new DoubleAnimation(fromOpacity, toOpacity, duration)
            {
                EasingFunction = TrayMotion.EaseOut,
                FillBehavior = FillBehavior.Stop
            };
            Timeline.SetDesiredFrameRate(opacityAnim, AnimationConfig.TargetFps);
            target.BeginAnimation(OpacityProperty, opacityAnim);
        }
    }

    protected override void OnPreviewMouseLeftButtonDown(MouseButtonEventArgs e)
    {
        if (IsActive && !IsDissolved)
        {
            e.Handled = true;
            RaiseEvent(new RoutedEventArgs(DissolveRequestedEvent, this));
        }
        base.OnPreviewMouseLeftButtonDown(e);
    }

    protected override void OnRender(DrawingContext drawingContext)
    {
        base.OnRender(drawingContext);
        if (!IsActive || !_inViewport || (IsDissolved && !_isDissolving) || ActualWidth <= 0 || ActualHeight <= 0) return;

        if (!_particlesInitialized)
        {
            InitParticles(ActualWidth, ActualHeight);
        }

        // Transparent hit-test surface across the entire spoiler area so clicking between
        // fine dust motes still triggers Dissolve reliably.
        if (!_isDissolving)
        {
            drawingContext.DrawRectangle(Brushes.Transparent, null, new Rect(0, 0, ActualWidth, ActualHeight));
        }

        if (_activeCount <= 0) return;

        DpiScale dpi = VisualTreeHelper.GetDpi(this);
        double scale = double.IsFinite(dpi.DpiScaleX) && dpi.DpiScaleX > 0
            ? Math.Clamp(dpi.DpiScaleX, 1.0, 3.0)
            : 1.0;
        int pxW = Math.Max(1, (int)Math.Round(ActualWidth * scale));
        int pxH = Math.Max(1, (int)Math.Round(ActualHeight * scale));
        double targetDpi = 96.0 * scale;
        if (_surfaceBitmap == null || _surfaceBitmap.PixelWidth != pxW || _surfaceBitmap.PixelHeight != pxH)
        {
            _surfaceBitmap = new WriteableBitmap(pxW, pxH, targetDpi, targetDpi, PixelFormats.Pbgra32, null);
        }

        _surfaceBitmap.Lock();
        try
        {
            var req = new VnDustRasterizeRequest
            {
                PixelBuffer = _surfaceBitmap.BackBuffer,
                PixelWidth = pxW,
                PixelHeight = pxH,
                StridePixels = _surfaceBitmap.BackBufferStride / 4,
                DpiScale = (float)scale,
            };
            _ = vn_dust_rasterize_pbgra32_v2(in req, _particles.AsSpan(0, _activeCount), _activeCount);
            _surfaceBitmap.AddDirtyRect(new Int32Rect(0, 0, pxW, pxH));
        }
        finally
        {
            _surfaceBitmap.Unlock();
        }

        drawingContext.DrawImage(_surfaceBitmap, new Rect(0, 0, ActualWidth, ActualHeight));
    }

    /// <summary>
    /// Shared static render coordinator so multiple visible spoiler overlays share a single
    /// CompositionTarget.Rendering subscription.
    /// </summary>
    private static class FrameCoordinator
    {
        private static readonly List<DustParticleOverlay> ActiveOverlays = new(4);
        private static bool _isSubscribed;

        public static void Register(DustParticleOverlay overlay)
        {
            if (!ActiveOverlays.Contains(overlay))
            {
                ActiveOverlays.Add(overlay);
            }

            if (!_isSubscribed && ActiveOverlays.Count > 0)
            {
                CompositionTarget.Rendering += OnCompositionTargetRendering;
                _isSubscribed = true;
            }
        }

        public static void Unregister(DustParticleOverlay overlay)
        {
            ActiveOverlays.Remove(overlay);
            if (_isSubscribed && ActiveOverlays.Count == 0)
            {
                CompositionTarget.Rendering -= OnCompositionTargetRendering;
                _isSubscribed = false;
            }
        }

        private static void OnCompositionTargetRendering(object? sender, EventArgs e)
        {
            if (ActiveOverlays.Count == 0)
            {
                CompositionTarget.Rendering -= OnCompositionTargetRendering;
                _isSubscribed = false;
                return;
            }

            long now = Environment.TickCount64;
            TimeSpan? renderingTime = (e as RenderingEventArgs)?.RenderingTime;
            for (int i = ActiveOverlays.Count - 1; i >= 0; i--)
            {
                if (i < ActiveOverlays.Count)
                {
                    ActiveOverlays[i].OnCoordinatorTick(now, renderingTime);
                }
            }
        }
    }
}
