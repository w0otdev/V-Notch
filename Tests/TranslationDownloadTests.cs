using System.IO;
using System.Security.Cryptography;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

public sealed class TranslationDownloadTests
{
    [Fact]
    public void AllowedDownloadUriRejectsHttpNonDefaultPortsCredentialsAndUntrustedHosts()
    {
        Assert.True(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://huggingface.co/owner/repo/resolve/rev/model.gguf")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("http://huggingface.co/owner/repo/resolve/rev/model.gguf")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://user@huggingface.co/owner/repo/resolve/rev/model.gguf")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://huggingface.co:8443/owner/repo/resolve/rev/model.gguf")));
        Assert.False(TranslationModelStore.IsAllowedDownloadUri(new Uri("https://evil.example.com/model.gguf")));
    }

    [Fact]
    public async Task LocalOnlyPrivacyBlocksModelDownloadBeforeNetworkCall()
    {
        using var fixture = new StoreFixture(localOnly: true);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => fixture.Store.DownloadAsync(null, default));
        Assert.False(fixture.Store.IsInstalled);
    }

    [Fact]
    public async Task FailedImport_RemovesTemporaryCopy_AndPreservesExistingModel()
    {
        using var fixture = new StoreFixture();
        string source = Directory.CreateTempSubdirectory("vnotch-import-test-").FullName;
        byte[] original = [1, 2, 3];
        try
        {
            await File.WriteAllBytesAsync(Path.Combine(source, "model.gguf"), StoreFixture.Payload);
            await File.WriteAllBytesAsync(fixture.Final, original);
            File.SetAttributes(fixture.Final, FileAttributes.ReadOnly);
            await Assert.ThrowsAsync<UnauthorizedAccessException>(() => fixture.Store.ImportAsync(source, default));
            Assert.False(File.Exists(fixture.Final + ".install.part"));
            Assert.Equal(original, await File.ReadAllBytesAsync(fixture.Final));
            Assert.Equal(1, fixture.Store.Gate.CurrentCount);
        }
        finally
        {
            if (File.Exists(fixture.Final))
            {
                File.SetAttributes(fixture.Final, FileAttributes.Normal);
            }

            Directory.Delete(source, recursive: true);
        }
    }

    [Fact]
    public async Task ReimportKeepsVerifiedInstallationUsableAcrossFailureAndRetry()
    {
        using var fixture = new StoreFixture();
        string folder = Directory.CreateTempSubdirectory("vnotch-reimport-").FullName;
        string source = Path.Combine(folder, "model.gguf");
        try
        {
            await File.WriteAllBytesAsync(source, StoreFixture.Payload);
            await fixture.Store.ImportAsync(folder, default);
            File.SetAttributes(fixture.Final, FileAttributes.ReadOnly);

            await File.WriteAllBytesAsync(source, [1, 2, 3]);
            await Assert.ThrowsAsync<TranslationException>(() => fixture.Store.ImportAsync(folder, default));
            Assert.True(fixture.Store.IsInstalled);
            await fixture.Store.VerifyAsync(default);

            await File.WriteAllBytesAsync(source, StoreFixture.Payload);
            await fixture.Store.ImportAsync(folder, default);
            Assert.True(fixture.Store.IsInstalled);
            Assert.Equal(StoreFixture.Payload, await File.ReadAllBytesAsync(fixture.Final));
        }
        finally
        {
            if (File.Exists(fixture.Final))
            {
                File.SetAttributes(fixture.Final, FileAttributes.Normal);
            }

            Directory.Delete(folder, recursive: true);
        }
    }

    private sealed class StoreFixture : IDisposable
    {
        internal static readonly byte[] Payload = Enumerable.Range(0, 600_000).Select(static i => (byte)(i % 251)).ToArray();
        internal TranslationModelStore Store { get; }
        internal string Final => Path.Combine(Store.Root, "model.gguf");

        internal StoreFixture(bool localOnly = true)
        {
            string root = Directory.CreateTempSubdirectory("vnotch-download-test-").FullName;
            var policy = new NetworkPrivacy();
            policy.Apply(new NotchSettings { EnableLocalOnlyMode = localOnly });
            var profile = new TranslationModelProfile(
                "test",
                "test/repo",
                "pinned-revision",
                [new TranslationModelStore.Asset("model.gguf", "model.gguf", Payload.Length, Convert.ToHexString(SHA256.HashData(Payload)))])
            {
                IsLite = true,
            };
            Store = new TranslationModelStore(root, profile, policy);
        }

        public void Dispose()
        {
            if (Directory.Exists(Store.Root))
            {
                foreach (string file in Directory.GetFiles(Store.Root))
                {
                    File.SetAttributes(file, FileAttributes.Normal);
                }

                Directory.Delete(Store.Root, recursive: true);
            }
        }
    }
}
