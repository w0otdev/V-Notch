using System.IO;
using VNotch.Interop;
namespace VNotch.Services.Translation;

/// <summary>UI profile adapter over the native custom-model registry.</summary>
internal sealed class CustomTranslationModels
{
    internal static CustomTranslationModels Shared { get; } = new(Path.Combine(AppPaths.LocalAppDataRoot, "translation-models"));
    private readonly string _root;
    private readonly CustomModelRegistrySafeHandle _registry;
    private sealed record Manifest(string Name, long Size, string Hash, TranslationPromptKind PromptKind, string? ModelPath = null);
    private sealed record Entry(string Id, Manifest Manifest);
    internal CustomTranslationModels(string root) { _root = Path.GetFullPath(root); _registry = CustomModelRegistrySafeHandle.Create(_root); }
    internal TranslationModelProfile[] Profiles => _registry.Command<Entry[]>(new { operation = "list" }).Select(entry =>
        new TranslationModelProfile(entry.Id, "", entry.Manifest.Hash, [new(entry.Manifest.ModelPath ?? "model.gguf", "", entry.Manifest.Size, entry.Manifest.Hash)])
        { DisplayName = entry.Manifest.Name, IsCustom = true, PromptKind = entry.Manifest.PromptKind }).ToArray();
    internal void Forget(string id) => _registry.Command<bool>(new { operation = "forget", id });
    internal async Task<TranslationModelProfile> ImportAsync(string source, TranslationPromptKind kind, CancellationToken ct, IProgress<double>? progress = null)
    {
        ct.ThrowIfCancellationRequested();
        TranslationModelProfile imported = await RustTranslationEngine.ImportCustomModelAsync(_root, source, kind, ct).ConfigureAwait(false);
        bool committed = false;
        try
        {
            ct.ThrowIfCancellationRequested();
            progress?.Report(100d);
            ct.ThrowIfCancellationRequested();
            var asset = imported.Assets[0];
            _registry.Command<bool>(new { operation = "commit", id = imported.Id,
                manifest = new Manifest(imported.DisplayName, asset.Size, imported.Revision, kind) });
            committed = true;
            return imported;
        }
        finally
        {
            if (!committed)
            {
                try { _registry.Command<bool>(new { operation = "rollback", id = imported.Id }); }
                catch (Exception ex) { VNotch.Services.RuntimeLog.Warn("CUSTOM-MODEL", $"Import rollback failed: {ex.Message}"); }
            }
        }
    }
}
