using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Services;
using IOPath = System.IO.Path;

namespace VNotch;

internal interface ISetupAnimatedPage
{
    IReadOnlyList<UIElement> GetAnimatedElements();
}

internal static class SetupFonts
{
    private static readonly Lazy<FontFamily> _sfProDisplayFont = new(() =>
    {
        if (!UriParser.IsKnownScheme("pack"))
        {
            _ = System.IO.Packaging.PackUriHelper.UriSchemePack;
        }

        return VNotch.Services.AppFonts.Get("Nirmala UI, Segoe UI");
    });

    public static FontFamily SFProDisplayFont => _sfProDisplayFont.Value;
}

public partial class SetupWindow : Window
{
    private const int SwShow = 5;
    private const string LocKeyWindowTitle = "setup.windowTitle";

    private enum NavigationDirection
    {
        Forward,
        Backward
    }

    private int _currentPageIndex = 0;
    private readonly Func<UIElement>[] _pageFactories;
    private readonly bool _isUpgrade;
    private readonly bool _isAutoUpdate;
    private readonly M14Native.SetupWizardModelDto _wizardModel;
    private readonly Func<SetupInstallOptions, Action<SetupProgressInfo>, Task> _install;
    private readonly IntroductionPage _introductionPage;
    private readonly DirectoryPage _directoryPage;
    private readonly StartupOptionsPage _startupOptionsPage;
    private readonly InstallProgressPage _installProgressPage;
    private readonly FinishPage _finishPage;
    private readonly CancelSetupPage _cancelSetupPage;
    private readonly LanguagePage _languagePage;
    private readonly TermsOfServicePage _termsPage;
    private readonly string _sourceDirectory;
    private bool _isWelcomePage = true;
    private bool _isTransitioning;
    private bool _isInstalling;
    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        base.OnClosing(e);
        if (_isInstalling) e.Cancel = true;
    }

    private bool _installationSucceeded;
    private bool _hasInstallFailed;
    private bool _isShowingCancelSetupPage;
    private bool _hasForcedForeground;
    internal bool HasInstallFailed => _hasInstallFailed;
    internal int CurrentPageIndex => _currentPageIndex;
    internal bool IsShowingCancelSetupPage => _isShowingCancelSetupPage;
    internal DirectoryPage DirectoryStepPage => _directoryPage;
    internal InstallProgressPage InstallProgressStepPage => _installProgressPage;
    public int ResultExitCode { get; private set; } = 1;

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetForegroundWindow(IntPtr hWnd);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool ShowWindow(IntPtr hWnd, int nCmdShow);

    public SetupWindow(string? sourceDirectory = null, string? initialLanguage = "en", bool isAutoUpdate = false)
        : this(sourceDirectory, initialLanguage ?? "en", SetupOperations.InstallAsync, installDirectory: null, isAutoUpdate: isAutoUpdate)
    {
    }

    internal SetupWindow(string? sourceDirectory, string initialLanguage,
        Func<SetupInstallOptions, Action<SetupProgressInfo>, Task> install, string? installDirectory = null, bool isAutoUpdate = false)
    {
        _install = install;
        Loc.SetLanguage(initialLanguage);
        InitializeComponent();
        AnimationPrimitives.ApplyFpsToTree(this);

        _sourceDirectory = sourceDirectory ?? AppContext.BaseDirectory;
        _introductionPage = new IntroductionPage();
        _languagePage = new LanguagePage(initialLanguage);
        _termsPage = new TermsOfServicePage();
        installDirectory ??= SetupOperations.GetDefaultInstallDirectory();
        if (isAutoUpdate && TryPrepareAutoUpdateInstallDirectory(installDirectory, _sourceDirectory, out var validatedInstallDir))
        {
            installDirectory = validatedInstallDir;
            _isAutoUpdate = true;
        }
        _isUpgrade = VNotch.Interop.DesktopMaintenanceNative.FileExists(IOPath.Combine(installDirectory, "V-Notch.exe"));
        _wizardModel = M14Native.BuildSetupWizardModel(
            AppSessionCoordinator.Current?.SessionId ?? 0,
            _isUpgrade,
            _isAutoUpdate);
        _directoryPage = new DirectoryPage(installDirectory);
        _startupOptionsPage = new StartupOptionsPage(SetupOperations.GetInitialStartupPreference(installDirectory));
        _installProgressPage = new InstallProgressPage();
        _finishPage = new FinishPage(launchAfterInstall: true);
        _cancelSetupPage = new CancelSetupPage();

        _termsPage.CanContinueChanged += OnTermsCanContinueChanged;

        _pageFactories = new Func<UIElement>[]
        {
            () => _languagePage,
            () => null!,
            () => _termsPage,
            () => _introductionPage,
            () => _directoryPage,
            () => _startupOptionsPage,
            () => _installProgressPage,
            () => _finishPage
        };

        _languagePage.LanguageChanged += OnSetupLanguageChanged;
        _languagePage.RefreshLocalization();
        ApplyLocalizationToSetupUi();
    }

    private void OnTermsCanContinueChanged(bool canContinue)
    {
        if (_currentPageIndex >= 0 && _currentPageIndex < _pageFactories.Length &&
            _pageFactories[_currentPageIndex]() is TermsOfServicePage &&
            !_isShowingCancelSetupPage && !_isTransitioning)
        {
            NextButton.IsEnabled = canContinue;
        }
    }

    private void OnSetupLanguageChanged(string lang)
    {
        Loc.SetLanguage(lang);
        ApplyLocalizationToSetupUi();

        _languagePage?.RefreshLocalization();
        _termsPage?.RefreshLocalization();
        _introductionPage?.RefreshLocalization();
        _directoryPage?.RefreshLocalization();
        _startupOptionsPage?.RefreshLocalization();
        _installProgressPage?.RefreshLocalization();
        _finishPage?.RefreshLocalization();
        _cancelSetupPage?.RefreshLocalization();
    }

    private void ApplyLocalizationToSetupUi()
    {
        LocalizedPresentation.Apply(this);
        Language = System.Windows.Markup.XmlLanguage.GetLanguage(Loc.GetCulture().IetfLanguageTag);
        Title = Loc.Get(LocKeyWindowTitle);
        SetupAssistantText.Text = Loc.Get("setup.assistant");
        SetupTaglineText.Text = Loc.Get("setup.tagline");
        HeadlineText.Text = Loc.Get("setup.welcome.headline");

        var stepLabels = new[]
        {
            Step1Text, Step2Text, Step3Text, Step4Text,
            Step5Text, Step6Text, Step7Text, Step8Text
        };
        foreach (M14Native.WizardStepViewDto step in _wizardModel.Steps)
        {
            if (step.Index < 0 || step.Index >= stepLabels.Length)
            {
                continue;
            }

            TextBlock element = stepLabels[step.Index];
            element.Visibility = step.Visible ? Visibility.Visible : Visibility.Collapsed;
            string label = Loc.Get("setup.step." + step.Key);
            element.Text = step.Visible && _isUpgrade && label.Length >= 2 && char.IsAsciiDigit(label[0]) && char.IsAsciiDigit(label[1])
                ? step.VisibleOrdinal.ToString("D2", System.Globalization.CultureInfo.InvariantCulture) + label[2..]
                : label;
        }

        if (!_isShowingCancelSetupPage)
        {
            NextButton.Content = _currentPageIndex == _pageFactories.Length - 1
                ? Loc.Get("setup.btn.finish")
                : Loc.Get("setup.btn.continue");
            BackButton.Content = Loc.Get("setup.btn.back");
            CancelButton.Content = Loc.Get("setup.btn.cancel");
        }
    }

    private static bool TryPrepareAutoUpdateInstallDirectory(string candidateInstallDirectory, string sourceDirectory, out string validatedDirectory)
    {
        validatedDirectory = candidateInstallDirectory;
        if (string.IsNullOrWhiteSpace(candidateInstallDirectory))
            return false;

        try
        {
            string normalized = InstallDirectoryCleanup.ValidateInstallDirectory(candidateInstallDirectory);
            if (!VNotch.Interop.DesktopMaintenanceNative.FileExists(IOPath.Combine(normalized, "V-Notch.exe")))
                return false;
            if (SafeFileDeletion.PathsOverlap(IOPath.GetFullPath(sourceDirectory), normalized))
                return false;
            if (SetupOperations.RequiresAdministratorForInstallPath(normalized) &&
                !SetupOperations.IsRunningAsAdministrator())
                return false;

            validatedDirectory = normalized;
            return true;
        }
        catch (Exception)
        {
            return false;
        }
    }

    private void Window_Loaded(object sender, RoutedEventArgs e)
    {
        AnimationPrimitives.ApplyFpsToTree(this);
        var storyboard = AnimationPrimitives.WithFps((Storyboard)FindResource("WindowEntranceStoryboard"));
        storyboard.Begin();
        ForceWindowToFront();

        InitializeFirstPage();
    }

    private void InitializeFirstPage()
    {
        IconContainer.Visibility = Visibility.Collapsed;
        HeadlineText.Visibility = Visibility.Collapsed;
        BodyText.Visibility = Visibility.Collapsed;
        _isWelcomePage = false;
        _currentPageIndex = _wizardModel.InitialStepIndex;

        _languagePage.RefreshLocalization();
        _termsPage.RefreshLocalization();
        if (_isAutoUpdate)
        {
            _installProgressPage.RefreshLocalization();
        }
        var firstPage = _pageFactories[_currentPageIndex]();
        ConfigurePageScrolling(firstPage);
        ContentPresenter.Content = firstPage;
        ContentPresenter.Visibility = Visibility.Visible;
        ContentPresenter.Opacity = 1;
        UpdateStepIndicators(_currentPageIndex);
        UpdateNavigationButtons(_currentPageIndex);

        if (_isAutoUpdate)
        {
            _ = BeginInstallationAsync();
        }
    }

    protected override void OnContentRendered(EventArgs e)
    {
        base.OnContentRendered(e);
        ForceWindowToFront();
    }

    private void TitleBar_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left)
            this.TryDragMove();
    }

    private void Window_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        MainBorder.CornerRadius = new CornerRadius(ActualWidth < 580 ? 18 : 24);
    }

    private void SidebarScrollViewer_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (IsLoaded) UpdateStepIndicators(_currentPageIndex);
    }

    private void CloseButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isInstalling)
        {
            MessageBox.Show(
                Loc.Get("setup.install.inProgress"),
                Loc.Get(LocKeyWindowTitle),
                MessageBoxButton.OK,
                MessageBoxImage.Information);
            return;
        }

        if (_installationSucceeded)
        {
            ResultExitCode = 0;
            Close();
            return;
        }

        if (_isShowingCancelSetupPage)
        {
            Close();
            return;
        }

        ShowCancelSetupPage();
    }

    private void BackButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isTransitioning)
        {
            return;
        }

        if (_isShowingCancelSetupPage)
        {
            HideCancelSetupPage();
            return;
        }

        if (_currentPageIndex > 0)
        {
            if (_isAutoUpdate && _currentPageIndex == 4)
            {
                return;
            }

            int targetIndex = _currentPageIndex == 6
                ? 4
                : (_isUpgrade && _currentPageIndex == 4 ? 2 : _currentPageIndex - 1);
            ShowPage(targetIndex, NavigationDirection.Backward);
        }
    }

    private void NextButton_Click(object sender, RoutedEventArgs e)
    {
        if (_isTransitioning)
        {
            return;
        }

        if (_isShowingCancelSetupPage)
        {
            Close();
            return;
        }

        if (!CommitCurrentStep())
        {
            return;
        }

        if (_currentPageIndex < _pageFactories.Length - 1)
        {
            int nextIndex = _isUpgrade && _currentPageIndex is 2 or 4 ? 6 : _currentPageIndex + 1;
            if (nextIndex == _pageFactories.Length - 2)
            {
                _hasInstallFailed = false;
            }

            ShowPage(nextIndex, NavigationDirection.Forward);
        }
        else
        {
            if (_installationSucceeded && _finishPage.LaunchAfterInstall)
            {
                SetupOperations.LaunchInstalledApp(_directoryPage.InstallPath);
            }

            ResultExitCode = 0;
            Close();
        }
    }

    private void CancelButton_Click(object sender, RoutedEventArgs e)
    {
        CloseButton_Click(sender, e);
    }

    internal void InitializeForTest() => InitializeFirstPage();
    internal void TriggerBack() => BackButton_Click(BackButton, new RoutedEventArgs());
    internal void TriggerNext() => NextButton_Click(NextButton, new RoutedEventArgs());
    internal void TriggerCancel() => CancelButton_Click(CancelButton, new RoutedEventArgs());
    internal void NavigateToPage(int index) => ShowPage(index, NavigationDirection.Forward);

    private void ShowPage(int index, NavigationDirection direction)
    {
        if (index < 0 || index >= _pageFactories.Length)
        {
            return;
        }

        if (_isUpgrade && index is not (2 or 6 or 7) && !(_hasInstallFailed && index == 4)) return;

        if (_isTransitioning)
        {
            return;
        }

        if (index == _pageFactories.Length - 2)
        {
            _hasInstallFailed = false;
        }

        _isTransitioning = true;
        SetNavigationEnabled(false);

        AnimateCurrentViewOut(direction, () =>
        {
            try
            {
                _currentPageIndex = index;

                if (index == 1)
                {
                    ShowWelcomePage(direction);
                }
                else
                {
                    ShowDynamicPage(index, direction);
                }

                UpdateStepIndicators(index);
                UpdateNavigationButtons(index);
            }
            catch (Exception ex)
            {
                CompleteTransition();
                MessageBox.Show(
                    Loc.Get("setup.pageLoadFailed", ex.Message),
                    Loc.Get(LocKeyWindowTitle),
                    MessageBoxButton.OK,
                    MessageBoxImage.Error);
            }
        });
    }

    private void ShowWelcomePage(NavigationDirection direction)
    {
        PageScrollViewer.VerticalScrollBarVisibility = ScrollBarVisibility.Auto;
        PageScrollViewer.ScrollToHome();
        ResetContentPresenter();
        ContentPresenter.Content = null;
        ContentPresenter.Visibility = Visibility.Collapsed;

        _isWelcomePage = true;

        HeadlineText.Text = Loc.Get("setup.welcome.headline");
        BodyText.Inlines.Clear();
        BodyText.Text = Loc.Get("setup.welcome.body");

        ResetElementForEntry(IconContainer, GetWelcomeOffset(direction));
        ResetElementForEntry(HeadlineText, GetWelcomeOffset(direction));
        ResetElementForEntry(BodyText, GetWelcomeOffset(direction));

        AnimateWelcomeIn(direction, CompleteTransition);
        AnimateButtonPanel();
    }

    private void ShowDynamicPage(int index, NavigationDirection direction)
    {
        var page = _pageFactories[index]();

        if (page is LanguagePage langPage) langPage.RefreshLocalization();
        else if (page is TermsOfServicePage terms) terms.RefreshLocalization();
        else if (page is IntroductionPage intro) intro.RefreshLocalization();
        else if (page is DirectoryPage dir) dir.RefreshLocalization();
        else if (page is StartupOptionsPage startup) startup.RefreshLocalization();
        else if (page is InstallProgressPage progress && !_hasInstallFailed) progress.RefreshLocalization();
        else if (page is FinishPage finish) finish.RefreshLocalization();

        ShowDynamicContent(page, direction, () =>
        {
            CompleteTransition();

            if (index == _pageFactories.Length - 2)
            {
                if (_hasInstallFailed)
                {
                    BackButton.Visibility = Visibility.Visible;
                    CancelButton.Visibility = Visibility.Visible;
                    NextButton.Visibility = Visibility.Collapsed;
                }
                else
                {
                    _ = BeginInstallationAsync();
                }
            }
        });
    }

    private void UpdateNavigationButtons(int index)
    {
        BackButton.Content = Loc.Get("setup.btn.back");
        CancelButton.Content = Loc.Get("setup.btn.cancel");

        if (_isShowingCancelSetupPage)
        {
            BackButton.Content = Loc.Get("setup.btn.keepSetup");
            NextButton.Content = Loc.Get("setup.btn.cancelSetup");
            BackButton.Visibility = Visibility.Visible;
            CancelButton.Visibility = Visibility.Collapsed;
            NextButton.Visibility = Visibility.Visible;
            NextButton.IsEnabled = true;
            return;
        }

        var showBack = index > 0 && index < _pageFactories.Length - 1 && (!_isUpgrade || index != 2) && !(_isAutoUpdate && index == 4);
        var showCancel = index < _pageFactories.Length - 1;
        var showNext = true;

        if (index == _pageFactories.Length - 2)
        {
            showBack = _hasInstallFailed;
            showCancel = _hasInstallFailed;
            showNext = false;
        }
        else if (index == _pageFactories.Length - 1)
        {
            NextButton.Content = Loc.Get("setup.btn.finish");
        }
        else
        {
            NextButton.Content = Loc.Get("setup.btn.continue");
        }

        BackButton.Visibility = showBack ? Visibility.Visible : Visibility.Collapsed;
        CancelButton.Visibility = showCancel ? Visibility.Visible : Visibility.Collapsed;
        NextButton.Visibility = showNext ? Visibility.Visible : Visibility.Collapsed;

        var currentPage = index >= 0 && index < _pageFactories.Length ? _pageFactories[index]() : null;
        if (currentPage is TermsOfServicePage termsPage)
        {
            NextButton.IsEnabled = termsPage.CanContinue;
        }
        else
        {
            NextButton.IsEnabled = true;
        }
    }

    private void AnimateCurrentViewOut(NavigationDirection direction, Action onComplete)
    {
        ResetButtonPanelForEntry();

        if (!IsLoaded && (_isWelcomePage || (ContentPresenter.Visibility == Visibility.Visible && ContentPresenter.Content != null)))
        {
            var next = onComplete;
            onComplete = () => Dispatcher.BeginInvoke(DispatcherPriority.Background, next);
        }
        if (_isWelcomePage)
        {
            AnimateWelcomeOut(direction, () =>
            {
                HideWelcomeElements();
                onComplete?.Invoke();
            });

            return;
        }

        if (ContentPresenter.Visibility != Visibility.Visible || ContentPresenter.Content == null)
        {
            ResetContentPresenter();
            onComplete?.Invoke();
            return;
        }

        AnimatePageOut(direction, () =>
        {
            ResetContentPresenter();
            onComplete?.Invoke();
        });
    }

    private void AnimatePageOut(NavigationDirection direction, Action onComplete)
    {
        var offset = direction == NavigationDirection.Forward ? -24 : 24;
        var slideOut = new DoubleAnimation
        {
            From = 0,
            To = offset,
            Duration = TimeSpan.FromMilliseconds(180),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };

        var fadeOut = new DoubleAnimation
        {
            From = 1,
            To = 0,
            Duration = TimeSpan.FromMilliseconds(180),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };

        var transform = EnsureTranslateTransform(ContentPresenter);
        StopAnimations(ContentPresenter);

        if (!IsLoaded)
        {
            transform.Y = offset;
            ContentPresenter.Opacity = 0;
            onComplete?.Invoke();
            return;
        }

        fadeOut.Completed += (s, e) =>
        {
            StopAnimations(ContentPresenter);
            transform.Y = offset;
            ContentPresenter.Opacity = 0;
            onComplete?.Invoke();
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideOut, VNotch.Services.AnimationConfig.TargetFps);
        transform.BeginAnimation(TranslateTransform.YProperty, slideOut);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOut, VNotch.Services.AnimationConfig.TargetFps);
        ContentPresenter.BeginAnimation(OpacityProperty, fadeOut);
    }

    private void AnimatePageIn(NavigationDirection direction, Action? onComplete = null)
    {
        var offset = direction == NavigationDirection.Forward ? 24 : -24;
        var slideIn = new DoubleAnimation
        {
            From = offset,
            To = 0,
            Duration = TimeSpan.FromMilliseconds(240),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        var fadeIn = new DoubleAnimation
        {
            From = 0,
            To = 1,
            Duration = TimeSpan.FromMilliseconds(240),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        var transform = EnsureTranslateTransform(ContentPresenter);
        StopAnimations(ContentPresenter);
        transform.Y = offset;
        ContentPresenter.Opacity = 0;

        if (!IsLoaded)
        {
            transform.Y = 0;
            ContentPresenter.Opacity = 1;
            onComplete?.Invoke();
            return;
        }

        fadeIn.Completed += (s, e) =>
        {
            StopAnimations(ContentPresenter);
            transform.Y = 0;
            ContentPresenter.Opacity = 1;
            onComplete?.Invoke();
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideIn, VNotch.Services.AnimationConfig.TargetFps);
        transform.BeginAnimation(TranslateTransform.YProperty, slideIn);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeIn, VNotch.Services.AnimationConfig.TargetFps);
        ContentPresenter.BeginAnimation(OpacityProperty, fadeIn);
    }

    private void AnimateDynamicPageIn(NavigationDirection direction, Action? onComplete = null)
    {
        var animatedElements = GetAnimatedElementsForCurrentPage();
        if (animatedElements.Count == 0)
        {
            AnimatePageIn(direction, onComplete);
            return;
        }

        StopAnimations(ContentPresenter);
        EnsureTranslateTransform(ContentPresenter).Y = 0;
        ContentPresenter.Opacity = 1;

        var offset = direction == NavigationDirection.Forward ? 12 : -12;
        var lastIndex = animatedElements.Count - 1;

        for (int i = 0; i < animatedElements.Count; i++)
        {
            var element = animatedElements[i];
            ResetElementForEntry(element, offset);

            Action? completion = null;
            if (i == lastIndex)
            {
                completion = () =>
                {
                    if (ContentPresenter.Content is FinishPage finishPage) finishPage.OnPageEntered();

                    onComplete?.Invoke();
                };
            }

            AnimateContentIn(element, i * 55, offset, completion);
        }
    }

    private void AnimateWelcomeIn(NavigationDirection direction, Action? onComplete = null)
    {
        var offset = GetWelcomeOffset(direction);
        AnimateContentIn(IconContainer, 0, offset);
        AnimateContentIn(HeadlineText, 50, offset);
        AnimateContentIn(BodyText, 100, offset, onComplete);
    }

    private void AnimateWelcomeOut(NavigationDirection direction, Action? onComplete = null)
    {
        var offset = direction == NavigationDirection.Forward ? -8 : 8;
        AnimateContentOut(IconContainer, offset);
        AnimateContentOut(HeadlineText, offset);
        AnimateContentOut(BodyText, offset, onComplete);
    }

    private void AnimateContentIn(UIElement element, int delay, double offsetY, Action? onComplete = null)
    {
        var slideIn = new DoubleAnimation
        {
            From = offsetY,
            To = 0,
            Duration = TimeSpan.FromMilliseconds(260),
            BeginTime = TimeSpan.FromMilliseconds(delay),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        var fadeIn = new DoubleAnimation
        {
            From = 0,
            To = 1,
            Duration = TimeSpan.FromMilliseconds(260),
            BeginTime = TimeSpan.FromMilliseconds(delay),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        var transform = EnsureTranslateTransform(element);
        StopAnimations(element);
        transform.Y = offsetY;
        element.Opacity = 0;
        element.Visibility = Visibility.Visible;

        if (!IsLoaded)
        {
            transform.Y = 0;
            element.Opacity = 1;
            onComplete?.Invoke();
            return;
        }

        fadeIn.Completed += (s, e) =>
        {
            StopAnimations(element);
            transform.Y = 0;
            element.Opacity = 1;
            onComplete?.Invoke();
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideIn, VNotch.Services.AnimationConfig.TargetFps);
        transform.BeginAnimation(TranslateTransform.YProperty, slideIn);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeIn, VNotch.Services.AnimationConfig.TargetFps);
        element.BeginAnimation(OpacityProperty, fadeIn);
    }

    private void AnimateContentOut(UIElement element, double offsetY, Action? onComplete = null)
    {
        var slideOut = new DoubleAnimation
        {
            From = 0,
            To = offsetY,
            Duration = TimeSpan.FromMilliseconds(160),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };

        var fadeOut = new DoubleAnimation
        {
            From = 1,
            To = 0,
            Duration = TimeSpan.FromMilliseconds(160),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };

        var transform = EnsureTranslateTransform(element);
        StopAnimations(element);

        if (!IsLoaded)
        {
            transform.Y = offsetY;
            element.Opacity = 0;
            element.Visibility = Visibility.Collapsed;
            onComplete?.Invoke();
            return;
        }

        fadeOut.Completed += (s, e) =>
        {
            StopAnimations(element);
            transform.Y = offsetY;
            element.Opacity = 0;
            element.Visibility = Visibility.Collapsed;
            onComplete?.Invoke();
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideOut, VNotch.Services.AnimationConfig.TargetFps);
        transform.BeginAnimation(TranslateTransform.YProperty, slideOut);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeOut, VNotch.Services.AnimationConfig.TargetFps);
        element.BeginAnimation(OpacityProperty, fadeOut);
    }

    private void AnimateButtonPanel()
    {
        ResetButtonPanelForEntry();

        var fadeIn = new DoubleAnimation
        {
            From = 0,
            To = 1,
            Duration = TimeSpan.FromMilliseconds(200),
            EasingFunction = new ExponentialEase { EasingMode = EasingMode.EaseOut, Exponent = 3 }
        };

        var slideIn = new DoubleAnimation
        {
            From = 8,
            To = 0,
            Duration = TimeSpan.FromMilliseconds(220),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(fadeIn, VNotch.Services.AnimationConfig.TargetFps);
        ButtonPanel.BeginAnimation(OpacityProperty, fadeIn);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(slideIn, VNotch.Services.AnimationConfig.TargetFps);
        ButtonTranslate.BeginAnimation(TranslateTransform.YProperty, slideIn);
    }

    private void ShowCancelSetupPage()
    {
        if (_isTransitioning || _isShowingCancelSetupPage)
        {
            return;
        }

        _isTransitioning = true;
        SetNavigationEnabled(false);

        _cancelSetupPage.RefreshLocalization();

        AnimateCurrentViewOut(NavigationDirection.Forward, () =>
        {
            _isShowingCancelSetupPage = true;
            ShowDynamicContent(_cancelSetupPage, NavigationDirection.Forward, CompleteTransition);
            UpdateNavigationButtons(_currentPageIndex);
        });
    }

    private void HideCancelSetupPage()
    {
        if (_isTransitioning || !_isShowingCancelSetupPage)
        {
            return;
        }

        _isTransitioning = true;
        SetNavigationEnabled(false);

        AnimateCurrentViewOut(NavigationDirection.Backward, () =>
        {
            _isShowingCancelSetupPage = false;

            if (_currentPageIndex == 1)
            {
                ShowWelcomePage(NavigationDirection.Backward);
            }
            else
            {
                ShowDynamicPage(_currentPageIndex, NavigationDirection.Backward);
            }

            UpdateStepIndicators(_currentPageIndex);
            UpdateNavigationButtons(_currentPageIndex);
        });
    }

    private void ShowDynamicContent(UIElement content, NavigationDirection direction, Action? onComplete = null)
    {
        HideWelcomeElements();

        ConfigurePageScrolling(content);
        ResetContentPresenter();
        ContentPresenter.Content = content;
        ContentPresenter.Visibility = Visibility.Visible;
        _isWelcomePage = false;

        AnimateDynamicPageIn(direction, onComplete);
        AnimateButtonPanel();
    }

    private void ConfigurePageScrolling(UIElement content)
    {
        // LanguagePage and TermsOfServicePage own their scroll viewports so headers stay visible
        PageScrollViewer.VerticalScrollBarVisibility = (content is LanguagePage || content is TermsOfServicePage)
            ? ScrollBarVisibility.Disabled
            : ScrollBarVisibility.Auto;
        PageScrollViewer.ScrollToHome();
    }

    private List<UIElement> GetAnimatedElementsForCurrentPage()
    {
        if (ContentPresenter.Content is ISetupAnimatedPage animatedPage)
        {
            return new List<UIElement>(animatedPage.GetAnimatedElements());
        }

        var elements = new List<UIElement>();

        if (ContentPresenter.Content is Panel panel)
        {
            foreach (UIElement child in panel.Children)
            {
                elements.Add(child);
            }

            return elements;
        }

        if (ContentPresenter.Content is Decorator decorator && decorator.Child != null)
        {
            elements.Add(decorator.Child);
            return elements;
        }

        if (ContentPresenter.Content is UIElement element)
        {
            elements.Add(element);
        }

        return elements;
    }

    private void ResetContentPresenter()
    {
        StopAnimations(ContentPresenter);
        var transform = EnsureTranslateTransform(ContentPresenter);
        transform.Y = 0;
        ContentPresenter.Opacity = 0;
    }

    private void HideWelcomeElements()
    {
        HideAndResetElement(IconContainer);
        HideAndResetElement(HeadlineText);
        HideAndResetElement(BodyText);
    }

    private static void HideAndResetElement(UIElement element)
    {
        StopAnimations(element);
        var transform = EnsureTranslateTransform(element);
        transform.Y = 0;
        element.Opacity = 0;
        element.Visibility = Visibility.Collapsed;
    }

    private static void ResetElementForEntry(UIElement element, double offsetY)
    {
        StopAnimations(element);
        var transform = EnsureTranslateTransform(element);
        transform.Y = offsetY;
        element.Opacity = 0;
        element.Visibility = Visibility.Visible;
    }

    private void ResetButtonPanelForEntry()
    {
        ButtonPanel.BeginAnimation(OpacityProperty, null);
        ButtonTranslate.BeginAnimation(TranslateTransform.YProperty, null);
        ButtonPanel.Opacity = 0;
        ButtonTranslate.Y = 8;
    }

    private static TranslateTransform EnsureTranslateTransform(UIElement element)
    {
        if (element.RenderTransform is TranslateTransform translateTransform)
        {
            return translateTransform;
        }

        var newTransform = new TranslateTransform();
        element.RenderTransform = newTransform;
        return newTransform;
    }

    private static void StopAnimations(UIElement element)
    {
        element.BeginAnimation(OpacityProperty, null);
        EnsureTranslateTransform(element).BeginAnimation(TranslateTransform.YProperty, null);
    }

    private static double GetWelcomeOffset(NavigationDirection direction)
    {
        return direction == NavigationDirection.Forward ? 8 : -8;
    }

    private void SetNavigationEnabled(bool isEnabled)
    {
        BackButton.IsEnabled = isEnabled;
        CancelButton.IsEnabled = isEnabled;

        if (_isShowingCancelSetupPage)
        {
            NextButton.IsEnabled = isEnabled;
        }
        else if (_currentPageIndex >= 0 && _currentPageIndex < _pageFactories.Length && _pageFactories[_currentPageIndex]() is TermsOfServicePage terms)
        {
            NextButton.IsEnabled = isEnabled && terms.CanContinue;
        }
        else
        {
            NextButton.IsEnabled = isEnabled;
        }
    }

    private void CompleteTransition()
    {
        _isTransitioning = false;
        SetNavigationEnabled(true);
    }

    private void UpdateStepIndicators(int currentStep)
    {
        var steps = new[] { Step1Text, Step2Text, Step3Text, Step4Text, Step5Text, Step6Text, Step7Text, Step8Text };

        for (int i = 0; i < steps.Length; i++)
        {
            if (i == currentStep)
            {
                steps[i].Foreground = SetupPageUi.StepCurrentBrush;
                steps[i].FontWeight = FontWeights.Bold;
            }
            else if (i < currentStep)
            {
                steps[i].Foreground = SetupPageUi.StepCompletedBrush;
                steps[i].FontWeight = FontWeights.Bold;
            }
            else
            {
                steps[i].Foreground = SetupPageUi.StepPendingBrush;
                steps[i].FontWeight = FontWeights.Bold;
            }
        }
        if (currentStep >= 0 && currentStep < steps.Length)
            steps[currentStep].BringIntoView();
    }

    public void AutoAdvanceToFinish()
    {
        if (_currentPageIndex == _pageFactories.Length - 2)
        {
            ShowPage(_currentPageIndex + 1, NavigationDirection.Forward);
        }
    }

    private void ForceWindowToFront()
    {
        if (_hasForcedForeground)
        {
            return;
        }

        _hasForcedForeground = true;
        BringToFront();

        var followUpTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(180)
        };
        followUpTimer.Tick += (_, _) =>
        {
            followUpTimer.Stop();
            followUpTimer.Dispose();
            BringToFront();
        };
        followUpTimer.Start();
    }

    private void BringToFront()
    {
        if (WindowState == WindowState.Minimized)
        {
            WindowState = WindowState.Normal;
        }

        Show();
        Activate();
        Focus();

        Topmost = true;
        Topmost = false;

        if (ContentPresenter.IsVisible)
        {
            ContentPresenter.Focus();
        }

        var windowHandle = new WindowInteropHelper(this).Handle;
        if (windowHandle != IntPtr.Zero)
        {
            _ = ShowWindow(windowHandle, SwShow);
            _ = SetForegroundWindow(windowHandle);
        }
    }

    private bool CommitCurrentStep()
    {
        var currentPage = _currentPageIndex >= 0 && _currentPageIndex < _pageFactories.Length
            ? _pageFactories[_currentPageIndex]()
            : null;

        if (currentPage is TermsOfServicePage termsPage)
        {
            return termsPage.CanContinue && (!_isUpgrade || ValidateInstallDirectory());
        }

        if (currentPage is DirectoryPage)
        {
            return ValidateInstallDirectory();
        }

        return true;
    }

    private bool ValidateInstallDirectory()
    {
        var installPath = _directoryPage.InstallPath;
        if (string.IsNullOrWhiteSpace(installPath))
        {
            MessageBox.Show(
                Loc.Get("setup.directory.required"),
                Loc.Get(LocKeyWindowTitle),
                MessageBoxButton.OK,
                MessageBoxImage.Warning);
            return false;
        }

        try
        {
            _directoryPage.InstallPath = InstallDirectoryCleanup.ValidateInstallDirectory(installPath);

            if (SetupOperations.RequiresAdministratorForInstallPath(_directoryPage.InstallPath) &&
                !SetupOperations.IsRunningAsAdministrator())
            {
                MessageBox.Show(
                    Loc.Get("setup.directory.adminRequired"),
                    Loc.Get(LocKeyWindowTitle),
                    MessageBoxButton.OK,
                    MessageBoxImage.Information);
                return false;
            }

            return true;
        }
        catch (Exception ex)
        {
            MessageBox.Show(
                Loc.Get("setup.directory.invalid", ex.Message),
                Loc.Get(LocKeyWindowTitle),
                MessageBoxButton.OK,
                MessageBoxImage.Warning);
            return false;
        }
    }

    private async Task BeginInstallationAsync()
    {
        if (_isInstalling || _installationSucceeded)
        {
            return;
        }

        _hasInstallFailed = false;
        _isInstalling = true;
        _installProgressPage.ShowIndeterminate(Loc.Get("setup.install.preparing"));

        try
        {
            var installOptions = new SetupInstallOptions(
                _sourceDirectory,
                _directoryPage.InstallPath,
                _startupOptionsPage.StartWithWindows,
                _languagePage.SelectedLanguage);

            await _install(installOptions, progress =>
            {
                if (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished) return;
                Dispatcher.Invoke(() =>
                {
                    if (Dispatcher.HasShutdownStarted || Dispatcher.HasShutdownFinished) return;
                    if (progress.IsIndeterminate)
                    {
                        _installProgressPage.ShowIndeterminate(progress.StatusText);
                    }
                    else
                    {
                        _installProgressPage.SetProgress(
                            progress.CurrentStep,
                            progress.TotalSteps,
                            progress.StatusText);
                    }
                });
            });

            _isInstalling = false;
            _installationSucceeded = true;
            _installProgressPage.SetProgress(1, 1, Loc.Get("setup.install.complete"));
            AutoAdvanceToFinish();
        }
        catch (Exception ex)
        {
            _isInstalling = false;
            ShowFailure(ex.Message);
        }
    }

    internal void ShowFailure(string message)
    {
        _hasInstallFailed = true;
        _installProgressPage.ShowFailure(message);
        BackButton.Visibility = Visibility.Visible;
        CancelButton.Visibility = Visibility.Visible;
        NextButton.Visibility = Visibility.Collapsed;
        SetNavigationEnabled(true);
    }
}

