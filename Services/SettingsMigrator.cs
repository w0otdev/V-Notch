using System.Security.Cryptography;
using System.Text.Json;
using VNotch.Interop;
using VNotch.Models;

namespace VNotch.Services;

public static class SettingsMigrator
{
    public const int CurrentVersion = 15;

    private sealed record MigrateResponseDto(NotchSettings Settings, bool Migrated, bool IsForwardVersion);
    private sealed record MigrationDiagnosticDto(string? ErrorCode, int? UnsupportedVersion, string? Message);

    public static string AppendCsvTokenIfMissing(string csv, string token) =>
        SettingsStoreSafeHandle.AppendCsvTokenIfMissing(csv, token);

    public static (NotchSettings settings, bool migrated) Migrate(string rawJson)
    {
        if (string.IsNullOrWhiteSpace(rawJson))
        {
            throw new JsonException("Settings JSON is null or empty");
        }

        int rc = SettingsStoreSafeHandle.TryMigrateJson(rawJson, out string responseJson);
        if (rc == (int)NativeStatus.Unauthorized)
        {
            throw new CryptographicException("DPAPI protection failed during settings migration.");
        }

        if (rc == (int)NativeStatus.InvalidArgument)
        {
            throw CreateInvalidSettingsException(responseJson);
        }

        NativeResult.RequireSuccess(rc, nameof(SettingsStoreSafeHandle.TryMigrateJson));
        MigrateResponseDto resp = JsonSerializer.Deserialize<MigrateResponseDto>(
            responseJson,
            SettingsStoreSafeHandle.FfiJsonOptions)
            ?? throw new JsonException("Settings migration returned null response.");
        return (resp.Settings, resp.Migrated);
    }

    private static JsonException CreateInvalidSettingsException(string diagnosticJson)
    {
        if (!string.IsNullOrWhiteSpace(diagnosticJson))
        {
            try
            {
                MigrationDiagnosticDto? diag = JsonSerializer.Deserialize<MigrationDiagnosticDto>(
                    diagnosticJson,
                    SettingsStoreSafeHandle.FfiJsonOptions);
                if (!string.IsNullOrWhiteSpace(diag?.Message))
                {
                    return new JsonException(diag.Message);
                }
            }
            catch (JsonException)
            {
                // Fall back to generic message if diagnostic JSON itself is unexpected.
            }
        }

        return new JsonException("Settings JSON is malformed or has an unsupported version.");
    }
}
