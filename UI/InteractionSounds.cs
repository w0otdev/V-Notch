using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Media3D;
using VNotch.Interop;

namespace VNotch.Services;

internal enum InteractionCue { Click, ToggleOn, ToggleOff, Navigate, Select, Slider, Menu, Confirm, Delete, Transport }

// One shared, asynchronous playback channel backed by Rust SfxEngineHandle (vn_sfx_*).
internal sealed class InteractionSoundPlayer : IDisposable
{
    internal const int VariantCount = 6;
    private const float DefaultVolume = 0.55f;

    private readonly Action<InteractionCue, int>? _playOverride;
    private readonly Func<long> _clock;
    private readonly object _sync = new();
    private SfxEngineHandle? _sfx;
    private M07Native.VnInteractionGateStateV2 _gate;
    private float _volume = DefaultVolume;
    private bool _reportedPlaybackFailure;

    internal InteractionSoundPlayer(Action<InteractionCue, int>? play = null, Func<long>? clock = null)
    {
        _playOverride = play;
        _clock = clock ?? (() => Environment.TickCount64);
        M07Native.ResetInteractionGate(ref _gate);
    }

    internal bool Enabled { get; set; }

    internal float Volume
    {
        get => _volume;
        set
        {
            _volume = float.IsFinite(value) ? Math.Clamp(value, 0, 1) : 0;
            if (_volume == 0)
            {
                Stop();
            }
        }
    }

    internal void Play(InteractionCue cue)
    {
        if (!Enabled || Volume == 0)
        {
            return;
        }

        if (_playOverride is not null)
        {
            PlayWithOverride(cue);
            return;
        }

        SfxEngineHandle engine = EnsureEngine();
        if (engine.PlayInteraction((int)cue, Volume, _clock(), (uint)Random.Shared.Next()) == (int)NativeStatus.Ok)
        {
            _reportedPlaybackFailure = false;
            return;
        }

        // Feedback must never interrupt the user's action if audio is unavailable.
        ReportFailure(new InvalidOperationException("Native interaction sound playback failed."));
    }

    internal void Stop()
    {
        lock (_sync)
        {
            _ = _sfx?.StopInteraction();
        }
    }

    internal static byte[] CreateWave(InteractionCue cue, int variant = 0)
    {
        if (variant < 0 || variant >= VariantCount)
        {
            throw new ArgumentOutOfRangeException(nameof(variant));
        }

        return M07Native.CreateInteractionWave((int)cue, variant);
    }

    public void Dispose()
    {
        lock (_sync)
        {
            _sfx?.Dispose();
            _sfx = null;
        }
    }

    private SfxEngineHandle EnsureEngine()
    {
        lock (_sync)
        {
            if (_sfx is { IsClosed: false, IsInvalid: false })
            {
                return _sfx;
            }

            _sfx?.Dispose();
            _sfx = SfxEngineHandle.Create();
            return _sfx;
        }
    }

    private void PlayWithOverride(InteractionCue cue)
    {
        if (!M07Native.EvaluateInteractionGate(
            ref _gate,
            (int)cue,
            _clock(),
            hasOverride: true,
            (uint)Random.Shared.Next(),
            out int variant,
            out _))
        {
            return;
        }

        try
        {
            _playOverride!(cue, variant);
        }
        catch (Exception ex) when (ex is InvalidOperationException or IOException or TimeoutException)
        {
            ReportFailure(ex);
        }
    }

    private void ReportFailure(Exception ex)
    {
        if (_reportedPlaybackFailure)
        {
            return;
        }

        _reportedPlaybackFailure = true;
        RuntimeLog.Error("SFX", ex, "Interaction sound playback failed");
    }
}

internal static class InteractionSounds
{
    private static readonly InteractionSoundPlayer Player = new();
    private static bool _initialized;

    internal static void Initialize(bool enabled, double volume)
    {
        if (!_initialized)
        {
            _initialized = true;
            EventManager.RegisterClassHandler(typeof(Window), ButtonBase.ClickEvent, new RoutedEventHandler(OnClick), true);
            EventManager.RegisterClassHandler(typeof(Window), Mouse.PreviewMouseDownEvent, new MouseButtonEventHandler(OnPointerDown), true);
            EventManager.RegisterClassHandler(typeof(Window), Mouse.PreviewMouseUpEvent, new MouseButtonEventHandler(OnPointerUp), true);
            EventManager.RegisterClassHandler(typeof(Window), Thumb.DragCompletedEvent, new DragCompletedEventHandler(OnDragCompleted), true);
            EventManager.RegisterClassHandler(typeof(Window), Selector.SelectionChangedEvent, new SelectionChangedEventHandler(OnSelection), true);
            EventManager.RegisterClassHandler(typeof(MenuItem), MenuItem.ClickEvent, new RoutedEventHandler(OnMenuClick), true);
        }

        Configure(enabled, volume);
    }