public class IntroductionPage : UserControl, ISetupAnimatedPage
{
    private readonly Border _eyebrow;
    private readonly TextBlock _headline;
    private readonly TextBlock _lead;
    private readonly Border _projectCard;
    private readonly Border _sourceCard;
    private readonly TextBlock _eyebrowText;
    private readonly TextBlock _projectTitle;
    private readonly TextBlock _projectBody;
    private readonly TextBlock _sourceTitle;
    private readonly TextBlock _sourceBody;

    public IntroductionPage()
    {
        TextOptions.SetTextFormattingMode(this, TextFormattingMode.Ideal);
        TextOptions.SetTextRenderingMode(this, TextRenderingMode.Grayscale);
        TextOptions.SetTextHintingMode(this, TextHintingMode.Animated);

        var grid = new Grid();
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });

        _eyebrow = CreateEyebrow(Loc.Get("setup.intro.eyebrow"), out _eyebrowText);
        Grid.SetRow(_eyebrow, 0);
        grid.Children.Add(_eyebrow);

        _headline = new TextBlock
        {
            Text = Loc.Get("setup.intro.headline"),
            FontSize = 28,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 12),
            TextWrapping = TextWrapping.Wrap
        };
        Grid.SetRow(_headline, 1);
        grid.Children.Add(_headline);

        _lead = new TextBlock
        {
            Text = Loc.Get("setup.intro.lead"),
            FontSize = 14,
            FontWeight = FontWeights.Medium,
            LineHeight = 21,
            Foreground = SetupPageUi.SecondaryTextBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 18),
            TextWrapping = TextWrapping.Wrap
        };
        Grid.SetRow(_lead, 2);
        grid.Children.Add(_lead);

        _projectCard = CreateInfoCard(Loc.Get("setup.intro.projectTitle"), Loc.Get("setup.intro.projectBody"), out _projectTitle, out _projectBody);
        Grid.SetRow(_projectCard, 3);
        grid.Children.Add(_projectCard);

        _sourceCard = CreateInfoCard(Loc.Get("setup.intro.sourceTitle"), Loc.Get("setup.intro.sourceBody"), out _sourceTitle, out _sourceBody);
        Grid.SetRow(_sourceCard, 4);
        grid.Children.Add(_sourceCard);

        Content = grid;
    }

    public void RefreshLocalization()
    {
        _eyebrowText.Text = Loc.Get("setup.intro.eyebrow");
        _headline.Text = Loc.Get("setup.intro.headline");
        _lead.Text = Loc.Get("setup.intro.lead");
        _projectTitle.Text = Loc.Get("setup.intro.projectTitle");
        _projectBody.Text = Loc.Get("setup.intro.projectBody");
        _sourceTitle.Text = Loc.Get("setup.intro.sourceTitle");
        _sourceBody.Text = Loc.Get("setup.intro.sourceBody");
    }

    public IReadOnlyList<UIElement> GetAnimatedElements()
    {
        return new UIElement[] { _eyebrow, _headline, _lead, _projectCard, _sourceCard };
    }

    private static Border CreateEyebrow(string text, out TextBlock textBlock)
    {
        textBlock = new TextBlock
        {
            Text = text,
            FontSize = 11.5,
            FontWeight = FontWeights.Bold,
            Foreground = SetupPageUi.EyebrowBrush,
            FontFamily = SetupFonts.SFProDisplayFont
        };
        return new Border
        {
            Background = Brushes.Transparent,
            BorderBrush = Brushes.Transparent,
            BorderThickness = new Thickness(0),
            CornerRadius = new CornerRadius(0),
            Padding = new Thickness(0),
            Margin = new Thickness(0, 0, 0, 18),
            HorizontalAlignment = HorizontalAlignment.Left,
            Child = textBlock
        };
    }

    private static Border CreateInfoCard(string title, string body, out TextBlock titleBlock, out TextBlock bodyBlock)
    {
        var stack = new StackPanel();
        titleBlock = new TextBlock
        {
            Text = title,
            FontSize = 13,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 7)
        };
        stack.Children.Add(titleBlock);

        bodyBlock = new TextBlock
        {
            Text = body,
            FontSize = 13,
            FontWeight = FontWeights.Bold,
            LineHeight = 20,
            TextWrapping = TextWrapping.Wrap,
            Foreground = SetupPageUi.MutedBodyBrush,
            FontFamily = SetupFonts.SFProDisplayFont
        };
        stack.Children.Add(bodyBlock);

        return new Border
        {
            Background = SetupPageUi.CardBackgroundBrush,
            BorderBrush = SetupPageUi.CardBorderBrush,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(14),
            Padding = new Thickness(16, 14, 16, 14),
            Margin = new Thickness(0, 0, 0, 10),
            Child = stack
        };
    }
}

