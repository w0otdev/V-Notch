using System.Buffers;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using VNotch.Interop;

namespace VNotch.Services.AiUsage;

internal enum ClaudeBridgeSetup { Installed, AlreadyInstalled, ExistingStatusLine }

internal readonly record struct ClaudeBridgeSetupStatus(
    bool HasSettingsFile,
    bool HasStatusLine,
    bool MatchesBridgeCommand,
    bool HasCustomApiEndpoint,
    bool NeedsRepair = false)
{
    internal bool IsConnected => MatchesBridgeCommand && !NeedsRepair;
}

/// <summary>
/// Thin facade over native Rust M05 <c>vn_claude_bridge_*</c> JSONC patching and reparse-checked atomic file deploys.
/// </summary>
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
        string configDirectory = Environment.GetEnvironmentVariable("CLAUDE_CONFIG_DIR")
            ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".claude");
        _settingsPath = settingsPath ?? Path.Combine(configDirectory, "settings.json");
    }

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
                return vn_claude_bridge_build_command_v2(utf8[..len], (uint)len, out owned) == 0
                    ? Encoding.UTF8.GetString(owned.AsSpan())
                    : string.Empty;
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
        (int rc, string json) = M05Native.RunClaudeBridgeCustomOp(1, _directory, _settingsPath);
        ThrowIfNativeError(rc);
        using var doc = JsonDocument.Parse(json);
        return doc.RootElement.GetString() switch
        {
            "Installed" or "installed" => ClaudeBridgeSetup.Installed,
            "AlreadyInstalled" or "alreadyInstalled" => ClaudeBridgeSetup.AlreadyInstalled,
            _ => ClaudeBridgeSetup.ExistingStatusLine,
        };
    }

    internal bool Remove()
    {
        (int rc, string json) = M05Native.RunClaudeBridgeCustomOp(2, _directory, _settingsPath);
        ThrowIfNativeError(rc);
        using var doc = JsonDocument.Parse(json);
        return doc.RootElement.TryGetProperty("removed", out JsonElement r) && r.ValueKind == JsonValueKind.True;
    }

    internal ClaudeBridgeSetupStatus InspectSetupState()
    {
        (int rc, string json) = M05Native.RunClaudeBridgeCustomOp(0, _directory, _settingsPath);
        if (rc != (int)NativeStatus.Ok || string.IsNullOrEmpty(json))
        {
            return default;
        }

        using var doc = JsonDocument.Parse(json);
        JsonElement root = doc.RootElement;
        return new ClaudeBridgeSetupStatus(
            root.TryGetProperty("hasSettingsFile", out JsonElement f) && f.ValueKind == JsonValueKind.True,
            root.TryGetProperty("hasStatusLine", out JsonElement s) && s.ValueKind == JsonValueKind.True,
            root.TryGetProperty("matchesBridgeCommand", out JsonElement m) && m.ValueKind == JsonValueKind.True,
            root.TryGetProperty("hasCustomApiEndpoint", out JsonElement c) && c.ValueKind == JsonValueKind.True,
            root.TryGetProperty("needsRepair", out JsonElement r) && r.ValueKind == JsonValueKind.True);
    }

    private static void ThrowIfNativeError(int rc)
    {
        if (rc == (int)NativeStatus.Ok)
        {
            return;
        }

        if (rc == (int)NativeStatus.InvalidArgument)
        {
            throw new JsonException("Invalid Claude settings.");
        }

        throw new IOException("Claude bridge file operation failed.");
    }
}
