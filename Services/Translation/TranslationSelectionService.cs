using System.Text.Json;
using System.Windows;
using VNotch.Interop;

namespace VNotch.Services.Translation;

/// <summary>
/// Thin C# facade over Rust M11 <see cref="SelectionReaderSafeHandle"/> (<c>vn_selection_reader_*</c>).
/// </summary>
internal sealed class TranslationSelectionService : IDisposable
{
    private const int DrainPollIntervalMs = 25;
    private const int DefaultSelectionLimit = TranslationInput.MaxCharacters;

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
    };

    private sealed record SelectionPolicyDto(
        int Limit,
        long TargetHwnd,
        bool AutomaticWatching,
        bool EnableShiftHook,
        bool AllowSelf);

    private readonly Func<IntPtr, bool>? _isBlocked;
    private readonly object _gate = new();
    private readonly M11WakeListener? _wakeListener;
    private SelectionReaderSafeHandle? _handle;
    private CancellationTokenSource? _drainCts;
    private Task? _drainTask;
    private long _manualRequestVersion;
    private TranslationSelection? _snapshot;
    private bool _automaticWatching;
    private bool _enableShiftHook;
    private volatile bool _disposed;

    internal TranslationSelectionService(
        Func<IntPtr, bool>? isBlocked = null,
        bool automaticWatching = true,
        bool enableShiftHook = false)
    {
        _isBlocked = isBlocked;
        _automaticWatching = automaticWatching;
        _enableShiftHook = enableShiftHook;
        _wakeListener = M11WakeListener.TryCreate(DrainAvailableEvents);
        if (_automaticWatching || _enableShiftHook)
        {
            EnsureReaderCreated();
        }
    }

    internal event Action<TranslationSelection?>? SelectionChanged;
    internal event Action<TranslationSelection?>? ManualTranslationRequested;
    internal event Action<IntPtr, long>? ManualSelectionUnavailable;

    internal bool HasShiftShortcut => !_disposed && _enableShiftHook;

    internal bool IsManualRequestCurrent(long version) =>
        !_disposed && version == Interlocked.Read(ref _manualRequestVersion);

    internal void RequestManualTranslation()
    {
        if (_disposed)
        {
            return;
        }

        SelectionReaderSafeHandle handle = EnsureReaderCreated();
        ulong version = handle.RequestManual();
        Interlocked.Exchange(ref _manualRequestVersion, checked((long)version));
        EnsureDrainLoopLocked(handle);
    }

    internal void SetAutomaticWatching(bool enabled)
    {
        if (_disposed || _automaticWatching == enabled)
        {
            return;
        }

        _automaticWatching = enabled;
        ApplyPolicy();
    }

    internal void SetShiftHookEnabled(bool enabled)
    {
        if (_disposed || _enableShiftHook == enabled)
        {
            return;
        }

        _enableShiftHook = enabled;
        ApplyPolicy();
    }

    internal Task<bool> ReplaceAsync(TranslationSelection selection, string text, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        SelectionReaderSafeHandle? handle;
        lock (_gate)
        {
            handle = _handle;
        }

        if (_disposed || handle is null || handle.IsClosed || handle.IsInvalid ||
            _snapshot?.Id != selection.Id || !selection.CanReplace)
        {
            return Task.FromResult(false);
        }

        return Task.Run(() =>
        {
            ct.ThrowIfCancellationRequested();
            if (_disposed || handle.IsClosed || handle.IsInvalid)
            {
                return false;
            }

            try
            {
                bool replaced = handle.Replace(selection.Id, text);
                if (replaced)
                {
                    _snapshot = null;
                }

                return replaced;
            }
            catch (ObjectDisposedException)
            {
                return false;
            }
        }, ct);
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        Interlocked.Increment(ref _manualRequestVersion);
        SelectionReaderSafeHandle? handle;
        CancellationTokenSource? drainCts;
        lock (_gate)
        {
            handle = _handle;
            _handle = null;
            drainCts = _drainCts;
            _drainCts = null;
            _snapshot = null;
        }

        try
        {
            drainCts?.Cancel();
        }
        catch (ObjectDisposedException)
        {
            // Ignore disposal races.
        }

        handle?.Dispose();
        drainCts?.Dispose();
        _wakeListener?.Dispose();
    }

    private void ApplyPolicy()
    {
        lock (_gate)
        {
            if (_disposed)
            {
                return;
            }

            if (_handle is null && !_automaticWatching && !_enableShiftHook)
            {
                return;
            }

            SelectionReaderSafeHandle handle = EnsureReaderCreatedLocked();
            handle.SetOptions(SerializePolicy(), ComputeFlags());
            if (_automaticWatching || _enableShiftHook)
            {
                EnsureDrainLoopLocked(handle);
            }
        }
    }

    private SelectionReaderSafeHandle EnsureReaderCreated()
    {
        lock (_gate)
        {
            return EnsureReaderCreatedLocked();
        }
    }

    private SelectionReaderSafeHandle EnsureReaderCreatedLocked()
    {
        if (_handle is { IsClosed: false, IsInvalid: false } existing)
        {
            return existing;
        }

        var created = SelectionReaderSafeHandle.Create(
            M05SessionChannel.Shared.SessionId,
            SerializePolicy(),
            ComputeFlags());
        _handle = created;
        if (_automaticWatching || _enableShiftHook)
        {
            EnsureDrainLoopLocked(created);
        }

        return created;
    }

    private void EnsureDrainLoopLocked(SelectionReaderSafeHandle handle)
    {
        if (_wakeListener is not null)
        {
            DrainHandleEvents(handle);
            return;
        }

        if (_disposed || _drainTask is { IsCompleted: false })
        {
            return;
        }

        _drainCts?.Dispose();
        _drainCts = new CancellationTokenSource();
        CancellationToken ct = _drainCts.Token;
        _drainTask = Task.Run(() => DrainLoopAsync(handle, ct), CancellationToken.None);
    }

    private void DrainAvailableEvents()
    {
        SelectionReaderSafeHandle? handle;
        lock (_gate)
        {
            handle = _handle;
        }

        if (!_disposed && handle is { IsClosed: false, IsInvalid: false })
        {
            DrainHandleEvents(handle);
        }
    }

    private void DrainHandleEvents(SelectionReaderSafeHandle handle)
    {
        IReadOnlyList<SelectionReaderSafeHandle.SelectionEventDto> events;
        try
        {
            events = handle.DrainEvents();
        }
        catch (ObjectDisposedException)
        {
            return;
        }

        foreach (SelectionReaderSafeHandle.SelectionEventDto ev in events)
        {
            DispatchEvent(ev);
        }
    }

    private async Task DrainLoopAsync(SelectionReaderSafeHandle handle, CancellationToken ct)
    {
        while (!ct.IsCancellationRequested && !_disposed && !handle.IsClosed && !handle.IsInvalid)
        {
            DrainHandleEvents(handle);
            await Task.Delay(DrainPollIntervalMs, ct).ConfigureAwait(false);
        }
    }

    private void DispatchEvent(SelectionReaderSafeHandle.SelectionEventDto ev)
    {
        if (_disposed)
        {
            return;
        }

        switch (ev.Kind)
        {
            case "selectionObserved":
                HandleSelectionObserved(ev);
                break;
            case "manualSelectionUnavailable":
                HandleManualUnavailable(ev);
                break;
        }
    }

    private void HandleSelectionObserved(SelectionReaderSafeHandle.SelectionEventDto ev)
    {
        IntPtr window = Win32Interop.GetForegroundWindow();
        bool isManual = ev.ManualVersion.HasValue;
        if (isManual)
        {
            Interlocked.Exchange(ref _manualRequestVersion, checked((long)ev.ManualVersion!.Value));
        }

        if (_isBlocked?.Invoke(window) == true || (ev.ProtectedInput ?? false))
        {
            PublishSnapshot(null, isManual);
            return;
        }

        long id = ev.SelectionId ?? 0;
        string text = ev.Text ?? string.Empty;
        if (id == 0 || string.IsNullOrEmpty(text))
        {
            PublishSnapshot(null, isManual);
            return;
        }

        Rect bounds = ev.Bounds is { Length: >= 4 } b
            ? new Rect(b[0], b[1], b[2], b[3])
            : Rect.Empty;
        var selection = new TranslationSelection(id, text, bounds, window, ev.Editable ?? false)
        {
            InputTruncated = ev.Truncated ?? false,
        };
        PublishSnapshot(selection, isManual);
    }

    private void HandleManualUnavailable(SelectionReaderSafeHandle.SelectionEventDto ev)
    {
        IntPtr hwnd = checked((IntPtr)(ev.WindowHwnd ?? 0));
        long version = checked((long)(ev.ManualVersion ?? 0));
        Interlocked.Exchange(ref _manualRequestVersion, version);
        if (_isBlocked?.Invoke(hwnd) == true)
        {
            return;
        }

        ManualSelectionUnavailable?.Invoke(hwnd, version);
    }

    private void PublishSnapshot(TranslationSelection? snapshot, bool isManual)
    {
        _snapshot = snapshot;
        if (_disposed)
        {
            return;
        }

        if (isManual)
        {
            ManualTranslationRequested?.Invoke(snapshot);
        }
        else if (_automaticWatching)
        {
            SelectionChanged?.Invoke(snapshot);
        }
    }

    private string SerializePolicy() => JsonSerializer.Serialize(new SelectionPolicyDto(
        DefaultSelectionLimit,
        _wakeListener?.Hwnd ?? 0,
        _automaticWatching,
        _enableShiftHook,
        false), JsonOptions);

    private uint ComputeFlags() =>
        (_automaticWatching ? M11Native.SelectionFlagAutomaticWatching : 0u) |
        (_enableShiftHook ? M11Native.SelectionFlagEnableShiftHook : 0u);
}