file static class SetupPageUi
{
    internal static readonly SolidColorBrush SecondaryTextBrush = CreateFrozenBrush(204, 255, 255, 255);
    internal static readonly SolidColorBrush SurfaceBrush = CreateFrozenBrush(255, 26, 26, 26);
    internal static readonly SolidColorBrush ContainerBorderBrush = CreateFrozenBrush(255, 60, 60, 60);
    internal static readonly SolidColorBrush AccentBlueBrush = CreateFrozenBrush(255, 10, 122, 255);
    internal static readonly SolidColorBrush SuccessGreenBrush = CreateFrozenBrush(255, 48, 209, 88);
    internal static readonly SolidColorBrush FailureRedBrush = CreateFrozenBrush(255, 255, 69, 58);
    internal static readonly SolidColorBrush StepCurrentBrush = CreateFrozenBrush(255, 220, 220, 220);
    internal static readonly SolidColorBrush StepCompletedBrush = CreateFrozenBrush(153, 255, 255, 255);
    internal static readonly SolidColorBrush StepPendingBrush = CreateFrozenBrush(136, 255, 255, 255);
    internal static readonly SolidColorBrush EyebrowBrush = CreateFrozenBrush(224, 255, 255, 255);
    internal static readonly SolidColorBrush MutedBodyBrush = CreateFrozenBrush(196, 255, 255, 255);
    internal static readonly SolidColorBrush CardBackgroundBrush = CreateFrozenBrush(255, 18, 18, 22);
    internal static readonly SolidColorBrush CardBorderBrush = CreateFrozenBrush(34, 255, 255, 255);
    internal static readonly SolidColorBrush FinishBadgeStrokeBrush = CreateFrozenBrush(48, 48, 209, 88);
    internal static readonly SolidColorBrush FinishRingBrush = CreateFrozenBrush(32, 255, 255, 255);
    internal static readonly RadialGradientBrush FinishGlowBrush = CreateFrozenRadialGlow();
    internal static readonly LinearGradientBrush FinishBadgeFillBrush = CreateFrozenBadgeFill();
    internal static readonly Geometry FinishCheckGeometry = CreateFrozenGeometry("M 4 18 L 16 30 L 40 4");
    internal static readonly CubicEase EaseOutCubic = CreateFrozenCubicOut();

    internal static SolidColorBrush CreateFrozenBrush(byte a, byte r, byte g, byte b)
    {
        var brush = new SolidColorBrush(Color.FromArgb(a, r, g, b));
        brush.Freeze();
        return brush;
    }

    private static RadialGradientBrush CreateFrozenRadialGlow()
    {
        var brush = new RadialGradientBrush(Color.FromArgb(90, 48, 209, 88), Color.FromArgb(0, 48, 209, 88));
        brush.Freeze();
        return brush;
    }

    private static LinearGradientBrush CreateFrozenBadgeFill()
    {
        var brush = new LinearGradientBrush(Color.FromArgb(255, 16, 34, 22), Color.FromArgb(255, 12, 23, 16), 90);
        brush.Freeze();
        return brush;
    }

    private static Geometry CreateFrozenGeometry(string data)
    {
        var geometry = Geometry.Parse(data);
        geometry.Freeze();
        return geometry;
    }

    private static CubicEase CreateFrozenCubicOut()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        ease.Freeze();
        return ease;
    }

    internal static void ConfigureTextRendering(DependencyObject target)
    {
        TextOptions.SetTextFormattingMode(target, TextFormattingMode.Ideal);
        TextOptions.SetTextRenderingMode(target, TextRenderingMode.Grayscale);
        TextOptions.SetTextHintingMode(target, TextHintingMode.Animated);
    }

    internal static Grid CreateFourRowGrid()
    {
        var grid = new Grid();
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
        return grid;
    }

    internal static TextBlock CreateHeadline(string text, bool wrap = false)
    {
        var headline = new TextBlock
        {
            Text = text,
            FontSize = 28,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 12)
        };
        if (wrap)
        {
            headline.TextWrapping = TextWrapping.Wrap;
            headline.TextAlignment = TextAlignment.Left;
        }
        Grid.SetRow(headline, 0);
        return headline;
    }
}

