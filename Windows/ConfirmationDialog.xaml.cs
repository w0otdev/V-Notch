using System;
using System.ComponentModel;
using System.Windows;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using VNotch.Services;

namespace VNotch.Windows;

public partial class ConfirmationDialog : Window
{
    public enum DialogIcon
    {
        Warning,
        Question,
        Error,
        Info,
        Trash
    }

    public enum DialogStyle
    {
        Normal,
        Danger
    }

    public bool Confirmed { get; private set; }
    private bool _isClosing = false;
    private UiScheduledTimer? _closeFallbackTimer;

    private const string DefaultTitleKey = "dialog.confirm.title";
    private const string ConfirmKey = "dialog.confirm";
    private const string CancelKey = "dialog.cancel";
    private const string LogCategory = "CONFIRM-DIALOG";

    private const string TrashIconPathData = "M410.886,43.93H301.533C299.778,19.793,280.576,0.093,256.005,0c-24.598,0.093-43.8,19.793-45.556,43.93H101.115c-22.787,0-41.407,18.628-41.407,41.398v1.792v15.543v14.822c0,5.692,4.648,10.35,10.34,10.35h0.674l23.859,342.87C96.152,493.408,116.075,512,138.853,512h75.745c22.76,0,60.027,0,82.814,0h75.726c22.769,0,42.701-18.592,44.281-41.296l23.84-342.87h0.675c5.702,0,10.358-4.658,10.358-10.35v-14.822V87.12v-1.792C452.292,62.558,433.654,43.93,410.886,43.93z";
    private const string WarningFilledPathData = "M12,1.67 C12.955,1.67 13.845,2.137 14.39,2.917 L14.495,3.077 L22.609,16.625 C23.63,18.33 22.4,20.99 20.302,21 L4.077,21 C1.979,20.99 0.749,18.33 1.77,16.625 L9.88,3.087 C10.425,2.137 11.315,1.67 12,1.67 Z M12.01,15 L11.883,15.007 A1,1 0 0,0 12.01,17 A1,1 0 0,0 12.01,15 Z M12,8 A1,1 0 0,0 11.007,8.883 L11,9 L11,13 A1,1 0 0,0 13,13 L13,9 A1,1 0 0,0 12,8 Z";
    private const string QuestionFilledPathData = "M12,2 C6.48,2 2,6.48 2,12 C2,17.52 6.48,22 12,22 C17.52,22 22,17.52 22,12 C22,6.48 17.52,2 12,2 Z M12,18.2 A1.2,1.2 0 1,1 12,15.8 A1.2,1.2 0 1,1 12,18.2 Z M13.07,13.25 C12.92,13.48 12.85,13.74 12.85,14.1 L12.85,14.35 L11.1,14.35 L11.1,13.95 C11.1,13.05 11.4,12.42 12.16,11.82 L12.76,11.35 C13.24,10.97 13.52,10.56 13.52,10.02 C13.52,9.16 12.86,8.55 11.9,8.55 C10.98,8.55 10.34,9.08 10.17,9.96 L8.48,9.65 C8.78,7.96 10.14,6.9 11.96,6.9 C13.94,6.9 15.32,8.08 15.32,9.88 C15.32,11.02 14.77,11.84 13.86,12.53 L13.41,12.87 C13.25,13 13.14,13.13 13.07,13.25 Z";
    private const string ErrorIconPathData = "M12,2 C6.48,2 2,6.48 2,12 C2,17.52 6.48,22 12,22 C17.52,22 22,17.52 22,12 C22,6.48 17.52,2 12,2 Z M15,9 L9,15 M9,9 L15,15";
    private const string InfoIconPathData = "M12,2 C6.48,2 2,6.48 2,12 C2,17.52 6.48,22 12,22 C17.52,22 22,17.52 22,12 C22,6.48 17.52,2 12,2 Z M12,7 L12,7.01 M12,11 L12,17";

    private static readonly SolidColorBrush ErrorIconStrokeBrush = CreateFrozenBrush(Color.FromRgb(217, 56, 58));
    private static readonly Geometry WarningIconGeometry = CreateFrozenGeometry(WarningFilledPathData);
    private static readonly Geometry TrashIconGeometry = CreateFrozenGeometry(TrashIconPathData);
    private static readonly Geometry QuestionIconGeometry = CreateFrozenGeometry(QuestionFilledPathData);
    private static readonly Geometry ErrorIconGeometry = CreateFrozenGeometry(ErrorIconPathData);
    private static readonly Geometry InfoIconGeometry = CreateFrozenGeometry(InfoIconPathData);
    private static readonly ExponentialEase CloseEaseIn = CreateFrozenCloseEaseIn();

