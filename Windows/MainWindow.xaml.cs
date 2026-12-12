using System.Diagnostics;
using System.Text;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using System.Windows.Threading;
using Microsoft.Win32;
using VNotch.Contracts;
using VNotch.Controllers;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Services;
using VNotch.ViewModels;
using static VNotch.Services.AnimationPrimitives;
using static VNotch.Services.Win32Interop;
using POINT = VNotch.Services.Win32Interop.POINT;
using RECT = VNotch.Services.Win32Interop.RECT;
namespace VNotch;

public partial class MainWindow : Window
{
    #region Fields

    private readonly ISettingsService _settingsService;
    private readonly NotchManager _notchManager;
    internal NotchManager NotchManager => _notchManager;
    private readonly IMediaDetectionService _mediaService;
    private readonly IUpdateService? _updateService;
    private readonly ShellViewModel _viewModel;
    private readonly UiScheduledTimer _updateTimer;
    private readonly UiScheduledTimer _updateCheckTimer;
    private readonly ZOrderManager _zOrderManager;
    private readonly UiScheduledTimer _hoverCollapseTimer;
    private readonly UiScheduledTimer _hoverThumbnailDelayTimer;
    private readonly UiScheduledTimer _compactThumbnailHoverLeaveTimer;

    private bool _isDraggingVolume = false;
    private NotchSettings _settings;

    private readonly NotchShellState _shellState = new();
    internal NotchShellState ShellState => _shellState;
    private const string CollapseBlockedLogTag = "COLLAPSE-BLOCKED";
    private const string CollapseTriggerLogTag = "COLLAPSE-TRIGGER";

    private bool _isNotchVisible
    {
        get => _shellState.IsNotchVisible;
        set => _shellState.IsNotchVisible = value;
    }
    private bool _isHiddenByFullscreen
    {
        get => _shellState.IsHiddenByFullscreen;
        set => _shellState.IsHiddenByFullscreen = value;
    }

    private IntPtr _hwnd => _shellState.Hwnd;

    private readonly OverlayWindowController _overlayWindow;
    private readonly ClipboardListenerController _clipboardListener;
    private readonly ISpotlightController _spotlightController;
    private bool _spotlightMorphSessionActive;
    private bool _spotlightMorphOwnsNotchVisibility;
    private bool _spotlightReturnHandoffActive;
    private BlurEffect? _spotlightReturnContentBlur;
    private double _spotlightRestoreNotchOpacity = 1;
    private double _spotlightRestoreShadowOpacity = 1;
    private bool _spotlightRestoreNotchHitTesting = true;
    private UiScheduledTimer? _fullscreenRecheckTimer;
    private bool _isTrayMenuOpen
    {
        get => _shellState.IsTrayMenuOpen;
        set => _shellState.IsTrayMenuOpen = value;
    }

    private readonly BatteryModule _batteryModule;
    private readonly CalendarModule _calendarModule;
    private readonly BluetoothModule _bluetoothModule;
    private readonly PrivacyIndicatorModule _privacyModule;
    private readonly WeatherModule _weatherModule;
    private readonly SystemMonitorModule _systemMonitorModule;
    private readonly IModuleLifecycleManager _moduleHost;

    private readonly MediaDisplayController _mediaDisplayController;
    private readonly FullscreenAutoHideController _fullscreenController;
    private readonly BluetoothNotificationController _bluetoothController;

    // Greeting, hover and in-view effects also animate without navigation.
    private bool _isVisualAnimationActive;
    internal bool IsAnimating { get => _isAnimating; set => _isAnimating = value; }
    private bool _isAnimating
    {
        get => _isVisualAnimationActive || _transitionCoordinator.IsTransitionActive ||
            _clockResizeGeneration == _viewTransitionGeneration;
        set
        {
            _isVisualAnimationActive = value;
            // Drive the liquid-glass refresh rate off notch motion: full rate while
            UpdateGlassMotionState();
        }
    }

    private bool _isExpanded
    {
        get
        {
            var snapshot = _transitionCoordinator.Snapshot;
            return snapshot.CurrentView != VNotch.Models.NotchView.Compact &&
                snapshot.TargetView != VNotch.Models.NotchView.Compact;
        }
    }

    private bool _isStartupLayoutReady = false;
    private bool _pendingStartupClickToggle = false;
    private double _collapsedWidth
    {
        get => _shellState.CollapsedWidth;
        set => _shellState.CollapsedWidth = value;
    }
    private double _collapsedHeight
    {
        get => _shellState.CollapsedHeight;
        set => _shellState.CollapsedHeight = value;
    }
    private bool _modeTransitionPending;
    private double _expandedWidth => _shellState.ExpandedWidth;
    private double _expandedHeight
    {
        get => _shellState.ExpandedHeight;
        set => _shellState.ExpandedHeight = value;
    }
    private double _cornerRadiusCollapsed
    {
        get => _shellState.CornerRadiusCollapsed;
        set => _shellState.CornerRadiusCollapsed = value;
    }
    private double _cornerRadiusExpanded => _shellState.CornerRadiusExpanded;
    private int _fixedX => _shellState.FixedX;
    private int _fixedY => _shellState.FixedY;
    private int _windowWidth => _shellState.WindowWidth;
    private int _windowHeight { get => _shellState.WindowHeight; set => _shellState.WindowHeight = value; }

    private MediaInfo? _currentMediaInfo;
    private bool _isMusicCompactMode = false;
    private bool _isCompactThumbnailHovered = false;
    private const double CompactThumbnailHoverExitMargin = 22.0;
    private DateTime _lastMediaActionTime = DateTime.MinValue;

    private bool _isDraggingNotch = false;
    private bool _hasActuallyDragged = false;
    private Point _notchDragStartMouse;
    private int _notchDragStartFixedX;
    private int _notchDragStartFixedY;

    private readonly VNotch.Controllers.CompactPillArbiter _compactPillArbiter = new();
    internal VNotch.Controllers.NotchTransitionCoordinator TransitionCoordinator => _transitionCoordinator;
    private readonly VNotch.Controllers.NotchTransitionCoordinator _transitionCoordinator;
    private readonly bool _ownsTransitionCoordinator;
    private readonly Func<NotchView, string, bool> _canInitiateTransition;
    private readonly Func<bool> _isExpandedCheck;
    private readonly VNotch.Presenters.GlassMaterialClipPresenter _glassMaterialPresenter;
    private VNotch.Presenters.NotchShellPresenter? _notchShellPresenter;
    private VNotch.Presenters.NotchContentTransitionPresenter? _notchContentPresenter;

    private int _viewTransitionGeneration => (int)_transitionCoordinator.ActiveTransitionId;

    private static readonly TimeSpan LyricsUpdateInterval = TimeSpan.FromMilliseconds(33);
    private static readonly TimeSpan VolumeSyncInterval = TimeSpan.FromMilliseconds(500);

    private readonly UiScheduledTimer _lyricsTimer;
    private readonly UiScheduledTimer _volumeSyncTimer;

    private static readonly SolidColorBrush _brushCharging = CreateFrozenBrush(48, 209, 88);
    private static readonly SolidColorBrush _brushLowBattery = CreateFrozenBrush(255, 59, 48);
    private static readonly SolidColorBrush _brushBlack = CreateFrozenBrush(0, 0, 0);
    private static readonly SolidColorBrush _brushTransparent = CreateFrozenBrush(0, 0, 0, 0);

    private static SolidColorBrush CreateFrozenBrush(byte r, byte g, byte b, byte a = 255)
    {
        var brush = new SolidColorBrush(Color.FromArgb(a, r, g, b));
        brush.Freeze();
        return brush;
    }

    private bool _isUpdateAvailable = false;
    private UpdateInfo? _availableUpdate = null;
    private bool _isUpdateInstalling = false;
    private int _updateCheckGeneration;
    private int _updateVisibilityGeneration;
    private DateTime _suspendTopmostUntilUtc
    {
        get => _shellState.SuspendTopmostUntilUtc;
        set => _shellState.SuspendTopmostUntilUtc = value;
    }

    #endregion

#pragma warning disable S107 // WPF Main window composition root accepts injected modules and sets up initial UI event wiring
    public MainWindow(
        ISettingsService settingsService,
        IMediaDetectionService mediaService,
        ShellViewModel viewModel,
        IUpdateService updateService,
        IModuleLifecycleManager moduleHost,
        BatteryModule batteryModule,
        CalendarModule calendarModule,
        BluetoothModule bluetoothModule,
        PrivacyIndicatorModule privacyIndicatorModule,
        WeatherModule weatherModule,
        SystemMonitorModule systemMonitorModule,
        ISpotlightController spotlightController,
        VNotch.Controllers.NotchTransitionCoordinator? transitionCoordinator = null,
        VNotch.Services.Clipboard.ClipboardHistoryStore? clipboardHistoryStore = null,
        Func<AudioMixerService>? audioMixerFactory = null, Func<IVolumeService>? volumeFactory = null)
    {
        InitializeComponent();
        // The glyph follows the label in XAML, so a name lookup can miss the first opacity change.
        BatteryPercent.SetBinding(OpacityProperty,
            new System.Windows.Data.Binding(nameof(Opacity)) { Source = BatteryGlyph });
        InitializeShellCornerRadiusSync();
        MusicCompactContent.Loaded += (_, _) => { MusicCompactContent.LayoutUpdated -= CacheCompactThumbnailRestOffset; MusicCompactContent.LayoutUpdated += CacheCompactThumbnailRestOffset; };
        MusicCompactContent.Unloaded += (_, _) => MusicCompactContent.LayoutUpdated -= CacheCompactThumbnailRestOffset;
        System.Windows.Input.InputManager.Current.PreProcessInput += BlockGreetingInput;
        _glassMaterialPresenter = new(GlassMaterialClipHost,
            GlassBackdropHost, GlassTintOverlay, GlassGrainOverlay,
            GlassDepthRimBorder, GlassCoolRimBorder, GlassWarmRimBorder,
            GlassFresnelBloomBorder, GlassFresnelBorder, GlassInnerFresnelBorder,
            GlassRimBorder, GlassSpecularBorder, GlassDarkOverlay);
        LocalizedPresentation.Apply(this);
        _mediaUpdates = new(action => Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Background, action), ApplyMediaUpdate);
        Language = System.Windows.Markup.XmlLanguage.GetLanguage(Loc.GetCulture().IetfLanguageTag);
        _ownsTransitionCoordinator = transitionCoordinator == null;
        _transitionCoordinator = transitionCoordinator ?? new VNotch.Controllers.NotchTransitionCoordinator();
        _canInitiateTransition = CanStartViewTransition;
        _transitionCoordinator.CanInitiateTransition = _canInitiateTransition;
        _transitionCoordinator.StateChanged += OnCoordinatorStateChanged;
        _transitionCoordinator.TransitionRequested += OnTransitionRequested;

        _notchShellPresenter = new VNotch.Presenters.NotchShellPresenter(new VNotch.Presenters.NotchShellViewRefs
        {
            NotchBorder = NotchBorder,
            NotchContainer = NotchContainer,
            AnimateCornerRadius = (radius, dur) => AnimateCornerRadius(radius, dur),
            CornerRadiusBuilder = MakeNotchCornerRadius,
            IsSessionCurrent = sessionId => !_cleanedUp && sessionId == _transitionCoordinator.ActiveTransitionId
        });
        _notchContentPresenter = new VNotch.Presenters.NotchContentTransitionPresenter(new VNotch.Presenters.NotchContentViewRefs
        {
            ExpandedContent = ExpandedContent,
            TimerContent = TimerContent,
            AudioContent = AudioContent,
            AudioScrollViewer = AudioScrollViewer,
            SecondaryContent = SecondaryContent,
            CameraContent = CameraContent,
            AiUsageContent = AiUsageContent,
            IsSessionCurrent = sessionId => !_cleanedUp && sessionId == _transitionCoordinator.ActiveTransitionId
        });
        _viewModel = viewModel;
        DataContext = _viewModel;
        MediaPlayback.Attach(_viewModel.Media, mediaService);
        _viewModel.Media.PlayPauseToggled += OnViewModelPlayPauseToggled;
        MediaPlayback.BufferingChanged += value => MusicViz.IsBuffering = value;
        CountdownWidget.Attach(_viewModel.Timer);
        CountdownWidget.Completed += (_, _) =>
        {
            WhiteNoiseService.OnTimerCompleted();
            OnCountdownCompleted();
        };
        CountdownWidget.KeyboardInputRequested += SetCountdownKeyboardInput;
        AudioContent.Attach(_viewModel.AudioMixer,
            audioMixerFactory ?? (() => throw new InvalidOperationException("Audio mixer was not supplied by the composition root.")),
            volumeFactory ?? (() => throw new InvalidOperationException("Volume service was not supplied by the composition root.")),
            () => _isAnimating, () => IsLiquidGlassEnabled);
        AudioContent.FitHeightRequested += AnimateAudioNotchHeight;
        AudioContent.OutputDeviceChanged += () =>
        {
            mediaService.InvalidateVolumeSessionCache();
            _volumeSynced = false;
        };
        _isExpandedCheck = () => _isExpanded || _isMusicExpanded;
        _viewModel.Progress.IsExpandedCheck = _isExpandedCheck;
        _viewModel.MediaInfoUpdated += ViewModel_MediaInfoUpdated;
        AnimationPrimitives.ApplyFpsToTree(this);
        _settingsService = settingsService;
        _settings = _settingsService.Load();
        // WPF registers a new window before assigning Owner, which requires a live presentation source.
        SettingsPreparation = new(Dispatcher, () => _settings, CreateSettingsWindow,
            () => spotlightController.IsHotkeyRegistered,
            () => _cleanedUp || PresentationSource.FromVisual(this) == null, () => _isAnimating);
        UpdateInvisibleTrayVisibility();
        ResolveSettingsMonitor();
        _notchManager = new NotchManager(this, _settings);
        _notchManager.GetAnchor = () => _shellState.HasFixedBounds ? NotchAnchor : null;
        _mediaService = mediaService;
        _updateService = updateService;
        if (_updateService != null)
        {
            _updateService.UpdateCheckCompleted += OnUpdateCheckCompleted;
        }
        _spotlightController = spotlightController;