public class DirectoryPage : UserControl, ISetupAnimatedPage
{
    private readonly TextBox _pathBox;
    private readonly TextBlock _headline;
    private readonly TextBlock _description;
    private readonly Border _container;
    private readonly TextBlock _browseText;

    public DirectoryPage(string initialInstallPath)
    {
        SetupPageUi.ConfigureTextRendering(this);
        var grid = SetupPageUi.CreateFourRowGrid();

        _headline = SetupPageUi.CreateHeadline(Loc.Get("setup.directory.headline"));
        grid.Children.Add(_headline);

        _description = new TextBlock
        {
            Text = Loc.Get("setup.directory.description"),
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            Foreground = SetupPageUi.SecondaryTextBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 24)
        };
        Grid.SetRow(_description, 1);
        grid.Children.Add(_description);

        _container = new Border
        {
            Background = SetupPageUi.SurfaceBrush,
            BorderBrush = SetupPageUi.ContainerBorderBrush,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(12, 10, 12, 10)
        };

        var pathPanel = new Grid();
        pathPanel.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Auto) });
        pathPanel.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        pathPanel.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Auto) });

        var folderIcon = new TextBlock
        {
            Text = "\uE8B7",
            FontSize = 16,
            FontFamily = new System.Windows.Media.FontFamily("pack://application:,,,/Fonts/#Segoe MDL2 Assets, Segoe Fluent Icons, Segoe MDL2 Assets, Segoe UI Symbol, Segoe UI"),
            Foreground = SetupPageUi.SecondaryTextBrush,
            Margin = new Thickness(0, 0, 12, 0),
            VerticalAlignment = VerticalAlignment.Center
        };
        Grid.SetColumn(folderIcon, 0);
        pathPanel.Children.Add(folderIcon);

        _pathBox = new TextBox
        {
            Text = initialInstallPath,
            FontSize = 13,
            FontWeight = FontWeights.Bold,
            FontFamily = SetupFonts.SFProDisplayFont,
            Background = System.Windows.Media.Brushes.Transparent,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            BorderThickness = new Thickness(0),
            VerticalContentAlignment = VerticalAlignment.Center,
            Padding = new Thickness(0)
        };
        Grid.SetColumn(_pathBox, 1);
        pathPanel.Children.Add(_pathBox);

        var browseButton = new Button
        {
            Height = 32,
            Padding = new Thickness(12, 0, 12, 0),
            Margin = new Thickness(12, 0, 0, 0),
            FontSize = 13,
            FontWeight = FontWeights.Bold,
            FontFamily = SetupFonts.SFProDisplayFont,
            Background = SetupPageUi.AccentBlueBrush,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            BorderThickness = new Thickness(0),
            Cursor = Cursors.Hand
        };

        _browseText = new TextBlock
        {
            Text = Loc.Get("setup.directory.browse"),
            FontWeight = FontWeights.Bold,
            FontFamily = SetupFonts.SFProDisplayFont,
            VerticalAlignment = VerticalAlignment.Center
        };
        browseButton.Content = _browseText;
        browseButton.Click += BrowseButton_Click;

        var buttonTemplate = new ControlTemplate(typeof(Button));
        var buttonBorder = new FrameworkElementFactory(typeof(VNotch.Controls.GlassButtonChrome));
        buttonBorder.Name = "border";
        buttonBorder.SetValue(VNotch.Controls.GlassButtonChrome.IsGlassEnabledProperty, true);
        buttonBorder.SetValue(Border.BackgroundProperty, new TemplateBindingExtension(Button.BackgroundProperty));
        buttonBorder.SetValue(Border.CornerRadiusProperty, new CornerRadius(6));
        buttonBorder.SetValue(Border.PaddingProperty, new TemplateBindingExtension(Button.PaddingProperty));
        var contentPresenter = new FrameworkElementFactory(typeof(ContentPresenter));
        contentPresenter.SetValue(ContentPresenter.HorizontalAlignmentProperty, HorizontalAlignment.Center);
        contentPresenter.SetValue(ContentPresenter.VerticalAlignmentProperty, VerticalAlignment.Center);
        buttonBorder.AppendChild(contentPresenter);
        buttonTemplate.VisualTree = buttonBorder;

        var hoverBrush = new SolidColorBrush(Color.FromRgb(45, 155, 255));
        hoverBrush.Freeze();
        var pressBrush = new SolidColorBrush(Color.FromRgb(0, 108, 214));
        pressBrush.Freeze();

        var hoverTrigger = new Trigger { Property = UIElement.IsMouseOverProperty, Value = true };
        hoverTrigger.Setters.Add(new Setter(Border.BackgroundProperty, hoverBrush, "border"));
        buttonTemplate.Triggers.Add(hoverTrigger);

        var pressTrigger = new Trigger { Property = System.Windows.Controls.Primitives.ButtonBase.IsPressedProperty, Value = true };
        pressTrigger.Setters.Add(new Setter(Border.BackgroundProperty, pressBrush, "border"));
        buttonTemplate.Triggers.Add(pressTrigger);

        browseButton.Template = buttonTemplate;

        Grid.SetColumn(browseButton, 2);
        pathPanel.Children.Add(browseButton);

        _container.Child = pathPanel;
        Grid.SetRow(_container, 2);
        grid.Children.Add(_container);

        Content = grid;
    }

    public void RefreshLocalization()
    {
        _headline.Text = Loc.Get("setup.directory.headline");
        _description.Text = Loc.Get("setup.directory.description");
        _browseText.Text = Loc.Get("setup.directory.browse");
    }

    public IReadOnlyList<UIElement> GetAnimatedElements()
    {
        return new UIElement[] { _headline, _description, _container };
    }

    public string InstallPath
    {
        get => _pathBox?.Text ?? string.Empty;
        set { if (_pathBox != null) _pathBox.Text = value; }
    }

    private void BrowseButton_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new Microsoft.Win32.SaveFileDialog
        {
            Title = Loc.Get("setup.directory.headline"),
            FileName = "V-Notch",
            Filter = "Folder|*.none",
            CheckFileExists = false,
            CheckPathExists = false
        };

        if (dialog.ShowDialog() == true && _pathBox != null)
        {
            var selectedPath = System.IO.Path.GetDirectoryName(dialog.FileName);
            if (string.IsNullOrEmpty(selectedPath))
            {
                selectedPath = System.IO.Path.GetPathRoot(dialog.FileName);
            }

            if (!string.IsNullOrEmpty(selectedPath))
            {
                var folderName = System.IO.Path.GetFileName(selectedPath.TrimEnd('\\', '/'));
                if (!string.Equals(folderName, "V-Notch", StringComparison.OrdinalIgnoreCase))
                {
                    selectedPath = System.IO.Path.Combine(selectedPath, "V-Notch");
                }
                _pathBox.Text = selectedPath;
            }
        }
    }
}

