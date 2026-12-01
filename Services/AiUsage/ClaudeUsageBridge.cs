using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using VNotch.Interop;

namespace VNotch.Services.AiUsage;

internal enum ClaudeBridgeSetup { Installed, AlreadyInstalled, ExistingStatusLine }

internal readonly record struct ClaudeBridgeSetupStatus(
    bool HasSettingsFile,
    bool HasStatusLine,
    bool MatchesBridgeCommand,
    bool HasCustomApiEndpoint);

internal sealed partial class ClaudeUsageBridge
{
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_claude_bridge_build_command_v2(
        ReadOnlySpan<byte> scriptUtf8,
        uint scriptLen,
        out VnOwnedBytes outUtf8);

    private readonly string _directory;
    private readonly string _settingsPath;
    internal ClaudeUsageBridge(string? dataDirectory = null, string? settingsPath = null)
    {
        _directory = dataDirectory ?? Path.Combine(AppPaths.LocalAppDataRoot, "ai-usage");
        string configDirectory = Environment.GetEnvironmentVariable("CLAUDE_CONFIG_DIR") ??
            Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".claude");
        _settingsPath = settingsPath ?? Path.Combine(configDirectory, "settings.json");
    }

    // Encode the invocation so Git Bash and cmd both pass it unchanged. The path is
    // a PowerShell single-quoted literal; quotes, $, &, and spaces cannot become code.
    internal string Command
    {
        get
        {
            string script = Path.Combine(_directory, "claude-statusline.ps1");
            int maxBytes = Encoding.UTF8.GetMaxByteCount(script.Length);
            byte[]? rented = maxBytes > 1024 ? ArrayPool<byte>.Shared.Rent(maxBytes) : null;
            Span<byte> utf8 = rented is null ? stackalloc byte[1024] : rented;
            VnOwnedBytes owned = default;
            try
            {
                int len = Encoding.UTF8.GetBytes(script, utf8);
                if (vn_claude_bridge_build_command_v2(utf8[..len], (uint)len, out owned) != 0)
                {
                    return string.Empty;
                }

                return Encoding.UTF8.GetString(owned.AsSpan());
            }
            finally
            {
                owned.Free();
                if (rented is not null)
                {
                    ArrayPool<byte>.Shared.Return(rented);
                }
            }
        }
    }

    internal ClaudeBridgeSetup Install()
    {
        AiUsageFiles.CheckPath(_settingsPath);
        string? original = File.Exists(_settingsPath) ? AiUsageFiles.Read(_settingsPath, 1024 * 1024) : null;
        var settings = ParseSettings(original);
        if (settings["statusLine"] != null)
        {
            if (settings["statusLine"] is not JsonObject line || line["command"]?.GetValue<string>() != Command)
            {
                WriteScript();
                return ClaudeBridgeSetup.ExistingStatusLine;
            }
            WriteScript(); // Repair the owned script after an app upgrade/move.
            return ClaudeBridgeSetup.AlreadyInstalled;
        }
        WriteScript();
        settings["statusLine"] = new JsonObject { ["type"] = "command", ["command"] = Command };
        SaveSettings(settings, original);
        return ClaudeBridgeSetup.Installed;
    }

    internal bool Remove()
    {
        if (!File.Exists(_settingsPath)) return false;
        string original = AiUsageFiles.Read(_settingsPath, 1024 * 1024);
        var settings = ParseSettings(original);
        if (settings["statusLine"] is not JsonObject line || line["command"]?.GetValue<string>() != Command) return false;
        settings.Remove("statusLine");
        SaveSettings(settings, original);
        // Keep a custom replacement untouched. The cached numeric sample is safe to forget.
        string data = Path.Combine(_directory, "claude.json");
        AiUsageFiles.CheckPath(data);
        if (File.Exists(data)) File.Delete(data);
        return true;
    }

    private static JsonObject ParseSettings(string? text) => text == null ? new JsonObject() :
        JsonNode.Parse(text, documentOptions: new JsonDocumentOptions { AllowTrailingCommas = true, CommentHandling = JsonCommentHandling.Skip }) as JsonObject
        ?? throw new IOException("Invalid Claude settings.");

    internal ClaudeBridgeSetupStatus InspectSetupState()
    {
        try
        {
            AiUsageFiles.CheckPath(_settingsPath);
            if (!File.Exists(_settingsPath)) return default;
            var settings = ParseSettings(AiUsageFiles.Read(_settingsPath, 1024 * 1024));
            bool hasStatusLine = settings["statusLine"] != null;
            bool matchesBridge = settings["statusLine"] is JsonObject line &&
                string.Equals(line["command"]?.GetValue<string>(), Command, StringComparison.Ordinal);
            return new(true, hasStatusLine, matchesBridge, HasCustomEndpoint(settings));
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or InvalidOperationException)
        {
            return default;
        }
    }

    private static bool HasCustomEndpoint(JsonObject settings)
    {
        if (settings["apiKeyHelper"] != null) return true;
        if (settings["env"] is not JsonObject env) return false;
        if (!string.IsNullOrWhiteSpace(env["ANTHROPIC_API_KEY"]?.ToString()) ||
            !string.IsNullOrWhiteSpace(env["ANTHROPIC_AUTH_TOKEN"]?.ToString()))
            return true;
        string? baseUrl = env["ANTHROPIC_BASE_URL"]?.ToString();
        if (string.IsNullOrWhiteSpace(baseUrl)) return false;
        return !Uri.TryCreate(baseUrl, UriKind.Absolute, out var uri) ||
            !string.Equals(uri.Host, "api.anthropic.com", StringComparison.OrdinalIgnoreCase);
    }

    private void SaveSettings(JsonObject settings, string? original)
    {
        AiUsageFiles.CheckPath(_settingsPath);
        Directory.CreateDirectory(Path.GetDirectoryName(_settingsPath)!);
        if ((File.Exists(_settingsPath) ? AiUsageFiles.Read(_settingsPath, 1024 * 1024) : null) != original)
            throw new IOException("Claude settings changed during setup. Retry.");
        if (original != null)
            AiUsageFiles.WriteAtomic(_settingsPath + ".v-notch-backup-" + Guid.NewGuid().ToString("N"), original);
        using var stream = new MemoryStream();
        using (var writer = new Utf8JsonWriter(stream, new JsonWriterOptions { Indented = true }))
        {
            settings.WriteTo(writer);
            writer.Flush();
        }
        AiUsageFiles.WriteAtomic(_settingsPath, Encoding.UTF8.GetString(stream.GetBuffer(), 0, (int)stream.Length) + Environment.NewLine);
    }

    private void WriteScript()
    {
        using var resource = typeof(ClaudeUsageBridge).Assembly.GetManifestResourceStream("VNotch.ClaudeUsageBridge.ps1")
            ?? throw new IOException("Claude usage bridge unavailable.");
        using var reader = new StreamReader(resource);
        AiUsageFiles.WriteAtomic(Path.Combine(_directory, "claude-statusline.ps1"), reader.ReadToEnd());
    }

}
