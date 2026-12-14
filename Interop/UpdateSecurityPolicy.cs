using VNotch.Interop;

namespace VNotch.Services;

public sealed class UpdateSecurityPolicy
{
    public const long MaximumInstallerBytes = 500L * 1024 * 1024;

    private readonly IReadOnlySet<string> _allowedPublisherNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
    private readonly IReadOnlySet<string> _allowedCertificateThumbprints = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

    public bool RequireAuthenticode { get; init; }

    public static UpdateSecurityPolicy ProductionDefault { get; } = new()
    {
        RequireAuthenticode = true,
        AllowedPublisherNames = new HashSet<string> { "SignPath Foundation" }
    };

    public IReadOnlySet<string> AllowedPublisherNames
    {
        get => _allowedPublisherNames;
        init => _allowedPublisherNames = value?
            .Select(s => s?.Trim() ?? string.Empty)
            .Where(s => !string.IsNullOrWhiteSpace(s))
            .ToHashSet(StringComparer.OrdinalIgnoreCase)
            ?? new HashSet<string>(StringComparer.OrdinalIgnoreCase);
    }

    public IReadOnlySet<string> AllowedCertificateThumbprints
    {
        get => _allowedCertificateThumbprints;
        init => _allowedCertificateThumbprints = value?
            .Select(UpdaterSafeHandle.NormalizeThumbprint)
            .Where(s => !string.IsNullOrWhiteSpace(s))
            .ToHashSet(StringComparer.OrdinalIgnoreCase)
            ?? new HashSet<string>(StringComparer.OrdinalIgnoreCase);
    }

    // Untrusted process environment variables must never weaken or alter updater trust policy.
    public static UpdateSecurityPolicy FromEnvironment() => new();

    public bool IsTrustedSignature(string installerPath, out string reason) =>
        UpdaterSafeHandle.VerifyAuthenticode(
            installerPath,
            RequireAuthenticode,
            AllowedPublisherNames,
            AllowedCertificateThumbprints,
            out reason);
}
