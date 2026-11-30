using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Interop;
using VNotch.Services;
using static VNotch.Services.AnimationPrimitives;

namespace VNotch;

public partial class MainWindow
{
    private const string CameraLogTag = "CAMERA";
    private const int HResultInvalidArg = unchecked((int)0x80070057);
    private const double CameraMorphInMs = 380;
    private const double CameraOverlayOutMs = 320;
    private const double CameraOverlayDelayMs = 40;
    private const double CameraPreviewZoomScale = 1.06;
    private const double CameraPreviewBlurRadius = 16.0;
    private const double CameraCornerExpanded = 16.0;
    private const double CameraCornerCompact = 12.0;

    private readonly WebcamCaptureController _camera = new();
    private readonly Dictionary<UIElement, Brush?> _cameraAppearanceMasks = new();

    private bool _cameraPreviewMorphPending;
    private Storyboard? _cameraPreviewExitStoryboard;
    private WriteableBitmap? _cameraWriteableBitmap;
    private byte[] _cpuCameraFrameBuffer = Array.Empty<byte>();
    private int _cameraFrameDispatchPending;
    private bool _pendingCameraPreviewVisualTeardown;
    private volatile D3DImageFramePresenter? _cameraPresenter;
    private volatile int _cameraFallbackToken = -1;

    private bool _isCameraActive => _camera.IsActive;
    private bool IsCameraPreviewLifecycleActive => _camera.IsLifecycleActive;

    private void InitializeCameraController()
    {
        _camera.FrameReady -= OnCameraNativeFrameReady;
        _camera.FrameReady += OnCameraNativeFrameReady;
        _camera.CaptureFailed -= OnCameraCaptureFailed;
        _camera.CaptureFailed += OnCameraCaptureFailed;
    }

    private void DisposeCameraController()
    {
        _camera.FrameReady -= OnCameraNativeFrameReady;
        _camera.CaptureFailed -= OnCameraCaptureFailed;
        DisposeCameraPresenter();
        _camera.Dispose();
    }

    private void OnCameraNativeFrameReady(int generation)
    {
        if (_cleanedUp || !_camera.IsActive || generation != _camera.FadeToken)
        {
            return;
        }

        if (_cameraFallbackToken == generation)
        {
            PresentCpuWebcamFrame(generation, out _, out _);
            return;
        }

        var presenter = _cameraPresenter;
        if (presenter is null || presenter.SessionGeneration != generation)
        {
            CreateCameraPresenterForToken(
                (int)M13Native.DefaultPreviewMaxWidth,
                (int)M13Native.DefaultPreviewMaxHeight,
                generation);
            presenter = _cameraPresenter;
        }

        if (presenter is not null && _cameraFallbackToken != generation)
        {
            presenter.RequestWebcamAcquire(_camera, generation);
            return;
        }

        PresentCpuWebcamFrame(generation, out _, out _);
    }

    private void OnCameraCaptureFailed(int generation, string message)
    {
        if (_cleanedUp || generation != _camera.FadeToken)
        {
            return;
        }

        StopCameraPreviewSafe();
        if (_isCameraView)
        {
            CameraErrorOverlay.Visibility = Visibility.Visible;
        }

        RuntimeLog.Error(CameraLogTag, $"Camera capture failed: {message}");
    }

    private void CreateCameraPresenterForToken(int width, int height, int token)
    {
        try
        {
            if (_cleanedUp || !_camera.IsActive || _camera.FadeToken != token || width <= 0 || height <= 0)
            {
                return;
            }

            nint hwnd = new WindowInteropHelper(this).Handle;
            if (hwnd == 0)
            {
                _cameraFallbackToken = token;
                return;
            }

            DisposeCameraPresenter();
            var next = new D3DImageFramePresenter(Dispatcher, hwnd, width, height, webcam: true);
            try
            {
                next.PrepareResources();
                next.BeginSession(token);
                WireCameraPresenterEvents(next, token);
                _cameraPresenter = next;
                if (next.PresenterHandle is { IsInvalid: false, IsClosed: false } handle)
                {
                    _camera.BindPresenter(handle);
                }
            }
            catch
            {
                next.Dispose();
                throw;
            }
        }
        catch (Exception ex)
        {
            _cameraFallbackToken = token;
            RuntimeLog.Error(CameraLogTag, ex, "Camera surface initialization failed");
        }
    }

