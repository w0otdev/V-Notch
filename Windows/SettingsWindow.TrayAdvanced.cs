using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private static readonly string SeenTraySettingsPath = Path.Combine(AppPaths.LocalAppDataRoot, "seen-tray-settings.txt");
    private static readonly SolidColorBrush TrayBadgeBackgroundBrush = CreateFrozenBrush(Color.FromRgb(157, 218, 184));
    private static readonly SolidColorBrush TrayBadgeForegroundBrush = CreateFrozenBrush(Color.FromRgb(21, 48, 34));
    private static readonly ExponentialEase TrayBadgeEase = CreateFrozenTrayBadgeEase();
    private readonly VNotch.Interop.SettingNoticesSafeHandle _seenTraySettings = VNotch.Interop.SettingNoticesSafeHandle.Create(SeenTraySettingsPath);

    private static SolidColorBrush CreateFrozenBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private static ExponentialEase CreateFrozenTrayBadgeEase()
    {
        var ease = new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 6 };
        ease.Freeze();
        return ease;
    }

    private void LoadTrayAdvanced(NotchSettings settings)
    {
        TraySensitiveCheck.IsChecked = settings.ClipboardAutoDeleteSensitive;
        TrayTextCheck.IsChecked = settings.ClipboardCaptureText;
        TrayImagesCheck.IsChecked = settings.ClipboardCaptureImages;
        TrayFilesCheck.IsChecked = settings.ClipboardCaptureFiles;
        TrayDelaySlider.Value = settings.ClipboardCaptureDelay;
        UpdateTrayCaptureControls();
    }

    private void LocalizeTrayAdvanced()
    {
        TrayAdvancedTitle.Text = Loc.Get("settings.trayAdvanced");
        NavFileTrayText.Text = Loc.Get("settings.trayAdvanced");
        TrayAdvancedHint.Text = Loc.Get("settings.trayAdvanced.hint");
        TraySensitiveCheck.Content = Loc.Get("settings.trayDeleteSensitive");
        TrayTextLabel.Text = Loc.Get("settings.trayCaptureText");
        TrayImagesLabel.Text = Loc.Get("settings.trayCaptureImages");
        TrayFilesLabel.Text = Loc.Get("settings.trayCaptureFiles");
        TrayDelaySlider.Label = Loc.Get("settings.trayCaptureDelay");
        TrayDelaySlider.Description = Loc.Get("settings.trayCaptureDelay.hint");
    }

    private void TrayAdvanced_Changed(object sender, RoutedEventArgs e)
    {
        UpdateTrayCaptureControls();
        PushLivePreview();
    }

    private void UpdateTrayCaptureControls()
    {
        AnimateDependentElement(TrayDelayRow, TrayTextCheck.IsChecked == true
            || TrayImagesCheck.IsChecked == true || TrayFilesCheck.IsChecked == true);
    }
    private void TrayDelay_Changed(object sender, RoutedPropertyChangedEventArgs<double> e) => PushLivePreview();

    private void InitializeTrayBadges()
    {
        AddTrayBadge(TrayTextBadgeHost, "capture-text-v1", TrayTextRow);
        AddTrayBadge(TrayImagesBadgeHost, "capture-images-v1", TrayImagesRow);
        AddTrayBadge(TrayFilesBadgeHost, "capture-files-v1", TrayFilesRow);
        AddTrayBadge(TrayDelayRow, "capture-delay-v1");
        if (NavFileTray.Child is Panel nav)
            AddTrayBadge(nav, "file-tray-v1", NavFileTray);
    }

    internal bool HasSeenSettingNotice(string key) => _seenTraySettings.Contains(key);

    internal bool TryMarkSettingNoticeSeen(string key)
    {
        if (!_seenTraySettings.Add(key)) return false;
        return true;
    }

    private void AddTrayBadge(Panel panel, string key, FrameworkElement? hoverTarget = null)
    {
        if (_seenTraySettings.Contains(key)) return;
        bool isNavFileTray = ReferenceEquals(hoverTarget, NavFileTray);
        bool isDelayRow = ReferenceEquals(panel, TrayDelayRow);
        bool isCenteredRow = isNavFileTray || panel is WrapPanel || panel is StackPanel { Orientation: Orientation.Horizontal };
        var scale = new ScaleTransform(1, 1);
        var badge = new Border
        {
            Background = TrayBadgeBackgroundBrush,
            CornerRadius = new CornerRadius(4),
            Padding = new Thickness(5, 2, 5, 2),
            Margin = isDelayRow
                ? new Thickness(0, 3, 72, 0)
                : isNavFileTray
                    ? new Thickness(6, 0, 0, 0)
                    : new Thickness(8, 0, 0, 0),
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = isCenteredRow ? VerticalAlignment.Center : VerticalAlignment.Top,
            IsHitTestVisible = false,
            RenderTransformOrigin = new Point(0.5, 0.5),
            RenderTransform = scale,
            Child = new TextBlock
            {
                Text = Loc.Get("common.new"),
                FontSize = 9,
                FontWeight = FontWeights.Bold,
                Foreground = TrayBadgeForegroundBrush
            }
        };
        if (isNavFileTray && NavFileTrayText != null)
        {
            NavFileTrayText.MaxWidth = 86;
            badge.IsVisibleChanged += (_, _) =>
            {
                if (badge.Visibility == Visibility.Collapsed)
                    NavFileTrayText.MaxWidth = 126;
            };
        }
        bool dismissed = false;
        static DoubleAnimation Motion(double from, double to, int milliseconds)
        {
            var animation = new DoubleAnimation(from, to, TimeSpan.FromMilliseconds(milliseconds))
            {
                EasingFunction = TrayBadgeEase,
                FillBehavior = FillBehavior.Stop
            };
            Timeline.SetDesiredFrameRate(animation, AnimationConfig.TargetFps);
            return animation;
        }
        void StopMotion()
        {
            badge.BeginAnimation(OpacityProperty, null);
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        }
        badge.IsVisibleChanged += (_, _) =>
        {
            if (!badge.IsVisible)
            {
                StopMotion();
                if (dismissed) badge.Visibility = Visibility.Collapsed;
                return;
            }
            if (dismissed) return;
            StopMotion();
            if (AnimationConfig.ReduceMotion) return;
            badge.BeginAnimation(OpacityProperty, Motion(0, 1, 300));
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, Motion(0.86, 1, 300));
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, Motion(0.86, 1, 300));
        };
        panel.Children.Add(badge);
        var target = hoverTarget ?? panel;
        void Dismiss()
        {
            if (!_seenTraySettings.Add(key)) return;
            dismissed = true;
            double opacity = badge.Opacity;
            double size = scale.ScaleX;
            StopMotion();
            if (AnimationConfig.ReduceMotion || !badge.IsVisible)
                badge.Visibility = Visibility.Collapsed;
            else
            {
                badge.Opacity = 0;
                var fade = Motion(opacity, 0, 180);
                fade.Completed += (_, _) => badge.Visibility = Visibility.Collapsed;
                badge.BeginAnimation(OpacityProperty, fade);
                scale.BeginAnimation(ScaleTransform.ScaleXProperty, Motion(size, 0.9, 180));
                scale.BeginAnimation(ScaleTransform.ScaleYProperty, Motion(size, 0.9, 180));
            }
            }
        target.MouseEnter += (_, _) => Dismiss();
        target.GotKeyboardFocus += (_, _) => Dismiss();
    }
}
