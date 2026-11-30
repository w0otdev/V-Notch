using System.IO;
using System.Net;
using System.Net.Http;
using System.Reflection;
using System.Security.Cryptography;
using VNotch.Services;
using VNotch.Services.Translation;
using Xunit;

namespace VNotch.Tests;

public sealed class TranslationStoreAndIntegrityTests
{
    [Fact]
    public async Task TranslationModelStore_RemoveAsync_CustomProfile_DeletesRootAndRemovesStoreInstance()
    {
        string customId = $"custom-{Guid.NewGuid():N}";
        var profile = CreateCustomProfile(customId);
        var store = TranslationModelStore.For(profile);
        try
        {
            Directory.CreateDirectory(store.Root);
            await File.WriteAllTextAsync(Path.Combine(store.Root, "custom.json"), "{}");
            Assert.True(Directory.Exists(store.Root));

            await store.RemoveAsync();

            Assert.False(Directory.Exists(store.Root));
            var replacement = TranslationModelStore.For(profile);
            Assert.False(ReferenceEquals(store, replacement));
            await replacement.RemoveAsync();
        }
        finally
        {
            if (Directory.Exists(store.Root)) Directory.Delete(store.Root, recursive: true);
        }
    }

    [Fact]
    public async Task TranslationModelStore_DownloadAsync_ProtectsRootWhileDownloadInProgress()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "V-Notch-Tests", Guid.NewGuid().ToString("N"));
        byte[] payload = "test-model-bytes"u8.ToArray();
        string sha256 = Convert.ToHexString(SHA256.HashData(payload));
        var asset = new TranslationModelStore.Asset("test.gguf", "test.gguf", payload.Length, sha256);
        var profile = CloneProfileWithAssets(TranslationModelProfile.QwenInstruct, asset);

        var enteredDownload = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var releaseDownload = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);

        using var handler = new ControlledHttpMessageHandler(async ct =>
        {
            enteredDownload.TrySetResult();
            await releaseDownload.Task.WaitAsync(ct);
            return new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(payload)
            };
        });
        using var client = new HttpClient(handler);
        var privacy = CreatePermissivePrivacy();
        var store = new TranslationModelStore(root: tempRoot, client: client, profile: profile, privacy: privacy);

        try
        {
            Assert.False(IsProtectedPath(store.Root));

            Task downloadTask = store.DownloadAsync(progress: null, CancellationToken.None);
            await enteredDownload.Task.WaitAsync(TimeSpan.FromSeconds(5));

            Assert.True(IsProtectedPath(store.Root));

            releaseDownload.TrySetResult();
            await downloadTask;

            Assert.False(IsProtectedPath(store.Root));
        }
        finally
        {
            releaseDownload.TrySetResult();
            if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, recursive: true);
        }
    }

    [Fact]
    public async Task TranslationModelStore_DownloadAsync_ReportsCompletedOnlyAfterPostDownloadWork()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "V-Notch-Tests", Guid.NewGuid().ToString("N"));
        byte[] payload = "stage-ordering-model-bytes"u8.ToArray();
        string sha256 = Convert.ToHexString(SHA256.HashData(payload));
        var asset = new TranslationModelStore.Asset("test.gguf", "test.gguf", payload.Length, sha256);
        var profile = CloneProfileWithAssets(TranslationModelProfile.QwenInstruct, asset);

        using var handler = new ControlledHttpMessageHandler(_ =>
            Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(payload),
            }));
        using var client = new HttpClient(handler);
        var store = new TranslationModelStore(root: tempRoot, client: client, profile: profile, privacy: CreatePermissivePrivacy());

        var stages = new List<TranslationDownloadStage>();
        bool? installedWhenCompletedReported = null;
        var details = new SyncProgress<TranslationDownloadProgress>(p =>
        {
            stages.Add(p.Stage);
            if (p.Stage == TranslationDownloadStage.Completed)
            {
                installedWhenCompletedReported = store.IsInstalled;
            }
        });

        try
        {
            await store.DownloadAsync(progress: null, CancellationToken.None, details);
            Assert.True(store.IsInstalled);
            Assert.Equal(TranslationDownloadStage.Completed, stages[^1]);
            Assert.Equal(1, stages.Count(s => s == TranslationDownloadStage.Completed));
            Assert.True(installedWhenCompletedReported);
        }
        finally
        {
            if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, recursive: true);
        }
    }

    private sealed class SyncProgress<T>(Action<T> handler) : IProgress<T>
    {
        public void Report(T value) => handler(value);
    }

    private static bool IsProtectedPath(string path)
    {
        var method = typeof(AppFileCleanupService).GetMethod("IsProtected", BindingFlags.NonPublic | BindingFlags.Static);
        Assert.NotNull(method);
        return (bool)method!.Invoke(null, [path])!;
    }

    private static TranslationModelProfile CreateCustomProfile(string id)
    {
        var baseProfile = TranslationModelProfile.QwenInstruct;
        var ctor = typeof(TranslationModelProfile)
            .GetConstructors(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance)
            .OrderByDescending(c => c.GetParameters().Length)
            .First();

        var parameters = ctor.GetParameters();
        var args = new object?[parameters.Length];
        for (int i = 0; i < parameters.Length; i++)
        {
            var param = parameters[i];
            if (string.Equals(param.Name, "id", StringComparison.OrdinalIgnoreCase))
            {
                args[i] = id;
            }
            else if (string.Equals(param.Name, "isCustom", StringComparison.OrdinalIgnoreCase))
            {
                args[i] = true;
            }
            else if (param.ParameterType == typeof(TranslationModelStore.Asset[]))
            {
                args[i] = new[] { new TranslationModelStore.Asset("custom.gguf", "custom.gguf", 4, new string('0', 64)) };
            }
            else
            {
                var prop = typeof(TranslationModelProfile).GetProperty(
                    param.Name!,
                    BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.IgnoreCase);
                args[i] = prop != null ? prop.GetValue(baseProfile) : (param.HasDefaultValue ? param.DefaultValue : null);
            }
        }

        var profile = (TranslationModelProfile)ctor.Invoke(args);
        if (!profile.IsCustom)
        {
            var isCustomProp = typeof(TranslationModelProfile).GetProperty(
                nameof(TranslationModelProfile.IsCustom),
                BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance);
            isCustomProp?.GetSetMethod(nonPublic: true)?.Invoke(profile, [true]);
        }
        Assert.Equal(id, profile.Id);
        Assert.True(profile.IsCustom);
        return profile;
    }

    private static TranslationModelProfile CloneProfileWithAssets(TranslationModelProfile baseProfile, params TranslationModelStore.Asset[] assets)
    {
        var ctor = typeof(TranslationModelProfile)
            .GetConstructors(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance)
            .OrderByDescending(c => c.GetParameters().Length)
            .First();

        var parameters = ctor.GetParameters();
        var args = new object?[parameters.Length];
        for (int i = 0; i < parameters.Length; i++)
        {
            var param = parameters[i];
            if (param.ParameterType == typeof(TranslationModelStore.Asset[]))
            {
                args[i] = assets;
            }
            else
            {
                var prop = typeof(TranslationModelProfile).GetProperty(
                    param.Name!,
                    BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance | BindingFlags.IgnoreCase);
                args[i] = prop != null ? prop.GetValue(baseProfile) : (param.HasDefaultValue ? param.DefaultValue : null);
            }
        }

        return (TranslationModelProfile)ctor.Invoke(args);
    }

    private static NetworkPrivacy CreatePermissivePrivacy()
    {
        var privacy = new NetworkPrivacy();
        privacy.Apply(new VNotch.Models.NotchSettings { EnableLocalOnlyMode = false });
        return privacy;
    }

    private sealed class ControlledHttpMessageHandler(Func<CancellationToken, Task<HttpResponseMessage>> responder) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken) =>
            responder(cancellationToken);
    }
}