public class StartupOptionsPage : UserControl, ISetupAnimatedPage
{
    private readonly TextBlock _headline;
    private readonly TextBlock _description;
    private readonly CheckBox _checkbox;

    public StartupOptionsPage(bool startWithWindows)
    {
        SetupPageUi.ConfigureTextRendering(this);
        var grid = SetupPageUi.CreateFourRowGrid();

        _headline = SetupPageUi.CreateHeadline(Loc.Get("setup.startup.headline"));
        grid.Children.Add(_headline);

        _description = new TextBlock
        {
            Text = Loc.Get("setup.startup.description"),
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            Foreground = SetupPageUi.SecondaryTextBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 32)
        };
        Grid.SetRow(_description, 1);
        grid.Children.Add(_description);

        _checkbox = new CheckBox
        {
            Content = Loc.Get("setup.startup.checkbox"),
            IsChecked = startWithWindows,
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont
        };
        Grid.SetRow(_checkbox, 2);
        grid.Children.Add(_checkbox);

        Content = grid;
    }

    public void RefreshLocalization()
    {
        _headline.Text = Loc.Get("setup.startup.headline");
        _description.Text = Loc.Get("setup.startup.description");
        _checkbox.Content = Loc.Get("setup.startup.checkbox");
    }

    public IReadOnlyList<UIElement> GetAnimatedElements()
    {
        return new UIElement[] { _headline, _description, _checkbox };
    }

    public bool StartWithWindows => _checkbox.IsChecked == true;
}

