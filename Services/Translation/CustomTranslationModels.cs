using System.IO;
using System.Runtime.InteropServices;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services.Translation;

/// <summary>
/// Registry and UI manifest store for user-imported GGUF translation models backed by Rust <c>vn_translation_model_import_custom</c>.
/// </summary>
internal sealed partial class CustomTranslationModels
{
    private const int MaxManifestBytes = 8192;
    private const int MinGgufBytes = 24;
    private const int MaxDisplayNameLength = 128;

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_custom_translation_models_is_valid_id(
        ReadOnlySpan<char> id,
        int idLen,
        out byte outValid);

    [LibraryImport(NativeAbi.RustLibraryName, StringMarshalling = StringMarshalling.Utf16)]
    private static partial int vn_custom_translation_models_is_valid_sha256_hex(
        ReadOnlySpan<char> hash,
        int hashLen,
        out byte outValid);

    internal static CustomTranslationModels Shared { get; } =
        new(Path.Combine(AppPaths.LocalAppDataRoot, "translation-models"));

    private readonly string _root;
    private readonly object _sync = new();
    private readonly Dictionary<string, TranslationModelProfile> _profiles = new();
    private TranslationModelProfile[] _profilesSnapshot = [];

    private sealed record Manifest(
        string Name,
        long Size,
        string Hash,
        TranslationPromptKind PromptKind,
        string? ModelPath = null);

    internal TranslationModelProfile[] Profiles
    {
        get
        {
            lock (_sync)
            {
                return _profilesSnapshot;
            }
        }
    }

    internal CustomTranslationModels(string root)
    {
        _root = Path.GetFullPath(root);
        LoadExistingManifests();
    }

    internal void Forget(string id)
    {
        lock (_sync)
        {
            _profiles.Remove(id);
            _profilesSnapshot = [.. _profiles.Values];
        }
    }

    internal async Task<TranslationModelProfile> ImportAsync(
        string source,
        TranslationPromptKind kind,
        CancellationToken ct,
        IProgress<double>? progress = null)
    {
        ct.ThrowIfCancellationRequested();
        Directory.CreateDirectory(_root);
        TranslationModelProfile imported = await RustTranslationEngine
            .ImportCustomModelAsync(_root, source, kind, ct)
            .ConfigureAwait(false);
        string directory = Path.Combine(_root, imported.Id);
        using var lease = AppFileCleanupService.Protect(directory);
        bool committed = false;
        try
        {
            ct.ThrowIfCancellationRequested();
            TranslationModelStore.Asset asset = imported.Assets[0];
            var manifest = new Manifest(imported.DisplayName, asset.Size, imported.Revision, kind);
            await File.WriteAllTextAsync(Path.Combine(directory, "verified.txt"), imported.Revision, ct)
                .ConfigureAwait(false);
            string partPath = Path.Combine(directory, "custom.json.part");
            string manifestPath = Path.Combine(directory, "custom.json");
            await File.WriteAllTextAsync(partPath, JsonSerializer.Serialize(manifest), ct)
                .ConfigureAwait(false);
            ct.ThrowIfCancellationRequested();
            File.Move(partPath, manifestPath, overwrite: true);
            progress?.Report(100d);
            ct.ThrowIfCancellationRequested();
            lock (_sync)
            {
                _profiles[imported.Id] = imported;
                _profilesSnapshot = [.. _profiles.Values];
            }

            committed = true;
            return imported;
        }
        finally
        {
            if (!committed)
            {
                CleanupDirectory(directory);
            }
        }
    }

    private void LoadExistingManifests()
    {
        if (!Directory.Exists(_root))
        {
            return;
        }

        foreach (string directory in Directory.EnumerateDirectories(_root, "custom-*"))
        {
            string id = Path.GetFileName(directory);
            if (vn_custom_translation_models_is_valid_id(id.AsSpan(), id.Length, out byte validId) != 0 || validId == 0)
            {
                continue;
            }

            TryLoadManifest(directory, id);
        }
    }

    private void TryLoadManifest(string directory, string id)
    {
        try
        {
            string path = Path.Combine(directory, "custom.json");
            if (!File.Exists(path) || new FileInfo(path).Length > MaxManifestBytes)
            {
                return;
            }

            var manifest = JsonSerializer.Deserialize<Manifest>(File.ReadAllText(path));
            string manifestHash = manifest?.Hash ?? string.Empty;
            if (manifest == null ||
                string.IsNullOrWhiteSpace(manifest.Name) ||
                manifest.Name.Length > MaxDisplayNameLength ||
                manifest.Size <= MinGgufBytes ||
                vn_custom_translation_models_is_valid_sha256_hex(
                    manifestHash.AsSpan(), manifestHash.Length, out byte validHash) != 0 ||
                validHash == 0 ||
                !Enum.IsDefined(manifest.PromptKind))
            {
                return;
            }

            _profiles[id] = CreateProfile(id, manifest);
            _profilesSnapshot = [.. _profiles.Values];
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            // Ignore unreadable or corrupt custom manifests.
        }
    }

    private static TranslationModelProfile CreateProfile(string id, Manifest manifest) =>
        new(id, string.Empty, manifest.Hash, [new(manifest.ModelPath ?? "model.gguf", string.Empty, manifest.Size, manifest.Hash)])
        {
            DisplayName = manifest.Name,
            IsCustom = true,
            PromptKind = manifest.PromptKind,
        };

    private static void CleanupDirectory(string directory)
    {
        foreach (string name in new[] { "model.gguf", "verified.txt", "custom.json.part", "custom.json" })
        {
            try
            {
                File.Delete(Path.Combine(directory, name));
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                // Best-effort staging cleanup.
            }
        }

        try
        {
            Directory.Delete(directory);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            // Best-effort staging directory cleanup.
        }
    }
}
