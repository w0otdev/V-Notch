using System.IO;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services.Spotlight;
using VNotch.ViewModels;

namespace VNotch.Tests;

internal sealed class SpotlightWindowFixture : IDisposable
{
    private readonly SpotlightSearchService? _ownedSearchService;
    private readonly SpotlightViewModel _viewModel;
    private readonly bool _ownsChatStore;
    private bool _disposed;
    internal string DirectoryPath { get; }
    internal string UsagePath { get; }
    internal SpotlightUsageStore Usage { get; }
    internal SpotlightWindow Window { get; }
    internal IChatRepository ChatStore { get; }

    internal SpotlightWindowFixture(NotchSettings settings, SpotlightAiService? aiService = null, bool saveChatHistory = false,
        ISpotlightSearchBackend? searchBackend = null, IChatRepository? chatStore = null,
        Func<bool>? systemTransparencyOverride = null)
    {
        LiquidGlassSpotlightTests.CreateApplicationResources();
        DirectoryPath = Directory.CreateTempSubdirectory("vnotch-test-lg-").FullName;
        UsagePath = Path.Combine(DirectoryPath, "usage.json");
        if (searchBackend is null)
        {
            _ownedSearchService = new SpotlightSearchService(new SpotlightSessionChannel(), ownsChannel: true, usagePath: UsagePath);
            Usage = new SpotlightUsageStore(_ownedSearchService);
            searchBackend = _ownedSearchService;
        }
        else
        {
            Usage = new SpotlightUsageStore(UsagePath);
        }

        _viewModel = new SpotlightViewModel(searchBackend, Usage);
        try
        {
            var isolatedSettings = settings.Clone();
            isolatedSettings.SaveAiChatHistory = saveChatHistory;
            _ownsChatStore = chatStore is null;
            ChatStore = chatStore ?? new SpotlightChatStore(Path.Combine(DirectoryPath, "chats.enc"));
            Window = new SpotlightWindow(_viewModel, new SpotlightLauncher(), isolatedSettings, aiService,
                ChatStore, systemTransparencyOverride ?? (static () => true))
            {
                Opacity = 0,
                SuppressForegroundActivationForTests = true
            };
            BackgroundTestWindows.ProtectInput(Window);
        }
        catch
        {
            _viewModel.Dispose();
            _ownedSearchService?.Dispose();
            Usage.Dispose();
            DeleteDirectory();
            throw;
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        try { Window.Shutdown(); }
        finally
        {
            // Drain persistence before removing temp files so a late save cannot recreate the directory.
            Window.FlushPersistenceAsync().GetAwaiter().GetResult();
            _viewModel.Dispose();
            Usage.Dispose();
            _ownedSearchService?.Dispose();
            if (_ownsChatStore && ChatStore is IDisposable disposableStore)
                disposableStore.Dispose();
            DeleteDirectory();
        }
    }

    private void DeleteDirectory()
    {
        string temporaryRoot = Path.GetFullPath(Path.GetTempPath());
        string target = Path.GetFullPath(DirectoryPath);
        if (!target.StartsWith(Path.TrimEndingDirectorySeparator(temporaryRoot) + Path.DirectorySeparatorChar,
                StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Fixture directory is outside the temporary root.");
        if (Directory.Exists(target)) Directory.Delete(target, recursive: true);
    }
}
