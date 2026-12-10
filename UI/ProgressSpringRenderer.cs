using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Interop;

namespace VNotch.Services;

/// <summary>
/// Frame scheduling for the progress bar spring. The integration step and its tuning live in
/// Rust vnotch-core; this class owns the Rendering hook and applies the ratio.
/// </summary>
internal sealed partial class ProgressSpringRenderer
{
    [StructLayout(LayoutKind.Sequential)]
    private struct VnProgressSpringStateV2
    {
        public double DisplayRatio;
        public double TargetRatio;
        public double SpringTargetRatio;
        public double Velocity;
        public double PlaybackRate;
        public double ElapsedMs;
        public int SettleFrames;
        public int Pad0;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_progress_spring_step_v2(
        ref VnProgressSpringStateV2 state,
        double targetRatio,
        double dt,
        out byte active);

    private VnProgressSpringStateV2 _state;

    #region Collaborators & state

    private readonly Action<double> _applyRatio;
    private readonly Func<bool> _shouldRender;
    private readonly Func<double> _getPlaybackRate;

    private readonly Stopwatch _stopwatch = new();
    private AnimationFrameClock _frameClock;

    private bool _hooked;
    private bool _active;

    #endregion

    public ProgressSpringRenderer(
        Action<double> applyRatio,
        Func<bool> shouldRender,
        Func<double> getPlaybackRate)
    {
        _applyRatio = applyRatio ?? throw new ArgumentNullException(nameof(applyRatio));
        _shouldRender = shouldRender ?? throw new ArgumentNullException(nameof(shouldRender));
        _getPlaybackRate = getPlaybackRate ?? throw new ArgumentNullException(nameof(getPlaybackRate));
    }

    #region Public state

    public bool IsActive => _active;

    public bool IsHooked => _hooked;

    public double DisplayRatio { get => _state.DisplayRatio; set => _state.DisplayRatio = value; }

    public double TargetRatio { get => _state.TargetRatio; set => _state.TargetRatio = value; }

    public double SpringTargetRatio { get => _state.SpringTargetRatio; set => _state.SpringTargetRatio = value; }

    public double Velocity { get => _state.Velocity; set => _state.Velocity = value; }

    public int SettleFrames { get => _state.SettleFrames; set => _state.SettleFrames = value; }

    #endregion

    #region Public API
    public void Start()
    {
        _active = true;
        _stopwatch.Restart();
        Hook();
    }
    public void Stop()
    {
        _active = false;
        SettleFrames = 0;
        Velocity = 0;
        Unhook();
    }
    public void Hook()
    {
        if (_hooked) return;
        _hooked = true;
        _frameClock.Reset(Stopwatch.GetTimestamp());

        CompositionTarget.Rendering += OnRendering;
    }
    public void Unhook()
    {
        if (!_hooked) return;
        _hooked = false;
        _stopwatch.Stop();

        CompositionTarget.Rendering -= OnRendering;
    }

    #endregion

    #region Render loop

    private void OnRendering(object? sender, EventArgs e)
    {
        if (!_active)
        {
            Stop();
            return;
        }

        if (!_shouldRender())
        {
            DisplayRatio = TargetRatio;
            Stop();
            return;
        }

        // WPF may raise Rendering more than once per presentation. Keep the
        // deadline's remainder instead of rounding the target to a display divisor.
        double seconds;
        bool advance = e is RenderingEventArgs frame
            ? _frameClock.TryAdvance(frame.RenderingTime, AnimationConfig.TargetFps, out seconds)
            : _frameClock.TryAdvance(Stopwatch.GetTimestamp(), AnimationConfig.TargetFps, out seconds);
        if (advance) RenderFrame(seconds);
    }

    private void RenderFrame(double frameSeconds)
    {
        _state.PlaybackRate = _getPlaybackRate();
        _state.ElapsedMs = _stopwatch.Elapsed.TotalMilliseconds;
        if (vn_progress_spring_step_v2(ref _state, _state.TargetRatio, frameSeconds, out byte active) != 0)
        {
            Stop();
            return;
        }

        if (active == 0)
        {
            _active = false;
            Unhook();
        }

        _applyRatio(_state.DisplayRatio);
    }
    #endregion
}
