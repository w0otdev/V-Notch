using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Threading;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;
using static VNotch.Services.Win32Interop;

namespace VNotch.Controllers;

internal sealed class SpotlightController : ISpotlightController, IAsyncDisposable
{
    private const string LogTag = "SPOTLIGHT-HOTKEY";
    private const int HotkeyId = 0x564E;
    private const int ErrorHotkeyAlreadyRegistered = 1409;
    private const uint FlagEnabled = 1u;
    private const uint FlagFallback = 2u;
    private const uint FlagOpen = 4u;
    private const int ActionToggle = 2;
    private const int ActionEscape = 3;

    private readonly Func<SpotlightWindow> _windowFactory;
    private SpotlightWindow? _window;
    private Window? _host;
    private HwndSource? _source;
    private IntPtr _hwnd;
    private ShellEventsSafeHandle? _shellEvents;
    private InputHookSafeHandle? _keyboardHookHandle;
    private bool _nativeRegistered;
    private NotchSettings? _settings;
    private bool _disposed;
    private int _hostGeneration;

    public bool IsHotkeyRegistered =>
        _nativeRegistered || (_keyboardHookHandle is { IsInvalid: false, IsClosed: false });

    public SpotlightController(Func<SpotlightWindow> windowFactory) => _windowFactory = windowFactory;