public class CancelSetupPage : UserControl, ISetupAnimatedPage
{
    private readonly TextBlock _headline;
    private readonly TextBlock _description;
    private readonly Border _warningCard;
    private readonly TextBlock _warningTitle;
    private readonly TextBlock _warningBody;

    public CancelSetupPage()
    {
        SetupPageUi.ConfigureTextRendering(this);
        var grid = SetupPageUi.CreateFourRowGrid();

        _headline = SetupPageUi.CreateHeadline(Loc.Get("setup.cancel.headline"));
        grid.Children.Add(_headline);

        _description = new TextBlock
        {
            Text = Loc.Get("setup.cancel.description"),
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            LineHeight = 22,
            Foreground = SetupPageUi.SecondaryTextBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 24),
            TextWrapping = TextWrapping.Wrap
        };
        Grid.SetRow(_description, 1);
        grid.Children.Add(_description);

        _warningCard = CreateWarningCard(out _warningTitle, out _warningBody);
        Grid.SetRow(_warningCard, 2);
        grid.Children.Add(_warningCard);

        Content = grid;
    }
    public void RefreshLocalization()
    {
        _headline.Text = Loc.Get("setup.cancel.headline");
        _description.Text = Loc.Get("setup.cancel.description");
        _warningTitle.Text = Loc.Get("setup.cancel.warningTitle");
        _warningBody.Text = Loc.Get("setup.cancel.warningBody");
    }

    public IReadOnlyList<UIElement> GetAnimatedElements()
    {
        return new UIElement[] { _headline, _description, _warningCard };
    }

    private static Border CreateWarningCard(out TextBlock titleBlock, out TextBlock bodyBlock)
    {
        var stack = new StackPanel();
        titleBlock = new TextBlock
        {
            Text = Loc.Get("setup.cancel.warningTitle"),
            FontSize = 13,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 6),
            TextWrapping = TextWrapping.Wrap
        };
        stack.Children.Add(titleBlock);

        bodyBlock = new TextBlock
        {
            Text = Loc.Get("setup.cancel.warningBody"),
            FontSize = 13,
            FontWeight = FontWeights.Bold,
            LineHeight = 20,
            Foreground = SetupPageUi.MutedBodyBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            TextWrapping = TextWrapping.Wrap
        };
        stack.Children.Add(bodyBlock);

        return new Border
        {
            Background = SetupPageUi.CardBackgroundBrush,
            BorderBrush = SetupPageUi.CardBorderBrush,
            BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(14),
            Padding = new Thickness(16, 14, 16, 14),
            Child = stack
        };
    }
}

