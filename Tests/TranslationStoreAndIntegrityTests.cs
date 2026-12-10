using System.IO;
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
            if (Directory.Exists(store.Root))
            {
                Directory.Delete(store.Root, recursive: true);
            }
        }
    }

    [Fact]
    public async Task TranslationModelStore_ImportVerifyAndProtectionLease_WorkThroughNativeBackend()
    {
        string tempRoot = Path.Combine(Path.GetTempPath(), "V-Notch-Tests", Guid.NewGuid().ToString("N"));
        string stageRoot = Path.Combine(Path.GetTempPath(), "V-Notch-Tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(stageRoot);
        byte[] payload = "test-model-bytes"u8.ToArray();
        string sha256 = Convert.ToHexString(SHA256.HashData(payload));
        var asset = new TranslationModelStore.Asset("test.gguf", "test.gguf", payload.Length, sha256);
        var profile = new TranslationModelProfile("test-native-store", "owner/repo", "rev1", [asset]) { IsLite = true };
        var store = new TranslationModelStore(root: tempRoot, profile: profile);

        try
        {
            Assert.False(IsProtectedPath(store.Root));
            using (AppFileCleanupService.Protect(store.Root))
            {
                Assert.True(IsProtectedPath(store.Root));
            }

            Assert.False(IsProtectedPath(store.Root));
            await File.WriteAllBytesAsync(Path.Combine(stageRoot, "test.gguf"), payload);
            await store.ImportAsync(stageRoot, CancellationToken.None);
            Assert.True(store.IsInstalled);
            await store.VerifyAsync(CancellationToken.None);
        }
        finally
        {
            if (Directory.Exists(tempRoot))
            {
                Directory.Delete(tempRoot, recursive: true);
            }

            if (Directory.Exists(stageRoot))
            {
                Directory.Delete(stageRoot, recursive: true);
            }
        }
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
}
