using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using Microsoft.Extensions.DependencyInjection;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Services;
using VNotch.Tests.Fakes;
using Xunit;

namespace VNotch.Tests;

[Collection("Localization")]
public sealed class MainWindowCameraPresentationTests
{
    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.NonPublic;

    [Fact]
    public void CameraIsASeparateViewAndDoesNotOpenTheDeviceByDefault() => SharedStaTestRunner.Run(() =>
    {
        using var fixture = CreateFixture(false);
        var window = fixture.Window;
        Assert.True(window.CameraContent.IsAncestorOf(window.CameraSection));
        Assert.False(window.SecondaryContent.IsAncestorOf(window.CameraSection));
        Assert.False(Field<WebcamCaptureController>(window, "_camera").IsLifecycleActive);
        Assert.NotNull(window.ClipboardTrayView);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void SyntheticFramesMatchResolutionAndDiscardStaleTokens(bool blur) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(blur);
        var window = fixture.Window;
        Set(window, "_isCameraView", true);
        var camera = Field<WebcamCaptureController>(window, "_camera");
        // Simulate the presentation state after capture starts; no device is opened.
        camera.SetTestActiveOverride(true);
        Invoke(window, "PrimeCameraPreviewMorphIn");
        byte[] firstPixels = Pixels(4, 3, 70);
        Invoke(window, "UpdateWriteableBitmapPreview", firstPixels, 4, 3, camera.FadeToken);
        var first = Assert.IsType<WriteableBitmap>(window.CameraPreviewImage.Source);
        Assert.Equal(4, first.PixelWidth);
        Assert.Equal(firstPixels, CopyPixels(first));
        await WpfFrameWaiter.UntilAsync(() => window.CameraOverlay.Visibility == Visibility.Collapsed, "camera preview appeared", ct);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.CameraPreviewImage.Opacity - 1) < 1e-6, "camera preview morph settled", ct);
        Assert.Equal(1, window.CameraPreviewImage.Opacity, 5);
        Assert.Equal(0, window.CameraPreviewBlur.Radius);
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(2, 2, 42), 2, 2, camera.FadeToken);
        var smaller = Assert.IsType<WriteableBitmap>(window.CameraPreviewImage.Source);
        Assert.Equal((2, 2), (smaller.PixelWidth, smaller.PixelHeight));
        Assert.Equal(Pixels(2, 2, 42), CopyPixels(smaller));
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(2, 2, 44), 2, 2, camera.FadeToken);
        Assert.Same(smaller, window.CameraPreviewImage.Source);
        Assert.Equal(Pixels(2, 2, 44), CopyPixels(smaller));
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(5, 2, 13), 5, 2, camera.FadeToken);
        var grown = Assert.IsType<WriteableBitmap>(window.CameraPreviewImage.Source);
        Assert.NotSame(first, grown);
        Assert.Equal(5, grown.PixelWidth);
        Assert.Equal(2, grown.PixelHeight);
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(5, 3, 88), 5, 3, camera.FadeToken - 1);
        Assert.Equal(13, CopyPixels(grown)[0]);
        Invoke(window, "UpdateWriteableBitmapPreview", Array.Empty<byte>(), 1, 1, camera.FadeToken);
        Assert.Same(grown, window.CameraPreviewImage.Source);
        await (Task)Invoke(window, "StopCameraPreview")!;
        await WpfFrameWaiter.UntilAsync(() => window.CameraPreviewImage.Source == null, "preview stopped", ct);
        Assert.False(camera.IsLifecycleActive);
        Assert.Equal(1.06, window.CameraPreviewScale.ScaleX);
        Assert.Equal(blur ? 16 : 0, window.CameraPreviewBlur.Radius);
        Invoke(window, "StopCameraPreviewForViewExit", true);
        Assert.Equal(Visibility.Visible, window.CameraOverlay.Visibility);
        Invoke(window, "StopCameraPreviewForViewExit", false);
        Assert.Equal(Visibility.Collapsed, window.CameraOverlay.Visibility);
    });

    [Fact]
    public void CameraPreviewExitTransitionDefersVisualTeardownAndRestoresCleanlyOnCompletion() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(false);
        var window = fixture.Window;
        Set(window, "_isCameraView", true);
        var camera = Field<WebcamCaptureController>(window, "_camera");

        camera.SetTestActiveOverride(true);
        Invoke(window, "PrimeCameraPreviewMorphIn");
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(4, 3, 55), 4, 3, camera.FadeToken);
        Assert.NotNull(window.CameraPreviewImage.Source);
        Assert.True(camera.IsLifecycleActive);

        // When switching views away from camera, transition begins:
        Invoke(window, "StopCameraPreviewForViewTransition");
        // Hardware is stopped immediately:
        Assert.False(camera.IsLifecycleActive);
        // But preview bitmap remains frozen for the exit crossfade:
        Assert.NotNull(window.CameraPreviewImage.Source);
        Assert.True(Field<bool>(window, "_pendingCameraPreviewVisualTeardown"));

        // On transition completion:
        Invoke(window, "FinalizePendingCameraPreviewTeardown");
        Assert.False(Field<bool>(window, "_pendingCameraPreviewVisualTeardown"));
        Assert.Null(window.CameraPreviewImage.Source);
        Assert.Equal(Visibility.Visible, window.CameraOverlay.Visibility);
    });

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void CameraExitHoldsTheCurrentFrameThenFinishesAllVisuals(bool blur) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(blur);
        var window = fixture.Window;
        var camera = Field<WebcamCaptureController>(window, "_camera");
        camera.SetTestActiveOverride(true);
        var frame = new WriteableBitmap(2, 2, 96, 96, System.Windows.Media.PixelFormats.Bgra32, null);
        window.CameraPreviewImage.Source = frame;
        window.CameraPreviewImage.Opacity = 0.73;
        window.CameraOverlay.Opacity = 0.2;
        window.CameraPreviewScale.ScaleX = 1.02;
        window.CameraPreviewScale.ScaleY = 1.03;
        window.CameraPreviewBlur.Radius = blur ? 4 : 0;

        await (Task)Invoke(window, "StopCameraPreview")!;
        var storyboard = Field<Storyboard>(window, "_cameraPreviewExitStoryboard");
        Assert.NotNull(storyboard);
        Assert.Equal(AnimationConfig.TargetFps, Timeline.GetDesiredFrameRate(storyboard));
        storyboard.SeekAlignedToLastTick(window, TimeSpan.FromMilliseconds(200), TimeSeekOrigin.BeginTime);
        Assert.Same(frame, window.CameraPreviewImage.Source);
        Assert.Equal(0.73, window.CameraPreviewImage.Opacity, 5);
        Assert.Equal(0.2, window.CameraOverlay.Opacity, 5);
        Assert.Equal(1.02, window.CameraPreviewScale.ScaleX, 5);
        Assert.Equal(1.03, window.CameraPreviewScale.ScaleY, 5);

        storyboard.SeekAlignedToLastTick(window, TimeSpan.FromMilliseconds(350), TimeSeekOrigin.BeginTime);
        Assert.InRange(window.CameraPreviewImage.Opacity, 0.01, 0.72);
        Assert.InRange(window.CameraOverlay.Opacity, 0.21, 1);
        if (!blur) Assert.Equal(0, window.CameraPreviewBlur.Radius);
        await WpfFrameWaiter.UntilAsync(() => window.CameraPreviewImage.Source == null, "camera exit completed", ct);
        Assert.Equal(0, window.CameraPreviewImage.Opacity);
        Assert.Equal(1, window.CameraOverlay.Opacity);
        Assert.Equal(1.06, window.CameraPreviewScale.ScaleX);
        Assert.Equal(1.06, window.CameraPreviewScale.ScaleY);
        Assert.Equal(blur ? 16 : 0, window.CameraPreviewBlur.Radius);
    });

    [Fact]
    public void RestartingPreviewCancelsTheOldExitStoryboard() => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(false);
        var window = fixture.Window;
        var camera = Field<WebcamCaptureController>(window, "_camera");
        camera.SetTestActiveOverride(true);
        window.CameraPreviewImage.Source = new WriteableBitmap(2, 2, 96, 96, System.Windows.Media.PixelFormats.Bgra32, null);
        await (Task)Invoke(window, "StopCameraPreview")!;
        Assert.NotNull(Field<Storyboard?>(window, "_cameraPreviewExitStoryboard"));

        camera.SetTestActiveOverride(true);
        Invoke(window, "PrimeCameraPreviewMorphIn");
        Assert.Null(Field<Storyboard?>(window, "_cameraPreviewExitStoryboard"));
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(4, 3, 42), 4, 3, camera.FadeToken);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.CameraPreviewImage.Opacity - 1) < 1e-6, "restarted preview appeared", ct);
        await Task.Delay(100, ct);
        Assert.NotNull(window.CameraPreviewImage.Source);
        Assert.Equal(1, window.CameraPreviewImage.Opacity);
        Assert.Equal(1, window.CameraPreviewScale.ScaleX);
    });

    [Fact]
    public void ReducedMotionStopsPreviewImmediately() => SharedStaTestRunner.RunAsync(async ct =>
    {
        bool previous = AnimationConfig.ReduceMotion;
        try
        {
            AnimationConfig.SetReduceMotion(true);
            await using var fixture = CreateFixture(false);
            var window = fixture.Window;
            window.CameraPreviewImage.Source = new WriteableBitmap(2, 2, 96, 96, System.Windows.Media.PixelFormats.Bgra32, null);
            await (Task)Invoke(window, "StopCameraPreview")!;
            Assert.Null(window.CameraPreviewImage.Source);
            Assert.Null(Field<Storyboard?>(window, "_cameraPreviewExitStoryboard"));
            Assert.Equal(1, window.CameraOverlay.Opacity);
        }
        finally { AnimationConfig.SetReduceMotion(previous); }
    });

    [Theory]
    [InlineData(0.1)]
    [InlineData(0.5)]
    [InlineData(1.0)]
    public void PreviewRemainsOpaqueWhenAppearanceOpacityChanges(double opacity) => SharedStaTestRunner.RunAsync(async ct =>
    {
        await using var fixture = CreateFixture(false);
        var window = fixture.Window;
        var settings = Field<NotchSettings>(window, "_settings");
        Invoke(window, "SetDesktopRevealOpacityImmediate", 1d);
        settings.Opacity = opacity;
        Invoke(window, "ApplyAppearanceOpacity");
        Assert.Null(window.NotchBackground.OpacityMask);
        Assert.Null(window.SecondaryContent.OpacityMask);
        Assert.Null(window.NotchShadowWrapper.OpacityMask);
        // The test harness coerces every Window's effective opacity to zero.
        Assert.Equal(opacity, window.ReadLocalValue(UIElement.OpacityProperty));

        Set(window, "_isCameraView", true);
        var camera = Field<WebcamCaptureController>(window, "_camera");
        camera.SetTestActiveOverride(true);
        window.CameraContent.Visibility = Visibility.Visible;
        window.CameraContent.Opacity = 1;
        Invoke(window, "PrimeCameraPreviewMorphIn");
        Invoke(window, "UpdateWriteableBitmapPreview", Pixels(4, 3, 255), 4, 3, camera.FadeToken);
        await WpfFrameWaiter.UntilAsync(() => Math.Abs(window.CameraPreviewImage.Opacity - 1) < 1e-6, "opaque camera preview", ct);
        Assert.Equal(1d, window.ReadLocalValue(UIElement.OpacityProperty));
        Assert.Equal(opacity, Assert.IsAssignableFrom<Brush>(window.NotchBackground.OpacityMask).Opacity);
        Assert.Equal(opacity, Assert.IsAssignableFrom<Brush>(window.SecondaryContent.OpacityMask).Opacity);
        Assert.Equal(opacity, Assert.IsAssignableFrom<Brush>(window.NotchShadowWrapper.OpacityMask).Opacity);

        // Every ancestor participates in the final pixel alpha, so a local
        // image opacity of 1 alone is insufficient to prevent this regression.
        for (DependencyObject? ancestor = window.CameraPreviewImage; ancestor != null; ancestor = VisualTreeHelper.GetParent(ancestor))
        {
            if (ancestor is UIElement element && ancestor is not Window)
            {
                Assert.Equal(1, element.Opacity);
                Assert.Null(element.OpacityMask);
            }
        }

        settings.Opacity = 0.35;
        Invoke(window, "ApplyAppearanceOpacity");
        Assert.Equal(1d, window.ReadLocalValue(UIElement.OpacityProperty));
        Assert.Equal(1, window.CameraPreviewImage.Opacity);
        Assert.Equal(0.35, Assert.IsAssignableFrom<Brush>(window.NotchBackground.OpacityMask).Opacity);
        Assert.Null(window.CameraContent.OpacityMask);
        await (Task)Invoke(window, "StopCameraPreview")!;
        await WpfFrameWaiter.UntilAsync(() => window.CameraPreviewImage.Source == null, "camera opacity restored on stop", ct);
        Assert.Equal(0.35, window.ReadLocalValue(UIElement.OpacityProperty));
        Assert.Null(window.NotchBackground.OpacityMask);
        Assert.Null(window.SecondaryContent.OpacityMask);
        Assert.Null(window.NotchShadowWrapper.OpacityMask);
    });

    [Fact]
    public void HandlePresenterFallbackResizesLargerFramesWithoutCpuFallback() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var source = new HwndSource(new HwndSourceParameters("CameraFallbackResizeTest")
        {
            Width = 2,
            Height = 2,
            WindowStyle = 0
        });
        await using var fixture = CreateFixture(false);
        var window = fixture.Window;
        window.SetCameraWindowHandleForTest(source.Handle);
        var camera = Field<WebcamCaptureController>(window, "_camera");
        camera.SetTestActiveOverride(true);
        int token = camera.FadeToken;

        Invoke(window, "CreateCameraPresenterForToken", 640, 480, token);
        var initial = Field<D3DImageFramePresenter?>(window, "_cameraPresenter");
        Assert.NotNull(initial);
        Assert.Equal((640, 480), (initial!.SurfaceWidth, initial.SurfaceHeight));

        Invoke(window, "HandlePresenterFallback", 1280, 720, unchecked((int)0x80070057), token);
        var resized = Field<D3DImageFramePresenter?>(window, "_cameraPresenter");
        Assert.NotNull(resized);
        Assert.NotSame(initial, resized);
        Assert.Equal((1280, 720), (resized!.SurfaceWidth, resized.SurfaceHeight));
        Assert.Equal(-1, Field<int>(window, "_cameraFallbackToken"));
    });

    [Fact]
    public void HandlePresenterFallbackAtMatchingSizeTriggersCpuFallback() => SharedStaTestRunner.RunAsync(async () =>
    {
        using var source = new HwndSource(new HwndSourceParameters("CameraFallbackCpuTest")
        {
            Width = 2,
            Height = 2,
            WindowStyle = 0
        });
        await using var fixture = CreateFixture(false);
        var window = fixture.Window;
        window.SetCameraWindowHandleForTest(source.Handle);
        var camera = Field<WebcamCaptureController>(window, "_camera");
        camera.SetTestActiveOverride(true);
        int token = camera.FadeToken;

        Invoke(window, "CreateCameraPresenterForToken", 640, 480, token);
        Assert.NotNull(Field<D3DImageFramePresenter?>(window, "_cameraPresenter"));

        Invoke(window, "HandlePresenterFallback", 640, 480, unchecked((int)0x80070057), token);
        Assert.Null(Field<D3DImageFramePresenter?>(window, "_cameraPresenter"));
        Assert.Equal(token, Field<int>(window, "_cameraFallbackToken"));
    });

    private static byte[] Pixels(int width, int height, byte value) => Enumerable.Repeat(value, width * height * 4).ToArray();
    private static byte[] CopyPixels(WriteableBitmap bitmap)
    {
        var bytes = new byte[bitmap.PixelWidth * bitmap.PixelHeight * 4];
        bitmap.CopyPixels(bytes, bitmap.PixelWidth * 4, 0);
        return bytes;
    }
    private static GreetingAcceptanceTests.MainWindowFixture CreateFixture(bool blur) => new("en", greeting: false,
        configureSettings: settings => { settings.EnableLocalOnlyMode = true; settings.EnableBlurEffects = blur; },
        configureServices: services => services.AddSingleton<IMediaDetectionService>(new FakeMediaDetectionService()));
    private static T Field<T>(MainWindow window, string name) => (T)typeof(MainWindow).GetField(name, Private)!.GetValue(window)!;
    private static void Set(MainWindow window, string name, object value)
    {
        var property = typeof(MainWindow).GetProperty(name, Private);
        if (property != null) property.SetValue(window, value);
        else typeof(MainWindow).GetField(name, Private)!.SetValue(window, value);
    }
    private static object? Invoke(MainWindow window, string name, params object?[] args) => typeof(MainWindow).GetMethod(name, Private)!.Invoke(window, args);
}