public class InstallProgressPage : UserControl, ISetupAnimatedPage
{
    private readonly TextBlock _headline;
    private readonly TextBlock _status;
    private readonly ProgressBar _progressBar;

    public InstallProgressPage()
    {
        SetupPageUi.ConfigureTextRendering(this);
        var grid = SetupPageUi.CreateFourRowGrid();

        _headline = SetupPageUi.CreateHeadline(Loc.Get("setup.install.headline"), wrap: true);
        grid.Children.Add(_headline);

        _status = new VNotch.Controls.NumberFlowText
        {
            Text = Loc.Get("setup.install.copying"),
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            TextWrapping = TextWrapping.Wrap,
            LineHeight = 21,
            Foreground = SetupPageUi.SecondaryTextBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            TextAlignment = TextAlignment.Left,
            MinHeight = 42,
            Margin = new Thickness(0, 0, 0, 20)
        };
        Grid.SetRow(_status, 1);
        grid.Children.Add(_status);

        _progressBar = new ProgressBar
        {
            Height = 8,
            IsIndeterminate = true,
            Background = SetupPageUi.SurfaceBrush,
            Foreground = SetupPageUi.SuccessGreenBrush,
            BorderThickness = new Thickness(0)
        };
        Grid.SetRow(_progressBar, 2);
        grid.Children.Add(_progressBar);

        Content = grid;
    }