    private void WireCameraPresenterEvents(D3DImageFramePresenter presenter, int token)
    {
        presenter.Failed += ex =>
        {
            if (_cameraPresenter != presenter)
            {
                return;
            }

            _cameraFallbackToken = token;
            DisposeCameraPresenter();
            RuntimeLog.Error(CameraLogTag, ex, "Camera surface failed");
        };
        presenter.WebcamResizeRequested += (w, h) =>
        {
            if (_cleanedUp || _cameraPresenter != presenter || !_camera.IsActive || _camera.FadeToken != token)
            {
                return;
            }

            CreateCameraPresenterForToken(w, h, token);
        };
        presenter.WebcamFallbackRequested += (w, h, hr) =>
        {
            if (_cleanedUp || _cameraPresenter != presenter || !_camera.IsActive || _camera.FadeToken != token)
            {
                return;
            }

            HandlePresenterFallback(w, h, hr, token);
        };
        presenter.FramePresented += _ =>
        {
            if (!_camera.IsActive || token != _camera.FadeToken || _cameraPresenter != presenter)
            {
                return;
            }

            if (!ReferenceEquals(CameraPreviewImage.Source, presenter.ImageSource))
            {
                CameraPreviewImage.Source = presenter.ImageSource;
                ApplyAppearanceOpacity();
            }

            if (_cameraPreviewMorphPending)
            {
                AnimateCameraPreviewMorphIn();
            }
        };
    }

    private void HandlePresenterFallback(int width, int height, int hresult, int token)
    {
        bool isSizeMismatch = hresult == HResultInvalidArg && width > 0 && height > 0;
        if (!isSizeMismatch)
        {
            _cameraFallbackToken = token;
            DisposeCameraPresenter();
        }

        PresentCpuWebcamFrame(token, out int acquiredW, out int acquiredH);
        if (isSizeMismatch && acquiredW > 0 && acquiredH > 0)
        {
            CreateCameraPresenterForToken(acquiredW, acquiredH, token);
        }
    }

    private void PresentCpuWebcamFrame(int token, out int width, out int height)
    {
        width = 0;
        height = 0;
        if (!_camera.TryAcquireCpuFrame(ref _cpuCameraFrameBuffer, out M13Native.VnWebcamFramePod frame))
        {
            return;
        }

        width = frame.Width;
        height = frame.Height;
        UpdateWriteableBitmapPreview(_cpuCameraFrameBuffer, frame.Width, frame.Height, token);
    }

    private void DisposeCameraPresenter()
    {
        var presenter = _cameraPresenter;
        _cameraPresenter = null;
        presenter?.Dispose();
    }

    private void ApplyAppearanceOpacity()
    {
        foreach (var (element, originalMask) in _cameraAppearanceMasks)
        {
            element.OpacityMask = originalMask;
        }

        _cameraAppearanceMasks.Clear();

        // Preserve whole-window compositing outside preview playback. The held
        // exit frame stays opaque until its visual teardown clears the source.
        bool hasPreview = CameraPreviewImage.Source != null;
        Opacity = hasPreview ? 1 : _settings.Opacity;
        if (!hasPreview)
        {
            return;
        }

        var mask = new SolidColorBrush(Colors.White) { Opacity = _settings.Opacity };
        mask.Freeze();
        // Apply the mask to sibling branches along the preview's ancestor path.
        // This preserves their animations and descendant masks without dimming
        // any ancestor of the camera or changing its layout and transitions.
        for (DependencyObject branch = CameraContent; branch != NotchContainer;)
        {
            var parent = VisualTreeHelper.GetParent(branch);
            if (parent == null)
            {
                break;
            }

            if (parent is Panel panel)
            {
                foreach (UIElement sibling in panel.Children)
                {
                    if (ReferenceEquals(sibling, branch))
                    {
                        continue;
                    }

                    _cameraAppearanceMasks.Add(sibling, sibling.OpacityMask);
                    sibling.OpacityMask = mask;
                }
            }

            branch = parent;
        }
    }

    private void PrimeCameraPreviewMorphIn()
    {
        CancelCameraPreviewMorphOut();
        _cameraPreviewMorphPending = true;

        CameraPreviewImage.BeginAnimation(OpacityProperty, null);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        CameraPreviewBlur.BeginAnimation(BlurEffect.RadiusProperty, null);
        CameraOverlay.BeginAnimation(OpacityProperty, null);

        CameraPreviewImage.Opacity = 0.0;
        CameraPreviewScale.ScaleX = CameraPreviewZoomScale;
        CameraPreviewScale.ScaleY = CameraPreviewZoomScale;
        CameraPreviewBlur.Radius = _settings.EnableBlurEffects ? CameraPreviewBlurRadius : 0.0;

        CameraOverlay.Visibility = Visibility.Visible;
        CameraOverlay.Opacity = 1.0;
    }