        _mediaDisplayController = new MediaDisplayController();
        InitializeCameraController();
        _fullscreenController = new FullscreenAutoHideController(() => _hwnd, _settings,
            isAutoHideSuppressed: () => _isSecondaryView || _transitionCoordinator.TargetView == VNotch.Models.NotchView.Secondary,
            isVisibilityFrozen: () => IsScreenCaptureActive);
        _fullscreenController.HideStateChanged += FullscreenController_HideStateChanged;
        _fullscreenController.RecheckNeeded += ScheduleFullscreenRecheck;
        _moduleHost = moduleHost;
        _batteryModule = batteryModule;
        _batteryModule.BatteryUpdated += BatteryModule_BatteryUpdated;
        AnimationConfig.ReduceMotionChanged += OnReduceMotionChanged;

        _calendarModule = calendarModule;

        _bluetoothModule = bluetoothModule;
        _bluetoothModule.DeviceConnected += BluetoothModule_DeviceConnected;
        _bluetoothModule.DeviceDisconnected += BluetoothModule_DeviceDisconnected;

        _privacyModule = privacyIndicatorModule;
        _privacyModule.StateChanged += PrivacyModule_StateChanged;

        _weatherModule = weatherModule;
        VNotch.Services.AiUsage.AiAccountUsageMonitor.Shared.QuotaLow += OnAiQuotaLow;
        VNotch.Services.AiUsage.AiAccountUsageMonitor.Shared.ApplySettings(_settings);
        WeatherWidgetView.Attach(_weatherModule,
            _settings.EnableWeather && !_settings.EnableLocalOnlyMode && _settings.AllowOnlineWeather);

        _systemMonitorModule = systemMonitorModule;
        InitializeSystemMonitorPresenter();

        _collapsedWidth = GetCollapsedWidth();
        _collapsedHeight = GetCollapsedHeight();
        // Notifications can arrive before Loaded applies the collapsed layout.
        NotchBorder.Width = _collapsedWidth;
        NotchBorder.Height = _collapsedHeight;
        _expandedHeight = _settings.EnableDynamicIslandMode ? 154 : 147;
        _cornerRadiusCollapsed = GetCollapsedCornerRadius();

        _updateTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromSeconds(30)
        };
        _updateTimer.Tick += UpdateTimer_Tick;

        _updateCheckTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromSeconds(90)
        };
        _updateCheckTimer.Tick += UpdateCheckTimer_Tick;

        Func<bool> isTopmostSuspended = () => _isTrayMenuOpen || IsNetworkMenuOpen || IsDisplayMenuOpen || IsBatteryMenuOpen || IsBluetoothMenuOpen ||
            (_clipboardTrayView?.IsContextMenuOpen ?? false) || DateTime.UtcNow < _suspendTopmostUntilUtc;
        _zOrderManager = new ZOrderManager(
            getHwnd: () => _hwnd,
            isEffectivelyVisible: () => IsEffectivelyNotchVisible,
            isSuspended: isTopmostSuspended,
            stayBehindWindows: () => ShouldStayOnDesktopLayer,
            onForegroundChanged: OnForegroundWindowChanged);
        _clipboardListener = new ClipboardListenerController(
            () => _hwnd,
            () =>
            {
                if (IsEffectivelyNotchVisible)
                    Dispatcher.BeginInvoke(new Action(PlayClipboardPeek));
            });
        _overlayWindow = new OverlayWindowController(
            this,
            _shellState,
            () => IsEffectivelyNotchVisible,
            () => ShouldStayOnDesktopLayer,
            () => _zOrderManager.EnsureTopmost(force: true),
            HandleAppDeactivated,
            () =>
            {
                InvalidateGlassDpiScale();
                if (!_isDraggingNotch) ApplyNotchPlacement();
            },
            HandleClipboardUpdated);
        _overlayWindow.TargetScreen = () => MonitorSelection.Resolve(_settings);
        _overlayWindow.IsZOrderSuspended = isTopmostSuspended;
        _overlayWindow.IsPointInteractive = IsPointInteractive;
        NotchBorder.SizeChanged += NotchBorder_PositionSizeChanged;
        // Size the layered HWND before Show allocates its first rendering surface.
        _overlayWindow.SetInitialSize(OverlaySurfaceWidth, _expandedHeight);

        _lyricsTimer = new UiScheduledTimer(DispatcherPriority.Normal)
        {
            Interval = LyricsUpdateInterval
        };
        _lyricsTimer.Tick += LyricsTimer_Tick;

        _volumeSyncTimer = new UiScheduledTimer(DispatcherPriority.Background)
        {
            Interval = VolumeSyncInterval
        };
        _volumeSyncTimer.Tick += VolumeSyncTimer_Tick;
        InputMonitorService.MouseActionTriggered += GlobalMouseHook_MouseLeftButtonDown;

        _hoverCollapseTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(_settings.HoverCollapseDelay)
        };
        _hoverCollapseTimer.Tick += OnHoverCollapseTick;

        _hoverThumbnailDelayTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(_settings.HoverExpandDelay)
        };
        _hoverThumbnailDelayTimer.Tick += OnHoverThumbnailDelayTick;

        _compactThumbnailHoverLeaveTimer = new UiScheduledTimer
        {
            Interval = TimeSpan.FromMilliseconds(140)
        };
        _compactThumbnailHoverLeaveTimer.Tick += OnCompactThumbnailLeaveTick;

        _notchManager.HoverService.HoverEnter += HoverService_HoverEnter;
        _notchManager.HoverService.HoverLeave += HoverService_HoverLeave;
        _notchManager.HoverService.MousePositionChanged += HoverService_MousePositionChangedForDesktopReveal;

        Loaded += MainWindow_Loaded;
        Deactivated += MainWindow_Deactivated;

        InitializeClipboardHistory(clipboardHistoryStore);
        InitializeGestureController();
        _bluetoothController = new BluetoothNotificationController();
        InitializeBluetoothNotificationController();
        InitializeIdleAutoHide();
    }