    private static SolidColorBrush CreateFrozenBrush(Color color)
    {
        var brush = new SolidColorBrush(color);
        brush.Freeze();
        return brush;
    }

    private static Geometry CreateFrozenGeometry(string data)
    {
        var geometry = Geometry.Parse(data);
        geometry.Freeze();
        return geometry;
    }

    private static ExponentialEase CreateFrozenCloseEaseIn()
    {
        var ease = new ExponentialEase { EasingMode = EasingMode.EaseIn, Exponent = 6 };
        ease.Freeze();
        return ease;
    }

    public readonly record struct DialogOptions(
        string Title = "",
        string ConfirmText = "",
        string CancelText = "",
        DialogIcon Icon = DialogIcon.Warning,
        DialogStyle Style = DialogStyle.Normal,
        string? DetailText = null,
        string? BadgeText = null);

    public ConfirmationDialog()
    {
        InitializeComponent();
        Language = System.Windows.Markup.XmlLanguage.GetLanguage(Loc.GetCulture().IetfLanguageTag);
        Title = Loc.Get(DefaultTitleKey);
        TitleText.Text = Loc.Get(DefaultTitleKey);
        ConfirmButton.Content = Loc.Get(ConfirmKey);
        CancelButton.Content = Loc.Get(CancelKey);
    }

    public static bool Show(
        Window? owner,
        string message,
        string title = "",
        string confirmText = "",
        string cancelText = "",
        DialogIcon icon = DialogIcon.Warning,
        DialogStyle style = DialogStyle.Normal)
    {
        return Show(owner, message, new DialogOptions(title, confirmText, cancelText, icon, style, null));
    }

    public static bool Show(
        Window? owner,
        string message,
        DialogOptions options)
    {
        try
        {
            var dialog = Create(owner, message, options);
            dialog.ShowDialog();
            return dialog.Confirmed;
        }
        catch (Exception ex)
        {
            RuntimeLog.Error(LogCategory, ex, "ConfirmationDialog.Show failed, falling back to MessageBox");
            var combinedMessage = string.IsNullOrEmpty(options.DetailText) ? message : $"{message}\n\n{options.DetailText}";
            var dlgTitle = string.IsNullOrEmpty(options.Title) ? Loc.Get(DefaultTitleKey) : options.Title;
            var msgBoxIcon = options.Icon switch
            {
                DialogIcon.Error => MessageBoxImage.Error,
                DialogIcon.Question => MessageBoxImage.Question,
                DialogIcon.Info => MessageBoxImage.Information,
                _ => MessageBoxImage.Warning
            };

            var result = MessageBox.Show(combinedMessage, dlgTitle, MessageBoxButton.OKCancel, msgBoxIcon);
            return result == MessageBoxResult.OK;
        }
    }

    internal static ConfirmationDialog Create(Window? owner, string message, DialogOptions options,
        Func<ConfirmationDialog>? factory = null)
    {
        var dialog = factory?.Invoke() ?? new ConfirmationDialog();

        if (owner != null && owner.IsVisible)
        {
            dialog.Owner = owner;
        }
        else
        {
            dialog.WindowStartupLocation = WindowStartupLocation.CenterScreen;
            dialog.ShowInTaskbar = true;
        }

        // Set title
        dialog.TitleText.Text = string.IsNullOrEmpty(options.Title) ? Loc.Get(DefaultTitleKey) : options.Title;
        dialog.Title = dialog.TitleText.Text;

        // Set message
        dialog.MessageText.Text = message;

        // Set badge if provided
        if (!string.IsNullOrEmpty(options.BadgeText))
        {
            dialog.BadgeText.Text = options.BadgeText;
            dialog.BadgeBorder.Visibility = Visibility.Visible;
        }

        // Set detail text in card if provided
        if (!string.IsNullOrEmpty(options.DetailText))
        {
            dialog.DetailText.Text = options.DetailText;
            dialog.DetailCard.Visibility = Visibility.Visible;

            if (Uri.TryCreate(options.DetailText, UriKind.Absolute, out var uri) &&
                (uri.Scheme == Uri.UriSchemeHttp || uri.Scheme == Uri.UriSchemeHttps))
            {
                dialog.DetailCard.Cursor = Cursors.Hand;
                dialog.DetailCard.MouseLeftButtonDown += (_, args) => args.Handled = true;
                dialog.DetailCard.MouseLeftButtonUp += (_, args) =>
                {
                    args.Handled = true;
                    SafeLauncher.TryOpenUrl(options.DetailText);
                };
            }
        }

        // Set button text
        dialog.ConfirmButton.Content = string.IsNullOrEmpty(options.ConfirmText) ? Loc.Get(ConfirmKey) : options.ConfirmText;
        dialog.CancelButton.Content = string.IsNullOrEmpty(options.CancelText) ? Loc.Get(CancelKey) : options.CancelText;

        // Set button style
        if (options.Style == DialogStyle.Danger)
        {
            dialog.ConfirmButton.Style = (Style)dialog.FindResource("DangerButton");
        }

        // Set icon
        dialog.SetIcon(options.Icon);

        return dialog;
    }