    public void Initialize(Window host, NotchSettings settings)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_host == host)
        {
            return;
        }

        DetachHost();
        _host = host;
        host.Closed += Host_Closed;
        _hwnd = new WindowInteropHelper(host).EnsureHandle();
        if (_hwnd != IntPtr.Zero)
        {
            _shellEvents = ShellEventsSafeHandle.Create(_hwnd);
            _source = HwndSource.FromHwnd(_hwnd);
            _source?.AddHook(WndProc);
        }

        ApplySettings(settings);
    }

    public void ApplySettings(NotchSettings settings)
    {
        if (_disposed)
        {
            return;
        }

        bool spotlightChanged = _settings == null || _settings.EnableSpotlight != settings.EnableSpotlight;
        bool historyChanged = _settings == null || _settings.EnableSpotlightHistory != settings.EnableSpotlightHistory;
        bool languageChanged = _settings == null || !string.Equals(_settings.Language, settings.Language, StringComparison.Ordinal);
        bool glassChanged = _settings == null
            || !string.Equals(_settings.NotchStyle, settings.NotchStyle, StringComparison.OrdinalIgnoreCase)
            || !(_settings.LiquidGlass?.ValueEquals(settings.LiquidGlass) ?? (settings.LiquidGlass == null));
        bool aiChanged = HasAiConfigChanged(_settings, settings);

        _settings = settings.Clone();
        if (glassChanged || historyChanged || languageChanged || aiChanged)
        {
            _window?.ApplySettings(_settings);
        }

        if (_hwnd == IntPtr.Zero)
        {
            return;
        }

        if (!spotlightChanged && (IsHotkeyRegistered || !settings.EnableSpotlight))
        {
            return;
        }

        DisableHotkey();
        if (!settings.EnableSpotlight)
        {
            _window?.HideSpotlight();
            return;
        }

        _nativeRegistered = RegisterHotKey(_hwnd, HotkeyId, MOD_ALT | MOD_NOREPEAT, VK_SPACE);
        if (_nativeRegistered)
        {
            RuntimeLog.Log(LogTag, "Alt+Space registered with Windows");
            UpdateKeyboardHook();
            return;
        }

        int error = Marshal.GetLastWin32Error();
        if (error == ErrorHotkeyAlreadyRegistered && EnsureKeyboardHook())
        {
            RuntimeLog.Warn(LogTag, "Alt+Space is owned by another app; keyboard fallback enabled");
            return;
        }

        RuntimeLog.Warn(LogTag, $"Could not enable Alt+Space (Win32={error})");
    }

    internal void ToggleSpotlight()
    {
        if (_host is MainWindow { IsGreetingInteractionBlocked: true })
        {
            return;
        }

        if (_disposed || _host == null || _settings?.EnableSpotlight != true)
        {
            return;
        }

        if (_window == null)
        {
            _window = CreateWindow();
            if (_host != null)
            {
                _window.Owner = _host;
            }

            if (_settings != null)
            {
                _window.ApplySettings(_settings);
            }
        }

        _window.ToggleFromHotkey();
        UpdateKeyboardHook();
    }

    public void Dispose()
    {
        var window = _window;
        DisposeCore();
        if (window != null)
        {
            Task.Run(() => FlushWindowPersistenceAsync(window)).Wait(TimeSpan.FromSeconds(5));
        }
    }

    public async ValueTask DisposeAsync()
    {
        var window = _window;
        DisposeCore();
        if (window != null)
        {
            await FlushWindowPersistenceAsync(window).ConfigureAwait(false);
        }
    }

    private static bool HasAiConfigChanged(NotchSettings? previous, NotchSettings current)
    {
        if (previous == null
            || previous.SpotlightDefaultAi != current.SpotlightDefaultAi
            || previous.SpotlightAiWordsPerSecond != current.SpotlightAiWordsPerSecond
            || !string.Equals(previous.SpotlightAiProvider, current.SpotlightAiProvider, StringComparison.Ordinal))
        {
            return true;
        }

        foreach (string provider in Services.Spotlight.SpotlightAiService.Providers)
        {
            if (Services.Spotlight.SpotlightAiService.Configuration(previous, provider)
                != Services.Spotlight.SpotlightAiService.Configuration(current, provider))
            {
                return true;
            }
        }

        return false;
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WM_HOTKEY && wParam.ToInt64() == HotkeyId)
        {
            handled = true;
            int generation = _hostGeneration;
            _source?.Dispatcher.BeginInvoke(
                DispatcherPriority.Input,
                () =>
                {
                    if (!_disposed && generation == _hostGeneration)
                    {
                        ToggleSpotlight();
                    }
                });
            return IntPtr.Zero;
        }

        if (msg == ShellEventsSafeHandle.WakeMessage)
        {
            DrainShellEvents();
        }

        return IntPtr.Zero;
    }

    private void DrainShellEvents()
    {
        if (_disposed || _shellEvents is null or { IsInvalid: true } or { IsClosed: true })
        {
            return;
        }

        var dispatcher = _source?.Dispatcher ?? _host?.Dispatcher;
        if (dispatcher == null)
        {
            return;
        }

        int generation = _hostGeneration;
        var events = _shellEvents.PollEvents();
        for (int i = 0; i < events.Count; i++)
        {
            var evt = events[i];
            if (!string.Equals(evt.Kind, "spotlightKeyAction", StringComparison.Ordinal) || evt.Action is null)
            {
                continue;
            }

            int action = evt.Action.Value;
            if (action is not (ActionToggle or ActionEscape))
            {
                continue;
            }

            dispatcher.BeginInvoke(
                DispatcherPriority.Input,
                () => DispatchSpotlightAction(generation, action));
        }
    }

    private void DispatchSpotlightAction(int generation, int action)
    {
        if (_disposed || generation != _hostGeneration)
        {
            return;
        }

        if (action == ActionToggle)
        {
            ToggleSpotlight();
        }
        else if (action == ActionEscape && _window?.IsSpotlightOpen == true)
        {
            _window.HandleGlobalEscape();
        }
    }

    private uint ComputeSpotlightHookFlags() =>
        ((!_disposed && _settings?.EnableSpotlight == true && _hwnd != IntPtr.Zero) ? FlagEnabled : 0u)
        | (!_nativeRegistered ? FlagFallback : 0u)
        | (_window?.IsSpotlightOpen == true ? FlagOpen : 0u);

    private bool EnsureKeyboardHook()
    {
        if (_shellEvents is null or { IsInvalid: true } or { IsClosed: true })
        {
            return false;
        }

        uint flags = ComputeSpotlightHookFlags();
        if (_keyboardHookHandle is { IsInvalid: false, IsClosed: false })
        {
            _keyboardHookHandle.SetSpotlightConfig(flags);
            return true;
        }

        if (InputHookSafeHandle.TryCreateKeyboard(
            (long)_shellEvents.DangerousGetHandle(),
            (flags & FlagEnabled) != 0,
            out var handle,
            out int win32Error) && handle != null)
        {
            _keyboardHookHandle = handle;
            _keyboardHookHandle.SetSpotlightConfig(flags);
            return true;
        }

        RuntimeLog.Warn(LogTag, $"Could not install keyboard hook (Win32={win32Error})");
        return false;
    }

    private void UpdateKeyboardHook()
    {
        uint flags = ComputeSpotlightHookFlags();
        if (_keyboardHookHandle is { IsInvalid: false, IsClosed: false })
        {
            _keyboardHookHandle.SetSpotlightConfig(flags);
        }

        if (_disposed || _settings?.EnableSpotlight != true || _hwnd == IntPtr.Zero)
        {
            RemoveKeyboardHook();
            return;
        }

        if (!_nativeRegistered || _window?.IsSpotlightOpen == true)
        {
            EnsureKeyboardHook();
            return;
        }

        RemoveKeyboardHook();
    }

    private void Window_OpenStateChanged(object? sender, EventArgs e) => UpdateKeyboardHook();

    private void Window_IsVisibleChanged(object sender, DependencyPropertyChangedEventArgs e) => UpdateKeyboardHook();

    private SpotlightWindow CreateWindow()
    {
        var window = _windowFactory();
        window.OpenStateChanged += Window_OpenStateChanged;
        window.IsVisibleChanged += Window_IsVisibleChanged;
        return window;
    }

    private void RemoveKeyboardHook()
    {
        _keyboardHookHandle?.Dispose();
        _keyboardHookHandle = null;
    }

    private void DisableHotkey()
    {
        if (_nativeRegistered)
        {
            UnregisterHotKey(_hwnd, HotkeyId);
        }

        _nativeRegistered = false;
        RemoveKeyboardHook();
    }

    private void Host_Closed(object? sender, EventArgs e) => DetachHost();

    private void DetachHost()
    {
        ++_hostGeneration;
        DisableHotkey();
        if (_source is { IsDisposed: false })
        {
            _source.RemoveHook(WndProc);
        }

        _source = null;
        _shellEvents?.Dispose();
        _shellEvents = null;
        if (_host != null)
        {
            _host.Closed -= Host_Closed;
        }

        _host = null;
        _hwnd = IntPtr.Zero;
        if (_window != null)
        {
            _window.OpenStateChanged -= Window_OpenStateChanged;
            _window.IsVisibleChanged -= Window_IsVisibleChanged;
            _window.Shutdown();
            _window = null;
        }
    }

    private void DisposeCore()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        DetachHost();
    }

    private static async Task FlushWindowPersistenceAsync(SpotlightWindow window)
    {
        try
        {
            await window.FlushPersistenceAsync().ConfigureAwait(false);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or AggregateException)
        {
            RuntimeLog.Warn("SPOTLIGHT", $"Could not flush window preferences: {ex.Message}");
        }
    }
}