    private void AnimateCameraPreviewMorphIn()
    {
        if (!_cameraPreviewMorphPending)
        {
            return;
        }

        _cameraPreviewMorphPending = false;
        int token = _camera.FadeToken;
        var morphDuration = new Duration(TimeSpan.FromMilliseconds(CameraMorphInMs));
        var overlayDuration = new Duration(TimeSpan.FromMilliseconds(CameraOverlayOutMs));

        var previewFadeIn = MakeAnim(CameraPreviewImage.Opacity, 1.0, morphDuration, _easeExpOut6, null);
        var scaleXIn = MakeAnim(CameraPreviewScale.ScaleX, 1.0, morphDuration, _easeExpOut6, null);
        var scaleYIn = MakeAnim(CameraPreviewScale.ScaleY, 1.0, morphDuration, _easeExpOut6, null);
        var blurClear = MakeAnim(CameraPreviewBlur.Radius, 0.0, morphDuration, _easeExpOut6, null);

        var overlayFadeOut = MakeAnim(
            CameraOverlay.Opacity,
            0.0,
            overlayDuration,
            _easeQuadOut,
            TimeSpan.FromMilliseconds(CameraOverlayDelayMs));
        overlayFadeOut.Completed += (_, _) =>
        {
            if (token != _camera.FadeToken || !_isCameraActive)
            {
                return;
            }

            CameraOverlay.BeginAnimation(OpacityProperty, null);
            CameraOverlay.Visibility = Visibility.Collapsed;
            CameraOverlay.Opacity = 0.0;
        };

        CameraPreviewImage.BeginAnimation(OpacityProperty, previewFadeIn, HandoffBehavior.SnapshotAndReplace);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleXIn, HandoffBehavior.SnapshotAndReplace);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleYIn, HandoffBehavior.SnapshotAndReplace);
        CameraPreviewBlur.BeginAnimation(BlurEffect.RadiusProperty, blurClear, HandoffBehavior.SnapshotAndReplace);
        CameraOverlay.BeginAnimation(OpacityProperty, overlayFadeOut, HandoffBehavior.SnapshotAndReplace);
    }

    private static double ComputeCameraCornerRadius(bool expandedToShelf) =>
        expandedToShelf ? CameraCornerExpanded : CameraCornerCompact;

    private void ApplyCameraCornerRadius(bool expandedToShelf)
    {
        double radius = ComputeCameraCornerRadius(expandedToShelf);
        double w = CameraSection.ActualWidth;
        double h = CameraSection.ActualHeight;
        if (w <= 0 || h <= 0)
        {
            return;
        }

        CameraSection.CornerRadius = new CornerRadius(radius);
        CameraSection.Clip = new RectangleGeometry(new Rect(0, 0, w, h), radius, radius);
    }

    private void ResetCameraSectionLayoutInstant()
    {
        if (!double.IsNaN(CameraSection.Width))
        {
            CameraSection.Width = double.NaN;
        }

        if (!double.IsNaN(CameraSection.Height))
        {
            CameraSection.Height = double.NaN;
        }

        if (CameraSection.Margin != new Thickness(0))
        {
            CameraSection.Margin = new Thickness(0);
        }

        ApplyCameraCornerRadius(true);
        if (!IsCameraPreviewLifecycleActive)
        {
            CameraOverlay.Visibility = Visibility.Visible;
            CameraOverlay.Opacity = 1;
        }
    }

    private void CameraSection_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        if (_isAnimating || !_isCameraView || _camera.IsStarting || _camera.IsStopping)
        {
            return;
        }

        if (!_isCameraActive)
        {
            StartCameraPreview().SafeFireAndForget("CAMERA-START");
        }
        else
        {
            StopCameraPreview().SafeFireAndForget("CAMERA-STOP");
        }
    }

    private void CameraSection_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (CameraContent == null || CameraContent.Visibility != Visibility.Visible || CameraContent.Opacity < 0.01)
        {
            return;
        }

        ApplyCameraCornerRadius(true);
    }

    private async Task StartCameraPreview()
    {
        if ((_camera.IsActive && _camera.HasReader) || _camera.IsStarting)
        {
            return;
        }

        try
        {
            _camera.AttachWindow(new WindowInteropHelper(this).Handle);
            CameraPreviewImage.BeginAnimation(OpacityProperty, null);
            CameraPreviewBlur.BeginAnimation(BlurEffect.RadiusProperty, null);
            PrimeCameraPreviewMorphIn();
            CameraErrorOverlay.Visibility = Visibility.Collapsed;

            string? error = await _camera.StartAsync(_settings.CameraDeviceId, () => _isCameraView);
            if (error != null)
            {
                throw new InvalidOperationException(error);
            }

            if (_isCameraView && _camera.IsActive)
            {
                int token = _camera.FadeToken;
                if (_cameraFallbackToken != token && _cameraPresenter?.SessionGeneration != token)
                {
                    CreateCameraPresenterForToken(
                        (int)M13Native.DefaultPreviewMaxWidth,
                        (int)M13Native.DefaultPreviewMaxHeight,
                        token);
                }
            }
        }
        catch (Exception ex)
        {
            StopCameraPreviewSafe();
            CameraErrorOverlay.Visibility = _isCameraView ? Visibility.Visible : Visibility.Collapsed;
            RuntimeLog.Error(CameraLogTag, ex, "Camera initialization failed");
        }
    }

    private void StopCameraPreviewForViewExit(bool resetLayout = true)
    {
        _pendingCameraPreviewVisualTeardown = false;
        StopCameraPreviewSafe();
        if (resetLayout)
        {
            ResetCameraSectionLayoutInstant();
        }
    }

    private void StopCameraPreviewForViewTransition()
    {
        _pendingCameraPreviewVisualTeardown = true;
        DetachCameraHardwareForExit();
    }

    private void DetachCameraHardwareForExit()
    {
        _cameraPreviewMorphPending = false;
        _cameraPresenter?.SuspendPresentation();
        _cameraWriteableBitmap = null;
        _camera.DetachForSafeStop();
    }

    private void FinalizePendingCameraPreviewTeardown()
    {
        if (!_pendingCameraPreviewVisualTeardown)
        {
            return;
        }

        _pendingCameraPreviewVisualTeardown = false;
        ResetCameraPreviewVisuals(overlayOpacity: 1, overlayVisibility: Visibility.Visible);
        if (CameraContent.Visibility == Visibility.Visible)
        {
            ResetCameraSectionLayoutInstant();
        }
    }

    private void StopCameraPreviewSafe()
    {
        _cameraPreviewMorphPending = false;
        _cameraPresenter?.SuspendPresentation();
        _cameraWriteableBitmap = null;
        _camera.DetachForSafeStop();
        ResetCameraPreviewVisuals(overlayOpacity: 0, overlayVisibility: Visibility.Collapsed);
    }

    private void ResetCameraPreviewVisuals(double overlayOpacity, Visibility overlayVisibility)
    {
        CancelCameraPreviewMorphOut();
        CameraPreviewImage.BeginAnimation(OpacityProperty, null);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        CameraPreviewBlur.BeginAnimation(BlurEffect.RadiusProperty, null);
        CameraOverlay.BeginAnimation(OpacityProperty, null);

        CameraPreviewImage.Opacity = 0;
        CameraPreviewImage.Source = null;
        DisposeCameraPresenter();
        ApplyAppearanceOpacity();
        CameraPreviewScale.ScaleX = CameraPreviewZoomScale;
        CameraPreviewScale.ScaleY = CameraPreviewZoomScale;
        CameraPreviewBlur.Radius = _settings.EnableBlurEffects ? CameraPreviewBlurRadius : 0.0;
        CameraOverlay.Opacity = overlayOpacity;
        CameraOverlay.Visibility = overlayVisibility;
        CameraErrorOverlay.Visibility = Visibility.Collapsed;
    }

    private void OnCameraFrameAvailable(byte[] buffer, int w, int h, int frameToken)
    {
        if (Interlocked.CompareExchange(ref _cameraFrameDispatchPending, 1, 0) != 0)
        {
            return;
        }

        int released = 0;
        void ReleaseFrame()
        {
            if (Interlocked.Exchange(ref released, 1) == 0)
            {
                Volatile.Write(ref _cameraFrameDispatchPending, 0);
            }
        }

        try
        {
            var dispatch = Dispatcher.BeginInvoke(DispatcherPriority.Input, () =>
            {
                try
                {
                    UpdateWriteableBitmapPreview(buffer, w, h, frameToken);
                }
                catch (Exception ex)
                {
                    RuntimeLog.Error(CameraLogTag, ex, "Frame update failed");
                }
                finally
                {
                    ReleaseFrame();
                }
            });
            dispatch.Aborted += (_, _) => ReleaseFrame();
            if (dispatch.Status == DispatcherOperationStatus.Aborted)
            {
                ReleaseFrame();
            }
        }
        catch (Exception ex)
        {
            ReleaseFrame();
            RuntimeLog.Error(CameraLogTag, ex, "Frame dispatch failed");
        }
    }

    private void UpdateWriteableBitmapPreview(byte[] buffer, int w, int h, int frameToken)
    {
        if (!_isCameraActive || frameToken != _camera.FadeToken || w <= 0 || h <= 0 || (long)w * h > buffer.Length / 4)
        {
            return;
        }

        var wbmp = _cameraWriteableBitmap;
        if (wbmp == null || wbmp.PixelWidth != w || wbmp.PixelHeight != h)
        {
            wbmp = new WriteableBitmap(w, h, 96, 96, PixelFormats.Bgra32, null);
            _cameraWriteableBitmap = wbmp;
            CameraPreviewImage.Source = wbmp;
            ApplyAppearanceOpacity();
        }

        wbmp.WritePixels(new Int32Rect(0, 0, w, h), buffer, w * 4, 0);
        if (_cameraPreviewMorphPending)
        {
            AnimateCameraPreviewMorphIn();
        }
    }

    private void AnimateCameraPreviewMorphOut(int fadeToken)
    {
        // Hold the current frame while the storyboard waits for the exit phase.
        double overlayFrom = Math.Clamp(CameraOverlay.Opacity, 0.0, 1.0);
        double previewFrom = Math.Clamp(CameraPreviewImage.Opacity, 0.0, 1.0);
        double scaleXFrom = CameraPreviewScale.ScaleX;
        double scaleYFrom = CameraPreviewScale.ScaleY;
        double blurFrom = CameraPreviewBlur.Radius;

        CancelCameraPreviewMorphOut();
        CameraOverlay.BeginAnimation(OpacityProperty, null);
        CameraPreviewImage.BeginAnimation(OpacityProperty, null);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        CameraPreviewScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        CameraPreviewBlur.BeginAnimation(BlurEffect.RadiusProperty, null);

        CameraOverlay.Opacity = overlayFrom;
        CameraPreviewImage.Opacity = previewFrom;
        CameraPreviewScale.ScaleX = scaleXFrom;
        CameraPreviewScale.ScaleY = scaleYFrom;
        CameraPreviewBlur.Radius = blurFrom;
        CameraOverlay.Visibility = Visibility.Visible;
        CameraErrorOverlay.Visibility = Visibility.Collapsed;

        if (AnimationConfig.ReduceMotion)
        {
            CompleteCameraPreviewMorphOut(fadeToken);
            return;
        }

        var storyboard = WithFps(((Storyboard)FindResource("CameraPreviewExit")).Clone());
        foreach (DoubleAnimation animation in storyboard.Children.OfType<DoubleAnimation>())
        {
            if (Storyboard.GetTargetName(animation) == nameof(CameraPreviewBlur))
            {
                animation.To = _settings.EnableBlurEffects ? CameraPreviewBlurRadius : 0.0;
            }
        }

        storyboard.Completed += (_, _) =>
        {
            if (ReferenceEquals(_cameraPreviewExitStoryboard, storyboard))
            {
                CompleteCameraPreviewMorphOut(fadeToken);
            }
        };
        _cameraPreviewExitStoryboard = storyboard;
        storyboard.Begin(this, HandoffBehavior.SnapshotAndReplace, isControllable: true);
    }

    private void CompleteCameraPreviewMorphOut(int fadeToken)
    {
        if (fadeToken != _camera.FadeToken || _isCameraActive)
        {
            return;
        }

        CancelCameraPreviewMorphOut();
        CameraPreviewImage.Opacity = 0;
        CameraPreviewScale.ScaleX = CameraPreviewZoomScale;
        CameraPreviewScale.ScaleY = CameraPreviewZoomScale;
        CameraPreviewBlur.Radius = _settings.EnableBlurEffects ? CameraPreviewBlurRadius : 0.0;
        CameraOverlay.Opacity = 1;
        CameraPreviewImage.Source = null;
        DisposeCameraPresenter();
        ApplyAppearanceOpacity();
        _cameraWriteableBitmap = null;
    }

    private void CancelCameraPreviewMorphOut()
    {
        _cameraPreviewExitStoryboard?.Remove(this);
        _cameraPreviewExitStoryboard = null;
    }

    private async Task StopCameraPreview()
    {
        if (!_camera.TryBeginGracefulStop(out int fadeToken))
        {
            return;
        }

        try
        {
            _cameraPreviewMorphPending = false;
            _cameraWriteableBitmap = null;
            _cameraPresenter?.SuspendPresentation();
            AnimateCameraPreviewMorphOut(fadeToken);
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(CameraLogTag, ex, "StopCameraPreview failed");
            StopCameraPreviewSafe();
        }
        finally
        {
            await _camera.WaitGracefulStopAsync(fadeToken);
        }
    }
}
