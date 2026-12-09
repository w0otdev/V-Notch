using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightLauncher : IDisposable
{
    private readonly SpotlightSearchService? _sharedService;
    private SpotlightEngineHandle? _standaloneEngine;
    private bool _disposed;

    public SpotlightLauncher()
    {
    }

    internal SpotlightLauncher(SpotlightSearchService searchService)
    {
        _sharedService = searchService ?? throw new ArgumentNullException(nameof(searchService));
    }

    public Task<bool> TryLaunchAsync(SpotlightSearchItem item, bool systemActionConfirmed = false)
    {
        if (!IsValidTarget(item))
        {
            return Task.FromResult(false);
        }

        if (SpotlightSystemCatalog.RequiresConfirmation(item) && !systemActionConfirmed)
        {
            return Task.FromResult(false);
        }

        try
        {
            int status = ResolveEngine().TryExecuteTarget(item.Target, revealInExplorer: false, out _);
            if (status == (int)NativeStatus.Ok)
            {
                return Task.FromResult(true);
            }

            RuntimeLog.Warn("SPOTLIGHT-LAUNCH", $"Failed to open {item.Kind}: {item.Target} ({(NativeStatus)status})");
            return Task.FromResult(false);
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("SPOTLIGHT-LAUNCH", ex, $"Failed to open {item.Kind}: {item.Target}");
            return Task.FromResult(false);
        }
    }

    public bool TryRevealInExplorer(SpotlightSearchItem item)
    {
        if (!CanReveal(item))
        {
            return false;
        }

        try
        {
            int status = ResolveEngine().TryExecuteTarget(item.Target, revealInExplorer: true, out _);
            if (status == (int)NativeStatus.Ok)
            {
                return true;
            }

            RuntimeLog.Warn("SPOTLIGHT-LAUNCH", $"Failed to reveal {item.Kind}: {item.Target}");
            return false;
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("SPOTLIGHT-LAUNCH", ex, $"Failed to reveal {item.Kind}: {item.Target}");
            return false;
        }
    }

    public bool TryLaunchElevated(SpotlightSearchItem item, out bool cancelled) =>
        LauncherNative.TryElevate(item.Target, (int)item.Kind, out cancelled);

    internal static bool CanReveal(SpotlightSearchItem item) =>
        (LauncherNative.Capabilities(item.Target, (int)item.Kind) & 2) != 0;

    internal static bool CanLaunchElevated(SpotlightSearchItem item) =>
        (LauncherNative.Capabilities(item.Target, (int)item.Kind) & 4) != 0;

    internal static string? GetCopyableText(SpotlightSearchItem item) =>
        (LauncherNative.Capabilities(item.Target, (int)item.Kind) & 8) != 0 ? item.Target : null;

    internal static bool IsValidTarget(SpotlightSearchItem item) =>
        (LauncherNative.Capabilities(item.Target, (int)item.Kind) & 1) != 0;

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        _standaloneEngine?.Dispose();
        _standaloneEngine = null;
    }

    private SpotlightEngineHandle ResolveEngine()
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (_sharedService != null && !_sharedService.IsDisposed)
        {
            return _sharedService.Engine;
        }

        return _standaloneEngine ??= SpotlightEngineHandle.Create(0);
    }
}