    private void SetIcon(DialogIcon icon)
    {
        switch (icon)
        {
            case DialogIcon.Warning:
                DialogIconPath.Fill = VNotch.Services.UiPalette.PrimaryBrush;
                DialogIconPath.Stroke = null;
                DialogIconPath.StrokeThickness = 0;
                DialogIconPath.Data = WarningIconGeometry;
                break;

            case DialogIcon.Trash:
                DialogIconPath.Fill = VNotch.Services.UiPalette.PrimaryBrush;
                DialogIconPath.Stroke = null;
                DialogIconPath.StrokeThickness = 0;
                DialogIconPath.Data = TrashIconGeometry;
                break;

            case DialogIcon.Question:
                DialogIconPath.Fill = VNotch.Services.UiPalette.PrimaryBrush;
                DialogIconPath.Stroke = null;
                DialogIconPath.StrokeThickness = 0;
                DialogIconPath.Data = QuestionIconGeometry;
                break;

            case DialogIcon.Error:
                DialogIconPath.Fill = null;
                DialogIconPath.Stroke = ErrorIconStrokeBrush;
                DialogIconPath.StrokeThickness = 2;
                DialogIconPath.StrokeStartLineCap = PenLineCap.Round;
                DialogIconPath.StrokeEndLineCap = PenLineCap.Round;
                DialogIconPath.StrokeLineJoin = PenLineJoin.Round;
                DialogIconPath.Data = ErrorIconGeometry;
                break;

            default:
                DialogIconPath.Fill = null;
                DialogIconPath.Stroke = VNotch.Services.UiPalette.PrimaryBrush;
                DialogIconPath.StrokeThickness = 2;
                DialogIconPath.StrokeStartLineCap = PenLineCap.Round;
                DialogIconPath.StrokeEndLineCap = PenLineCap.Round;
                DialogIconPath.StrokeLineJoin = PenLineJoin.Round;
                DialogIconPath.Data = InfoIconGeometry;
                break;
        }
    }

    private void Window_Loaded(object sender, RoutedEventArgs e)
    {
        if (AnimationConfig.ReduceMotion)
        {
            DialogCard.Opacity = 1.0;
            CardScale.ScaleX = 1.0;
            CardScale.ScaleY = 1.0;
            CardTranslate.Y = 0.0;
            return;
        }

        var easeOut = new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 6 };
        var dur = TimeSpan.FromMilliseconds(280);
        int fps = AnimationConfig.TargetFps;