#pragma warning restore S107

    private void OnHoverCollapseTick(object? sender, EventArgs e)
    {
        _hoverCollapseTimer.Stop();
        if (IsScreenCaptureActive) return;
        if (IsKeyboardFocusWithin || _isControlCenterDragging) return;
        _hoverCollapseTimer.Interval = TimeSpan.FromMilliseconds(_settings.HoverCollapseDelay);

        if (_isDebugViewLocked || _isSecondaryView || _spotlightMorphSessionActive || _spotlightMorphOwnsNotchVisibility || IsNetworkMenuOpen || IsDisplayMenuOpen || IsBatteryMenuOpen || IsBluetoothMenuOpen) return;
        if (_isExpanded && !NotchWrapper.IsMouseOver)
        {
            if (DateTime.UtcNow < _suppressHoverCollapseUntilUtc)
            {
                double remaining = (_suppressHoverCollapseUntilUtc - DateTime.UtcNow).TotalMilliseconds;
                _hoverCollapseTimer.Interval = TimeSpan.FromMilliseconds(remaining + 50);
                _hoverCollapseTimer.Start();
                return;
            }

            if (IsCursorInsideNotchVisual())
            {
                RuntimeLog.Log(CollapseBlockedLogTag,
                    $"HoverCollapseTimer: cursor is inside notch visual — suppressing");
                return;
            }

            RuntimeLog.Log(CollapseTriggerLogTag,
                $"HoverCollapseTimer fired: isExpanded={_isExpanded} isMouseOver={NotchWrapper.IsMouseOver} " +
                $"isSecondary={_isSecondaryView} isMusicExpanded={_isMusicExpanded}");
            CollapseNotch();
        }
    }

    private void OnHoverThumbnailDelayTick(object? sender, EventArgs e)
    {
        _hoverThumbnailDelayTimer.Stop();

        if (IsScreenCaptureActive) return;
        if (IsCountdownCompletionVisualActive || _isVolumeIndicatorActive) return;

        if (_settings.EnableHoverExpand && !_isExpanded && !_isAnimating)
        {
            ExpandNotch();
        }
        else if (!_settings.EnableHoverExpand && IsCursorInsideCompactThumbnailExitZone())
        {
            SetCompactThumbnailHover(true);
        }
    }

    private void OnCompactThumbnailLeaveTick(object? sender, EventArgs e)
    {
        if (!_isExpanded && !_isAnimating && (_isMusicCompactMode) && IsCursorInsideCompactThumbnailExitZone())
        {
            return;
        }

        _compactThumbnailHoverLeaveTimer.Stop();
        SetCompactThumbnailHover(false);
    }

    private bool CanStartViewTransition(NotchView target, string reason) =>
        !_isGreetingActive && !(_isDebugViewLocked && target == NotchView.Compact);

    private void SetCountdownKeyboardInput(bool enabled)
    {
        if (enabled) EnableKeyboardInput();
        else DisableKeyboardInput();
    }

    internal void RecordCurrentVersion()
    {
        if (_settings.LastRunVersion == AppVersion.Current) return;
        _settings.LastRunVersion = AppVersion.Current;
        _settingsService.SaveAsync(_settings).SafeFireAndForget("POST-UPDATE-SAVE");
    }

    private void ResolveSettingsMonitor()
    {
        if (string.IsNullOrEmpty(_settings.MonitorDeviceId))
        {
            var monitors = MonitorSelection.GetChoices();
            var preferred = monitors.FirstOrDefault(m => m.Index == _settings.MonitorIndex)
                ?? monitors.FirstOrDefault(m => m.Screen?.Primary == true)
                ?? monitors.FirstOrDefault();
            if (preferred != null)
            {
                _settings.MonitorDeviceId = preferred.Id;
                _settings.MonitorIndex = preferred.Index;
                _settingsService.SaveAsync(_settings).SafeFireAndForget("SETTINGS-SAVE");
            }
        }
    }


    #region Window Lifecycle

    private void MainWindow_Loaded(object sender, RoutedEventArgs e)
    {
        InitializeSessionUnlockFeedback();
        _invisibleHotkey ??= new VNotch.Controllers.InvisibleHotkeyController(this, ToggleInvisibleMode);
        _overlayWindow.Initialize();
        _spotlightController.Initialize(this, _settings);
        InitializeLiveTranslation();
        _clipboardListener.Start();
        InitializeAppNotificationBanner();
        InitializeAiQuotaPreview();
        InitializeNetworkStatus();
        InitializeDisplayControls();

        try
        {
            var iconPath = System.IO.Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "logo.ico");
            if (System.IO.File.Exists(iconPath))
            {
                var icon = new System.Drawing.Icon(iconPath);
                SetTrayIcon(icon);

                this.Icon = System.Windows.Media.Imaging.BitmapFrame.Create(new Uri(iconPath));
            }
            else
            {
                SetTrayIcon(IconGenerator.CreateNotchIcon(16));
            }
        }
        catch
        {
            SetTrayIcon(IconGenerator.CreateNotchIcon(16));
        }

        ApplySettings();
        ConfigureOverlayWindow();
        ApplyNotchPlacement();
        StartZOrderWatchdog();
        UpdateFullscreenAutoHideState(OverlayWindowController.GetForegroundWindowHandle(), force: true);

        _updateTimer.Start();
        _updateCheckTimer.Start();
        if (_updateService?.LatestUpdateInfo is { IsNewerVersion: true } initialUpdate)
        {
            SetAvailableUpdate(initialUpdate);
        }
        CheckForUpdatesAsync().SafeFireAndForget("UPDATE-CHECK");

        if (IsEffectivelyNotchVisible)
        {
            PlayAppearAnimation();
        }
        else
        {
            StartStartupHold(TimeSpan.FromSeconds(3));
            SchedulePostAppearInitialization();
        }

        Dispatcher.BeginInvoke(new Action(() =>
        {
            if (_cleanedUp) return;
            PrepareFirstOpenUi();
            UpdateLayout();
            UpdateNotchClip();
            UpdateMediaBackgroundFootprint();

            _isStartupLayoutReady = true;
            _pendingStartupClickToggle = false;
        }), DispatcherPriority.ContextIdle);
    }

    internal bool PostAppearInitializationStarted => _postAppearInitializationStarted;
    private bool _postAppearInitializationStarted;

    private void SchedulePostAppearInitialization()
    {
        if (_postAppearInitializationStarted || _cleanedUp) return;
        _postAppearInitializationStarted = true;

        Dispatcher.BeginInvoke(new Action(() =>
        {
            if (_cleanedUp) return;
            _viewModel.Initialize();
            StartCoreModules();
        }), DispatcherPriority.ApplicationIdle);
    }

    private void HandleAppDeactivated()
    {
        if (IsScreenCaptureActive) return;
        if (_clipboardHistory?.IsDragging == true || _clipboardTrayView?.IsContextMenuOpen == true || IsNetworkMenuOpen || IsDisplayMenuOpen || IsBatteryMenuOpen || IsBluetoothMenuOpen) return;

        if (!_isDebugViewLocked && ShouldCollapseOnDeactivation(
                _spotlightMorphSessionActive,
                _spotlightMorphOwnsNotchVisibility,
                _isSecondaryView,
                _isTimerView,
                _isExpanded,
                isMusicExpanded: false,
                isAnimating: _isAnimating))
        {
            RuntimeLog.Log(CollapseTriggerLogTag,
                $"WM_ACTIVATEAPP(deactivate) -> CollapseNotch: isSecondary={_isSecondaryView} isTimer={_isTimerView}");
            CollapseNotch();
        }
    }

    private void MainWindow_Deactivated(object? sender, EventArgs e)
    {
        if (IsScreenCaptureActive) return;
        if (_clipboardHistory?.IsDragging == true || _clipboardTrayView?.IsContextMenuOpen == true || IsNetworkMenuOpen || IsDisplayMenuOpen || IsBatteryMenuOpen || IsBluetoothMenuOpen) return;

        if (!_isDebugViewLocked && ShouldCollapseOnDeactivation(
                _spotlightMorphSessionActive,
                _spotlightMorphOwnsNotchVisibility,
                _isSecondaryView,
                _isTimerView,
                _isExpanded,
                _isMusicExpanded,
                _isAnimating))
        {
            RuntimeLog.Log(CollapseTriggerLogTag,
                $"Deactivated event -> CollapseAll: isExpanded={_isExpanded} isMusicExpanded={_isMusicExpanded} isSecondary={_isSecondaryView} isTimer={_isTimerView}");
            CollapseAll();
        }
    }

    internal static bool ShouldCollapseOnDeactivation(
        bool spotlightMorphSessionActive,
        bool spotlightMorphOwnsNotchVisibility,
        bool isSecondaryView,
        bool isTimerView,
        bool isExpanded,
        bool isMusicExpanded,
        bool isAnimating) =>
        !spotlightMorphSessionActive
        && !spotlightMorphOwnsNotchVisibility
        // Focus can be taken by another app without an outside click.
        && !isSecondaryView
        && isTimerView
        && (isExpanded || isMusicExpanded)
        && !isAnimating;

    private void CollapseAll()
    {
        if (_isDebugViewLocked) return;
        if (_isMusicExpanded) CollapseMusicWidget();
        if (_isExpanded) CollapseNotch();
    }

    private bool _cleanedUp;
    private System.Drawing.Icon? _ownedTrayIcon;

    private void SetTrayIcon(System.Drawing.Icon icon)
    {
        try { TrayIcon.Icon = icon; }
        catch { icon.Dispose(); throw; }
        var previous = _ownedTrayIcon;
        _ownedTrayIcon = icon;
        previous?.Dispose();
    }
    private Task _clipboardShutdown = Task.CompletedTask;

    internal Task CleanupAsync()
    {
        PerformCleanup();
        return Task.WhenAll(_clipboardShutdown, _spotlightController.ShutdownAsync());
    }

    private void PerformCleanup()
    {
        if (_cleanedUp) return;
        _cleanedUp = true;
        EndControlCenterDrag(commit: false);
        SettingsPreparation.Close();
        StopLiquidGlass();
        _moduleHost.StopAll();
        DisposeGreetingLifecycle();
        DisposeSessionUnlockFeedback();
        _mediaUpdates.Dispose();

        _notchManager.HoverService.HoverEnter -= HoverService_HoverEnter;
        _notchManager.HoverService.HoverLeave -= HoverService_HoverLeave;
        _notchManager.HoverService.MousePositionChanged -= HoverService_MousePositionChangedForDesktopReveal;
        _viewModel.Media.PlayPauseToggled -= OnViewModelPlayPauseToggled;
        _viewModel.MediaInfoUpdated -= ViewModel_MediaInfoUpdated;
        if (_viewModel.Progress.IsExpandedCheck == _isExpandedCheck) _viewModel.Progress.IsExpandedCheck = null;
        _batteryModule.BatteryUpdated -= BatteryModule_BatteryUpdated;
        _bluetoothModule.DeviceConnected -= BluetoothModule_DeviceConnected;
        _bluetoothModule.DeviceDisconnected -= BluetoothModule_DeviceDisconnected;
        AnimationConfig.ReduceMotionChanged -= OnReduceMotionChanged;
        MusicCompactContent.LayoutUpdated -= CacheCompactThumbnailRestOffset;
        DisposeCalendarPresenter();
        DisposeClockWidgetPresenter();
        _privacyModule.StateChanged -= PrivacyModule_StateChanged;
        WeatherWidgetView.Dispose();
        DisposeSystemMonitorPresenter();

        InputMonitorService.MouseActionTriggered -= GlobalMouseHook_MouseLeftButtonDown;
        InputMonitorService.Stop();

        _clipboardTrayView?.Dispose();
        if (_clipboardHistory != null) _clipboardHistory.DropImported -= PlayClipboardDropFeedback;
        _clipboardShutdown = _clipboardHistory?.DisposeAsync().AsTask() ?? Task.CompletedTask;
        _clipboardShutdown.SafeFireAndForget("CLIPBOARD-SHUTDOWN");
        DisposeClipboardHotkey();
        _invisibleHotkey?.Dispose();
        _invisibleHotkey = null;
        _liveTranslation?.Dispose();
        _liveTranslation = null;
        _clipboardListener.Dispose();
        DisposeAiQuotaPreview();
        DisposeNetworkStatus();
        CloseDisplayConfigMenu(animate: false);
        CloseBatteryMenu();
        SetWirelessBatteryPolling(false);
        CloseBluetoothMenu();
        ++_displayBrightnessVersion;
        _overlayWindow.Dispose();
        StopZOrderWatchdog();
        StopTitleGradientShift();
        StopChargingNotificationDismissTimer();
        DisposeAppNotificationBanner();
        VNotch.Services.AiUsage.AiAccountUsageMonitor.Shared.QuotaLow -= OnAiQuotaLow;
        DisposeAiQuotaNotifications();
        StopClipboardRevertTimer();
        MediaPlayback.Dispose();
        System.Windows.Input.InputManager.Current.PreProcessInput -= BlockGreetingInput;
        _lyricsTimer?.Dispose();
        _volumeSyncTimer?.Dispose();
        _lyricsService?.Dispose();
        _youtubeSubtitleService?.Dispose();
        _mediaBackgroundRecoveryTimer?.Dispose();
        _mediaBackgroundRecoveryTimer = null;
        DisposeSpotifyCanvasLifecycle();
        _notchManager?.Dispose();
        _zOrderManager?.Dispose();
        TrayIcon?.Dispose();
        _ownedTrayIcon?.Dispose();
        _ownedTrayIcon = null;
        _updateTimer?.Dispose();
        _updateCheckTimer?.Dispose();
        _updatePulseTimer?.Dispose();
        _updatePulseTimer = null;
        if (_updateService != null)
        {
            _updateService.UpdateCheckCompleted -= OnUpdateCheckCompleted;
        }
        _hoverCollapseTimer?.Dispose();
        _hoverThumbnailDelayTimer?.Dispose();
        _compactThumbnailHoverLeaveTimer?.Dispose();
        _startupHoldTimer?.Dispose();
        _startupHoldTimer = null;
        _desktopDemotionDelayTimer?.Dispose();
        _fullscreenRecheckTimer?.Dispose();
        _volumeIndicatorHideTimer?.Dispose();
        _musicCompactExitDebounceTimer?.Dispose();
        _blurDissolveDebounce?.Dispose();
        _scrollSessionResetTimer?.Dispose();
        _glassGpuRetryTimer?.Dispose();
        // No-op when the debug FPS overlay never subscribed.
        CompositionTarget.Rendering -= CompositionTarget_Rendering_DebugFps;
        DetachDesktopTransparentFrameHandler();
        SetDesktopRevealCloaked(false);
        DisposeIdleAutoHide();
        _fullscreenController?.Dispose();
        DisposeCameraController();
        DisposeGestureController();
        CancelDragDropTimers();
        CountdownWidget.Dispose();
        AudioContent.Dispose();
        _transitionCoordinator.StateChanged -= OnCoordinatorStateChanged;
        _transitionCoordinator.TransitionRequested -= OnTransitionRequested;
        _notchShellPresenter?.Dispose();
        _notchContentPresenter?.Dispose();
        if (_transitionCoordinator.CanInitiateTransition == _canInitiateTransition)
            _transitionCoordinator.CanInitiateTransition = null;
        // Only the optional coordinator constructed by this window is view-owned.
        if (_ownsTransitionCoordinator) _transitionCoordinator.Dispose();
        _compactPillArbiter.Dispose();
    }

    private void OnCoordinatorStateChanged(object? sender, VNotch.Models.NotchTransitionSnapshot snapshot)
    {
        if (Dispatcher.CheckAccess())
        {
            ApplyCoordinatorSnapshot(snapshot);
        }
        else
        {
            Dispatcher.BeginInvoke(() => ApplyCoordinatorSnapshot(snapshot));
        }
    }

    private void ApplyCoordinatorSnapshot(VNotch.Models.NotchTransitionSnapshot snapshot)
    {
        if (_cleanedUp || snapshot != _transitionCoordinator.Snapshot) return;
        if (snapshot.TargetView == VNotch.Models.NotchView.Compact
            || snapshot.ShapeState is VNotch.Models.NotchShapeState.Collapsed or VNotch.Models.NotchShapeState.Hidden)
            HideSharedSettingsButton();
        if (snapshot.TargetView == VNotch.Models.NotchView.Compact) ResetClipboardDropFeedback();
        _isCameraView = snapshot.CurrentView == VNotch.Models.NotchView.Camera;
        _isAiUsageView = snapshot.CurrentView == VNotch.Models.NotchView.AiUsage;
        _isAudioView = snapshot.CurrentView == VNotch.Models.NotchView.AudioMixer;
        _isSecondaryView = snapshot.CurrentView == VNotch.Models.NotchView.Secondary;
        _isTimerView = snapshot.CurrentView == VNotch.Models.NotchView.Timer;
        UpdateExpandedInputAndTimers(snapshot);
        UpdateGlassMotionState();
        SyncPrivacyDotVisibilityForCurrentView();
        UpdateSpotifyCanvasPresentationContext();
    }

    private readonly object _transitionRequestGate = new();
    private VNotch.Controllers.TransitionRequestEventArgs? _pendingTransitionRequest;
    private bool _transitionRequestQueued;

    private void OnTransitionRequested(object? sender, VNotch.Controllers.TransitionRequestEventArgs args)
    {
        lock (_transitionRequestGate)
        {
            if (_cleanedUp || args.TransitionId != _transitionCoordinator.ActiveTransitionId ||
                (_pendingTransitionRequest != null && args.TransitionId < _pendingTransitionRequest.TransitionId)) return;
            _pendingTransitionRequest = args;
            if (_transitionRequestQueued) return;
            _transitionRequestQueued = true;
        }
        // Several requests can arrive before the next UI turn. Animate only the
        // newest target, at input priority, so render/layout can finish first.
        Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Input, (Action)(() =>
        {
            VNotch.Controllers.TransitionRequestEventArgs? latest;
            lock (_transitionRequestGate)
            {
                latest = _pendingTransitionRequest;
                _pendingTransitionRequest = null;
                _transitionRequestQueued = false;
            }
            if (latest != null) ExecuteTransitionRequest(latest);
        }));
    }

    private void ExecuteTransitionRequest(VNotch.Controllers.TransitionRequestEventArgs args)
    {
        if (_cleanedUp || !_transitionCoordinator.IsTransitionActive ||
            args.TransitionId != _transitionCoordinator.ActiveTransitionId) return;
        _navigationVisualTarget = args.TargetView == VNotch.Models.NotchView.Compact ? null : args.TargetView;
        UpdateNavIconsActiveState();
        if (args.FromView == VNotch.Models.NotchView.Secondary && args.TargetView != VNotch.Models.NotchView.Secondary)
            _clipboardTrayView?.BeginExit();
        if (args.TargetView != VNotch.Models.NotchView.Secondary &&
            _clipboardHistory?.Store.IsPersonalUnlocked == true)
            _clipboardHistory.LockPersonalAsync().SafeFireAndForget("CLIPBOARD-LOCK");
        NavTabsStackPanel.Margin = new Thickness(12, 1, 0, 0);
        // Direct view switches do not always start another presenter animation.
        // Detach its old clocks first so HoldEnd cannot override the new view.
        _notchShellPresenter?.CancelCurrentAnimation();
        _notchContentPresenter?.CancelActiveTransition();
        CancelMediaThumbnailTransition();
        // An interrupted shell animation must resume from its rendered geometry,
        // even when the requested view matches the last completed view.
        bool requiresExpansion = args.FromView == VNotch.Models.NotchView.Compact ||
            args.FromShape is VNotch.Models.NotchShapeState.Expanding
                or VNotch.Models.NotchShapeState.Collapsing
                or VNotch.Models.NotchShapeState.MusicExpanding
                or VNotch.Models.NotchShapeState.MusicCollapsing;
        if (args.TargetView != VNotch.Models.NotchView.Camera && IsCameraPreviewLifecycleActive)
            StopCameraPreviewForViewTransition();
        else if (args.TargetView == VNotch.Models.NotchView.Camera && _pendingCameraPreviewVisualTeardown)
            FinalizePendingCameraPreviewTeardown();
        if (args.TargetView != VNotch.Models.NotchView.Compact && args.Reason != "CountdownCompletion" &&
            ((args.FromView != VNotch.Models.NotchView.Compact && args.FromView != args.TargetView) ||
             args.TargetView is VNotch.Models.NotchView.Secondary or VNotch.Models.NotchView.Camera or VNotch.Models.NotchView.AiUsage || args.FromView is VNotch.Models.NotchView.Secondary or VNotch.Models.NotchView.Camera or VNotch.Models.NotchView.AiUsage))
        {
            ExpandNotch(args.TransitionId, targetView: args.TargetView, fromView: args.FromView);
            return;
        }
        switch (args.TargetView)
        {
            case VNotch.Models.NotchView.Compact:
                if (args.Reason == "CountdownDismiss")
                    AnimateCountdownDismissCollapse(args.TransitionId);
                else
                    CollapseNotch(args.TransitionId, args.FromView);
                break;

            case VNotch.Models.NotchView.Media:
                if (args.Reason == "CollapseMusicWidget")
                {
                    CollapseMusicWidget(args.TransitionId);
                }
                else if (requiresExpansion)
                {
                    ExpandNotch(args.TransitionId, targetView: args.TargetView, fromView: args.FromView);
                }
                else if (_isAudioView)
                {
                    SwitchFromAudioToPrimaryView(args.TransitionId);
                }
                else if (_isTimerView)
                {
                    SwitchFromTimerToPrimaryView(args.TransitionId);
                }
                else
                {
                    _transitionCoordinator.CompleteTransition(args.TransitionId);
                }
                break;

            case VNotch.Models.NotchView.Timer:
                if (args.Reason == "CountdownCompletion")
                {
                    ShowCountdownCompletionOnPill(args.TransitionId);
                }
                else if (requiresExpansion)
                {
                    ExpandNotch(args.TransitionId, targetView: VNotch.Models.NotchView.Timer, fromView: args.FromView);
                }
                else if (_isAudioView)
                {
                    SwitchFromAudioToTimerView(args.TransitionId);
                }
                else
                {
                    SwitchToTimerView(args.TransitionId);
                }
                break;

            case VNotch.Models.NotchView.AudioMixer:
                if (requiresExpansion)
                {
                    ExpandNotch(args.TransitionId, targetView: VNotch.Models.NotchView.AudioMixer, fromView: args.FromView);
                }
                else if (_isTimerView)
                {
                    SwitchFromTimerToAudioView(args.TransitionId);
                }
                else
                {
                    SwitchToAudioView(args.TransitionId);
                }
                break;

            case VNotch.Models.NotchView.Secondary:
                if (requiresExpansion)
                {
                    ExpandNotch(args.TransitionId, targetView: VNotch.Models.NotchView.Secondary);
                }
                else
                {
                    SwitchToSecondaryView(args.TransitionId);
                }
                break;
        }
    }

    // The ViewModel is the single production subscriber to media state.  This window
    private void ViewModel_MediaInfoUpdated(object? sender, MediaInfo info) => OnMediaChanged(info);

    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        base.OnClosing(e);
        if (!e.Cancel && Application.Current is App { IsShutdownRequested: false })
        {
            e.Cancel = true;
            App.RequestShutdownAsync().SafeFireAndForget("APP-CLOSE");
        }
    }

    protected override void OnClosed(EventArgs e)
    {
        PerformCleanup();
        base.OnClosed(e);
    }

    #endregion

    #region Window Configuration

    private void ConfigureOverlayWindow()
    {
        _overlayWindow.ConfigureOverlay();
    }

    private void EnableKeyboardInput()
    {
        _overlayWindow.SetKeyboardInput(true);
    }

    private void DisableKeyboardInput()
    {
        _overlayWindow.SetKeyboardInput(false);
    }

    private bool IsEffectivelyNotchVisible => _shellState.IsEffectivelyNotchVisible;

    private bool _fullscreenSlideVisible = true;
    private bool _isFullscreenSlideAnimating = false;
    private int _fullscreenSlideGeneration;

    private const int NotchRevealFadeDurationMs = 300;
    private const int NotchRevealSlideDurationMs = 350;
    private const int NotchHideFadeDurationMs = 220;
    private const int NotchHideSlideDurationMs = 250;

    private double NotchVisibilitySlideDistance =>
        (NotchBorder.ActualHeight > 0 ? NotchBorder.ActualHeight : _collapsedHeight) + 10;

    internal void ApplyNotchVisibilityState()
    {
        if (NotchContainer == null) return;

        bool shouldBeVisible = IsEffectivelyNotchVisible;
        _transitionCoordinator.SetEffectivelyVisible(shouldBeVisible, "ApplyNotchVisibilityState");

        // Repeated visibility notifications must not restart an in-flight reveal.
        if (shouldBeVisible == _fullscreenSlideVisible) return;

        int gen = ++_fullscreenSlideGeneration;
        _fullscreenSlideVisible = shouldBeVisible;
        _isFullscreenSlideAnimating = true;

        double slideDistance = NotchVisibilitySlideDistance;

        double currentY = NotchContainerTranslate.Y;
        double currentOpacity = NotchContainer.Opacity;
        bool wasCollapsed = NotchContainer.Visibility != Visibility.Visible;
        NotchContainerTranslate.BeginAnimation(TranslateTransform.YProperty, null);
        NotchContainer.BeginAnimation(UIElement.OpacityProperty, null);
        NotchContainerTranslate.Y = currentY;
        NotchContainer.Opacity = currentOpacity;

        if (shouldBeVisible)
        {
            NotchContainer.Visibility = Visibility.Visible;
            if (wasCollapsed || currentY > 0 || currentY < -slideDistance)
            {
                NotchContainerTranslate.Y = -slideDistance;
                NotchContainer.Opacity = 0;
            }
            AnimateNotchFade(toOpacity: 1, durationMs: NotchRevealFadeDurationMs, easeOut: true);
            AnimateNotchSlide(toY: 0, durationMs: NotchRevealSlideDurationMs, easeOut: true, onComplete: () =>
            {
                if (gen != _fullscreenSlideGeneration || !_isFullscreenSlideAnimating) return;
                _isFullscreenSlideAnimating = false;
            });
        }
        else
        {
            AnimateNotchFade(toOpacity: 0, durationMs: NotchHideFadeDurationMs, easeOut: false);
            AnimateNotchSlide(toY: -slideDistance, durationMs: NotchHideSlideDurationMs, easeOut: false, onComplete: () =>
            {
                if (gen != _fullscreenSlideGeneration || !_isFullscreenSlideAnimating) return;
                _isFullscreenSlideAnimating = false;
                if (!_fullscreenSlideVisible)
                {
                    NotchContainer.Visibility = Visibility.Collapsed;
                    NotchContainerTranslate.BeginAnimation(TranslateTransform.YProperty, null);
                    NotchContainerTranslate.Y = 0;
                    NotchContainer.BeginAnimation(UIElement.OpacityProperty, null);
                    NotchContainer.Opacity = 0;
                }
            });
        }
    }

    private void AnimateNotchSlide(double toY, int durationMs, bool easeOut, Action? onComplete)
    {
        var easing = easeOut
            ? (IEasingFunction)new CubicEase { EasingMode = EasingMode.EaseOut }
            : new CubicEase { EasingMode = EasingMode.EaseIn };

        var anim = new DoubleAnimation(toY, TimeSpan.FromMilliseconds(durationMs))
        {
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(anim, VNotch.Services.AnimationConfig.TargetFps);

        if (onComplete != null)
        {
            anim.Completed += (s, e) => onComplete();
        }

        NotchContainerTranslate.BeginAnimation(TranslateTransform.YProperty, anim);
    }

    private void AnimateNotchFade(double toOpacity, int durationMs, bool easeOut)
    {
        var easing = new CubicEase
        {
            EasingMode = easeOut ? EasingMode.EaseOut : EasingMode.EaseIn
        };

        var anim = new DoubleAnimation(toOpacity, TimeSpan.FromMilliseconds(durationMs))
        {
            EasingFunction = easing
        };
        Timeline.SetDesiredFrameRate(anim, VNotch.Services.AnimationConfig.TargetFps);
        NotchContainer.BeginAnimation(UIElement.OpacityProperty, anim);
    }

    private void UpdateFullscreenAutoHideState(IntPtr foregroundHwnd = default, bool force = false)
    {
        _fullscreenController.Evaluate(foregroundHwnd, force);
    }

    private void FullscreenController_HideStateChanged(bool shouldHide)
    {
        if (shouldHide && IsScreenCaptureActive)
        {
            // A poll can have sampled the overlay just before suppression began.
            _fullscreenController.Reset();
            return;
        }
        if (_isDebugViewLocked) return;
        _isHiddenByFullscreen = shouldHide;

        if (_isHiddenByFullscreen)
        {
            if ((_isExpanded || _isMusicExpanded) && !_isAnimating)
            {
                RuntimeLog.Log(CollapseTriggerLogTag,
                    $"FullscreenAutoHide -> CollapseAll: shouldHide={shouldHide} isExpanded={_isExpanded} isMusicExpanded={_isMusicExpanded}");
                CollapseAll();
            }

            _hoverCollapseTimer.Stop();
            _hoverThumbnailDelayTimer.Stop();
        }

        ApplyNotchVisibilityState();

        RefreshAmbientAnimations();

        if (!_isHiddenByFullscreen && _isNotchVisible)
        {
            TriggerZOrderBurst(TimeSpan.FromMilliseconds(900));
            EnsureTopmost(force: true);
        }
    }

    private void ScheduleFullscreenRecheck()
    {
        if (_fullscreenRecheckTimer == null)
        {
            _fullscreenRecheckTimer = new UiScheduledTimer(DispatcherPriority.Normal)
            {
                Interval = TimeSpan.FromMilliseconds(400)
            };
            _fullscreenRecheckTimer.Tick += (s, e) =>
            {
                _fullscreenRecheckTimer.Stop();
                if (_cleanedUp) return;
                UpdateFullscreenAutoHideState(force: true);
            };
        }
        _fullscreenRecheckTimer.Stop();
        _fullscreenRecheckTimer.Start();
    }

    private void EnsureTopmost()
    {
        _zOrderManager.EnsureTopmost(force: false);
    }

    private void EnsureTopmost(bool force)
    {
        _zOrderManager.EnsureTopmost(force: force);
    }

    private void StartZOrderWatchdog()
    {
        _zOrderManager.Start();
    }

    private void StopZOrderWatchdog()
    {
        _zOrderManager.Stop();
    }

    private void OnForegroundWindowChanged(IntPtr hwnd)
    {
        if (_hwnd == IntPtr.Zero) return;
        if (ScreenCaptureActivityProbe == null) _screenCaptureActivity.IsActive(hwnd);

        UpdateFullscreenAutoHideState(hwnd, force: true);
        ScheduleFullscreenRecheck();

        if (!IsEffectivelyNotchVisible) return;

        ScheduleDesktopLayerDemotionIfIdle();

        var processName = TryGetProcessName(hwnd);
        if (IsMyDockFinder(processName))
        {
            _zOrderManager.TriggerBurst(TimeSpan.FromSeconds(4), aggressive: true);
        }
        else
        {
            _zOrderManager.TriggerBurst(TimeSpan.FromMilliseconds(1200));
        }

        _zOrderManager.EnsureTopmost(force: true);
    }

    private void TriggerZOrderBurst(TimeSpan duration, bool aggressive = false)
    {
        _zOrderManager.TriggerBurst(duration, aggressive);
    }

    private static string TryGetProcessName(IntPtr hwnd) => FullscreenDetector.TryGetProcessName(hwnd);

    private static bool IsMyDockFinder(string processName)
    {
        return processName.Contains("mydockfinder", StringComparison.OrdinalIgnoreCase);
    }

    private double MaxExpandedNotchHeight =>
        Math.Max(CameraViewHeight,
        Math.Max(ClipboardTrayHeight,
        Math.Max(_clockViewHeight,
        Math.Max(_expandedHeight, _audioViewMaxHeight))));

    private void ApplyNotchPlacement()
    {
        // Compact needs the same room as after a collapse. Taller views grow
        // their host before their entrance animation.
        double height = _isExpanded || _isAnimating ? MaxExpandedNotchHeight : _expandedHeight;
        if (_isAppNotificationBannerVisible || _isAppNotificationBannerExiting)
            height = Math.Max(height, _appNotificationBaseHeight);
        _overlayWindow.PositionOnScreen(OverlaySurfaceWidth, height, _settings.CustomNotchPosition, VisibleNotchSize);

        // Initialize the global hover/top-edge bounds at startup as well as after
        _notchManager.UpdatePosition(_settings);

        if (_hwnd != IntPtr.Zero)
        {
            UpdateFullscreenAutoHideState(OverlayWindowController.GetForegroundWindowHandle(), force: true);
        }
    }

    private double OverlaySurfaceWidth =>
        Math.Max(ClipboardTrayWidth, Math.Max(Math.Max(_expandedWidth, _clockViewWidth), _audioViewWidth));

    private void ResetPosition()
    {
        if (_settings.CustomNotchPosition != null) StoreNotchPosition(null, null);
        else ApplyNotchPlacement();
    }
    public (double Left, double Top, double Width, double Height, double CornerRadius) GetNotchScreenRect()
    {
        return _overlayWindow.GetNotchScreenRect(_collapsedWidth, _collapsedHeight, _cornerRadiusCollapsed);
    }

    internal (double Left, double Top, double Width, double Height, double TopCornerRadius, double BottomCornerRadius)
        GetSpotlightMorphRect()
    {
        double width = NotchBorder.ActualWidth;
        double height = NotchBorder.ActualHeight;
        if (!double.IsFinite(width) || width <= 0) width = _collapsedWidth;
        if (!double.IsFinite(height) || height <= 0) height = _collapsedHeight;

        CornerRadius corners = NotchBorder.CornerRadius;
        bool islandMode = _settings.EnableDynamicIslandMode;
        double topRadius = islandMode ? Math.Max(0, Math.Min(corners.TopLeft, corners.TopRight)) : 0;
        double bottomRadius = Math.Max(0, Math.Min(corners.BottomLeft, corners.BottomRight));
        var rect = _overlayWindow.GetNotchScreenRect(width, height, bottomRadius);

        double left = rect.Left;
        double top = rect.Top + (islandMode ? DynamicIslandTopMargin : 0);

        RuntimeLog.Debug("SPOTLIGHT-MORPH", () =>
            $"Source rect: {width:F1}x{height:F1}, expanded={_isExpanded}, " +
            $"musicExpanded={_isMusicExpanded}, topRadius={topRadius:F1}, bottomRadius={bottomRadius:F1}");

        return (left,
            top,
            rect.Width,
            rect.Height,
            topRadius,
            bottomRadius);
    }

    internal void SetSpotlightMorphSessionActive(bool active)
    {
        // A completed return fade used to leave its slightly longer scale
        if (active) CompleteSpotlightReturnScaleHandoff();
        _spotlightMorphSessionActive = active;
        if (!active) return;

        // Match the unscaled geometry used by Spotlight for both ends of the morph.
        // A hover clock must not keep stretching the hidden destination shell.
        NotchScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        NotchScale.ScaleX = NotchScale.ScaleY = 1;
        NotchShadowScale.ScaleX = NotchShadowScale.ScaleY = 1;
        HoverGlow.BeginAnimation(OpacityProperty, null);
        HoverGlow.Opacity = 0;

        // This guard is acquired before Spotlight calls Show(). Showing or
        SyncLiquidGlassAfterSpotlightHandoff();
        _hoverCollapseTimer.Stop();
        _hoverThumbnailDelayTimer.Stop();
    }

    private long _activeSpotlightSessionId;

    internal void SetSpotlightMorphActive(bool active)
    {
        if (active)
        {
            _activeSpotlightSessionId = _transitionCoordinator.BeginSpotlightHandoff("SpotlightMorphOpen");
            CompleteSpotlightReturnScaleHandoff();
            // Spotlight now owns the visible notch snapshot. Do not let hover
            _hoverCollapseTimer.Stop();
            _hoverThumbnailDelayTimer.Stop();

            // Repeated ownership requests are common when a running exit morph
            if (!_spotlightMorphOwnsNotchVisibility)
            {
                // Preserve the animation targets, not a transient presentation
                _spotlightRestoreNotchOpacity =
                    (double)NotchWrapper.GetAnimationBaseValue(OpacityProperty);
                _spotlightRestoreShadowOpacity =
                    (double)NotchShadowWrapper.GetAnimationBaseValue(OpacityProperty);
                _spotlightRestoreNotchHitTesting = NotchWrapper.IsHitTestVisible;
            }
            _spotlightMorphOwnsNotchVisibility = true;

            // Change the base underneath any return-handoff animation before
            NotchWrapper.Opacity = 0;
            NotchShadowWrapper.Opacity = 0;
            NotchWrapper.BeginAnimation(OpacityProperty, null);
            NotchShadowWrapper.BeginAnimation(OpacityProperty, null);
            NotchWrapper.IsHitTestVisible = false;

            if (NotchContainerTranslate != null)
            {
                NotchContainerTranslate.BeginAnimation(TranslateTransform.YProperty, null);
                NotchContainerTranslate.Y = 0;
            }
            return;
        }

        if (!_spotlightMorphOwnsNotchVisibility)
        {
            CompleteSpotlightReturnScaleHandoff();
            return;
        }

        // Likewise, make the restored values the bases before clearing a
        NotchWrapper.Opacity = _spotlightRestoreNotchOpacity;
        NotchShadowWrapper.Opacity = _spotlightRestoreShadowOpacity;
        NotchWrapper.BeginAnimation(OpacityProperty, null);
        NotchShadowWrapper.BeginAnimation(OpacityProperty, null);
        NotchWrapper.IsHitTestVisible = _spotlightRestoreNotchHitTesting;

        if (NotchContainerTranslate != null)
        {
            NotchContainerTranslate.BeginAnimation(TranslateTransform.YProperty, null);
            NotchContainerTranslate.Y = 0;
        }

        _spotlightMorphOwnsNotchVisibility = false;
        CompleteSpotlightReturnScaleHandoff();
        _transitionCoordinator.CompleteSpotlightHandoff(_activeSpotlightSessionId, restorePreviousView: true);
        SyncLiquidGlassAfterSpotlightHandoff();
    }

    internal void BeginSpotlightReturnHandoff(TimeSpan duration)
    {
        if (!_spotlightMorphOwnsNotchVisibility)
        {
            SetSpotlightMorphActive(false);
            return;
        }

        if (NotchContainerTranslate != null)
        {
            NotchContainerTranslate.BeginAnimation(TranslateTransform.YProperty, null);
            NotchContainerTranslate.Y = 0;
        }

        CompleteSpotlightReturnScaleHandoff();
        // Restore material once. Only the dedicated content host animates, so
        // glass, tint and shadow cannot pulse as two window fades overlap.
        NotchWrapper.Opacity = _spotlightRestoreNotchOpacity;
        NotchShadowWrapper.Opacity = _spotlightRestoreShadowOpacity;
        // Ownership remains with Spotlight until its HWND is actually hidden.
        NotchWrapper.BeginAnimation(OpacityProperty, null);
        NotchShadowWrapper.BeginAnimation(OpacityProperty, null);
        NotchScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);

        NotchWrapper.Opacity = _spotlightRestoreNotchOpacity;
        NotchShadowWrapper.Opacity = _spotlightRestoreShadowOpacity;
        NotchWrapper.IsHitTestVisible = false;
        NotchScale.ScaleX = NotchScale.ScaleY = 1;
        NotchShadowScale.ScaleX = NotchShadowScale.ScaleY = 1;
        _spotlightReturnHandoffActive = true;
        SyncLiquidGlassAfterSpotlightHandoff();

        _liquidGlass?.ForceRefresh();
        if (AnimationConfig.ReduceMotion || duration <= TimeSpan.Zero)
            return;

        SpotlightReturnContentHost.Opacity = 1;
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        // Make content readable as soon as ownership returns; keep the longer
        // blur-to-clear animation without spending its first frames invisible.
        var contentFade = new DoubleAnimation(0.3, 1,
            TimeSpan.FromMilliseconds(duration.TotalMilliseconds * 0.45))
        {
            EasingFunction = ease
        };
        Timeline.SetDesiredFrameRate(contentFade, AnimationConfig.TargetFps);
        SpotlightReturnContentHost.BeginAnimation(OpacityProperty, contentFade);

        if (_settings.EnableBlurEffects)
        {
            var blur = new BlurEffect
            {
                Radius = 14,
                KernelType = KernelType.Gaussian,
                RenderingBias = RenderingBias.Performance
            };
            _spotlightReturnContentBlur = blur;
            VNotch.Controls.ActiveBlur.SetBlur(SpotlightReturnContentHost,
                new VNotch.Controls.BlurDefinition { Effect = blur });
            var contentSharpen = new DoubleAnimation(14, 0, duration)
            {
                EasingFunction = ease
            };
            Timeline.SetDesiredFrameRate(contentSharpen, AnimationConfig.TargetFps);
            contentSharpen.Completed += (_, _) =>
            {
                if (!ReferenceEquals(_spotlightReturnContentBlur, blur)) return;
                blur.BeginAnimation(BlurEffect.RadiusProperty, null);
                blur.Radius = 0;
                VNotch.Controls.ActiveBlur.SetBlur(SpotlightReturnContentHost, null);
                SpotlightReturnContentHost.Effect = null;
                _spotlightReturnContentBlur = null;
            };
            blur.BeginAnimation(BlurEffect.RadiusProperty, contentSharpen);
        }
        else
        {
            VNotch.Controls.ActiveBlur.SetBlur(SpotlightReturnContentHost, null);
            SpotlightReturnContentHost.Effect = null;
            _spotlightReturnContentBlur = null;
        }
    }

    private void CompleteSpotlightReturnScaleHandoff()
    {
        if (!_spotlightReturnHandoffActive) return;

        SpotlightReturnContentHost.Opacity = 1;
        SpotlightReturnContentHost.BeginAnimation(OpacityProperty, null);
        VNotch.Controls.ActiveBlur.SetBlur(SpotlightReturnContentHost, null);
        if (_spotlightReturnContentBlur != null)
        {
            _spotlightReturnContentBlur.BeginAnimation(BlurEffect.RadiusProperty, null);
            _spotlightReturnContentBlur.Radius = 0;
            if (ReferenceEquals(SpotlightReturnContentHost.Effect, _spotlightReturnContentBlur))
                SpotlightReturnContentHost.Effect = null;
            _spotlightReturnContentBlur = null;
        }

        // Set the bases first so removing an interrupted or completed clock
        NotchScale.ScaleX = 1;
        NotchScale.ScaleY = 1;
        NotchShadowScale.ScaleX = 1;
        NotchShadowScale.ScaleY = 1;
        NotchScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        _spotlightReturnHandoffActive = false;
    }

    internal void PlayNotchReturnBounce()
    {
        NotchScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);

        NotchScale.ScaleX = 1;
        NotchScale.ScaleY = 1;
        NotchShadowScale.ScaleX = 1;
        NotchShadowScale.ScaleY = 1;

        if (CompactThumbnailBorder != null) CompactThumbnailBorder.Opacity = 1;
        if (ThumbnailBorder != null) ThumbnailBorder.Opacity = 1;
        _isAnimating = false;

        var bounce = new DoubleAnimationUsingKeyFrames();
        bounce.KeyFrames.Add(new EasingDoubleKeyFrame(1.12,
            KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(120)),
            _easeQuadOut));
        bounce.KeyFrames.Add(new EasingDoubleKeyFrame(1,
            KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(600)),
            _easeSoftSpring));
        Timeline.SetDesiredFrameRate(bounce, VNotch.Services.AnimationConfig.TargetFps);

        NotchScale.BeginAnimation(ScaleTransform.ScaleXProperty, bounce);
        NotchScale.BeginAnimation(ScaleTransform.ScaleYProperty, bounce);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleXProperty, bounce);
        NotchShadowScale.BeginAnimation(ScaleTransform.ScaleYProperty, bounce);
    }

    private void ApplyCollapsedLayoutDirect()
    {
        NotchBorder.Width = _collapsedWidth;
        NotchBorder.Height = _collapsedHeight;
        var cr = MakeNotchCornerRadius(_cornerRadiusCollapsed);
        NotchBorder.CornerRadius = cr;
        InnerClipBorder.CornerRadius = cr;
        NotchBackground.CornerRadius = cr;
        NotchBorderShadow.CornerRadius = cr;
        MediaBackground.CornerRadius = cr;
        MediaBackground2.CornerRadius = cr;
        _glassMaterialPresenter.SyncCornerRadius(cr);
        CurrentCornerRadius = _cornerRadiusCollapsed;
    }

    internal void ApplyWindowShadow(bool enabled)
    {
        if (NotchShadowWrapper != null)
        {
            NotchShadowWrapper.Visibility = enabled ? Visibility.Visible : Visibility.Collapsed;
        }
        if (CountdownWidget?.TimerControlBarShadow != null)
        {
            CountdownWidget.TimerControlBarShadow.Opacity = (IsLiquidGlassEnabled || !enabled) ? 0 : 0.45;
        }
        if (IsLiquidGlassEnabled)
        {
            ApplyGlassContentShadow(_isExpanded || _isMusicCompactMode);
        }
    }

    private void ApplyNotchShadowSetting()
    {
        WindowAnimationPolicy.SetShadowEnabled(_settings.EnableShadow);
        ApplyWindowShadow(_settings.EnableShadow);
    }

    private void ApplyPerformanceSettings()
    {
        if (!_settings.EnableBlurEffects)
        {
            DisableBlurEffectsImmediate();
            return;
        }

        if (_currentMediaInfo != null && _settings.ShowMediaArtBackground)
        {
            UpdateMediaBackground(_currentMediaInfo, forceRefresh: true);
        }
        FadeInLyricsBlurBackgroundIfActive();
    }

    private void DisableBlurEffectsImmediate()
    {
        _blurDissolveDebounce?.Stop();
        _pendingBlurResult = null;
        _lastBlurThumbnailRef = null;
        _blurTaskVersion++;
        _blurCrossfadeVersion++;

        ResetBlur(ExpandedContentBlur);
        CollapsedContent.Effect = null;
        ResetBlur(MusicCompactContentBlur);
        ResetBlur(CompactThumbnailOutBlur);
        ResetBlur(CompactThumbnailNextBlur);
        ResetBlur(ThumbnailOutBlur);
        ResetBlur(ThumbnailNextBlur);
        GreetingSection.Effect = null;
        ResetBlur(CameraPreviewBlur);
        VNotch.Controls.ActiveBlur.SetBlur(SpotlightReturnContentHost, null);
        if (_spotlightReturnContentBlur != null)
        {
            ResetBlur(_spotlightReturnContentBlur);
            _spotlightReturnContentBlur = null;
        }
        SpotlightReturnContentHost.Effect = null;
        MediaPlayback.ResetHoverBlur();

        MediaPlayback.MediaControls.Effect = null;
        TimerContent.Effect = null;
        ExpandedContent.Effect = null;
        SecondaryContent.Effect = null;

        MediaBackground.BeginAnimation(OpacityProperty, null);
        MediaBackground2.BeginAnimation(OpacityProperty, null);
        MediaBackground.Opacity = 0;
        MediaBackground2.Opacity = 0;
        MediaBackground.Visibility = Visibility.Collapsed;
        MediaBackground2.Visibility = Visibility.Collapsed;

        MediaBackgroundImage.BeginAnimation(OpacityProperty, null);
        MediaBackgroundImage2.BeginAnimation(OpacityProperty, null);
        MediaBackgroundImageBack.BeginAnimation(OpacityProperty, null);
        MediaBackgroundImageBack2.BeginAnimation(OpacityProperty, null);
        MediaBackgroundImage.Source = null;
        MediaBackgroundImage2.Source = null;
        MediaBackgroundImageBack.Source = null;
        MediaBackgroundImageBack2.Source = null;
        MediaBackgroundImage.Opacity = 0;
        MediaBackgroundImage2.Opacity = 0;
        MediaBackgroundImageBack.Opacity = 0;
        MediaBackgroundImageBack2.Opacity = 0;

        BrightnessDimOverlay.BeginAnimation(OpacityProperty, null);
        BrightnessDimOverlay2.BeginAnimation(OpacityProperty, null);
        BrightnessDimOverlay.Opacity = 0;
        BrightnessDimOverlay2.Opacity = 0;

        if (LyricsBlurBackground != null)
        {
            LyricsBlurBackground.BeginAnimation(OpacityProperty, null);
            LyricsBlurBackground.Opacity = 0;
            LyricsBlurBackground.Visibility = Visibility.Collapsed;
        }
    }

    private static void ResetBlur(BlurEffect? effect)
    {
        if (effect == null) return;

        effect.BeginAnimation(BlurEffect.RadiusProperty, null);
        effect.Radius = 0;
    }

    private void RefreshNotchLocalization()
    {
        CloseBatteryMenu();
        RenderWirelessBatteryStrip(force: true);
        _clipboardTrayView?.ApplyLocalization();
        if (_activeAppNotification != null && !_isAiQuotaNotification && !_isAppNotificationBannerExiting)
        {
            ResetAppNotificationBlurCover();
            ApplyAppNotificationContent(_activeAppNotification);
            if (Height < _appNotificationBaseHeight + 32) ResizeHostWindowHeight(_appNotificationBaseHeight);
            AnimateAppNotificationShell(_appNotificationBaseWidth, _appNotificationBaseHeight,
                _appNotificationBaseCornerRadius, NotificationTransitionMs);
        }
        if (_currentMediaInfo is { IsMetadataPending: false } mediaInfo)
        {
            var text = MediaDisplayController.ResolveDisplayText(mediaInfo,
                !string.IsNullOrEmpty(mediaInfo.CurrentTrack), _viewModel.Media.SourceIcon);
            MediaPlayback.UpdateTitleText(text.Title);
            MediaPlayback.UpdateArtistText(text.Artist);
            CompactTitleMarquee.SetCurrentValue(TextBlock.TextProperty, text.Title);
        }
        LocalizedPresentation.Apply(this);
        RefreshAccessibleNames();
        EventText.Text = Loc.Get("greeting.enjoyDay");
        ChargingStatusText.Text = Loc.Get("battery.charging");
        ClipboardCopiedText.Text = Loc.Get("clipboard.copied").TrimStart('✓', ' ');
        CameraErrorText.Text = Loc.Get("notch.camera.error");
        CameraRetryText.Text = Loc.Get("notch.camera.retry");
        AudioContent.AudioLoadingText.Text = Loc.Get("audio.loading");
        MenuToggleText.Text = Loc.Get(_isNotchVisible ? "tray.hide" : "tray.show");
        MenuResetText.Text = Loc.Get("tray.reset");
        MenuSettingsText.Text = Loc.Get("tray.settings");
        MenuInvisibleText.Text = Loc.Get(_settings.InvisibleMode ? "settings.privacy.invisible.disable" : "settings.privacy.invisible.enable");
        MenuRestartText.Text = Loc.Get("tray.restart");
        MenuExitText.Text = Loc.Get("tray.exit");
        MenuOpenText.Text = Loc.Get("tray.expand");
        _calendarPresenter?.RefreshLocale();
        _weatherModule.RefreshLocalization();
        RefreshNetworkAccessibleName();
        RefreshDisplayAccessibleName();
        AudioContent.RefreshLocalization();
        RefreshClockViewLocale();
        WordClockWidget.RefreshLocalization();
        _spotlightController?.ApplySettings(_settings);
        if (_isUpdateAvailable && _availableUpdate != null)
        {
            UpdateNotificationButton.Tag = Loc.Get(LocKeyUpdateVersion, _availableUpdate.Version?.ToString() ?? "-");
        }
    }

    private const double DynamicIslandTopMargin = 8.0;

    private void ApplyDynamicIslandLayout(bool animateTransition = false)
    {
        bool islandMode = _settings.EnableDynamicIslandMode;

        if (!animateTransition)
        {
            if (NotchContainer != null)
            {
                var current = NotchContainer.Margin;
                double targetTop = islandMode ? DynamicIslandTopMargin : 0;
                if (Math.Abs(current.Top - targetTop) > 0.01)
                {
                    NotchContainer.Margin = new Thickness(current.Left, targetTop, current.Right, current.Bottom);
                }
            }

            UpdateEarVisibility();
        }

        ApplyDynamicIslandContentAlignment(islandMode);
    }

    private void UpdateEarVisibility()
    {
        bool showEars = !_settings.EnableDynamicIslandMode && !IsLiquidGlassEnabled;
        var earVisibility = showEars ? Visibility.Visible : Visibility.Collapsed;
        double earOpacity = showEars ? 1.0 : 0.0;

        if (LeftEar != null) { LeftEar.Visibility = earVisibility; LeftEar.Opacity = earOpacity; }
        if (RightEar != null) { RightEar.Visibility = earVisibility; RightEar.Opacity = earOpacity; }
        if (LeftShadowEar != null) { LeftShadowEar.Visibility = earVisibility; LeftShadowEar.Opacity = earOpacity; }
        if (RightShadowEar != null) { RightShadowEar.Visibility = earVisibility; RightShadowEar.Opacity = earOpacity; }
    }

    private void ApplyDynamicIslandContentAlignment(bool islandMode)
    {
        if (StatusBarTranslate != null)
        {
            StatusBarTranslate.Y = 0;
        }

        if (MusicCompactContent != null)
        {
            double islandTop = Math.Max(0, (GetCollapsedHeight() - 22) / 2.0);
            MusicCompactContent.VerticalAlignment = VerticalAlignment.Top;
            MusicCompactContent.Margin = islandMode ? new Thickness(12, islandTop, 12, 0) : new Thickness(8, 4, 8, 4);
        }

        if (CompactHoverInfo != null)
        {
            CompactHoverInfo.Margin = islandMode ? new Thickness(0, 8, 0, 8) : new Thickness(-6, 14, -6, 8);
        }

        if (CompactThumbnailBorder != null)
        {
            CompactThumbnailBorder.RenderTransformOrigin = islandMode ? new Point(0.5, 0.5) : new Point(0, 0);
        }

        if (MusicViz != null)
        {
            MusicViz.VerticalAlignment = islandMode ? VerticalAlignment.Center : VerticalAlignment.Top;
            MusicViz.Margin = islandMode ? new Thickness(0, 0, -4, 0) : new Thickness(0, 2.5, -4, 0);
        }

        if (_privacyIndicatorsVisible) UpdatePrivacyDotPosition();

        if (ClipboardCheckIcon != null)
        {
            ClipboardCheckIcon.Margin = new Thickness(2, 4, -2, 0);
        }

        if (ClipboardCopiedText != null)
        {
            ClipboardCopiedText.Margin = new Thickness(0, 4, 0, 0);
        }

        if (BluetoothNotification?.Children.Count > 0 && BluetoothNotification.Children[0] is FrameworkElement bluetoothContent)
        {
            bluetoothContent.Margin = islandMode ? new Thickness(0) : new Thickness(0, 0, 0, 6);
        }

        if (BluetoothDisconnectNotification?.Children.Count > 0 && BluetoothDisconnectNotification.Children[0] is FrameworkElement bluetoothDisconnectContent)
        {
            bluetoothDisconnectContent.Margin = islandMode ? new Thickness(0) : new Thickness(0, 0, 0, 6);
        }

        if (ChargingNotification?.Children.Count > 0 && ChargingNotification.Children[0] is FrameworkElement chargingContent)
        {
            chargingContent.Margin = islandMode ? new Thickness(0) : new Thickness(0, 0, 0, 4);
        }
    }

    #endregion

    #region Click & Hover Handling

    private void NotchBorder_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (_isAppNotificationBannerVisible && !_isAiQuotaNotification)
        {
            // The shell padding is outside the banner grid, but belongs to the same badge.
            e.Handled = true;
            AppNotificationBanner_MouseLeftButtonDown(sender, e);
            return;
        }

        if (_isDebugDraggable || _settings.AllowNotchDragging)
        {
            var hit = e.OriginalSource as DependencyObject;
            if (!IsInteractiveControl(hit))
            {
                NotchWrapper.CaptureMouse();
                BeginNotchDrag(NotchWrapper.PointToScreen(e.GetPosition(NotchWrapper)));
                e.Handled = true;
                return;
            }
        }

        if (_isAnimating)
        {
            e.Handled = true;
            return;
        }

        if (_isDraggingVolumeIndicator)
        {
            e.Handled = true;
            return;
        }

        if (!_isExpanded)
        {
            SuppressCompactVolumeWheelForClick();
        }

        if (TryBeginGesture(e))
        {
            e.Handled = true;
            return;
        }

        if (!_isStartupLayoutReady)
        {
            if (!_pendingStartupClickToggle)
            {
                _pendingStartupClickToggle = true;
                int clickCount = e.ClickCount;
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    UpdateLayout();
                    UpdateNotchClip();
                    _isStartupLayoutReady = true;
                    _pendingStartupClickToggle = false;

                    if (_isAnimating) return;
                    ToggleNotchFromClick(clickCount);
                }), DispatcherPriority.Render);
            }

            e.Handled = true;
            return;
        }

        ToggleNotchFromClick(e.ClickCount);
        e.Handled = true;
    }

    private static bool IsInteractiveControl(DependencyObject? element)
    {
        while (element != null)
        {
            if (element is System.Windows.Controls.Primitives.ButtonBase ||
                element is System.Windows.Controls.Primitives.RangeBase ||
                element is System.Windows.Controls.Primitives.TextBoxBase ||
                element is System.Windows.Controls.TextBox ||
                element is System.Windows.Controls.PasswordBox ||
                element is System.Windows.Controls.ComboBox ||
                element is System.Windows.Controls.ListBox ||
                element is System.Windows.Controls.MenuItem)
            {
                return true;
            }
            if (element is Window) break;
            element = WindowInteraction.Parent(element);
        }
        return false;
    }

    private void ToggleNotchFromClick(int clickCount)
    {
        if (_isDebugViewLocked) return;
        if (IsCountdownCompletionVisualActive || IsAppNotificationBannerActive) return;
        if (_isExpanded)
        {
            if (_isSecondaryView)
            {
                if (clickCount == 2) CollapseNotch();
            }
            else
            {
                CollapseNotch();
            }
        }
        else
        {
            ExpandNotch();
        }
    }
    private void NotchWrapper_MouseEnter(object sender, MouseEventArgs e)
    {
        _hoverCollapseTimer.Stop();
        _hoverCollapseTimer.Interval = TimeSpan.FromMilliseconds(_settings.HoverCollapseDelay);
        AnimateNotchHover(true);
        QueueHoverExpand();
    }

    private void NotchWrapper_MouseLeave(object sender, MouseEventArgs e)
    {
        if (_isControlCenterDragging) return;
        CancelUncapturedNotchDrag();
        if (IsScreenCaptureActive)
        {
            _hoverCollapseTimer.Stop();
            _hoverThumbnailDelayTimer.Stop();
            return;
        }

        _hoverThumbnailDelayTimer.Stop();
        if (_isMusicCompactMode && _isCompactThumbnailHovered && !_isGestureActive)
        {
            _compactThumbnailHoverLeaveTimer.Stop();
            _compactThumbnailHoverLeaveTimer.Start();
        }
        if (_spotlightMorphSessionActive || _spotlightMorphOwnsNotchVisibility) return;

        if (_settings.DisableMouseLeaveAutoClose)
        {
            if (!_isExpanded)
            {
                AnimateNotchHover(false);
            }
            return;
        }

        if (_isExpanded && !_isAnimating && !_isSecondaryView)
        {
            double remainingGrace = (_suppressHoverCollapseUntilUtc - DateTime.UtcNow).TotalMilliseconds;
            double delayMs = Math.Max(_settings.HoverCollapseDelay, remainingGrace > 0 ? remainingGrace + 50 : 0);

            RuntimeLog.Log("COLLAPSE-HOVER",
                $"MouseLeave -> starting hoverCollapseTimer: interval={delayMs:F0}ms " +
                $"isExpanded={_isExpanded} isMusicExpanded={_isMusicExpanded}");
            _hoverCollapseTimer.Interval = TimeSpan.FromMilliseconds(delayMs);
            _hoverCollapseTimer.Start();
        }
        else if (!_isExpanded)
        {
            AnimateNotchHover(false);
        }
    }

    private void QueueHoverExpand()
    {
        if (IsScreenCaptureActive) return;
        if (IsCountdownCompletionVisualActive || IsAppNotificationBannerActive) return;

        if (_settings.EnableHoverExpand && !_isExpanded && !_isAnimating)
        {
            _hoverThumbnailDelayTimer.Stop();
            _hoverThumbnailDelayTimer.Start();
        }
    }

    private void HoverService_HoverEnter(object? sender, EventArgs e)
    {
        Dispatcher.BeginInvoke(new Action(QueueHoverExpand));
    }

    private void HoverService_HoverLeave(object? sender, EventArgs e)
    {
        Dispatcher.BeginInvoke(new Action(() =>
        {
            if (_isControlCenterDragging) return;
            _hoverThumbnailDelayTimer.Stop();
            if (IsScreenCaptureActive)
            {
                _hoverCollapseTimer.Stop();
                return;
            }
            if (_isCompactThumbnailHovered && !_isGestureActive && !IsCursorInsideCompactThumbnailExitZone())
            {
                SetCompactThumbnailHover(false);
            }
            if (_spotlightMorphSessionActive || _spotlightMorphOwnsNotchVisibility) return;
            if (_settings.DisableMouseLeaveAutoClose) return;
            if (_isExpanded && !_isAnimating && !_isSecondaryView)
            {
                double remainingGrace = (_suppressHoverCollapseUntilUtc - DateTime.UtcNow).TotalMilliseconds;
                double delayMs = Math.Max(_settings.HoverCollapseDelay, remainingGrace > 0 ? remainingGrace + 50 : 0);

                RuntimeLog.Log("COLLAPSE-HOVER",
                    $"HoverService_HoverLeave -> starting hoverCollapseTimer: interval={delayMs:F0}ms");
                _hoverCollapseTimer.Interval = TimeSpan.FromMilliseconds(delayMs);
                _hoverCollapseTimer.Start();
            }
        }));
    }

    private void CompactThumbnailBorder_MouseEnter(object sender, MouseEventArgs e)
    {
        if (!_isExpanded && !_isAnimating && (_isMusicCompactMode))
        {
            _compactThumbnailHoverLeaveTimer.Stop();
            _hoverThumbnailDelayTimer.Stop();
            _hoverThumbnailDelayTimer.Start();
        }
    }

    private void CompactThumbnailBorder_MouseLeave(object sender, MouseEventArgs e)
    {
        _hoverThumbnailDelayTimer.Stop();
        if (!_isExpanded && !_isAnimating && (_isMusicCompactMode))
        {
            _compactThumbnailHoverLeaveTimer.Stop();
            _compactThumbnailHoverLeaveTimer.Start();
        }
    }

    private void SetCompactThumbnailHover(bool isHovered)
    {
        if (isHovered && _isVolumeIndicatorActive) return;
        if (_isCompactThumbnailHovered == isHovered) return;

        _isCompactThumbnailHovered = isHovered;
        if (!isHovered)
        {
            _compactThumbnailHoverLeaveTimer.Stop();
        }
        AnimateThumbnailHover(isHovered);
    }

    private bool IsCursorInsideCompactThumbnailExitZone()
    {
        FrameworkElement? thumbnail = CompactThumbnailBorder;
        if (thumbnail == null || NotchBorder == null) return false;

        Point cursor = Mouse.GetPosition(NotchBorder);

        Rect thumbnailBounds;
        try
        {
            thumbnailBounds = thumbnail
                .TransformToVisual(NotchBorder)
                .TransformBounds(new Rect(0, 0, thumbnail.ActualWidth, thumbnail.ActualHeight));
        }
        catch
        {
            return false;
        }

        Rect exitBounds = thumbnailBounds;

        if ((_settings.EnableDynamicIslandMode) && _isCompactThumbnailHovered)
        {
            double notchWidth = NotchBorder.ActualWidth > 0 ? NotchBorder.ActualWidth : NotchBorder.Width;
            double notchHeight = NotchBorder.ActualHeight > 0 ? NotchBorder.ActualHeight : NotchBorder.Height;
            if (double.IsFinite(notchWidth) && double.IsFinite(notchHeight) && notchWidth > 0 && notchHeight > 0)
            {
                exitBounds.Union(new Rect(0, 0, notchWidth, notchHeight));
            }
        }
        else if (CompactHoverInfo?.Visibility == Visibility.Visible)
        {
            try
            {
                var hoverBounds = CompactHoverInfo
                    .TransformToVisual(NotchBorder)
                    .TransformBounds(new Rect(0, 0, CompactHoverInfo.ActualWidth, CompactHoverInfo.ActualHeight));
                exitBounds.Union(hoverBounds);
            }
            catch (InvalidOperationException)
            {
                // CompactHoverInfo visual tree not connected during layout transitions
            }
        }

        exitBounds.Inflate(CompactThumbnailHoverExitMargin, CompactThumbnailHoverExitMargin);
        return exitBounds.Contains(cursor);
    }

    #endregion

    #region Battery & Calendar

    private void Battery_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        ToggleBatteryMenu(BatterySection);
    }

    private void BatterySection_MouseEnter(object sender, MouseEventArgs e)
    {
        AnimateBatteryHover(true);
    }

    private void BatterySection_MouseLeave(object sender, MouseEventArgs e)
    {
        AnimateBatteryHover(false);
    }

    private void AnimateBatteryHover(bool isHovered)
    {
        if (BatterySectionScale == null) return;
        UpdateBatteryGlyphOpacity();
        if (AnimationConfig.ReduceMotion || !SystemParameters.ClientAreaAnimation)
        {
            BatterySectionScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
            BatterySectionScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
            return;
        }

        double targetScale = isHovered ? 1.1 : 1.0;
        var dur = isHovered ? TimeSpan.FromMilliseconds(220) : TimeSpan.FromMilliseconds(280);
        IEasingFunction ease = isHovered ? _easeBackOut040 : _easeExpOut5;

        var anim = new DoubleAnimation(targetScale, dur)
        {
            EasingFunction = ease
        };
        Timeline.SetDesiredFrameRate(anim, VNotch.Services.AnimationConfig.TargetFps);

        BatterySectionScale.BeginAnimation(ScaleTransform.ScaleXProperty, anim);
        BatterySectionScale.BeginAnimation(ScaleTransform.ScaleYProperty, anim);
    }

    private void OpenSettings_Click(object sender, RoutedEventArgs e)
    {
        OpenAppSettings();
    }

    private void TraySettingsTargeted(object sender, RoutedEventArgs e) => SettingsPreparation.Schedule();

    private void Settings_Click(object sender, MouseButtonEventArgs e)
    {
        e.Handled = true;
        OpenAppSettings();
    }

    private void SettingsButton_PreviewMouseRightButtonDown(object sender, MouseButtonEventArgs e) =>
        Settings_Click(sender, e);

    private void SettingsButton_MouseEnter(object sender, MouseEventArgs e)
    {
        SettingsPreparation.Schedule();
        SettingsButton.CacheMode = null;
        AnimateSettingsHover(true);
    }

    private void SettingsButton_MouseLeave(object sender, MouseEventArgs e)
    {
        AnimateSettingsHover(false);
    }

    private void AnimateSettingsHover(bool isEnter)
    {
        // MouseLeave can arrive after collapse has hidden the shared header.
        if (!SettingsButton.IsHitTestVisible || SettingsButton.Visibility != Visibility.Visible) return;
        int fps = VNotch.Services.AnimationConfig.TargetFps;
        var dur = TimeSpan.FromMilliseconds(isEnter ? 360 : 300);
        var scaleDur = new Duration(dur);
        var rotateDur = new Duration(TimeSpan.FromMilliseconds(isEnter ? 520 : 360));
        var easeOut = isEnter ? _easeBackOut032 : _easeBackOut018;
        var rotateEase = _easeExpOut5;

        var scaleAnim = new DoubleAnimation
        {
            To = isEnter ? 1.18 : 1.0,
            Duration = scaleDur,
            EasingFunction = easeOut
        };
        Timeline.SetDesiredFrameRate(scaleAnim, fps);

        var rotateAnim = new DoubleAnimation
        {
            To = isEnter ? 132 : 45,
            Duration = rotateDur,
            EasingFunction = rotateEase
        };
        Timeline.SetDesiredFrameRate(rotateAnim, fps);

        var opacityAnim = new DoubleAnimation
        {
            To = isEnter ? 0.95 : 1.0,
            Duration = new Duration(TimeSpan.FromMilliseconds(180)),
            EasingFunction = _easeQuadOut
        };
        Timeline.SetDesiredFrameRate(opacityAnim, fps);

        SettingsScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim, HandoffBehavior.SnapshotAndReplace);
        SettingsScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim, HandoffBehavior.SnapshotAndReplace);
        SettingsRotate.BeginAnimation(RotateTransform.AngleProperty, rotateAnim, HandoffBehavior.SnapshotAndReplace);
        SettingsButton.BeginAnimation(OpacityProperty, opacityAnim, HandoffBehavior.SnapshotAndReplace);
    }

    #endregion

    #region Timer Handlers

    private void UpdateTimer_Tick(object? sender, EventArgs e)
    {
        if (_isMusicExpanded) _ = SyncVolumeFromActiveSession();
        if (_isExpanded) RequestNetworkHeaderRefresh();
        EnsureTopmost();
    }

    private void BatteryModule_BatteryUpdated(object? sender, BatteryInfo battery)
    {
        _viewModel.Secondary.UpdateBattery(battery);
        HandleBatteryUpdate(battery);
    }

    #endregion

    #region Notch Clip

    private void NotchContent_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        UpdateNotchClip();
        UpdateMediaBackgroundFootprint();
        if (e.WidthChanged && _wirelessDevicesButton == null) RenderWirelessBatteryStrip();
    }

    private void UpdateMediaBackgroundFootprint()
    {
        if (MediaBackground == null || MediaBackground2 == null || NotchBorder == null) return;

        if (_isTimerView) return;

        double fallbackWidth = NotchBorder.ActualWidth > 0 ? NotchBorder.ActualWidth : NotchBorder.Width;
        double notchLength = NotchContent?.ActualWidth > 0
            ? NotchContent.ActualWidth
            : fallbackWidth;
        if (notchLength <= 0) return;

        double effectiveMediaLength = Math.Max(notchLength, 480.0);
        double primaryLength = effectiveMediaLength * (2.0 / 3.0);
        double secondaryLength = primaryLength * 0.84;

        double notchBreadth = NotchBorder.ActualHeight > 0 ? NotchBorder.ActualHeight : NotchBorder.Height;
        double primaryBreadth = Math.Clamp(notchBreadth * 1.24, 140.0, 220.0);
        double secondaryBreadth = primaryBreadth * 0.82;

        // SizeChanged already follows the animated notch geometry. Starting four
        // new layout animations on every frame creates clock churn and a trailing
        // layout tail after the notch has settled. Follow that geometry directly.
        if (MediaBackground.Width != primaryLength) MediaBackground.Width = primaryLength;
        if (MediaBackground.Height != primaryBreadth) MediaBackground.Height = primaryBreadth;
        if (MediaBackground2.Width != secondaryLength) MediaBackground2.Width = secondaryLength;
        if (MediaBackground2.Height != secondaryBreadth) MediaBackground2.Height = secondaryBreadth;
    }

    private double _lastNotchClipW = -1;
    private double _lastNotchClipH = -1;
    private CornerRadius _lastNotchClipCr = new CornerRadius(-1);
    private double _lastNotchClipPower = -1;

    private RectangleGeometry? _solidRoundedClip, _solidTopFill;
    private GeometryGroup? _solidNotchClip;
    private bool _lastClipUsedGlass;

    private Geometry? SolidShellClip(double width, double height, CornerRadius corners)
    {
        if (corners.BottomLeft != corners.BottomRight || corners.TopLeft != corners.TopRight ||
            (corners.TopLeft != 0 && corners.TopLeft != corners.BottomLeft))
            return BuildNotchClipGeometry(width, height);
        double radius = Math.Min(corners.BottomLeft, Math.Min(width, height) / 2);
        _solidRoundedClip ??= new RectangleGeometry();
        _solidRoundedClip.Rect = new Rect(0, 0, width, height);
        if (_solidRoundedClip.RadiusX != radius) _solidRoundedClip.RadiusX = _solidRoundedClip.RadiusY = radius;
        if (corners.TopLeft == corners.BottomLeft) return _solidRoundedClip;
        if (_solidNotchClip == null)
        {
            _solidTopFill = new RectangleGeometry();
            _solidNotchClip = new GeometryGroup { FillRule = FillRule.Nonzero };
            _solidNotchClip.Children.Add(_solidRoundedClip);
            _solidNotchClip.Children.Add(_solidTopFill);
        }
        _solidTopFill!.Rect = new Rect(0, 0, width, radius);
        return _solidNotchClip;
    }

    private void UpdateNotchClip()
    {
        if (NotchContent == null || NotchBorder == null) return;

        double w = NotchContent.ActualWidth;
        double h = NotchContent.ActualHeight;

        if (w <= 0 || h <= 0) return;

        CornerRadius cr = NotchBorder.CornerRadius;
        double power = IsLiquidGlassEnabled ? _settings.LiquidGlass?.PowerFactor ?? 3 : 2;

        if (NotchContent.Clip == null || _lastClipUsedGlass != IsLiquidGlassEnabled ||
            Math.Abs(w - _lastNotchClipW) > 0.05 ||
            Math.Abs(h - _lastNotchClipH) > 0.05 ||
            !cr.Equals(_lastNotchClipCr) ||
            Math.Abs(power - _lastNotchClipPower) > 1e-3)
        {
            var geometry = IsLiquidGlassEnabled ? BuildNotchClipGeometry(w, h) : SolidShellClip(w, h, cr);
            if (geometry != null)
            {
                _lastClipUsedGlass = IsLiquidGlassEnabled;
                _lastNotchClipW = w;
                _lastNotchClipH = h;
                _lastNotchClipCr = cr;
                _lastNotchClipPower = power;
                NotchContent.Clip = geometry;
                HoverGlow.Clip = geometry;
            }
        }

        // Keep the complete glass material stack clipped to its current silhouette.
        UpdateGlassClip();
    }

    private void UpdateGlassClip() =>
        _glassMaterialPresenter?.UpdateClip(NotchBorder.CornerRadius);

    private void GlassMaterialClipHost_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        UpdateGlassClip();
        // Layout can widen the clip before the next capture or animation tick.
        if (_liquidGlass?.UsesNativeRefraction == true) AlignGpuBackdropToLiveNotch();
    }

    private StreamGeometry? BuildNotchClipGeometry(double w, double h) =>
        GlassClipBuilder.CreateClip(new Size(Math.Max(0, w), Math.Max(0, h)), NotchBorder.CornerRadius,
            IsLiquidGlassEnabled ? _settings.LiquidGlass?.PowerFactor ?? 3 : 2);

    #endregion

    #region Menu Actions

    private object? _trayMenuEntranceToken;

    private void TrayContextMenu_Opened(object sender, RoutedEventArgs e)
    {
        if (IsGreetingInteractionBlocked)
        {
            if (sender is System.Windows.Controls.ContextMenu blockedMenu) blockedMenu.IsOpen = false;
            return;
        }
        _isTrayMenuOpen = true;
        MenuInvisibleText.Text = Loc.Get(_settings.InvisibleMode ? "settings.privacy.invisible.disable" : "settings.privacy.invisible.enable");
        MenuInvisible.IsChecked = _settings.InvisibleMode;
        MenuToggleText.Text = Loc.Get(_isNotchVisible ? "tray.hide" : "tray.show");
        MenuToggle.Icon = TryFindResource(_isNotchVisible ? "TrayHideNotchIconGeometry" : "TrayVisibleIconGeometry");

        if (sender is System.Windows.Controls.ContextMenu menu)
        {
            if (menu.Parent is System.Windows.Controls.Primitives.Popup popup)
            {
                popup.PopupAnimation = System.Windows.Controls.Primitives.PopupAnimation.None;
            }
            menu.ApplyTemplate();
            if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface)
            {
                var token = new object();
                _trayMenuEntranceToken = token;
                surface.BeginAnimation(OpacityProperty, null);
                surface.Opacity = 0;
                surface.RenderTransform = Transform.Identity;
                Dispatcher.BeginInvoke(DispatcherPriority.Loaded, new Action(() =>
                {
                    if (!ReferenceEquals(_trayMenuEntranceToken, token) || !menu.IsOpen) return;
                    AnimateTrayMenuEntrance(surface);
                    if (menu.Parent is System.Windows.Controls.Primitives.Popup openPopup)
                    {
                        openPopup.PopupAnimation = !AnimationConfig.ReduceMotion
                            ? System.Windows.Controls.Primitives.PopupAnimation.Fade
                            : System.Windows.Controls.Primitives.PopupAnimation.None;
                    }
                }));
            }
        }
    }

    private static void AnimateTrayMenuEntrance(FrameworkElement surface)
    {
        surface.BeginAnimation(OpacityProperty, null);
        surface.Opacity = 1;
        surface.RenderTransform = Transform.Identity;

        bool reduced = AnimationConfig.ReduceMotion;
        int duration = reduced ? 80 : 200;
        if (!reduced)
        {
            Point anchor = ResolveCursorAnchor(surface);
            surface.RenderTransformOrigin = anchor;
            var scale = new ScaleTransform(1, 1);
            var slide = new TranslateTransform(0, 0);
            surface.RenderTransform = new TransformGroup { Children = { scale, slide } };

            double fromX = (anchor.X - 0.5) * 6;
            double fromY = (anchor.Y - 0.5) * 8;
            var ease = VNotch.Controls.TrayMotion.EaseOut;
            scale.BeginAnimation(ScaleTransform.ScaleXProperty, VNotch.Controls.ClipboardTray.MenuAnimation(0.95, 1, duration, ease));
            scale.BeginAnimation(ScaleTransform.ScaleYProperty, VNotch.Controls.ClipboardTray.MenuAnimation(0.95, 1, duration, ease));
            slide.BeginAnimation(TranslateTransform.XProperty, VNotch.Controls.ClipboardTray.MenuAnimation(fromX, 0, duration, ease));
            slide.BeginAnimation(TranslateTransform.YProperty, VNotch.Controls.ClipboardTray.MenuAnimation(fromY, 0, duration, ease));
        }

        surface.BeginAnimation(OpacityProperty, VNotch.Controls.ClipboardTray.MenuAnimation(0, 1, reduced ? 80 : 140, VNotch.Controls.TrayMotion.EaseOut), HandoffBehavior.SnapshotAndReplace);
    }

    private static Point ResolveCursorAnchor(FrameworkElement surface)
    {
        if (surface.ActualWidth <= 0 || surface.ActualHeight <= 0 || PresentationSource.FromVisual(surface) == null)
            return new Point(0.5, 1.0);
        try
        {
            if (Win32Interop.GetCursorPos(out var pt))
            {
                Point local = surface.PointFromScreen(new Point(pt.X, pt.Y));
                return new Point(
                    Math.Clamp(local.X / surface.ActualWidth, 0, 1),
                    Math.Clamp(local.Y / surface.ActualHeight, 0, 1));
            }
        }
        catch (InvalidOperationException)
        {
            // Intentionally ignored.
        }
        return new Point(0.5, 1.0);
    }

    private void TrayContextMenu_Closed(object sender, RoutedEventArgs e)
    {
        _isTrayMenuOpen = false;
        _trayMenuEntranceToken = null;
        if (sender is System.Windows.Controls.ContextMenu menu)
        {
            if (menu.Template?.FindName("MenuSurface", menu) is FrameworkElement surface)
            {
                surface.BeginAnimation(OpacityProperty, null);
                surface.Opacity = 1;
                surface.RenderTransform = Transform.Identity;
            }
            if (menu.Parent is System.Windows.Controls.Primitives.Popup popup)
            {
                popup.PopupAnimation = System.Windows.Controls.Primitives.PopupAnimation.None;
            }
        }
        TriggerZOrderBurst(TimeSpan.FromMilliseconds(900));
        EnsureTopmost(force: true);
    }

    private void TrayMenuItem_Pressed(object sender, RoutedEventArgs e) => SetTrayMenuRowState(sender, 0.72, 0.97);
    private void TrayMenuItem_Released(object sender, RoutedEventArgs e) => SetTrayMenuRowState(sender, 1.0, 1.0);

    private static void SetTrayMenuRowState(object sender, double opacity, double scale)
    {
        if (sender is System.Windows.Controls.MenuItem item && item.Template?.FindName("MenuRow", item) is Border row)
        {
            VNotch.Controls.TrayMotion.SetOpacity(row, opacity);
            VNotch.Controls.TrayMotion.SetScale(row, scale);
        }
    }

    private void ToggleNotch_Click(object sender, RoutedEventArgs e)
    {
        if (IsGreetingInteractionBlocked) return;
        _isNotchVisible = !_isNotchVisible;
        if (!_isNotchVisible && (_isExpanded || _isMusicExpanded) && !_isAnimating)
        {
            CollapseAll();
        }

        ApplyNotchVisibilityState();

        RefreshAmbientAnimations();

        if (_isNotchVisible)
        {
            UpdateFullscreenAutoHideState(OverlayWindowController.GetForegroundWindowHandle(), force: true);
            if (IsEffectivelyNotchVisible)
            {
                TriggerZOrderBurst(TimeSpan.FromMilliseconds(900));
                EnsureTopmost(force: true);
            }
        }
    }

    private void ResetPosition_Click(object sender, RoutedEventArgs e)
    {
        if (IsGreetingInteractionBlocked) return;
        ResetPosition();
    }

    private void Exit_Click(object sender, RoutedEventArgs e)
    {
        if (IsGreetingInteractionBlocked) return;
        CleanupBeforeShutdown();
        App.RequestShutdownAsync().SafeFireAndForget("APP-SHUTDOWN");
    }

    internal Func<ProcessStartInfo, Process?> StartRestartProcess { private get; set; } = Process.Start;

    private void Restart_Click(object sender, RoutedEventArgs e)
    {
        if (IsGreetingInteractionBlocked) return;
        App.RestartApplication(StartRestartProcess);
    }

    private void CleanupBeforeShutdown()
    {
        PerformCleanup();
    }

    private bool IsPointInteractive(Point windowPt)
    {
        if (System.Windows.Input.Mouse.Captured != null) return true;
        if (windowPt.X < 0 || windowPt.Y < 0 || windowPt.X > ActualWidth || windowPt.Y > ActualHeight)
            return false;

        HitTestResult result = VisualTreeHelper.HitTest(this, windowPt);
        if (result?.VisualHit == null) return false;

        DependencyObject? current = result.VisualHit;
        while (current != null && current != this)
        {
            if (ReferenceEquals(current, NotchWrapper) ||
                ReferenceEquals(current, NavIconsPanel) ||
                ReferenceEquals(current, AudioContent.AudioOverlay) ||
                ReferenceEquals(current, CompactHoverInfo) ||
                (ChargingNotification != null && ReferenceEquals(current, ChargingNotification)) ||
                (AppNotificationBanner != null && ReferenceEquals(current, AppNotificationBanner)) ||
                (BluetoothNotification != null && ReferenceEquals(current, BluetoothNotification)) ||
                (BluetoothDisconnectNotification != null && ReferenceEquals(current, BluetoothDisconnectNotification)) ||
                (UpdateNotificationButton != null && ReferenceEquals(current, UpdateNotificationButton)))
            {
                return true;
            }
            current = VisualTreeHelper.GetParent(current);
        }

        return false;
    }

    #endregion

}
