using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services.Spotlight;

internal sealed class SpotlightLauncher : IDisposable
{
    private const int ErrorCancelledByUser = 1223;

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

    public bool TryLaunchElevated(SpotlightSearchItem item, out bool cancelled)
    {
        cancelled = false;
        if (!CanLaunchElevated(item))
        {
            return false;
        }

        try
        {
            using var process = Process.Start(new ProcessStartInfo(item.Target)
            {
                UseShellExecute = true,
                Verb = "runas",
            });
            return true;
        }
        catch (Win32Exception ex) when (ex.NativeErrorCode == ErrorCancelledByUser)
        {
            cancelled = true;
            return false;
        }
        catch (Exception ex)
        {
            RuntimeLog.Error("SPOTLIGHT-LAUNCH", ex, $"Failed to elevate {item.Kind}: {item.Target}");
            return false;
        }
    }

    internal static bool CanReveal(SpotlightSearchItem item) =>
        IsValidTarget(item) && item.Kind switch
        {
            SpotlightResultKind.File or SpotlightResultKind.Folder => true,
            SpotlightResultKind.Application => File.Exists(item.Target),
            _ => false,
        };

    internal static bool CanLaunchElevated(SpotlightSearchItem item) =>
        item.Kind is SpotlightResultKind.Application or SpotlightResultKind.File
        && IsValidTarget(item)
        && File.Exists(item.Target);

    internal static string? GetCopyableText(SpotlightSearchItem item)
    {
        if (item.Kind == SpotlightResultKind.Calculation)
        {
            return string.IsNullOrWhiteSpace(item.Target) ? null : item.Target;
        }

        return CanReveal(item) ? item.Target : null;
    }

    internal static bool IsValidTarget(SpotlightSearchItem item)
    {
        if (item.Target == null
            || !M09Native.IsTargetStringSafe(item.Target)
            || LocalPathPolicy.IsUncPath(item.Target))
        {
            return false;
        }

        return item.Kind switch
        {
            SpotlightResultKind.Settings or SpotlightResultKind.SystemAction =>
                SpotlightSystemCatalog.IsKnownTarget(item),
            SpotlightResultKind.Application =>
                M09Native.IsAppsFolderTarget(item.Target)
                || File.Exists(item.Target)
                || Directory.Exists(item.Target),
            SpotlightResultKind.File => File.Exists(item.Target),
            SpotlightResultKind.Folder => Directory.Exists(item.Target),
            _ => false,
        };
    }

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