    public void RefreshLocalization()
    {
        _headline.Text = Loc.Get("setup.install.headline");
        _status.Text = Loc.Get("setup.install.copying");
    }

    public IReadOnlyList<UIElement> GetAnimatedElements()
    {
        return new UIElement[] { _headline, _status, _progressBar };
    }

    internal string StatusText => _status.Text;
    internal bool IsProgressIndeterminate => _progressBar.IsIndeterminate;

    public void ShowIndeterminate(string status)
    {
        _status.Text = status;
        _progressBar.IsIndeterminate = true;
        _progressBar.Value = 0;
        _progressBar.Foreground = SetupPageUi.SuccessGreenBrush;
    }

    public void SetProgress(int current, int total, string status)
    {
        _status.Text = status;
        _progressBar.IsIndeterminate = false;
        _progressBar.Minimum = 0;
        _progressBar.Maximum = Math.Max(1, total);
        _progressBar.Value = Math.Min(Math.Max(0, current), _progressBar.Maximum);
        _progressBar.Foreground = SetupPageUi.SuccessGreenBrush;
    }

    public void ShowFailure(string errorMessage)
    {
        _status.Text = Loc.Get("setup.install.failed", errorMessage);
        _progressBar.IsIndeterminate = false;
        _progressBar.Minimum = 0;
        _progressBar.Maximum = 1;
        _progressBar.Value = 0;
        _progressBar.Foreground = SetupPageUi.FailureRedBrush;
    }
}

public class FinishPage : UserControl, ISetupAnimatedPage
{
    private readonly Grid _icon;
    private readonly Ellipse _glow;
    private readonly System.Windows.Shapes.Path _checkPath;
    private readonly double _checkDashUnits;
    private readonly TextBlock _headline;
    private readonly TextBlock _description;
    private readonly CheckBox _checkbox;

    public FinishPage(bool launchAfterInstall)
    {
        TextOptions.SetTextFormattingMode(this, TextFormattingMode.Ideal);
        TextOptions.SetTextRenderingMode(this, TextRenderingMode.Grayscale);
        TextOptions.SetTextHintingMode(this, TextHintingMode.Animated);

        var grid = new Grid();
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Auto) });
        grid.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });

        _icon = new Grid
        {
            Width = 84,
            Height = 84,
            Margin = new Thickness(0, 0, 0, 24),
            HorizontalAlignment = HorizontalAlignment.Left,
            RenderTransformOrigin = new Point(0.5, 0.5)
        };

        _glow = new Ellipse
        {
            Width = 84,
            Height = 84,
            Fill = SetupPageUi.FinishGlowBrush,
            Opacity = 0
        };
        _icon.Children.Add(_glow);

        var badge = new Ellipse
        {
            Width = 72,
            Height = 72,
            Fill = SetupPageUi.FinishBadgeFillBrush,
            Stroke = SetupPageUi.FinishBadgeStrokeBrush,
            StrokeThickness = 1.5,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center
        };
        _icon.Children.Add(badge);

        var ring = new Ellipse
        {
            Width = 62,
            Height = 62,
            Stroke = SetupPageUi.FinishRingBrush,
            StrokeThickness = 1,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center
        };
        _icon.Children.Add(ring);

        var checkContainer = new Viewbox
        {
            Width = 44,
            Height = 34,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            Margin = new Thickness(0, 2, 0, 0),
            Stretch = Stretch.Uniform
        };

        _checkPath = new System.Windows.Shapes.Path
        {
            Data = SetupPageUi.FinishCheckGeometry,
            Stroke = SetupPageUi.SuccessGreenBrush,
            StrokeThickness = 5.5,
            StrokeStartLineCap = PenLineCap.Round,
            StrokeEndLineCap = PenLineCap.Round,
            StrokeLineJoin = PenLineJoin.Round,
            Stretch = Stretch.Fill
        };

        var checkPathLength = CalculatePathLength(_checkPath.Data);
        _checkDashUnits = checkPathLength / _checkPath.StrokeThickness;
        _checkPath.StrokeDashArray = new DoubleCollection { _checkDashUnits, _checkDashUnits };
        _checkPath.StrokeDashOffset = _checkDashUnits;

        checkContainer.Child = _checkPath;
        _icon.Children.Add(checkContainer);

        Grid.SetRow(_icon, 0);
        grid.Children.Add(_icon);

        _headline = new TextBlock
        {
            Text = Loc.Get("setup.finish.headline"),
            FontSize = 28,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            Margin = new Thickness(0, 0, 0, 12)
        };
        Grid.SetRow(_headline, 1);
        grid.Children.Add(_headline);

        _description = new TextBlock
        {
            Text = Loc.Get("setup.finish.description"),
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            Foreground = SetupPageUi.SecondaryTextBrush,
            FontFamily = SetupFonts.SFProDisplayFont,
            LineHeight = 22,
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(0, 0, 0, 24)
        };
        Grid.SetRow(_description, 2);
        grid.Children.Add(_description);

        _checkbox = new CheckBox
        {
            Content = Loc.Get("setup.finish.launch"),
            IsChecked = launchAfterInstall,
            FontSize = 14,
            FontWeight = FontWeights.Bold,
            Foreground = VNotch.Services.UiPalette.PrimaryBrush,
            FontFamily = SetupFonts.SFProDisplayFont
        };
        Grid.SetRow(_checkbox, 3);
        grid.Children.Add(_checkbox);

        Content = grid;
    }

    public void RefreshLocalization()
    {
        _headline.Text = Loc.Get("setup.finish.headline");
        _description.Text = Loc.Get("setup.finish.description");
        _checkbox.Content = Loc.Get("setup.finish.launch");
    }

    public IReadOnlyList<UIElement> GetAnimatedElements()
    {
        return new UIElement[] { _icon, _headline, _description, _checkbox };
    }

    public bool LaunchAfterInstall => _checkbox.IsChecked == true;

    public void OnPageEntered()
    {
        StartFinishIconAnimation(_glow, _checkPath, _checkDashUnits);
    }

    private static void StartFinishIconAnimation(Ellipse glow, System.Windows.Shapes.Path checkPath, double dashUnits)
    {
        glow.BeginAnimation(OpacityProperty, null);
        checkPath.BeginAnimation(Shape.StrokeDashOffsetProperty, null);
        glow.Opacity = 0;
        checkPath.StrokeDashOffset = dashUnits;

        var glowFade = new DoubleAnimation
        {
            From = 0,
            To = 1,
            BeginTime = TimeSpan.FromMilliseconds(40),
            Duration = TimeSpan.FromMilliseconds(260),
            EasingFunction = SetupPageUi.EaseOutCubic
        };

        var drawCheck = new DoubleAnimation
        {
            From = dashUnits,
            To = 0,
            BeginTime = TimeSpan.FromMilliseconds(10),
            Duration = TimeSpan.FromMilliseconds(520),
            EasingFunction = SetupPageUi.EaseOutCubic
        };

        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(glowFade, VNotch.Services.AnimationConfig.TargetFps);
        glow.BeginAnimation(OpacityProperty, glowFade);
        System.Windows.Media.Animation.Timeline.SetDesiredFrameRate(drawCheck, VNotch.Services.AnimationConfig.TargetFps);
        checkPath.BeginAnimation(Shape.StrokeDashOffsetProperty, drawCheck);
    }

    private static double CalculatePathLength(Geometry geometry)
    {
        var pathGeometry = geometry.GetFlattenedPathGeometry();
        double length = 0;

        foreach (var figure in pathGeometry.Figures)
        {
            var currentPoint = figure.StartPoint;

            foreach (var segment in figure.Segments)
            {
                if (segment is PolyLineSegment polyLineSegment)
                {
                    foreach (var point in polyLineSegment.Points)
                    {
                        length += (point - currentPoint).Length;
                        currentPoint = point;
                    }
                }
                else if (segment is LineSegment lineSegment)
                {
                    length += (lineSegment.Point - currentPoint).Length;
                    currentPoint = lineSegment.Point;
                }
            }
        }

        return length;
    }
}