    internal static void Configure(bool enabled, double volume)
    {
        // Tests and setup windows do not initialize application feedback.
        if (!_initialized)
        {
            return;
        }

        Player.Enabled = enabled;
        Player.Volume = (float)volume;
        if (!enabled)
        {
            Player.Stop();
        }
    }

    internal static void Shutdown()
    {
        Player.Enabled = false;
        Player.Dispose();
    }

    internal static void Preview()
    {
        if (_initialized)
        {
            Player.Play(InteractionCue.Select);
        }
    }

    internal static InteractionCue ClassifyAction(FrameworkElement element) =>
        (InteractionCue)M07Native.ClassifyInteractionAction(element.Name, element is TabItem);

    // The notch intentionally accepts pointer input without activating its window.
    private static bool CanPlay(object sender) => sender is Window { IsVisible: true, IsEnabled: true };

    private static void OnClick(object sender, RoutedEventArgs e)
    {
        if (!CanPlay(sender) || e.OriginalSource is not ButtonBase { IsEnabled: true } button)
        {
            return;
        }

        InteractionCue cue = ClassifyAction(button);
        if (cue == InteractionCue.Click && button is ToggleButton toggle)
        {
            cue = toggle.IsChecked == true ? InteractionCue.ToggleOn : InteractionCue.ToggleOff;
        }

        Player.Play(cue);
    }

    private static void OnMenuClick(object sender, RoutedEventArgs e)
    {
        if (!ReferenceEquals(sender, e.OriginalSource) || sender is not MenuItem { IsEnabled: true, HasItems: false } menu)
        {
            return;
        }

        InteractionCue cue = ClassifyAction(menu);
        InteractionCue resolvedCue = menu.IsCheckable
            ? (menu.IsChecked ? InteractionCue.ToggleOn : InteractionCue.ToggleOff)
            : (cue == InteractionCue.Click ? InteractionCue.Menu : cue);
        Player.Play(resolvedCue);
    }

    private static void OnPointerDown(object sender, MouseButtonEventArgs e)
    {
        if (!CanPlay(sender) || (e.ChangedButton != MouseButton.Left && e.ChangedButton != MouseButton.Right))
        {
            return;
        }

        bool customAction = false;
        var cue = InteractionCue.Click;
        for (var node = e.OriginalSource as DependencyObject; node != null && node is not Window; node = Parent(node))
        {
            // Standard controls have semantic events; editable content stays quiet.
            if (node is ButtonBase or MenuItem or Slider or TextBoxBase or PasswordBox or Thumb)
            {
                return;
            }

            // ComboBoxItem and TabItem fire OnSelection when their selection actually changes; only ListBoxItem needs direct pointer sound.
            if (node is ListBoxItem)
            {
                if (e.ChangedButton == MouseButton.Left)
                {
                    Player.Play(InteractionCue.Select);
                }

                return;
            }

            if (node is ComboBoxItem or TabItem or Selector or FrameworkElement { IsEnabled: false })
            {
                return;
            }

            if (node is FrameworkElement element)
            {
                if (element.Cursor == Cursors.Hand && (e.ChangedButton == MouseButton.Left || element.Name == "SettingsButton"))
                {
                    customAction = true;
                }

                if (cue == InteractionCue.Click)
                {
                    cue = ClassifyAction(element);
                }
            }
        }

        if (customAction)
        {
            Player.Play(cue);
        }
    }

    private static void OnDragCompleted(object sender, DragCompletedEventArgs e)
    {
        if (!CanPlay(sender) || e.Canceled || e.OriginalSource is not DependencyObject source)
        {
            return;
        }

        for (var node = source; node != null; node = Parent(node))
        {
            if (node is Slider slider)
            {
                if (slider.Name != "InteractionSoundVolumeSlider")
                {
                    Player.Play(InteractionCue.Slider);
                }

                break;
            }
        }
    }

    private static void OnPointerUp(object sender, MouseButtonEventArgs e)
    {
        if (!CanPlay(sender) || (e.ChangedButton != MouseButton.Left && e.ChangedButton != MouseButton.Right))
        {
            return;
        }

        for (var node = e.OriginalSource as DependencyObject; node != null; node = Parent(node))
        {
            if (node is Thumb)
            {
                return;
            }

            if (node is Slider slider)
            {
                // The volume control previews its chosen gain in its own handler.
                if (slider.Name != "InteractionSoundVolumeSlider")
                {
                    Player.Play(InteractionCue.Slider);
                }

                return;
            }
        }
    }

    private static void OnSelection(object sender, SelectionChangedEventArgs e)
    {
        if (CanPlay(sender) && e.AddedItems.Count > 0 && e.OriginalSource is Selector { IsKeyboardFocusWithin: true } selector &&
            selector is TabControl or ComboBox)
        {
            Player.Play(selector is TabControl ? InteractionCue.Navigate : InteractionCue.Select);
        }
    }

    private static DependencyObject? Parent(DependencyObject node) => node is Visual or Visual3D
        ? VisualTreeHelper.GetParent(node)
        : LogicalTreeHelper.GetParent(node);
}
