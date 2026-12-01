using System.IO;
using VNotch.Interop;
using VNotch.Services.Spotlight;
using Xunit;

namespace VNotch.Tests;

public sealed class SpotlightSafeHandleTests : IDisposable
{
    private readonly string _root = Path.Combine(
        Path.GetTempPath(),
        $"vnotch-safehandle-{Guid.NewGuid():N}");

    [Fact]
    public void RepeatedCreateDestroy_DoesNotLeakHandlesAndDisposeIsIdempotent()
    {
        Directory.CreateDirectory(_root);
        for (int i = 0; i < 100; i++)
        {
            using var session = SpotlightEventSessionHandle.Create();
            Assert.False(session.IsInvalid);
            Assert.False(session.IsClosed);

            using var engine = SpotlightEngineHandle.Create(session.SessionId);
            Assert.False(engine.IsInvalid);
            Assert.False(engine.IsClosed);

            using var ai = SpotlightAiHandle.Create(session.SessionId);
            Assert.False(ai.IsInvalid);
            Assert.False(ai.IsClosed);

            string storeDir = Path.Combine(_root, $"chat-{i}");
            Assert.Equal((int)NativeStatus.Ok, ChatRepoHandle.TryCreate(session.SessionId, storeDir, null, out ChatRepoHandle? repo));
            Assert.NotNull(repo);
            using (repo!)
            {
                Assert.False(repo.IsInvalid);
                Assert.False(repo.IsClosed);
                repo.Dispose();
                Assert.True(repo.IsClosed);
            }

            engine.Dispose();
            engine.Dispose();
            Assert.True(engine.IsClosed);

            ai.Dispose();
            ai.Dispose();
            Assert.True(ai.IsClosed);

            session.Dispose();
            session.Dispose();
            Assert.True(session.IsClosed);
        }
    }

    [Fact]
    public void InteropErrorPaths_ReturnStableStatusCodesWithoutCrashing()
    {
        Directory.CreateDirectory(_root);
        using var session = SpotlightEventSessionHandle.Create();
        using var engine = SpotlightEngineHandle.Create(session.SessionId);

        int badFolderStatus = engine.TryPrefsCommand(
            M09Native.PrefsOpSetExcludedFolders,
            """{"folders":["relative\\path"]}""",
            out _);
        Assert.Equal((int)NativeStatus.InvalidArgument, badFolderStatus);

        Assert.NotEqual((int)NativeStatus.Ok, engine.TryExecuteTarget("shell:AppsFolder\\", false, out int _));
        Assert.NotEqual((int)NativeStatus.Ok, engine.TryExecuteTarget("C:\\definitely-missing-vnotch-target.exe", false, out int _));

        using var ai = SpotlightAiHandle.Create(session.SessionId);
        int authStatus = ai.TrySendOnce(
            """{"provider":"OpenAI","apiKey":"bad key\r\n","model":"gpt-4o","messages":[{"Role":"user","Content":"hi"}]}""",
            out _);
        Assert.Equal((int)NativeStatus.Unauthorized, authStatus);

        int invalidReqStatus = ai.TrySendOnce("{not json", out _);
        Assert.Equal((int)NativeStatus.InvalidArgument, invalidReqStatus);

        string storeDir = Path.Combine(_root, "chats");
        Assert.Equal((int)NativeStatus.InvalidArgument, ChatRepoHandle.TryCreate(session.SessionId, string.Empty, null, out ChatRepoHandle? badRepo));
        Assert.Null(badRepo);

        Assert.Equal((int)NativeStatus.Ok, ChatRepoHandle.TryCreate(session.SessionId, storeDir, null, out ChatRepoHandle? repo));
        ArgumentNullException.ThrowIfNull(repo);
        using (repo)
        {
            Assert.Equal((int)NativeStatus.InvalidArgument, repo.TryLoad("not-a-guid", int.MaxValue, 32, out _));
            Assert.Equal((int)NativeStatus.InvalidArgument, repo.TryList(-1, 10, out _));
            Assert.Equal((int)NativeStatus.InvalidArgument, repo.TryList(0, 101, out _));
        }

        Assert.Equal("OpenAI", M09Native.FormatModelName(string.Empty, "OpenAI"));
        Assert.Equal(string.Empty, M09Native.FormatModelName(string.Empty, string.Empty));
        Assert.Empty(M09Native.PruneAiContext([]));
        Assert.False(M09Native.IsTargetStringSafe("  \t "));
        Assert.True(M09Native.IsTargetStringSafe(@"C:\Windows\notepad.exe"));
        Assert.True(M09Native.IsAppsFolderTarget(@"SHELL:APPSFOLDER\App"));
        Assert.False(M09Native.IsAppsFolderTarget(@"C:\Windows\notepad.exe"));
        Assert.Equal(3, M09Native.ExtractCatalogFallbackLength("ÄÖÜ;abc"));
        Assert.True(M09Native.ShouldUseCatalogFallback("  ", "spotlight.system.key"));
        Assert.False(M09Native.ShouldUseCatalogFallback("Display Label", "spotlight.system.key"));
        Assert.Equal(680, M09Native.ResolveMeasureWidth(double.NaN, 680));
        (double w, double h) = M09Native.CalculateEntranceSize(680, 120, 80, 10, 8, 10, 8);
        Assert.Equal(660, w);
        Assert.Equal(104, h);
    }

    public void Dispose()
    {
        if (Directory.Exists(_root))
        {
            Directory.Delete(_root, recursive: true);
        }
    }
}