        var scaleX = new DoubleAnimation(0.9, 1.0, dur) { EasingFunction = easeOut };
        var scaleY = new DoubleAnimation(0.9, 1.0, dur) { EasingFunction = easeOut };
        var transY = new DoubleAnimation(12.0, 0.0, dur) { EasingFunction = easeOut };
        var opacity = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(220)) { EasingFunction = easeOut };

        Timeline.SetDesiredFrameRate(scaleX, fps);
        Timeline.SetDesiredFrameRate(scaleY, fps);
        Timeline.SetDesiredFrameRate(transY, fps);
        Timeline.SetDesiredFrameRate(opacity, fps);

        CardScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleX);
        CardScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleY);
        CardTranslate.BeginAnimation(TranslateTransform.YProperty, transY);
        DialogCard.BeginAnimation(UIElement.OpacityProperty, opacity);
    }

    private void CloseWithAnimation(bool confirmed)
    {
        if (_isClosing) return;
        _isClosing = true;

        Confirmed = confirmed;

        if (AnimationConfig.ReduceMotion)
        {
            Close();
            return;
        }

        var easeIn = CloseEaseIn;
        var dur = TimeSpan.FromMilliseconds(180);
        int fps = AnimationConfig.TargetFps;

        var scaleX = new DoubleAnimation(1.0, 0.92, dur) { EasingFunction = easeIn };
        var scaleY = new DoubleAnimation(1.0, 0.92, dur) { EasingFunction = easeIn };
        var transY = new DoubleAnimation(0.0, 8.0, dur) { EasingFunction = easeIn };
        var opacity = new DoubleAnimation(1.0, 0.0, TimeSpan.FromMilliseconds(160)) { EasingFunction = easeIn };

        Timeline.SetDesiredFrameRate(scaleX, fps);
        Timeline.SetDesiredFrameRate(scaleY, fps);
        Timeline.SetDesiredFrameRate(transY, fps);
        Timeline.SetDesiredFrameRate(opacity, fps);

        StopCloseFallbackTimer();
        var fallbackTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(250)
        };
        _closeFallbackTimer = fallbackTimer;

        bool closed = false;
        void SafeClose()
        {
            if (closed) return;
            closed = true;
            StopCloseFallbackTimer();
            Close();
        }

        opacity.Completed += (s, e) => SafeClose();

        // Safety fallback in case WPF animation clock doesn't tick (e.g. headless CI)
        fallbackTimer.Tick += (_, _) =>
        {
            SafeClose();
        };
        fallbackTimer.Start();

        CardScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleX);
        CardScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleY);
        CardTranslate.BeginAnimation(TranslateTransform.YProperty, transY);
        DialogCard.BeginAnimation(UIElement.OpacityProperty, opacity);
    }

    private void StopCloseFallbackTimer()
    {
        if (_closeFallbackTimer == null) return;
        _closeFallbackTimer.Stop();
        _closeFallbackTimer.Dispose();
        _closeFallbackTimer = null;
    }

    protected override void OnClosed(EventArgs e)
    {
        StopCloseFallbackTimer();
        base.OnClosed(e);
    }

    private void Window_Closing(object sender, CancelEventArgs e)
    {
        if (!_isClosing)
        {
            e.Cancel = true;
            CloseWithAnimation(Confirmed);
        }
    }

    private void Window_KeyDown(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape)
        {
            e.Handled = true;
            CloseWithAnimation(false);
        }
        else if (e.Key == Key.Enter)
        {
            var focused = GetFocusedElement(e);
            if (ReferenceEquals(focused, CancelButton))
            {
                CloseWithAnimation(false);
                e.Handled = true;
                return;
            }

            if (focused is System.Windows.Controls.Primitives.ButtonBase focusedBtn &&
                !ReferenceEquals(focusedBtn, ConfirmButton))
            {
                return;
            }

            e.Handled = true;
            CloseWithAnimation(true);
        }
    }

    private IInputElement? GetFocusedElement(KeyEventArgs e)
    {
        if (Keyboard.FocusedElement is DependencyObject kb && GetWindow(kb) == this)
            return (IInputElement)kb;
        var logicalFocus = FocusManager.GetFocusedElement(this);
        if (!IsVisible && logicalFocus != null)
            FocusManager.SetFocusedElement(this, null);
        if (logicalFocus != null && !ReferenceEquals(logicalFocus, this))
            return logicalFocus;
        return Keyboard.FocusedElement ?? e.OriginalSource as IInputElement;
    }

    private void Window_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.LeftButton == MouseButtonState.Pressed && !IsInsideClickableDetailCard(e.OriginalSource as DependencyObject))
        {
            this.TryDragMove();
        }
    }

    private bool IsInsideClickableDetailCard(DependencyObject? source)
    {
        if (DetailCard.Cursor != Cursors.Hand) return false;
        while (source != null)
        {
            if (ReferenceEquals(source, DetailCard)) return true;
            source = WindowInteraction.Parent(source);
        }
        return false;
    }

    private void ConfirmButton_Click(object sender, RoutedEventArgs e)
    {
        CloseWithAnimation(true);
    }

    private void CancelButton_Click(object sender, RoutedEventArgs e)
    {
        CloseWithAnimation(false);
    }

    protected override void OnSourceInitialized(EventArgs e)
    {
        base.OnSourceInitialized(e);

        var hwnd = new System.Windows.Interop.WindowInteropHelper(this).Handle;
        if (hwnd != IntPtr.Zero)
        {
            int exStyle = Win32Interop.GetWindowLong(hwnd, Win32Interop.GWL_EXSTYLE);
            Win32Interop.SetWindowLong(hwnd, Win32Interop.GWL_EXSTYLE, exStyle | Win32Interop.WS_EX_TOOLWINDOW);
        }
    }
}
